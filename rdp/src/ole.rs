//! Files copied on the desktop, on this computer's clipboard (Windows). They go there as an OLE
//! data object holding virtual files (FileGroupDescriptorW and FileContents, as a mail program's
//! attachments do), so pasting in Explorer copies them with its own progress window and each
//! file's bytes come from the desktop only as Explorer reads them.
//!
//! The object lives on a thread of its own (OLE wants a single-threaded apartment that pumps
//! messages); Explorer's calls arrive there, and a read waits for the session to bring the bytes.
//!
//! The same thread reads such objects other programs put on the clipboard (`look`, `part`): files
//! copied on another desktop, in another tab, or a mail's attachments, for this one to paste.

use crate::clip::{Event, Read, RemoteFile};
use ironrdp_cliprdr::pdu::{ClipboardFileAttributes, FileContentsFlags, FileContentsRequest, FileContentsResponse, FileDescriptor};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{GetClipboardOwner, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    DROPEFFECT_COPY, OleGetClipboard, OleInitialize, OleSetClipboard, ReleaseStgMedium,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FD_WRITESTIME, FILEDESCRIPTORW, SHCreateStdEnumFmtEtc,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, TranslateMessage, WM_APP,
};
use windows::core::{BOOL, Error, HRESULT, Ref, Result, implement, w};

/// One read asks the desktop for this much at most. Smaller pieces, several on their way at once
/// (`Ahead`), so the picture and what is typed get their turn between them.
const CHUNK: u32 = 256 << 10;
/// Pieces of a file asked for at once: from the first, to the last.
const PIECES: (usize, usize) = (2, 32);
/// More pieces are asked for at once while an answer takes no longer than this over the quickest one:
/// past that they only wait in line, and the picture behind them.
const QUEUED: Duration = Duration::from_millis(80);
/// Small files are asked for before Explorer comes to them, this many and this many bytes in all: a
/// folder of them would else wait for the network once a file.
const NEXT_FILES: usize = 32;
const NEXT_BYTES: u64 = 2 << 20;
/// A read the desktop hasn't answered in this long fails (the paste stops with an error).
const WAIT: Duration = Duration::from_secs(60);
/// A file's size before it is known.
const UNKNOWN: u64 = u64::MAX;
/// FILE_ATTRIBUTE_DIRECTORY and FILE_ATTRIBUTE_NORMAL (the file system's feature, for two numbers).
const DIRECTORY: u32 = 0x10;
const NORMAL: u32 = 0x80;

/// Files taken from other programs that can still be read: the last few copies, as a paste under way
/// goes on reading the one it began with.
const KEPT: usize = 4;

/// What the clipboard thread is asked for.
enum Job {
    /// Put the desktop's files on the clipboard, under this number (`clip::Read::list`).
    Offer(u32, Vec<RemoteFile>),
    /// See what another program has there.
    Look,
    /// Read part of one of its files.
    Part(u32, FileContentsRequest),
}

/// The clipboard thread: `offer` puts a desktop's files on the clipboard.
#[derive(Clone, Debug)]
pub struct Ole {
    thread: u32,
    jobs: mpsc::Sender<Job>,
}

impl Ole {
    /// Starts the thread; reads of the files it offers, and what it finds, go to `events`. None if
    /// OLE won't start.
    pub fn start(events: UnboundedSender<Event>) -> Option<Self> {
        let (jobs, todo) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: this thread's own apartment and message queue; the loop below pumps it.
            unsafe {
                if OleInitialize(None).is_err() {
                    return;
                }
                let mut msg = MSG::default();
                // Makes the queue, so `ask`'s posts aren't lost.
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let _ = tx.send(GetCurrentThreadId());
                let formats = Formats::get();
                // What was taken from other programs.
                let mut theirs: Vec<Theirs> = vec![];
                let mut number = 0;
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    if msg.message == WM_APP && msg.hwnd.is_invalid() {
                        while let Ok(job) = todo.try_recv() {
                            match job {
                                Job::Offer(list, files) => {
                                    let obj: IDataObject = Files { list, files, formats, events: events.clone(), next: Mutex::default() }.into();
                                    let _ = OleSetClipboard(&obj);
                                }
                                Job::Look => {
                                    // The desktop's own files (OLE's clipboard window is in this process).
                                    let mut owner = 0;
                                    GetWindowThreadProcessId(GetClipboardOwner().unwrap_or_default(), Some(&mut owner));
                                    let own = owner == std::process::id();
                                    let found = if own { None } else { OleGetClipboard().ok().and_then(|data| listed(&data, formats).map(|f| (data, f))) };
                                    let _ = events.send(Event::Found(found.map(|(data, (files, at))| {
                                        number += 1;
                                        theirs.insert(0, Theirs { number, data, at, open: None });
                                        theirs.truncate(KEPT);
                                        (number, files)
                                    })));
                                }
                                Job::Part(number, r) => {
                                    let part = theirs.iter_mut().find(|t| t.number == number).and_then(|t| t.part(&r, formats));
                                    let _ = events.send(Event::Part(part.unwrap_or_else(|| FileContentsResponse::new_error(r.stream_id))));
                                }
                            }
                        }
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
        Some(Self { thread: rx.recv().ok()?, jobs })
    }

    fn ask(&self, job: Job) {
        let _ = self.jobs.send(job);
        // SAFETY: posting to a thread that has a message queue (made before `start` returned).
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0));
        }
    }

    /// Puts the desktop's file list `list` on the clipboard here.
    pub fn offer(&self, list: u32, files: Vec<RemoteFile>) {
        self.ask(Job::Offer(list, files));
    }

    /// Looks for files another program has on the clipboard; `Event::Found` answers.
    pub fn look(&self) {
        self.ask(Job::Look);
    }

    /// Reads part of a file of the copy found under `number`; `Event::Part` answers.
    pub fn part(&self, number: u32, r: FileContentsRequest) {
        self.ask(Job::Part(number, r));
    }
}

/// Files another program has on the clipboard.
struct Theirs {
    number: u32,
    data: IDataObject,
    /// Each file's place in the program's own list, by its index in the one the desktop got.
    at: Vec<i32>,
    /// The file read last, kept open: a desktop reads one from start to end.
    open: Option<(i32, Content)>,
}

/// One such file's bytes, as the program gives them.
enum Content {
    Stream(IStream),
    Bytes(Vec<u8>),
}

impl Theirs {
    fn part(&mut self, r: &FileContentsRequest, formats: Formats) -> Option<FileContentsResponse<'static>> {
        let at = *self.at.get(usize::try_from(r.index).ok()?)?;
        if self.open.as_ref().is_none_or(|(i, _)| *i != at) {
            self.open = Some((at, content(&self.data, formats, at)?));
        }
        let (_, content) = self.open.as_ref()?;
        // SAFETY: plain calls on a stream this thread holds; reads go to a buffer of the size given.
        unsafe {
            let size = match content {
                Content::Stream(s) => {
                    let mut end = 0;
                    s.Seek(0, STREAM_SEEK_END, Some(&mut end)).ok()?;
                    end
                }
                Content::Bytes(b) => b.len() as u64,
            };
            if r.flags.contains(FileContentsFlags::SIZE) {
                return Some(FileContentsResponse::new_size_response(r.stream_id, size));
            }
            // Never more than there is: the desktop names the size.
            let n = u64::from(r.requested_size).min(size.saturating_sub(r.position)) as usize;
            let out = match content {
                Content::Bytes(b) => b.get(r.position as usize..)?[..n].to_vec(),
                Content::Stream(s) => {
                    s.Seek(r.position as i64, STREAM_SEEK_SET, None).ok()?;
                    let mut out = vec![0u8; n];
                    let mut got = 0;
                    while got < n {
                        let mut k = 0u32;
                        s.Read(out[got..].as_mut_ptr().cast(), (n - got) as u32, Some(&mut k)).ok().ok()?;
                        if k == 0 {
                            break;
                        }
                        got += k as usize;
                    }
                    out.truncate(got);
                    out
                }
            };
            Some(FileContentsResponse::new_data_response(r.stream_id, out))
        }
    }
}

/// The files `data` holds, as the desktop gets them, with each one's place in `data`'s own list.
fn listed(data: &IDataObject, formats: Formats) -> Option<(Vec<FileDescriptor>, Vec<i32>)> {
    let bytes = medium(data, &Formats::etc(formats.descriptor, TYMED_HGLOBAL, -1), global)?;
    let found = described(&bytes);
    (!found.0.is_empty()).then_some(found)
}

/// The files of a FILEGROUPDESCRIPTORW's bytes. The channel skips a name it won't send, which would
/// shift the files after it: such a one is left out here, and each kept one's place is noted.
fn described(bytes: &[u8]) -> (Vec<FileDescriptor>, Vec<i32>) {
    let each = bytes.get(4..).unwrap_or_default().as_chunks::<{ std::mem::size_of::<FILEDESCRIPTORW>() }>().0;
    let count = bytes.get(..4).map_or(0, |n| u32::from_le_bytes(n.try_into().expect("4 bytes")) as usize);
    let mut out = (vec![], vec![]);
    for (i, d) in each.iter().take(count).enumerate() {
        // SAFETY: the chunk is as long as this plain C struct, which any bytes make.
        let d = unsafe { d.as_ptr().cast::<FILEDESCRIPTORW>().read_unaligned() };
        let (flags, name) = (d.dwFlags, d.cFileName);
        let name = String::from_utf16_lossy(&name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())]).replace('/', "\\");
        let (folder, file) = name.rsplit_once('\\').map_or((None, name.as_str()), |(f, n)| (Some(f), n));
        if file.is_empty() || name.starts_with('\\') || name.as_bytes().get(1) == Some(&b':') {
            continue;
        }
        let has = |f: windows::Win32::UI::Shell::FD_FLAGS| flags & f.0 as u32 != 0;
        let dir = has(FD_ATTRIBUTES) && d.dwFileAttributes & DIRECTORY != 0;
        let mut f = FileDescriptor::new(file).with_attributes(if dir { ClipboardFileAttributes::DIRECTORY } else { ClipboardFileAttributes::NORMAL });
        if has(FD_FILESIZE) && !dir {
            f = f.with_file_size(u64::from(d.nFileSizeHigh) << 32 | u64::from(d.nFileSizeLow));
        }
        if has(FD_WRITESTIME) {
            let t = d.ftLastWriteTime;
            f = f.with_last_write_time(u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime));
        }
        if let Some(folder) = folder {
            f = f.with_relative_path(folder);
        }
        out.0.push(f);
        out.1.push(i as i32);
    }
    out
}

/// File `at` of `data`.
fn content(data: &IDataObject, formats: Formats, at: i32) -> Option<Content> {
    let either = TYMED(TYMED_ISTREAM.0 | TYMED_HGLOBAL.0);
    medium(data, &Formats::etc(formats.contents, either, at), |m| {
        if m.tymed == TYMED_ISTREAM.0 as u32 {
            // SAFETY: the medium says it holds a stream.
            unsafe { (*m.u.pstm).clone() }.map(Content::Stream)
        } else {
            global(m).map(Content::Bytes)
        }
    })
}

/// What `take` makes of `data`'s answer to `f`, which is let go of after.
fn medium<T>(data: &IDataObject, f: &FORMATETC, take: impl FnOnce(&STGMEDIUM) -> Option<T>) -> Option<T> {
    // SAFETY: a valid FORMATETC; the medium is ours to release once read.
    unsafe {
        let mut m = data.GetData(f).ok()?;
        let out = take(&m);
        ReleaseStgMedium(&mut m);
        out
    }
}

/// The bytes of an HGLOBAL medium.
fn global(m: &STGMEDIUM) -> Option<Vec<u8>> {
    if m.tymed != TYMED_HGLOBAL.0 as u32 {
        return None;
    }
    // SAFETY: the medium says it holds a global block, read whole while it's locked.
    unsafe {
        let h = m.u.hGlobal;
        let p = GlobalLock(h);
        if p.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(p.cast::<u8>(), GlobalSize(h)).to_vec();
        let _ = GlobalUnlock(h);
        Some(out)
    }
}

/// The registered clipboard formats a virtual file paste uses.
#[derive(Clone, Copy)]
struct Formats {
    descriptor: u16,
    contents: u16,
    effect: u16,
}

impl Formats {
    fn get() -> Self {
        // SAFETY: registering format names; the same name always gives the same number.
        unsafe {
            Self {
                descriptor: RegisterClipboardFormatW(w!("FileGroupDescriptorW")) as u16,
                contents: RegisterClipboardFormatW(w!("FileContents")) as u16,
                effect: RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16,
            }
        }
    }

    fn etc(format: u16, tymed: TYMED, lindex: i32) -> FORMATETC {
        FORMATETC { cfFormat: format, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex, tymed: tymed.0 as u32 }
    }
}

#[implement(IDataObject)]
struct Files {
    list: u32,
    files: Vec<RemoteFile>,
    formats: Formats,
    events: UnboundedSender<Event>,
    /// Small files asked for ahead (`NEXT_FILES`), by index, and the first index not yet looked at.
    next: Mutex<(HashMap<usize, Piece>, usize)>,
}

impl Files_Impl {
    /// Asks for file `index` whole if it's small, and for the small ones after it; what came of `index`.
    fn small(&self, index: usize) -> Option<Piece> {
        let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
        let (coming, seen) = &mut *next;
        // Files passed over won't be read any more (one skipped in Explorer's question).
        coming.retain(|&i, _| i >= index);
        let size = |i: usize| self.files[i].size.filter(|&s| !self.files[i].dir && s > 0 && s <= u64::from(CHUNK));
        let mut bytes: u64 = coming.keys().filter_map(|&i| size(i)).sum();
        *seen = (*seen).max(index);
        while *seen < self.files.len() && coming.len() < NEXT_FILES && bytes < NEXT_BYTES {
            if let Some(s) = size(*seen) {
                bytes += s;
                coming.insert(*seen, Piece::ask(&self.events, self.list, *seen as u32, 0, s as u32)?);
            }
            *seen += 1;
        }
        coming.remove(&index)
    }

    /// Which of the formats `f` asks for, if it's one of them in a medium offered.
    fn which(&self, f: *const FORMATETC) -> Option<(u16, i32)> {
        // SAFETY: COM hands a valid FORMATETC or null.
        let f = unsafe { f.as_ref()? };
        let fm = self.formats;
        let medium = if f.cfFormat == fm.contents { TYMED_ISTREAM } else { TYMED_HGLOBAL };
        ([fm.descriptor, fm.contents, fm.effect].contains(&f.cfFormat) && f.tymed & medium.0 as u32 != 0).then_some((f.cfFormat, f.lindex))
    }
}

/// An HGLOBAL medium holding `bytes`.
fn hglobal(bytes: &[u8]) -> Result<STGMEDIUM> {
    // SAFETY: a fresh block of the right size, locked while it's written.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(h);
        if p.is_null() {
            return Err(Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(h);
        Ok(STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: ManuallyDrop::new(None) })
    }
}

/// FILEGROUPDESCRIPTORW: the count, then one FILEDESCRIPTORW per file.
fn descriptors(files: &[RemoteFile]) -> Vec<u8> {
    let mut out = (files.len() as u32).to_le_bytes().to_vec();
    for f in files {
        let mut d = FILEDESCRIPTORW {
            dwFlags: (FD_ATTRIBUTES.0 | FD_PROGRESSUI.0) as u32,
            dwFileAttributes: if f.dir { DIRECTORY } else { NORMAL },
            ..Default::default()
        };
        if let Some(s) = f.size.filter(|_| !f.dir) {
            d.dwFlags |= FD_FILESIZE.0 as u32;
            (d.nFileSizeHigh, d.nFileSizeLow) = ((s >> 32) as u32, s as u32);
        }
        if let Some(t) = f.written {
            d.dwFlags |= FD_WRITESTIME.0 as u32;
            d.ftLastWriteTime = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
        }
        // The struct is packed: its name is filled whole, not through a reference into it.
        let mut name = [0u16; 260];
        for (slot, c) in name.iter_mut().zip(f.path.encode_utf16().take(259)) {
            *slot = c;
        }
        d.cFileName = name;
        // SAFETY: a plain C struct, read as its bytes.
        out.extend_from_slice(unsafe {
            std::slice::from_raw_parts((&raw const d).cast::<u8>(), std::mem::size_of::<FILEDESCRIPTORW>())
        });
    }
    out
}

impl IDataObject_Impl for Files_Impl {
    fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
        let Some((format, lindex)) = self.which(f) else { return Err(DV_E_FORMATETC.into()) };
        let fm = self.formats;
        if format == fm.descriptor {
            return hglobal(&descriptors(&self.files));
        }
        if format == fm.effect {
            return hglobal(&DROPEFFECT_COPY.0.to_le_bytes());
        }
        let index = usize::try_from(lindex).ok().filter(|&i| self.files.get(i).is_some_and(|f| !f.dir));
        let Some(index) = index else { return Err(DV_E_LINDEX.into()) };
        let stream: IStream = Stream {
            list: self.list,
            index: index as u32,
            size: AtomicU64::new(self.files[index].size.unwrap_or(UNKNOWN)),
            pos: AtomicU64::new(0),
            events: self.events.clone(),
            ahead: Mutex::new(Ahead::new(self.small(index))),
        }
        .into();
        Ok(STGMEDIUM { tymed: TYMED_ISTREAM.0 as u32, u: STGMEDIUM_0 { pstm: ManuallyDrop::new(Some(stream)) }, pUnkForRelease: ManuallyDrop::new(None) })
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
        if self.which(f).is_some() { S_OK } else { DV_E_FORMATETC }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        // SAFETY: COM hands a FORMATETC to fill, or null.
        if let Some(out) = unsafe { out.as_mut() } {
            out.ptd = std::ptr::null_mut();
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        // Explorer reports how the paste went; nothing here needs it.
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let fm = self.formats;
        let all = [
            Formats::etc(fm.descriptor, TYMED_HGLOBAL, -1),
            Formats::etc(fm.contents, TYMED_ISTREAM, -1),
            Formats::etc(fm.effect, TYMED_HGLOBAL, -1),
        ];
        // SAFETY: the shell copies the array into the enumerator it makes.
        unsafe { SHCreateStdEnumFmtEtc(&all) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Part of a desktop file, asked for and on its way.
struct Piece {
    at: u64,
    size: u32,
    asked: Instant,
    answer: mpsc::Receiver<Option<Vec<u8>>>,
}

impl Piece {
    fn ask(events: &UnboundedSender<Event>, list: u32, index: u32, at: u64, size: u32) -> Option<Self> {
        let (tx, answer) = mpsc::channel();
        events.send(Event::Read(Read { list, index, position: at, size, reply: tx })).ok()?;
        Some(Self { at, size, asked: Instant::now(), answer })
    }
}

/// What a stream has of its file beyond what was read: Explorer reads a file from start to end, a piece
/// at a time, and would wait for the network at each.
struct Ahead {
    /// The piece being read, the place in the file it is from, and what of it was read.
    got: Vec<u8>,
    at: u64,
    read: usize,
    coming: VecDeque<Piece>,
    /// Pieces to have on their way, and the quickest answer so far (`QUEUED`).
    pieces: usize,
    quickest: Duration,
}

impl Ahead {
    fn new(first: Option<Piece>) -> Self {
        Self { got: vec![], at: 0, read: 0, coming: first.into_iter().collect(), pieces: PIECES.0, quickest: Duration::MAX }
    }
}

/// One desktop file's bytes, read from the desktop as they're asked for, and a little ahead.
#[implement(IStream)]
struct Stream {
    list: u32,
    index: u32,
    size: AtomicU64,
    pos: AtomicU64,
    events: UnboundedSender<Event>,
    ahead: Mutex<Ahead>,
}

impl Stream_Impl {
    /// Asks the session for a part of the file (`size` 0: its length); None if that failed.
    fn ask(&self, position: u64, size: u32) -> Option<Vec<u8>> {
        Piece::ask(&self.events, self.list, self.index, position, size)?.answer.recv_timeout(WAIT).ok().flatten()
    }

    /// Up to `out.len()` bytes from `pos` in a file of `size`, and more asked for behind them. None if
    /// the desktop gave none.
    fn part(&self, pos: u64, size: u64, out: &mut [u8]) -> Option<usize> {
        let a = &mut *self.ahead.lock().unwrap_or_else(|e| e.into_inner());
        if a.at + a.read as u64 != pos || a.read == a.got.len() {
            // Read on, or from somewhere else (`Seek`): what was asked for there is of no use.
            if a.coming.front().is_some_and(|p| p.at != pos) {
                a.coming.clear();
            }
            let mut from = a.coming.back().map_or(pos, |p| p.at + u64::from(p.size));
            while from < size && a.coming.len() < a.pieces {
                let n = (size - from).min(u64::from(CHUNK)) as u32;
                a.coming.push_back(Piece::ask(&self.events, self.list, self.index, from, n)?);
                from += u64::from(n);
            }
            let p = a.coming.pop_front()?;
            let got = p.answer.recv_timeout(WAIT).ok().flatten()?;
            let took = p.asked.elapsed();
            a.quickest = a.quickest.min(took);
            a.pieces = if took <= a.quickest + QUEUED { a.pieces + 1 } else { a.pieces / 2 }.clamp(PIECES.0, PIECES.1);
            // (A piece that came short leaves a gap before the next: that one is asked for again.)
            (a.got, a.at, a.read) = (got, pos, 0);
            a.got.truncate(p.size as usize);
        }
        let n = out.len().min(a.got.len() - a.read);
        out[..n].copy_from_slice(&a.got[a.read..a.read + n]);
        a.read += n;
        Some(n)
    }

    fn size(&self) -> Option<u64> {
        let s = self.size.load(Relaxed);
        if s != UNKNOWN {
            return Some(s);
        }
        let s = u64::from_le_bytes(self.ask(0, 0)?.get(..8)?.try_into().ok()?);
        self.size.store(s, Relaxed);
        Some(s)
    }
}

impl ISequentialStream_Impl for Stream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        let Some(size) = self.size() else { return E_FAIL };
        let mut got = 0u32;
        while got < cb {
            let pos = self.pos.load(Relaxed);
            if pos >= size {
                break;
            }
            // SAFETY: the caller's buffer holds `cb` bytes, and `got < cb` of them are filled.
            let out = unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>().add(got as usize), (cb - got) as usize) };
            let Some(k) = self.part(pos, size, out) else {
                if got == 0 {
                    return E_FAIL;
                }
                break;
            };
            if k == 0 {
                break;
            }
            got += k as u32;
            self.pos.store(pos + k as u64, Relaxed);
        }
        // SAFETY: COM hands a count to fill, or null.
        if let Some(r) = unsafe { pcbread.as_mut() } {
            *r = got;
        }
        S_OK
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for Stream_Impl {
    fn Seek(&self, by: i64, origin: STREAM_SEEK, new: *mut u64) -> Result<()> {
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => self.pos.load(Relaxed),
            STREAM_SEEK_END => self.size().ok_or(Error::from(E_FAIL))?,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let to = base.checked_add_signed(by).ok_or(Error::from(STG_E_INVALIDFUNCTION))?;
        self.pos.store(to, Relaxed);
        // SAFETY: COM hands a position to fill, or null.
        if let Some(n) = unsafe { new.as_mut() } {
            *n = to;
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Ok(())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, st: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        let size = self.size().ok_or(Error::from(E_FAIL))?;
        // SAFETY: COM hands a STATSTG to fill; no name is given (null, as STATFLAG_NONAME would).
        if let Some(st) = unsafe { st.as_mut() } {
            *st = STATSTG { r#type: STGTY_STREAM.0 as u32, cbSize: size, ..Default::default() };
        }
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list this side writes reads back the same, folders and sizes with it, and a name the
    /// channel would skip doesn't shift the files after it.
    #[test]
    fn descriptors_read_back() {
        let f = |path: &str, dir, size| RemoteFile { path: path.into(), dir, size, written: Some(5 << 32 | 7) };
        let bytes = descriptors(&[f("top", true, None), f("C:\\x", false, Some(1)), f("top\\sub\\é.txt", false, Some(5_000_000_000)), f("b", false, None)]);
        let (files, at) = described(&bytes);
        let got: Vec<_> = files.iter().map(|f| (f.relative_path.as_deref(), f.name.as_str(), f.file_size, f.last_write_time)).collect();
        let t = Some(5 << 32 | 7);
        assert_eq!(got, [(None, "top", None, t), (Some("top\\sub"), "é.txt", Some(5_000_000_000), t), (None, "b", None, t)]);
        assert_eq!(at, [0, 2, 3]);
        assert!(described(&bytes[..3]).0.is_empty());
    }

    /// A desktop whose every answer takes `DELAY`: files read as Explorer does come whole, also after a
    /// seek and when an answer is short, and far sooner than one wait a read.
    #[test]
    fn files_are_read_ahead() {
        const DELAY: Duration = Duration::from_millis(20);
        let byte = |index: u32, at: u64| (at.wrapping_mul(31) >> 3) as u8 ^ index as u8;
        let (events, mut asked) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            while let Some(e) = asked.blocking_recv() {
                let Event::Read(r) = e else { continue };
                std::thread::spawn(move || {
                    std::thread::sleep(DELAY);
                    // One answer comes short, as a desktop may give less than it was asked for.
                    let n = if r.position == u64::from(CHUNK) { r.size / 2 } else { r.size };
                    let _ = r.reply.send(Some((0..u64::from(n)).map(|i| byte(r.index, r.position + i)).collect()));
                });
            }
        });
        const BIG: usize = 10 * CHUNK as usize + 123;
        let file = |size: usize| RemoteFile { path: "f".into(), dir: false, size: Some(size as u64), written: None };
        let files: Vec<_> = std::iter::once(file(BIG)).chain((0..64).map(|_| file(3000))).chain([file(0)]).collect();
        // SAFETY: registering format names; the streams are used on this thread alone.
        let formats = Formats::get();
        let data: IDataObject = Files { list: 1, files, formats, events, next: Mutex::default() }.into();
        let open = |i: i32| match content(&data, formats, i) {
            Some(Content::Stream(s)) => s,
            _ => panic!("no stream"),
        };
        let all = |s: &IStream| {
            let (mut out, mut buf) = (vec![], vec![0u8; 100_000]);
            loop {
                let mut n = 0;
                unsafe { s.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n)) }.ok().unwrap();
                if n == 0 {
                    return out;
                }
                out.extend_from_slice(&buf[..n as usize]);
            }
        };
        let want = |index: u32, from: u64, size: usize| (from..size as u64).map(|i| byte(index, i)).collect::<Vec<_>>();
        let start = Instant::now();
        let big = open(0);
        assert!(all(&big) == want(0, 0, BIG));
        unsafe { big.Seek(777, STREAM_SEEK_SET, None) }.unwrap();
        assert!(all(&big) == want(0, 777, BIG));
        for i in 1..65 {
            assert!(all(&open(i)) == want(i as u32, 0, 3000), "file {i}");
        }
        assert!(all(&open(65)).is_empty());
        let (took, one_by_one) = (start.elapsed(), DELAY * 88);
        assert!(took < one_by_one / 3, "{took:?}, one by one {one_by_one:?}");
    }
}
