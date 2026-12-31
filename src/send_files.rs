//! The disk side of sending files (send.rs), with no network in it: what is picked, the names the
//! other side may give a file, reading a file into frames, writing frames into a partial file that
//! gets its name only once its BLAKE3 matches, and the speed limit through the relay. Everything
//! that comes from the other app is treated as hostile here.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The most files and folders one send holds: each is kept in memory and in the sealed state.
/// Sizes have no limit.
pub const MAX_ENTRIES: usize = 500_000;
/// The most all the paths of one send take together, in bytes.
pub const MAX_PATHS: usize = 64 << 20;
const MAX_DEPTH: usize = 64;
/// The longest name kept, in UTF-8 bytes: room is left for what a partial file adds (255 is what
/// file systems take).
const MAX_NAME: usize = 230;
/// What one read, and so one data frame, carries. Also the most a data frame may carry.
pub const PIECE: usize = 128 << 10;
pub const MAX_DATA: usize = 1 << 20;
/// Files from this size on are on disk before they get their name. ponytail: smaller ones aren't
/// synced one by one (20,000 of them would take minutes), so a power cut right then can leave one
/// short; it is not asked for again.
const SYNC_FROM: u64 = 8 << 20;
/// What a partial file's name ends with, after the send's own tag.
pub const PART: &str = "xtpart";

/// One file or folder of a send, as the sender lists it. `path` is relative, parts joined by `/`,
/// and a folder comes before what is in it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub dir: bool,
    pub size: u64,
    /// Seconds since 1970; 0 when the system doesn't say.
    pub mtime: i64,
    pub exec: bool,
}

/// What was picked, listed: the entries, where each top name is on this computer, and what was
/// left out (links, special files, unreadable or oddly encoded names).
pub struct Picked {
    pub entries: Vec<Entry>,
    pub roots: BTreeMap<String, PathBuf>,
    pub skipped: Vec<String>,
}

/// Lists `paths` and everything under them. A link is never followed and a special file never
/// read: both are left out and said.
pub fn walk(paths: &[PathBuf]) -> Result<Picked, String> {
    let mut out = Picked { entries: vec![], roots: BTreeMap::new(), skipped: vec![] };
    let mut bytes = 0;
    let mut taken = HashSet::new();
    let mut todo: Vec<(PathBuf, String)> = vec![];
    for p in paths {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            // A drive's root has no name.
            return Err(format!("{} can't be sent as a whole. Pick what is in it instead.", p.display()));
        };
        let name = free_in(name, &mut 2, |n| taken.contains(&n.to_lowercase()));
        taken.insert(name.to_lowercase());
        out.roots.insert(name.clone(), p.clone());
        todo.push((p.clone(), name));
    }
    todo.reverse();
    while let Some((path, rel)) = todo.pop() {
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                out.skipped.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let kind = meta.file_type();
        if kind.is_symlink() {
            out.skipped.push(format!("{rel}: a link"));
            continue;
        }
        if !kind.is_file() && !kind.is_dir() {
            out.skipped.push(format!("{rel}: not a file or a folder"));
            continue;
        }
        // The receiver refuses a list with anything deeper.
        if rel.split('/').count() > MAX_DEPTH {
            out.skipped.push(format!("{rel}: too deep"));
            continue;
        }
        bytes += rel.len();
        if out.entries.len() >= MAX_ENTRIES || bytes > MAX_PATHS {
            return Err(format!("That is more than {MAX_ENTRIES} files and folders. Send them in parts."));
        }
        if kind.is_dir() {
            let listing = match fs::read_dir(&path) {
                Ok(d) => d,
                Err(e) => {
                    out.skipped.push(format!("{rel}: {e}"));
                    continue;
                }
            };
            let mut inside = vec![];
            for e in listing.flatten() {
                match e.file_name().to_str() {
                    Some(n) => inside.push((e.path(), format!("{rel}/{n}"))),
                    None => out.skipped.push(format!("{rel}/{}: its name isn't valid text", e.file_name().to_string_lossy())),
                }
            }
            inside.sort_by(|a, b| b.1.cmp(&a.1));
            todo.extend(inside);
        }
        out.entries.push(Entry {
            path: rel,
            dir: kind.is_dir(),
            size: if kind.is_file() { meta.len() } else { 0 },
            mtime: mtime(&meta),
            exec: executable(&meta),
        });
    }
    if out.entries.is_empty() {
        // (Why each was left out: a link, a file that went or can't be read.)
        return Err(match out.skipped.first() {
            Some(why) => format!("There is nothing to send. Left out: {why}"),
            None => "There is nothing to send.".into(),
        });
    }
    Ok(out)
}

fn mtime(m: &Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(unix)]
fn executable(m: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.is_file() && m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &Metadata) -> bool {
    false
}

/// Where entry `path` of a picked list is on this computer.
pub fn source(roots: &BTreeMap<String, PathBuf>, path: &str) -> Option<PathBuf> {
    let (top, rest) = path.split_once('/').unwrap_or((path, ""));
    let mut p = roots.get(top)?.clone();
    p.extend(rest.split('/').filter(|s| !s.is_empty()));
    Some(p)
}

/// How much of a file system's limit on a name `c` takes: Windows counts UTF-16 units, the others bytes.
fn units(c: char) -> usize {
    if cfg!(windows) { c.len_utf16() } else { c.len_utf8() }
}

fn long(s: &str) -> usize {
    s.chars().map(units).sum()
}

/// A reason from the other app as it may be shown: no control or direction characters, and short.
pub fn plain(s: &str) -> String {
    s.chars().filter(|&c| !c.is_control() && !direction(c)).take(200).collect()
}

fn direction(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// One name from the other side as it may be written here, on Windows, macOS and Linux alike: no
/// separators, drive colons, reserved characters or device names, no control or direction
/// characters, no trailing dot or space, and not too long.
pub fn safe_name(s: &str) -> String {
    let bad = |c: char| {
        c.is_control() || "<>:\"/\\|?*".contains(c) || direction(c)
    };
    let mut name: String = s.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    if long(&name) > MAX_NAME {
        let (stem, ext) = split_ext(&name);
        let ext = if ext.len() <= 24 { ext } else { "" };
        let mut room = MAX_NAME - long(ext);
        let cut: String = stem.chars().take_while(|&c| room.checked_sub(units(c)).map(|left| room = left).is_some()).collect();
        name = cut + ext;
    }
    name.truncate(name.trim_end_matches(['.', ' ']).len());
    if name.is_empty() {
        return "_".into();
    }
    let device = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|p| {
        device.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| "0123456789¹²³".contains(c)))
    });
    if numbered || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&device.as_str()) {
        name.insert(0, '_');
    }
    name
}

/// `a.tar.gz` → (`a.tar`, `.gz`); a leading dot is no extension.
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// `name`, or the first of `name (2)`, `name (3)`… that isn't taken, counting from `next` and
/// leaving it past the one given, so that the same name asked for again and again stays cheap.
fn free_in(name: &str, next: &mut u64, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.into();
    }
    let (stem, ext) = split_ext(name);
    loop {
        let n = format!("{stem} ({next}){ext}");
        *next += 1;
        if !taken(&n) {
            return n;
        }
    }
}

/// Checks the list the other side sent and gives each entry its path under the chosen folder. A
/// list that tries to leave the folder (`..`, an absolute path), names an entry twice or puts one
/// outside a listed folder is refused whole; a name this system can't hold is changed, and two that
/// would then be one file (also by case) are told apart.
pub fn targets(entries: &[Entry]) -> Result<Vec<PathBuf>, String> {
    let bad = || "The other side's list of files isn't valid, so nothing was written.".to_string();
    if entries.len() > MAX_ENTRIES || entries.iter().map(|e| e.path.len()).sum::<usize>() > MAX_PATHS {
        return Err(bad());
    }
    let mut dirs: HashMap<&str, PathBuf> = HashMap::from([("", PathBuf::new())]);
    let mut seen = HashSet::new();
    let mut taken = HashSet::new();
    // The next number to try for each name that was asked for twice.
    let mut numbers: HashMap<String, u64> = HashMap::new();
    let mut total: u64 = 0;
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let (parent, name) = e.path.rsplit_once('/').unwrap_or(("", &e.path));
        if name.is_empty() || name == "." || name == ".." || e.path.starts_with('/') || e.path.split('/').count() > MAX_DEPTH {
            return Err(bad());
        }
        if !seen.insert(e.path.as_str()) {
            return Err(bad());
        }
        total = total.checked_add(e.size).ok_or_else(bad)?;
        let parent = dirs.get(parent).ok_or_else(bad)?.clone();
        let lower = |n: &str| parent.join(n).to_string_lossy().to_lowercase();
        let name = safe_name(name);
        let next = numbers.entry(lower(&name)).or_insert(2);
        let name = free_in(&name, next, |n| taken.contains(&lower(n)));
        let target = parent.join(name);
        taken.insert(target.to_string_lossy().to_lowercase());
        if e.dir {
            dirs.insert(&e.path, target.clone());
        }
        out.push(target);
    }
    Ok(out)
}

/// The partial file of `target` for the send tagged `tag`, beside where the file will be.
pub fn part_of(target: &Path, tag: &str) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!("{name}.{tag}.{PART}"))
}

/// Indices as ranges, both ends included, for the sealed state and the wire.
pub fn ranges(set: &BTreeSet<u32>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = vec![];
    for &i in set {
        match out.last_mut() {
            Some(r) if r.1 + 1 == i => r.1 = i,
            _ => out.push((i, i)),
        }
    }
    out
}

/// The indices below `count` that `ranges` names; what names more (a lying peer) is cut off.
pub fn unranged(ranges: &[(u32, u32)], count: usize) -> BTreeSet<u32> {
    let last = (count as u32).saturating_sub(1);
    let mut out = BTreeSet::new();
    for &(a, b) in ranges {
        if count == 0 || out.len() >= count {
            break;
        }
        if a <= b && a <= last {
            out.extend(a..=b.min(last));
        }
    }
    out
}

/// What the file stream carries.
#[derive(Debug, PartialEq)]
pub enum Frame {
    Start { index: u32, offset: u64 },
    Data(Vec<u8>),
    End { hash: [u8; 32] },
    /// The sender can't send this one.
    Fail { index: u32, why: String },
}

/// Reads one file into frames from `offset`, hashing it from the start, so what the receiver kept
/// from before is checked too. `out` says false when nobody listens any more. A file that changed
/// size since it was listed, or can't be read, becomes `Fail`.
pub fn produce(path: &Path, index: u32, size: u64, offset: u64, out: &mut dyn FnMut(Frame) -> bool) -> bool {
    let offset = if offset <= size { offset } else { 0 };
    let fail = |why: String, out: &mut dyn FnMut(Frame) -> bool| out(Frame::Fail { index, why });
    let opened = fs::symlink_metadata(path).and_then(|m| Ok((m.is_file(), File::open(path)?)));
    let mut f = match opened {
        Ok((true, f)) => f,
        Ok(_) => return fail("It isn't a file any more.".into(), out),
        Err(e) => return fail(e.to_string(), out),
    };
    if f.metadata().map(|m| m.len()).ok() != Some(size) {
        return fail("It changed since it was picked.".into(), out);
    }
    if !out(Frame::Start { index, offset }) {
        return false;
    }
    let mut hash = blake3::Hasher::new();
    let mut buf = vec![0; PIECE];
    let mut at = 0u64;
    while at < size {
        let want = (size - at).min(if at < offset { offset - at } else { u64::MAX }).min(PIECE as u64) as usize;
        match f.read_exact(&mut buf[..want]) {
            Ok(()) => {}
            Err(e) => return fail(e.to_string(), out),
        }
        hash.update(&buf[..want]);
        if at >= offset && !out(Frame::Data(buf[..want].to_vec())) {
            return false;
        }
        at += want as u64;
    }
    out(Frame::End { hash: hash.finalize().into() })
}

/// What to do about a file that is already there.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Conflict {
    /// The new one is written beside it, under another name.
    #[default]
    Both,
    Replace,
    Skip,
}

/// What the receiver tells the sender about a file, or about all of them.
#[derive(Debug, PartialEq)]
pub enum Ack {
    Done(u32),
    /// It didn't match its hash: send it again from the start.
    Bad(u32),
    /// Given up on, with why.
    Failed(u32, String),
}

#[derive(Debug, PartialEq)]
pub enum Trouble {
    /// The disk has no room: stop, keep the partial file, and say so.
    Full,
    /// The other side broke the rules: drop the connection.
    Lied(&'static str),
}

struct Open {
    index: u32,
    file: File,
    part: PathBuf,
    hash: blake3::Hasher,
    at: u64,
}

/// Writes what arrives under `dest`. A file is written to its partial file and gets its name only
/// once the whole of it matches the sender's hash; nothing is written through a link, past the
/// announced size, or over a file that is there unless `conflict` says so.
pub struct Sink {
    dest: PathBuf,
    tag: String,
    entries: std::sync::Arc<Vec<Entry>>,
    targets: Vec<PathBuf>,
    conflict: Conflict,
    /// The files still to come.
    pub left: BTreeSet<u32>,
    open: Option<Open>,
    /// Bytes of the files that are done and of the open one.
    pub bytes: u64,
    /// The index being skipped after a problem on this side: its data is dropped.
    drain: Option<u32>,
    /// For tests and development builds: the disk is full after this many bytes.
    pub room: Option<u64>,
}

impl Sink {
    pub fn new(dest: PathBuf, tag: String, entries: std::sync::Arc<Vec<Entry>>, targets: Vec<PathBuf>, conflict: Conflict, done: &BTreeSet<u32>) -> Self {
        let left = (0..entries.len() as u32).filter(|i| !entries[*i as usize].dir && !done.contains(i)).collect();
        let bytes = done.iter().filter_map(|&i| entries.get(i as usize)).map(|e| e.size).sum();
        Sink { dest, tag, entries, targets, conflict, left, open: None, bytes, drain: None, room: None }
    }

    fn target(&self, index: u32) -> PathBuf {
        self.dest.join(&self.targets[index as usize])
    }

    /// How much of each file still to come is here already, for the sender to carry on from.
    pub fn offsets(&mut self) -> Vec<(u32, u64)> {
        let mut out = vec![];
        for &i in &self.left {
            let part = part_of(&self.target(i), &self.tag);
            if let Ok(m) = fs::symlink_metadata(&part) {
                let size = self.entries[i as usize].size;
                if m.is_file() && m.len() <= size && m.len() > 0 {
                    self.bytes += m.len();
                    out.push((i, m.len()));
                } else {
                    let _ = fs::remove_file(&part);
                }
            }
        }
        out
    }

    /// Makes the folders, empty ones too.
    pub fn make_dirs(&self) {
        for (i, e) in self.entries.iter().enumerate() {
            if e.dir {
                let _ = self.folder(&self.targets[i]);
            }
        }
    }

    /// Folder `rel` under `dest`, made one step at a time; a link or a file in the way is refused.
    fn folder(&self, rel: &Path) -> std::io::Result<PathBuf> {
        let mut p = self.dest.clone();
        for c in rel.components() {
            p.push(c);
            match fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
                Ok(_) => return Err(std::io::Error::other(format!("{} is in the way", p.display()))),
                Err(e) if e.kind() == ErrorKind::NotFound => fs::create_dir(&p)?,
                Err(e) => return Err(e),
            }
        }
        Ok(p)
    }

    /// Whether `rel` under `dest` is a folder, reached through folders only.
    fn real_folder(&self, rel: &Path) -> bool {
        let mut p = self.dest.clone();
        rel.components().all(|c| {
            p.push(c);
            fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir())
        })
    }

    fn start(&mut self, index: u32, offset: u64) -> Result<(), std::io::Error> {
        let rel = &self.targets[index as usize];
        self.folder(rel.parent().unwrap_or(Path::new("")))?;
        let part = part_of(&self.target(index), &self.tag);
        let mut hash = blake3::Hasher::new();
        let kept = fs::symlink_metadata(&part).ok();
        let file = if offset > 0 && kept.as_ref().is_some_and(|m| m.is_file() && m.len() == offset) {
            let mut f = File::options().read(true).write(true).open(&part)?;
            hash.update_reader(&mut f)?;
            f.seek(SeekFrom::End(0))?;
            f
        } else {
            if offset > 0 {
                return Err(std::io::Error::other("the partial file changed"));
            }
            if kept.is_some() {
                fs::remove_file(&part)?;
            }
            // `create_new` never follows a link someone put there meanwhile.
            File::options().write(true).create_new(true).open(&part)?
        };
        self.open = Some(Open { index, file, part, hash, at: offset });
        Ok(())
    }

    /// Takes the next frame; an `Ack` is for the sender.
    pub fn take(&mut self, frame: Frame) -> Result<Option<Ack>, Trouble> {
        match frame {
            Frame::Start { index, offset } => {
                if self.open.is_some() || !self.left.contains(&index) || offset > self.entries[index as usize].size {
                    return Err(Trouble::Lied("a file that wasn't asked for"));
                }
                self.drain = None;
                let before = fs::symlink_metadata(part_of(&self.target(index), &self.tag)).map_or(0, |m| m.len());
                // What `offsets` counted comes off again when the sender starts over.
                if offset < before && before <= self.entries[index as usize].size {
                    self.bytes = self.bytes.saturating_sub(before - offset);
                }
                match self.start(index, offset) {
                    Ok(()) => Ok(None),
                    Err(e) if full(&e) => Err(Trouble::Full),
                    Err(e) => {
                        self.drain = Some(index);
                        self.left.remove(&index);
                        Ok(Some(Ack::Failed(index, e.to_string())))
                    }
                }
            }
            Frame::Data(d) => {
                let Some(o) = &mut self.open else {
                    return if self.drain.is_some() { Ok(None) } else { Err(Trouble::Lied("data for no file")) };
                };
                if d.len() > MAX_DATA || o.at + d.len() as u64 > self.entries[o.index as usize].size {
                    return Err(Trouble::Lied("more bytes than announced"));
                }
                if let Some(room) = &mut self.room {
                    *room = room.checked_sub(d.len() as u64).ok_or(Trouble::Full)?;
                }
                if let Err(e) = o.file.write_all(&d) {
                    if full(&e) {
                        return Err(Trouble::Full);
                    }
                    let index = o.index;
                    self.open = None;
                    self.drain = Some(index);
                    self.left.remove(&index);
                    return Ok(Some(Ack::Failed(index, e.to_string())));
                }
                o.hash.update(&d);
                o.at += d.len() as u64;
                self.bytes += d.len() as u64;
                Ok(None)
            }
            Frame::End { hash } => {
                let Some(o) = self.open.take() else {
                    return if self.drain.take().is_some() { Ok(None) } else { Err(Trouble::Lied("the end of no file")) };
                };
                let size = self.entries[o.index as usize].size;
                if o.at != size || o.hash.finalize() != blake3::Hash::from_bytes(hash) {
                    drop(o.file);
                    let _ = fs::remove_file(&o.part);
                    self.bytes = self.bytes.saturating_sub(o.at);
                    return Ok(Some(Ack::Bad(o.index)));
                }
                let index = o.index;
                self.left.remove(&index);
                match self.place(o, hash) {
                    Ok(()) => Ok(Some(Ack::Done(index))),
                    Err(e) if full(&e) => Err(Trouble::Full),
                    Err(e) => Ok(Some(Ack::Failed(index, e.to_string()))),
                }
            }
            Frame::Fail { index, why } => {
                if !self.left.remove(&index) {
                    return Err(Trouble::Lied("a file that wasn't asked for"));
                }
                // What came of it so far is of no use.
                let _ = self.open.take_if(|o| o.index == index).map(|o| fs::remove_file(o.part));
                self.drain = None;
                Ok(Some(Ack::Failed(index, plain(&why))))
            }
        }
    }

    /// Gives a checked partial file its name, with the sender's time and executable bit.
    fn place(&self, o: Open, hash: [u8; 32]) -> std::io::Result<()> {
        let e = &self.entries[o.index as usize];
        if e.size >= SYNC_FROM {
            o.file.sync_all()?;
        }
        // Before the time is set: marking a file changes it.
        mark(&o.part);
        if e.mtime > 0 {
            let _ = o.file.set_modified(UNIX_EPOCH + Duration::from_secs(e.mtime as u64));
        }
        #[cfg(unix)]
        if e.exec {
            use std::os::unix::fs::PermissionsExt;
            let mut p = o.file.metadata()?.permissions();
            // Executable for whoever may read it, as `chmod +x` under the usual umask.
            p.set_mode(p.mode() | ((p.mode() & 0o444) >> 2));
            o.file.set_permissions(p)?;
        }
        drop(o.file);
        let mut to = self.target(o.index);
        if let Ok(there) = fs::symlink_metadata(&to) {
            // The same file already (xtermium stopped between naming it and noting that): no copy.
            let same = there.is_file() && there.len() == e.size && File::open(&to).and_then(|mut f| Ok(blake3::Hasher::new().update_reader(&mut f)?.finalize() == blake3::Hash::from_bytes(hash))).unwrap_or(false);
            if same || (self.conflict == Conflict::Skip) {
                return fs::remove_file(&o.part);
            }
            if self.conflict == Conflict::Replace && !there.is_dir() {
                // A rename replaces a link itself, never what it points at.
                return fs::rename(&o.part, &to);
            }
        }
        let parent = to.parent().unwrap_or(&self.dest).to_path_buf();
        let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut next = 2;
        loop {
            to = parent.join(free_in(&name, &mut next, |n| fs::symlink_metadata(parent.join(n)).is_ok()));
            // A hard link never replaces what appeared meanwhile; where the disk has none (FAT), rename.
            match fs::hard_link(&o.part, &to) {
                Ok(()) => return fs::remove_file(&o.part),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(_) => return fs::rename(&o.part, &to),
            }
        }
    }

    /// The folders' own times, set last so that writing into them doesn't move them.
    pub fn finish_dirs(&self) {
        for (i, e) in self.entries.iter().enumerate().rev() {
            // Only a folder of its own, never through a link or onto a file that was in the way.
            if e.dir && e.mtime > 0 && self.real_folder(&self.targets[i]) {
                let mut open = File::options();
                #[cfg(windows)]
                {
                    use std::os::windows::fs::OpenOptionsExt;
                    // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS to open a folder.
                    open.access_mode(0x100).custom_flags(0x0200_0000);
                }
                #[cfg(not(windows))]
                open.read(true);
                let _ = open.open(self.dest.join(&self.targets[i])).and_then(|f| f.set_modified(UNIX_EPOCH + Duration::from_secs(e.mtime as u64)));
            }
        }
    }
}

/// Says of a received file what a browser says of a download, so that the system asks before
/// running it: the Mark of the Web on Windows, the quarantine flag on macOS. A disk that can't keep
/// it (FAT) keeps the file without.
fn mark(path: &Path) {
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let value = format!("0081;{now:08x};xtermium;");
        if let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
            // SAFETY: both strings end in a zero and the value's length is its own.
            unsafe { libc::setxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = path;
}

fn full(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

/// How many of the files to come are already there, for the question before writing.
pub fn existing(dest: &Path, entries: &[Entry], targets: &[PathBuf]) -> BTreeSet<u32> {
    (0..entries.len()).filter(|&i| !entries[i].dir && fs::symlink_metadata(dest.join(&targets[i])).is_ok()).map(|i| i as u32).collect()
}

/// Whether something that isn't a folder is where a listed folder goes: nothing in it could be saved.
pub fn blocked(dest: &Path, entries: &[Entry], targets: &[PathBuf]) -> bool {
    entries.iter().zip(targets).any(|(e, t)| e.dir && fs::symlink_metadata(dest.join(t)).is_ok_and(|m| !m.is_dir()))
}

/// Takes away the partial files of a send that was cancelled.
pub fn remove_parts(dest: &Path, targets: &[PathBuf], tag: &str) {
    for t in targets {
        let part = part_of(&dest.join(t), tag);
        if fs::symlink_metadata(&part).is_ok_and(|m| m.is_file()) {
            let _ = fs::remove_file(part);
        }
    }
}

/// The speed limit through the relay, in bytes a second. Direct is never slowed.
pub const RELAY_RATE: u64 = 3_000_000;
/// How much of a late timer's time may be caught up on: the most sent at once after a pause.
const CATCH_UP: Duration = Duration::from_millis(100);

/// Paces what goes through the relay: `wait` says how long to hold `n` bytes back.
#[derive(Default)]
pub struct Pacer {
    free: Option<Instant>,
}

impl Pacer {
    pub fn wait(&mut self, n: usize, relayed: bool, now: Instant) -> Duration {
        if !relayed {
            self.free = None;
            return Duration::ZERO;
        }
        let earliest = now.checked_sub(CATCH_UP).unwrap_or(now);
        let from = self.free.map_or(earliest, |f| f.max(earliest));
        let free = from + Duration::from_nanos(n as u64 * 1_000_000_000 / RELAY_RATE);
        self.free = Some(free);
        free.saturating_duration_since(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("xtermium-send-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn file(path: &str, size: u64) -> Entry {
        Entry { path: path.into(), dir: false, size, mtime: 1_700_000_000, exec: false }
    }

    fn dir(path: &str) -> Entry {
        Entry { dir: true, size: 0, ..file(path, 0) }
    }

    fn sink(dest: &Path, entries: Vec<Entry>, conflict: Conflict) -> Sink {
        let t = targets(&entries).unwrap();
        Sink::new(dest.into(), "cafe0001".into(), Arc::new(entries), t, conflict, &BTreeSet::new())
    }

    fn frames(path: &Path, index: u32, size: u64, offset: u64) -> Vec<Frame> {
        let mut out = vec![];
        produce(path, index, size, offset, &mut |f| {
            out.push(f);
            true
        });
        out
    }

    fn take_all(s: &mut Sink, frames: Vec<Frame>) -> Vec<Ack> {
        frames.into_iter().filter_map(|f| s.take(f).unwrap()).collect()
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// Nothing left to send says why: a file that isn't there is no "link".
    #[test]
    fn nothing_to_send_says_why() {
        let why = walk(&[std::env::temp_dir().join("xtm-not-there.txt")]).err().unwrap();
        assert!(why.starts_with("There is nothing to send. Left out: xtm-not-there.txt: "), "{why}");
    }

    #[test]
    fn names_from_the_other_side_are_made_safe() {
        for (from, to) in [
            ("C:", "C_"),
            ("a\\..\\b", "a_.._b"),
            ("con", "_con"),
            ("CON .txt", "_CON .txt"),
            ("lpt¹.log", "_lpt¹.log"),
            ("COM10", "COM10"),
            ("trailing. . ", "trailing"),
            (" leading", " leading"),
            ("...", "_"),
            ("a\u{202e}gpj.exe", "a_gpj.exe"),
            ("line\nfeed\u{0}", "line_feed_"),
            ("what?*<>|\"", "what______"),
            ("\u{3b4}\u{3bf}\u{3ba}\u{3b9}\u{3bc}\u{3ae} 👨‍👩‍👧.txt", "\u{3b4}\u{3bf}\u{3ba}\u{3b9}\u{3bc}\u{3ae} 👨‍👩‍👧.txt"),
        ] {
            assert_eq!(safe_name(from), to, "{from:?}");
        }
        let long = safe_name(&format!("{}.tar.gz", "é".repeat(300)));
        assert!(super::long(&long) <= MAX_NAME && long.ends_with(".gz"), "{long}");
        assert!(safe_name(&"x".repeat(1000)).len() <= MAX_NAME);
        // A name NTFS holds keeps all of itself there.
        let greek = format!("{}.txt", "\u{3b4}".repeat(125));
        assert_eq!(safe_name(&greek) == greek, cfg!(windows));
    }

    #[test]
    fn a_list_that_leaves_the_folder_is_refused_whole() {
        for bad in ["..", "a/../b", "/etc/passwd", "a//b", "", ".", "a/.", "unlisted/b"] {
            assert!(targets(&[dir("a"), file(bad, 1)]).is_err(), "{bad:?}");
        }
        assert!(targets(&[file("a", 1), file("a", 1)]).is_err(), "twice");
        assert!(targets(&[file("a", 1), file("a/b", 1)]).is_err(), "under a file");
        assert!(targets(&[file("a", u64::MAX), file("b", 2)]).is_err(), "sizes that overflow");
        assert!(targets(&[dir(&vec!["d"; MAX_DEPTH + 1].join("/"))]).is_err(), "too deep");
        assert!(targets(&vec![file("a", 0); MAX_ENTRIES + 1]).is_err(), "too many");
    }

    #[test]
    fn names_that_become_one_are_told_apart() {
        let t = targets(&[dir("d"), file("d/a:b", 1), file("d/a_b", 1), file("d/A_B", 1), dir("D"), file("D/a_b", 1)]).unwrap();
        let t: Vec<String> = t.iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(t, ["d", "d/a_b", "d/a_b (2)", "d/A_B (3)", "D (2)", "D (2)/a_b"]);
    }

    /// Every one of these becomes the same name; numbering them may not start over each time.
    #[test]
    fn thousands_of_colliding_names_are_numbered_at_once() {
        let list: Vec<Entry> = (0..20_000u32).map(|i| file(&(0..15).map(|b| if i >> b & 1 == 1 { ':' } else { '?' }).collect::<String>(), 1)).collect();
        let start = Instant::now();
        let t = targets(&list).unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(t[19_999], PathBuf::from(format!("{} (20000)", "_".repeat(15))));
    }

    #[test]
    fn ranges_hold_what_was_done() {
        let set: BTreeSet<u32> = [0, 1, 2, 5, 7, 8].into();
        assert_eq!(ranges(&set), [(0, 2), (5, 5), (7, 8)]);
        assert_eq!(unranged(&ranges(&set), 9), set);
        assert_eq!(unranged(&[(0, u32::MAX), (0, u32::MAX)], 3), [0, 1, 2].into());
        assert!(unranged(&[(0, 9)], 0).is_empty());
    }

    #[test]
    fn a_file_arrives_checked_and_an_interrupted_one_carries_on() {
        let d = temp("resume");
        let (from, to) = (d.join("from"), d.join("to"));
        fs::create_dir_all(&to).unwrap();
        let data: Vec<u8> = (0..PIECE * 5 + 17).map(|i| (i % 251) as u8).collect();
        fs::write(&from, &data).unwrap();
        let size = data.len() as u64;
        let entries = vec![file("f.bin", size)];

        // Two pieces arrive, then the connection drops.
        let mut s = sink(&to, entries.clone(), Conflict::Both);
        let all = frames(&from, 0, size, 0);
        take_all(&mut s, all.into_iter().take(3).collect());
        drop(s);
        assert_eq!(names(&to), ["f.bin.cafe0001.xtpart"], "no name before it is checked");

        let mut s = sink(&to, entries, Conflict::Both);
        let have = s.offsets();
        assert_eq!(have, [(0, 2 * PIECE as u64)]);
        let rest = frames(&from, 0, size, have[0].1);
        let sent: usize = rest.iter().map(|f| if let Frame::Data(d) = f { d.len() } else { 0 }).sum();
        assert_eq!(sent as u64, size - have[0].1, "only the rest is sent");
        assert_eq!(take_all(&mut s, rest), [Ack::Done(0)]);
        assert_eq!((s.bytes, s.left.is_empty()), (size, true));
        assert_eq!(fs::read(to.join("f.bin")).unwrap(), data);
        assert_eq!(names(&to), ["f.bin"]);
        #[cfg(windows)]
        assert!(fs::read_to_string(to.join("f.bin:Zone.Identifier")).unwrap().contains("ZoneId=3"), "marked as from elsewhere");
        assert_eq!(mtime(&fs::metadata(to.join("f.bin")).unwrap()), 1_700_000_000);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_corrupted_byte_is_caught_and_the_file_asked_for_again() {
        let d = temp("corrupt");
        let (from, to) = (d.join("from"), d.join("to"));
        fs::create_dir_all(&to).unwrap();
        fs::write(&from, vec![7; PIECE * 2]).unwrap();
        let size = PIECE as u64 * 2;
        let mut bad = vec![7; PIECE];
        bad[100] = 8;
        // In the partial file kept from before…
        fs::write(to.join("f.cafe0001.xtpart"), &bad).unwrap();
        let mut s = sink(&to, vec![file("f", size)], Conflict::Both);
        let have = s.offsets();
        assert_eq!(take_all(&mut s, frames(&from, 0, size, have[0].1)), [Ack::Bad(0)]);
        assert_eq!((names(&to), s.bytes), (vec![], 0), "the bad partial is gone");
        // …or on the way.
        let mut on_the_way = frames(&from, 0, size, 0);
        on_the_way[1] = Frame::Data(bad);
        assert_eq!(take_all(&mut s, on_the_way), [Ack::Bad(0)]);
        assert_eq!(take_all(&mut s, frames(&from, 0, size, 0)), [Ack::Done(0)]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_lying_sender_writes_nothing_it_did_not_announce() {
        let d = temp("lies");
        let entries = vec![file("a", 4), dir("d"), file("b", 4)];
        let mut s = sink(&d, entries.clone(), Conflict::Both);
        for f in [Frame::Start { index: 9, offset: 0 }, Frame::Start { index: 1, offset: 0 }, Frame::Start { index: 0, offset: 5 }, Frame::Data(vec![1]), Frame::End { hash: [0; 32] }, Frame::Fail { index: 9, why: String::new() }] {
            assert!(matches!(s.take(f), Err(Trouble::Lied(_))));
        }
        s.take(Frame::Start { index: 0, offset: 0 }).unwrap();
        assert!(matches!(s.take(Frame::Start { index: 2, offset: 0 }), Err(Trouble::Lied(_))), "two at once");
        s.take(Frame::Data(vec![1; 4])).unwrap();
        assert!(matches!(s.take(Frame::Data(vec![1])), Err(Trouble::Lied(_))), "more than announced");
        assert_eq!(fs::metadata(d.join("a.cafe0001.xtpart")).unwrap().len(), 4);
        // Fewer bytes than announced never get the name either.
        let mut s = sink(&d, entries, Conflict::Both);
        s.take(Frame::Start { index: 2, offset: 0 }).unwrap();
        s.take(Frame::Data(vec![1; 3])).unwrap();
        assert_eq!(s.take(Frame::End { hash: blake3::hash(&[1; 3]).into() }), Ok(Some(Ack::Bad(2))));
        assert!(!d.join("b").exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_existing_file_is_only_replaced_when_told() {
        let d = temp("conflict");
        let from = d.join("from");
        fs::write(&from, b"new!").unwrap();
        for (conflict, after) in [
            (Conflict::Both, vec![("f.txt", "old"), ("f (2).txt", "new!")]),
            (Conflict::Replace, vec![("f.txt", "new!")]),
            (Conflict::Skip, vec![("f.txt", "old")]),
        ] {
            let to = temp("conflict-to");
            fs::write(to.join("f.txt"), "old").unwrap();
            let entries = vec![file("f.txt", 4)];
            assert_eq!(existing(&to, &entries, &targets(&entries).unwrap()), [0].into());
            let mut s = sink(&to, entries, conflict);
            take_all(&mut s, frames(&from, 0, 4, 0));
            assert_eq!(names(&to).len(), after.len(), "{conflict:?}: {:?}", names(&to));
            for (name, text) in after {
                assert_eq!(fs::read_to_string(to.join(name)).unwrap(), text, "{conflict:?}");
            }
        }
        // The same file already there is not copied a second time.
        let to = temp("conflict-to");
        fs::write(to.join("f.txt"), "new!").unwrap();
        take_all(&mut sink(&to, vec![file("f.txt", 4)], Conflict::Both), frames(&from, 0, 4, 0));
        assert_eq!(names(&to), ["f.txt"]);
        fs::remove_dir_all(to).unwrap();
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_full_disk_stops_and_keeps_the_partial_file() {
        let d = temp("full");
        let from = d.join("from");
        fs::write(&from, vec![1; PIECE * 3]).unwrap();
        let mut s = sink(&d, vec![file("f", PIECE as u64 * 3)], Conflict::Both);
        s.room = Some(PIECE as u64);
        let stopped = frames(&from, 0, PIECE as u64 * 3, 0).into_iter().find_map(|f| s.take(f).err());
        assert_eq!(stopped, Some(Trouble::Full));
        assert_eq!(fs::metadata(d.join("f.cafe0001.xtpart")).unwrap().len(), PIECE as u64);
        remove_parts(&d, &targets(&[file("f", 1)]).unwrap(), "cafe0001");
        assert_eq!(names(&d), ["from"]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_link_is_neither_sent_nor_written_through() {
        let d = temp("links");
        let (src, elsewhere, to) = (d.join("src"), d.join("elsewhere"), d.join("to"));
        for p in [&src, &elsewhere, &to] {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(elsewhere.join("secret"), "s").unwrap();
        fs::write(src.join("plain"), "p").unwrap();
        #[cfg(unix)]
        let link = |a: &Path, b: &Path| std::os::unix::fs::symlink(a, b).is_ok();
        // A junction needs no rights on Windows.
        #[cfg(windows)]
        let link = |a: &Path, b: &Path| {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("cmd").raw_arg(format!("/c mklink /J \"{}\" \"{}\"", b.display(), a.display())).output().is_ok_and(|o| o.status.success())
        };
        assert!(link(&elsewhere, &src.join("out")));
        let picked = walk(std::slice::from_ref(&src)).unwrap();
        assert_eq!(picked.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["src", "src/plain"]);
        assert_eq!(picked.skipped, ["src/out: a link"]);

        assert!(link(&elsewhere, &to.join("d")));
        let mut s = sink(&to, vec![dir("d"), file("d/f", 1)], Conflict::Replace);
        s.make_dirs();
        assert!(matches!(s.take(Frame::Start { index: 1, offset: 0 }), Ok(Some(Ack::Failed(1, _)))));
        assert_eq!(s.take(Frame::Data(vec![1])), Ok(None), "its data is dropped");
        assert_eq!(s.take(Frame::End { hash: [0; 32] }), Ok(None));
        assert_eq!(names(&elsewhere), ["secret"]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_where_a_folder_goes_is_told_and_keeps_its_time() {
        let d = temp("blocked");
        fs::write(d.join("d"), "mine").unwrap();
        let before = mtime(&fs::metadata(d.join("d")).unwrap());
        let entries = vec![dir("d"), file("d/f", 1)];
        assert!(blocked(&d, &entries, &targets(&entries).unwrap()));
        sink(&d, entries, Conflict::Both).finish_dirs();
        assert_eq!(mtime(&fs::metadata(d.join("d")).unwrap()), before);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn picked_things_with_one_name_keep_both() {
        let d = temp("walk");
        for sub in ["x", "y"] {
            fs::create_dir_all(d.join(sub)).unwrap();
            fs::write(d.join(sub).join("r.txt"), sub).unwrap();
        }
        let p = walk(&[d.join("x/r.txt"), d.join("y/r.txt")]).unwrap();
        assert_eq!(p.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["r.txt", "r (2).txt"]);
        assert_eq!(source(&p.roots, "r (2).txt"), Some(d.join("y/r.txt")));
        assert_eq!(frames(&d.join("y/r.txt"), 0, 99, 0), [Frame::Fail { index: 0, why: "It changed since it was picked.".into() }]);
        fs::remove_dir_all(d).unwrap();
    }

    /// Measured with a clock of its own that wakes late, as timers do.
    #[test]
    fn the_relay_is_held_to_three_megabytes_a_second_and_direct_is_free() {
        let mut p = Pacer::default();
        let start = Instant::now();
        let mut now = start;
        let mut sent = 0u64;
        while now - start < Duration::from_secs(20) {
            let wait = p.wait(32 << 10, true, now);
            if !wait.is_zero() {
                now += wait + Duration::from_millis(15);
            }
            sent += 32 << 10;
        }
        let rate = sent as f64 / (now - start).as_secs_f64();
        assert!((rate - 3e6).abs() / 3e6 < 0.05, "{rate}");
        assert_eq!(p.wait(1 << 30, false, now), Duration::ZERO, "direct is never held");
        assert!(p.wait(32 << 10, true, now) < Duration::from_millis(1), "and coming back to the relay owes nothing");
    }
}
