//! The shared clipboard (MS-RDPECLIP, the `cliprdr` channel): text and pictures both ways, files
//! from here to the desktop (read from disk as the desktop asks for them) and, on Windows, files
//! from the desktop to here (`ole.rs`). xtermium decides what may cross: it offers this computer's
//! clipboard with `ToHelper::ClipText` / `ClipFiles` / `ClipImage` / `ClipVirtual`, hears of each
//! copy on the desktop as `FromHelper::ClipOffer` and asks for it with `ToHelper::ClipFetch`.
//! Files dropped on the desktop go the same way (`ToHelper::Drop`): RDP has no channel for a drop.

use crate::proto::FromHelper;
use crate::send;
use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFileAttributes, ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags,
    ClipboardPdu, FileContentsFlags, FileContentsRequest, FileContentsResponse, FileDescriptor, FormatDataRequest, FormatDataResponse,
    LockDataId, MAX_FILE_COUNT, OwnedFormatDataResponse,
};
use ironrdp_cliprdr::{Client, CliprdrClient, CliprdrSvcMessages};
use ironrdp_pdu::{PduResult, encode_err};
use ironrdp_session::ActiveStage;
use ironrdp_svc::SvcProcessor as _;
use std::collections::{HashMap, VecDeque};
use std::io::{Read as _, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Text bigger than this doesn't cross (xtermium's side refuses messages over 64 MiB).
pub const MAX_TEXT: usize = 16 << 20;
/// A picture bigger than this doesn't cross (an 8K screenshot is 130 MiB; xtermium's side refuses
/// messages over 64 MiB).
pub const MAX_IMAGE: usize = 60 << 20;

/// A desktop that can't lock what it pastes loses a copy under way when the clipboard changes: a
/// change waits until it has read nothing for this long.
const IDLE: Duration = Duration::from_secs(2);

/// What this computer's clipboard offers the desktop. Kept across reconnections.
#[derive(Debug, Default)]
pub enum Offer {
    #[default]
    Nothing,
    Text(String),
    /// Files and folders, as full paths here.
    Files(Vec<PathBuf>),
    /// A picture, as CF_DIB and as a PNG file (one may be empty).
    Image { dib: Vec<u8>, png: Vec<u8> },
    /// Files another program hands out itself, by their number and as it lists them (`ole.rs`).
    #[cfg_attr(not(windows), allow(dead_code))]
    Virtual(u32, Vec<FileDescriptor>),
}

/// A file or folder copied on the desktop.
#[derive(Clone, Debug)]
pub struct RemoteFile {
    /// Its path within what was copied, `folder\name`.
    pub path: String,
    pub dir: bool,
    pub size: Option<u64>,
    /// Last written, as a Windows FILETIME.
    pub written: Option<u64>,
}

/// A read of a desktop file for a paste here: `size` bytes from `position`, or with `size` 0 the
/// file's length as 8 bytes (little-endian). `list` is the file list it belongs to (`Clip::list`):
/// a newer copy on the desktop makes reads of an older list fail.
pub struct Read {
    pub list: u32,
    pub index: u32,
    pub position: u64,
    pub size: u32,
    pub reply: Sender<Option<Vec<u8>>>,
}

/// What the clipboard thread here (`ole.rs`) asks of the session, or brings it.
pub enum Event {
    Read(Read),
    /// After `Kit::look`: the files another program has on the clipboard, None if there are none
    /// (or they are the desktop's own).
    #[cfg_attr(not(windows), allow(dead_code))]
    Found(Option<(u32, Vec<FileDescriptor>)>),
    /// Part of such a file, for the desktop.
    #[cfg_attr(not(windows), allow(dead_code))]
    Part(FileContentsResponse<'static>),
}

/// Numbers the desktop's file lists across connections.
static LIST: AtomicU32 = AtomicU32::new(0);

/// The clipboard's state for the whole run: what is offered, and what the clipboard thread says.
pub struct Kit {
    offer: Arc<Mutex<Offer>>,
    pub events: UnboundedReceiver<Event>,
    /// Kept so `events` never ends.
    _events_tx: UnboundedSender<Event>,
    #[cfg(windows)]
    ole: Option<crate::ole::Ole>,
}

impl Kit {
    pub fn new() -> Self {
        let (tx, events) = unbounded_channel();
        Self {
            offer: Default::default(),
            events,
            #[cfg(windows)]
            ole: crate::ole::Ole::start(tx.clone()),
            _events_tx: tx,
        }
    }

    /// This computer's clipboard changed (as xtermium saw it), or files were dropped: what the
    /// desktop may paste from now on (`offer` tells it, if it's there).
    pub fn set(&self, offer: Offer) {
        *lock(&self.offer) = offer;
    }

    /// Looks for files another program hands out itself; `Event::Found` answers.
    pub fn look(&self) {
        #[cfg(windows)]
        if let Some(ole) = &self.ole {
            return ole.look();
        }
        let _ = self._events_tx.send(Event::Found(None));
    }

    /// The channel for a new connection.
    pub fn channel(&self) -> CliprdrClient {
        CliprdrClient::new(Box::new(Clip {
            todo: vec![],
            offer: self.offer.clone(),
            local: Local::default(),
            remote_text: None,
            remote_files: None,
            remote_image: None,
            asked: VecDeque::new(),
            list: 0,
            lists: HashMap::new(),
            locks: false,
            locked: HashMap::new(),
            last_read: None,
            late: false,
            unanswered: 0,
            taken: false,
            reads: HashMap::new(),
            next_stream: 0,
            ready: false,
            plain: false,
            #[cfg(windows)]
            ole: self.ole.clone(),
        }))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where the files of one offer are, by their index in the list the desktop got.
#[derive(Clone, Debug)]
enum Local {
    Paths(Arc<Vec<PathBuf>>),
    /// Another program hands them out, under this number (`Offer::Virtual`).
    Virtual(u32),
}

impl Default for Local {
    fn default() -> Self {
        Self::Paths(Arc::default())
    }
}

/// PNG's names as a clipboard format, with a number of ours each (a format that isn't one of
/// Windows' own goes by its name).
const PNG: [(ClipboardFormatId, &str); 2] = [(ClipboardFormatId(0xC0F0), "PNG"), (ClipboardFormatId(0xC0F1), "image/png")];

/// What was asked of the desktop's copy.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Asked {
    Text { unicode: bool },
    Image,
    Files,
}

/// What the backend needs done on the channel: its callbacks run while a PDU is processed and
/// can't send, so the session does these right after (`flush`).
#[derive(Debug)]
enum Todo {
    /// Tell the desktop what this side's clipboard holds.
    Announce,
    Data(OwnedFormatDataResponse),
    Contents(FileContentsResponse<'static>),
    Paste(ClipboardFormatId),
}

/// The channel's backend.
#[derive(Debug)]
struct Clip {
    todo: Vec<Todo>,
    offer: Arc<Mutex<Offer>>,
    local: Local,
    /// The desktop's latest copy: its text, file list and picture formats, if it holds them.
    remote_text: Option<ClipboardFormatId>,
    remote_files: Option<ClipboardFormatId>,
    remote_image: Option<ClipboardFormatId>,
    /// What was asked for and isn't answered yet, oldest first: an answer doesn't say what it
    /// is, and a program that copies in two steps (Firefox, Word) is asked twice in a row.
    asked: VecDeque<Asked>,
    /// The desktop's file list on this computer's clipboard.
    list: u32,
    /// The lists that can still be read, each with the lock that keeps its contents on the desktop
    /// after the desktop's clipboard changes (the last list goes without one where there are none).
    lists: HashMap<u32, Option<u32>>,
    /// The desktop can lock what it pastes (it and we said so when the channel started).
    locks: bool,
    /// The offers the desktop locked, by lock: a paste under way goes on reading the files it
    /// began with, whatever is offered since.
    locked: HashMap<u32, Local>,
    /// When the desktop last read from an offered file, and whether a change waits for it (`IDLE`).
    last_read: Option<Instant>,
    late: bool,
    /// Offers the desktop hasn't answered yet, and whether it took the last one.
    unanswered: u32,
    taken: bool,
    /// Reads waiting for the desktop's answer, by stream.
    reads: HashMap<u32, Sender<Option<Vec<u8>>>>,
    next_stream: u32,
    /// The channel finished starting: file lists may go.
    ready: bool,
    /// The server passes text between here and Linux programs without turning its line ends: xrdp and KDE's
    /// do (GNOME's turns them). Lines pasted in a terminal there would end twice.
    plain: bool,
    #[cfg(windows)]
    ole: Option<crate::ole::Ole>,
}

impl ironrdp_core::AsAny for Clip {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

fn backend(c: &mut CliprdrClient) -> &mut Clip {
    c.downcast_backend_mut::<Clip>().expect("the channel's backend is a Clip")
}

/// Turns what the channel wants sent into frames for the connection. A clipboard step the
/// channel refuses (it isn't ready, say) is dropped: the desktop goes on without it.
fn frames(stage: &mut ActiveStage, msgs: Vec<CliprdrSvcMessages<Client>>) -> Vec<Vec<u8>> {
    msgs.into_iter().filter_map(|m| stage.process_svc_processor_messages(m).ok()).collect()
}

/// Does what the backend asked for while the last PDU was processed.
pub fn flush(stage: &mut ActiveStage) -> Vec<Vec<u8>> {
    let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() else { return vec![] };
    let todo = std::mem::take(&mut backend(c).todo);
    if todo.is_empty() {
        return vec![];
    }
    let msgs = todo
        .into_iter()
        .filter_map(|t| match t {
            Todo::Announce => announce(c).inspect(|_| backend(c).unanswered += 1),
            Todo::Data(d) => c.submit_format_data(d),
            Todo::Contents(r) => c.submit_file_contents(r),
            Todo::Paste(f) => c.initiate_paste(f),
        }.ok())
        .collect();
    frames(stage, msgs)
}

/// What is offered changed (`Kit::set`): the desktop hears of it. Nothing comes back when it can't
/// (its channel isn't up) or had better wait: it is reading files it can't lock.
pub fn offer(stage: &mut ActiveStage) -> Vec<Vec<u8>> {
    if let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() {
        let b = backend(c);
        // Before the channel is up, the offer goes when it asks (`on_request_format_list`).
        if b.ready {
            b.late = !b.locks && b.last_read.is_some_and(|t| t.elapsed() < IDLE);
            if !b.late {
                b.todo.push(Todo::Announce);
            }
        }
    }
    flush(stage)
}

/// Files were dropped (`Kit::set` has them): the desktop hears of it at once, even while it's
/// reading other files (they were dropped to be pasted now). Nothing comes back when it can't.
pub fn drop(stage: &mut ActiveStage) -> Vec<Vec<u8>> {
    if let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() {
        let b = backend(c);
        if b.ready {
            b.late = false;
            b.todo.push(Todo::Announce);
        }
    }
    flush(stage)
}

/// Whether the desktop answered every offer (it has them now, or said no): what is pressed next
/// finds the new clipboard there, not the one before.
pub fn answered(stage: &mut ActiveStage) -> bool {
    stage.get_svc_processor_mut::<CliprdrClient>().is_none_or(|c| backend(c).unanswered == 0)
}

/// Whether the desktop took the last offer.
pub fn taken(stage: &mut ActiveStage) -> bool {
    answered(stage) && stage.get_svc_processor_mut::<CliprdrClient>().is_some_and(|c| backend(c).taken)
}

/// Does what the clipboard thread asks (`Event::Found` is the session's: it's an offer).
pub fn event(stage: &mut ActiveStage, e: Event) -> Vec<Vec<u8>> {
    match e {
        Event::Read(r) => read(stage, r),
        Event::Part(p) => {
            if let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() {
                backend(c).todo.push(Todo::Contents(p));
            }
            flush(stage)
        }
        Event::Found(_) => vec![],
    }
}

/// Brings the desktop's latest copy here: its files on Windows (`ole.rs`), else its text, else
/// its picture (a copied table offers both text and a picture of itself: the text is wanted).
pub fn fetch(stage: &mut ActiveStage) -> Vec<Vec<u8>> {
    if let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() {
        let b = backend(c);
        #[cfg(windows)]
        let files = b.remote_files.filter(|_| b.ole.is_some());
        #[cfg(not(windows))]
        let files: Option<ClipboardFormatId> = None;
        let unicode = b.remote_text == Some(ClipboardFormatId::CF_UNICODETEXT);
        let what = files.map(|f| (f, Asked::Files)).or(b.remote_text.map(|f| (f, Asked::Text { unicode })));
        if let Some((f, asked)) = what.or(b.remote_image.map(|f| (f, Asked::Image))) {
            b.ask(f, asked);
        }
    }
    flush(stage)
}

/// Asks the desktop for part of a file pasted here; the answer goes to `r.reply`.
fn read(stage: &mut ActiveStage, r: Read) -> Vec<Vec<u8>> {
    let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() else {
        let _ = r.reply.send(None);
        return vec![];
    };
    let b = backend(c);
    let Some(&lock) = b.lists.get(&r.list) else {
        let _ = r.reply.send(None);
        return vec![];
    };
    b.next_stream = b.next_stream.wrapping_add(1);
    let stream_id = b.next_stream;
    let (flags, requested_size) = if r.size == 0 { (FileContentsFlags::SIZE, 8) } else { (FileContentsFlags::RANGE, r.size) };
    let position = if r.size == 0 { 0 } else { r.position };
    let req = FileContentsRequest { stream_id, index: r.index as i32, flags, position, requested_size, data_id: lock };
    match c.request_file_contents(req) {
        Ok(m) => {
            backend(c).reads.insert(stream_id, r.reply);
            frames(stage, vec![m])
        }
        Err(_) => {
            let _ = r.reply.send(None);
            vec![]
        }
    }
}

/// Lets go of the desktop's locked copies nobody reads any more, and tells the desktop of a change
/// that waited for it; call every few seconds.
pub fn tick(stage: &mut ActiveStage) -> Vec<Vec<u8>> {
    let late = stage.get_svc_processor_mut::<CliprdrClient>().is_some_and(|c| backend(c).late);
    let mut out = if late { offer(stage) } else { vec![] };
    if let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>()
        && let Ok(m) = c.drive_timeouts()
    {
        out.extend(frames(stage, vec![m]));
    }
    out
}

fn announce(c: &mut CliprdrClient) -> PduResult<CliprdrSvcMessages<Client>> {
    let b = backend(c);
    let offer = b.offer.clone();
    let files = match &*lock(&offer) {
        // Files go once the channel is ready (`on_ready`); the first announcement can't wait.
        Offer::Files(_) | Offer::Virtual(..) if !b.ready => return c.initiate_copy(&[]),
        Offer::Files(paths) => {
            let (files, local) = walk(paths);
            b.local = Local::Paths(Arc::new(local));
            files
        }
        Offer::Virtual(id, files) => {
            b.local = Local::Virtual(*id);
            files.clone()
        }
        Offer::Text(_) => return c.initiate_copy(&[ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]),
        Offer::Image { dib, png } => {
            // PNG under both its names: Windows programs know "PNG", GNOME "image/png" (its
            // programs paste no bitmap).
            let named = PNG.map(|(id, name)| ClipboardFormat::new(id).with_name(ClipboardFormatName::new_static(name)));
            let dib = (!dib.is_empty()).then(|| ClipboardFormat::new(ClipboardFormatId::CF_DIB));
            let all: Vec<_> = dib.into_iter().chain(named.into_iter().filter(|_| !png.is_empty())).collect();
            return c.initiate_copy(&all);
        }
        Offer::Nothing => return c.initiate_copy(&[]),
    };
    let locks = b.locks;
    let out = c.initiate_file_copy(files)?;
    if !locks {
        // xrdp names a lock in every read (always 0) without ever making one, and the channel
        // refuses a lock it doesn't know: each pasted file came out empty. Where the desktop
        // can't lock, 0 is the files offered now.
        let _ = c.process(&ironrdp_core::encode_vec(&ClipboardPdu::LockData(LockDataId(0))).map_err(|e| encode_err!(e))?);
    }
    Ok(out)
}

/// What the desktop gets for `paths`: each file, and each folder followed by everything in it,
/// with the path here of each, in the same order.
fn walk(paths: &[PathBuf]) -> (Vec<FileDescriptor>, Vec<PathBuf>) {
    let mut out = (vec![], vec![]);
    for p in paths {
        add(p, None, &mut out);
    }
    out
}

fn add(p: &Path, folder: Option<&str>, out: &mut (Vec<FileDescriptor>, Vec<PathBuf>)) {
    if out.0.len() >= MAX_FILE_COUNT {
        return;
    }
    let (Ok(meta), Some(name)) = (std::fs::metadata(p), p.file_name().and_then(|n| n.to_str())) else { return };
    // The desktop takes 259 characters at most for the path inside what was copied; the channel
    // would drop a longer one, and the files after it would be read for the wrong ones.
    let len = folder.map_or(0, |f| f.chars().count() + 1) + name.chars().count();
    // It drops a path that looks absolute to Windows too: elsewhere a name may be `c:notes`.
    if len > 259 || name.contains('\\') || folder.unwrap_or(name).as_bytes().get(1) == Some(&b':') {
        return;
    }
    let attributes = if meta.is_dir() { ClipboardFileAttributes::DIRECTORY } else { ClipboardFileAttributes::NORMAL };
    let mut d = FileDescriptor::new(name).with_attributes(attributes);
    if !meta.is_dir() {
        d = d.with_file_size(meta.len());
    }
    if let Some(t) = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
        // FILETIME: 100 ns steps since 1601.
        d = d.with_last_write_time((t.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(t.subsec_nanos() / 100));
    }
    if let Some(f) = folder {
        d = d.with_relative_path(f);
    }
    out.0.push(d);
    out.1.push(p.to_path_buf());
    if meta.is_dir() {
        let inside = folder.map_or_else(|| name.to_string(), |f| format!("{f}\\{name}"));
        let mut entries: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort();
        for e in entries {
            add(&e, Some(&inside), out);
        }
    }
}

/// Up to `size` bytes of `path` from `position`.
fn read_at(path: &Path, position: u64, size: u32) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(position))?;
    let mut v = vec![];
    f.take(u64::from(size)).read_to_end(&mut v)?;
    Ok(v)
}

/// Text as the desktop has it: the clipboard's lines end with CR LF, as Windows' do. A server that hands
/// them on to Linux programs as they come (`plain`, `Clip::plain`) gets LF alone.
fn to_desktop(t: &str, plain: bool) -> std::borrow::Cow<'_, str> {
    match (plain, cfg!(windows)) {
        (true, _) => t.replace("\r\n", "\n").into(),
        (false, true) => t.into(),
        (false, false) => t.replace("\r\n", "\n").replace('\n', "\r\n").into(),
    }
}

/// Text as this computer has it: only Windows ends a line with CR LF, and a `plain` server doesn't.
fn from_desktop(t: String, plain: bool) -> String {
    match (cfg!(windows), plain) {
        (true, false) => t,
        (true, true) => t.replace("\r\n", "\n").replace('\n', "\r\n"),
        (false, _) => t.replace("\r\n", "\n"),
    }
}

/// The server is one that leaves line ends as they come (`Clip::plain`): xrdp.
pub fn plain(stage: &mut ActiveStage) {
    if let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() {
        backend(c).plain = true;
    }
}

/// Whether a picture is a PNG file (else it's a CF_DIB).
fn is_png(d: &[u8]) -> bool {
    d.starts_with(b"\x89PNG\r\n")
}

impl Clip {
    /// Asks the desktop for its copy in format `f`.
    fn ask(&mut self, f: ClipboardFormatId, asked: Asked) {
        self.asked.push_back(asked);
        self.todo.push(Todo::Paste(f));
    }
}

impl CliprdrBackend for Clip {
    fn temporary_directory(&self) -> &str {
        // Only used for file paths, which aren't sent (`FILECLIP_NO_FILE_PATHS`).
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
            | ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
            | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
    }

    fn on_ready(&mut self) {
        self.ready = true;
        if matches!(*lock(&self.offer), Offer::Files(_) | Offer::Virtual(..)) {
            self.todo.push(Todo::Announce);
        }
    }

    fn on_request_format_list(&mut self) {
        self.todo.push(Todo::Announce);
    }

    fn on_process_negotiated_capabilities(&mut self, flags: ClipboardGeneralCapabilityFlags) {
        self.locks = flags.contains(ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA);
        let files = flags.contains(ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED);
        // KDE's server alone has text and no files.
        self.plain |= !files;
        let _ = send(&FromHelper::TakesFiles(files));
    }

    fn on_format_list_response(&mut self, ok: bool) {
        self.unanswered = self.unanswered.saturating_sub(1);
        self.taken = ok;
    }

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        // The desktop's clipboard is its own now: what was offered before must not come back over
        // it when the connection does (`on_format_data_response` puts the copy in its place).
        *lock(&self.offer) = Offer::Nothing;
        self.late = false;
        let has = |id| formats.iter().any(|f| f.id == id).then_some(id);
        self.remote_text = has(ClipboardFormatId::CF_UNICODETEXT).or(has(ClipboardFormatId::CF_TEXT));
        let named = |name: &str| formats.iter().find(|f| f.name.as_ref().is_some_and(|n| n.value() == name)).map(|f| f.id);
        // A PNG first: it keeps what is transparent, is smaller on the way, and is all GNOME has.
        self.remote_image = PNG.iter().find_map(|(_, name)| named(name)).or(has(ClipboardFormatId::CF_DIB));
        self.remote_files = named(ClipboardFormatName::FILE_LIST.value());
        let (text, files, image) = (self.remote_text.is_some(), self.remote_files.is_some(), self.remote_image.is_some());
        let _ = send(&FromHelper::ClipOffer { text, files, image });
    }

    fn on_format_data_request(&mut self, r: FormatDataRequest) {
        let res = match &*lock(&self.offer) {
            Offer::Text(t) if r.format == ClipboardFormatId::CF_UNICODETEXT => OwnedFormatDataResponse::new_unicode_string(&to_desktop(t, self.plain)),
            Offer::Text(t) if r.format == ClipboardFormatId::CF_TEXT => OwnedFormatDataResponse::new_string(&to_desktop(t, self.plain)),
            Offer::Image { dib, .. } if r.format == ClipboardFormatId::CF_DIB => OwnedFormatDataResponse::new_data(dib.clone()),
            Offer::Image { png, .. } if PNG.iter().any(|(id, _)| *id == r.format) => OwnedFormatDataResponse::new_data(png.clone()),
            _ => OwnedFormatDataResponse::new_error(),
        };
        self.todo.push(Todo::Data(res));
    }

    fn on_format_data_response(&mut self, r: FormatDataResponse<'_>) {
        let asked = self.asked.pop_front();
        if r.is_error() {
            return;
        }
        match asked {
            Some(Asked::Image) if r.data().len() <= MAX_IMAGE => {
                let data = r.data().to_vec();
                let (dib, png) = if is_png(&data) { (vec![], data.clone()) } else { (data.clone(), vec![]) };
                *lock(&self.offer) = Offer::Image { dib, png };
                let _ = send(&FromHelper::ClipImage(data));
            }
            Some(Asked::Text { unicode }) => {
                let text = if unicode { r.to_unicode_string() } else { r.to_string() };
                if let Ok(t) = text
                    && t.len() <= MAX_TEXT
                {
                    let t = from_desktop(t, self.plain);
                    *lock(&self.offer) = Offer::Text(t.clone());
                    let _ = send(&FromHelper::ClipText(t));
                }
            }
            _ => {}
        }
    }

    fn on_file_contents_request(&mut self, r: FileContentsRequest) {
        self.last_read = Some(Instant::now());
        let local = r.data_id.and_then(|id| self.locked.get(&id)).unwrap_or(&self.local);
        let paths = match local {
            Local::Paths(p) => p,
            Local::Virtual(_id) => {
                #[cfg(windows)]
                if let Some(ole) = &self.ole {
                    return ole.part(*_id, r);
                }
                return self.todo.push(Todo::Contents(FileContentsResponse::new_error(r.stream_id)));
            }
        };
        let path = usize::try_from(r.index).ok().and_then(|i| paths.get(i));
        let res = path
            .and_then(|p| {
                if r.flags.contains(FileContentsFlags::SIZE) {
                    Some(FileContentsResponse::new_size_response(r.stream_id, std::fs::metadata(p).ok()?.len()))
                } else {
                    Some(FileContentsResponse::new_data_response(r.stream_id, read_at(p, r.position, r.requested_size).ok()?))
                }
            })
            .unwrap_or_else(|| FileContentsResponse::new_error(r.stream_id));
        self.todo.push(Todo::Contents(res));
    }

    fn on_file_contents_response(&mut self, r: FileContentsResponse<'_>) {
        if let Some(tx) = self.reads.remove(&r.stream_id()) {
            let _ = tx.send((!r.is_error()).then(|| r.data().to_vec()));
        }
    }

    fn on_lock(&mut self, id: LockDataId) {
        self.locked.insert(id.0, self.local.clone());
    }

    fn on_unlock(&mut self, id: LockDataId) {
        self.locked.remove(&id.0);
    }

    fn on_outgoing_locks_cleared(&mut self, ids: &[LockDataId]) {
        let latest = self.list;
        self.lists.retain(|&list, lock| list == latest || !ids.iter().any(|id| Some(id.0) == *lock));
    }

    fn on_remote_file_list(&mut self, files: &[FileDescriptor], lock: Option<u32>) {
        self.asked.pop_front();
        self.list = LIST.fetch_add(1, Relaxed) + 1;
        self.lists.retain(|_, l| l.is_some());
        self.lists.insert(self.list, lock);
        #[cfg(windows)]
        if let Some(ole) = &self.ole {
            let files = files
                .iter()
                .map(|f| RemoteFile {
                    path: f.relative_path.as_ref().map_or_else(|| f.name.clone(), |p| format!("{p}\\{}", f.name)),
                    dir: f.attributes.is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY)),
                    size: f.file_size,
                    written: f.last_write_time,
                })
                .collect();
            ole.offer(self.list, files);
        }
        #[cfg(not(windows))]
        let _ = files;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays the desktop's side of a channel to `c` (its PDUs, encoded as they'd come).
    fn says(c: &mut CliprdrClient, pdu: ClipboardPdu<'_>) {
        c.process(&ironrdp_core::encode_vec(&pdu).unwrap()).unwrap();
    }

    /// The channel of a desktop with `flags`, ready, offering `offer`.
    fn ready(flags: ClipboardGeneralCapabilityFlags, offer: Offer) -> CliprdrClient {
        use ironrdp_cliprdr::pdu::{Capabilities, ClipboardProtocolVersion, FormatListResponse};
        let kit = Kit::new();
        kit.set(offer);
        let mut c = kit.channel();
        says(&mut c, ClipboardPdu::Capabilities(Capabilities::new(ClipboardProtocolVersion::V2, flags)));
        says(&mut c, ClipboardPdu::MonitorReady);
        backend(&mut c).todo.clear();
        announce(&mut c).unwrap();
        says(&mut c, ClipboardPdu::FormatListResponse(FormatListResponse::Ok));
        backend(&mut c).todo.clear();
        announce(&mut c).unwrap();
        c
    }

    /// The file a read under `lock` gets, as text ("" for a refusal).
    fn read(c: &mut CliprdrClient, lock: Option<u32>) -> String {
        let req = FileContentsRequest { stream_id: 1, index: 0, flags: FileContentsFlags::RANGE, position: 0, requested_size: 100, data_id: lock };
        says(c, ClipboardPdu::FileContentsRequest(req));
        match backend(c).todo.pop() {
            Some(Todo::Contents(r)) => String::from_utf8_lossy(r.data()).into(),
            _ => String::new(),
        }
    }

    /// xrdp can't lock what it pastes, yet names lock 0 in every read: the files offered are read
    /// (they came out empty). A desktop that locks keeps reading what it locked after the offer
    /// changes.
    #[test]
    fn reads_find_the_files() {
        use ironrdp_cliprdr::pdu::ClipboardGeneralCapabilityFlags as F;
        let root = std::env::temp_dir().join(format!("xtermium-rdp-read-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (a, b) = (root.join("a.txt"), root.join("b.txt"));
        std::fs::write(&a, b"first").unwrap();
        std::fs::write(&b, b"second").unwrap();
        let streams = F::STREAM_FILECLIP_ENABLED | F::FILECLIP_NO_FILE_PATHS;

        let mut xrdp = ready(streams, Offer::Files(vec![a.clone()]));
        assert_eq!(read(&mut xrdp, Some(0)), "first");

        let mut windows = ready(streams | F::CAN_LOCK_CLIPDATA, Offer::Files(vec![a.clone()]));
        says(&mut windows, ClipboardPdu::LockData(LockDataId(7)));
        *lock(&backend(&mut windows).offer) = Offer::Files(vec![b.clone()]);
        announce(&mut windows).unwrap();
        assert_eq!(read(&mut windows, Some(7)), "first");
        assert_eq!(read(&mut windows, None), "second");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Text goes with Windows' line ends and comes back with this computer's.
    #[test]
    fn line_ends() {
        assert_eq!(to_desktop("a\nb\r\nc", true), "a\nb\nc");
        let back = from_desktop("a\nb".into(), true);
        assert_eq!(back, if cfg!(windows) { "a\r\nb" } else { "a\nb" });
        let there = to_desktop("a\nb\r\nc", false);
        if cfg!(windows) {
            assert_eq!(there, "a\nb\r\nc");
        } else {
            assert_eq!(there, "a\r\nb\r\nc");
            assert_eq!(from_desktop(there.into_owned(), false), "a\nb\nc");
        }
    }

    /// A folder goes before what's in it, nested paths are `folder\name`, and each descriptor's
    /// path here sits at the same index: the desktop reads files by that index.
    #[test]
    fn folders_walk_in_order() {
        let root = std::env::temp_dir().join(format!("xtermium-rdp-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("top/sub")).unwrap();
        std::fs::write(root.join("top/a.txt"), b"hello").unwrap();
        std::fs::write(root.join("top/sub/b.txt"), b"hi").unwrap();
        std::fs::write(root.join("c.txt"), b"x").unwrap();
        // A name Windows would read as a drive's (possible elsewhere) is left out, not sent.
        let odd = root.join(if cfg!(windows) { "missing" } else { "c:odd" });
        if !cfg!(windows) {
            std::fs::write(&odd, b"y").unwrap();
        }
        let (files, local) = walk(&[root.join("top"), odd, root.join("c.txt"), root.join("missing")]);
        let names: Vec<_> = files.iter().map(|f| (f.relative_path.clone(), f.name.as_str(), f.file_size)).collect();
        assert_eq!(
            names,
            [
                (None, "top", None),
                (Some("top".into()), "a.txt", Some(5)),
                (Some("top".into()), "sub", None),
                (Some("top\\sub".into()), "b.txt", Some(2)),
                (None, "c.txt", Some(1)),
            ]
        );
        assert_eq!(local[3], root.join("top/sub/b.txt"));
        assert_eq!(read_at(&local[1], 1, 3).unwrap(), b"ell");
        assert_eq!(read_at(&local[1], 4, 100).unwrap(), b"o");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
