//! File browser panel: SFTP for SSH tabs (on the tab's own SSH connection) and VNC tabs (on one
//! of its own to the desktop's host), and SMB for RDP tabs (the Windows host's shares), and for a
//! File transfer tab SFTP, S3 or FTP. The UI's panel sends commands; every change is published back
//! as a `files` event carrying the whole state. Paths on a server are `/`-separated; on SMB the
//! first part is the share and `/` lists the shares; on S3 without a bucket in the session the
//! first part is the bucket and `/` lists the buckets, with one the path is the key. This computer (`Fs::Local`) is one more `Fs`,
//! with the system's own paths: on Windows `""` lists the drives. A delete there moves things to
//! the system's bin (`Fs::bins`); nothing on this computer is ever deleted for good.
//!
//! Downloads, uploads, copies, moves and deletes are jobs, done one after another in the order
//! they were asked for, whole folders included. `copy_tree` is behind every copy, between any two
//! `Fs`: a download is a copy to `Fs::Local`, an upload one from it.

use crate::config::{Endpoint, FtpTls};
use crate::ftp::{self, Ftp};
use crate::prompt::Prompter;
use crate::s3::{self, S3};
use crate::shield::Secret;
use crate::ssh::Ctl;
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use smb2::{ClientConfig, ErrorKind, RenameOptions, SmbClient, Tree};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Serialize, Clone, Default)]
struct Entry {
    name: String,
    dir: bool,
    size: u64,
    date: String,
    /// A symlink (or a junction): told apart so nothing recursive goes through it.
    link: bool,
    /// When it last changed, in Unix seconds (0: the server didn't say).
    #[serde(skip)]
    secs: u64,
    /// Its Unix mode, type and permissions (0 on SMB, or when the server didn't say).
    #[serde(skip)]
    mode: u32,
    /// Its file number, where a recursive job's SMB listing has it (`Fs::children`).
    #[serde(skip)]
    id: Option<u64>,
}

impl Entry {
    fn sftp(name: String, m: &FileAttributes) -> Self {
        let mode = m.permissions.unwrap_or_default();
        let date = m.mtime.map(date).unwrap_or_default();
        Self { name, dir: m.is_dir(), size: m.len(), date, link: m.is_symlink(), secs: m.mtime.unwrap_or_default() as u64, mode, id: None }
    }

    fn s3(i: s3::Item) -> Self {
        let date = if i.secs > 0 { date(i.secs as u32) } else { String::new() };
        Self { name: i.name, dir: i.dir, size: i.size, date, secs: i.secs, ..Default::default() }
    }

    fn ftp(i: ftp::Item) -> Self {
        // What `LIST` says of the time is the server's own, with no zone: shown as written, never worked into seconds.
        let date = if i.secs > 0 { date(i.secs as u32) } else { i.date };
        // A pipe, a socket or a device: neither a file nor a folder.
        let mode = if i.special { 0o010000 } else { 0 };
        Self { name: i.name, dir: i.dir, size: i.size, date, link: i.link, secs: i.secs, mode, id: None }
    }

    fn dated(link: bool, name: String, dir: bool, size: u64, modified: Option<SystemTime>) -> Self {
        let secs = modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let date = if secs > 0 { date(secs as u32) } else { String::new() };
        Self { name, dir, size, date, link, secs, ..Default::default() }
    }

    /// Neither a file, a folder nor a link: a socket or a device, which may never end.
    fn special(&self) -> bool {
        !matches!(self.mode & 0o170000, 0 | 0o040000 | 0o100000 | 0o120000)
    }
}

/// What a job does, as its row in the panel says it.
#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum What {
    Download,
    Upload,
    Copy,
    Move,
    Delete,
}

struct Transfer {
    /// Its own number in this panel, so a Stop names it whatever was cleared meanwhile.
    id: u64,
    /// The person stopped it (`Cmd::Stop`): the job ends at its next file or megabyte.
    stop: Arc<AtomicBool>,
    /// It is writing straight into a file that was there (`Fs::over`): stopped now, that file is
    /// left half written. The panel asks before it stops such a job.
    over: Arc<AtomicBool>,
    what: What,
    label: String,
    /// Its turn has come: jobs run one at a time.
    started: bool,
    /// Bytes, or for a delete the files and folders gone.
    done: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    /// None while running; Some(Ok(message)) or Some(Err(message)) when finished.
    result: Option<Result<String, String>>,
}

#[derive(Default)]
struct State {
    fs: Option<Arc<Fs>>,
    cwd: String,
    entries: Vec<Entry>,
    error: String,
    transfers: Vec<Arc<Mutex<Transfer>>>,
    /// Held by the job running: the next ones wait for it, in the order they came.
    queue: Arc<tokio::sync::Mutex<()>>,
    /// Operations whose listing is on its way: a slow host's can take seconds.
    listing: usize,
    /// The last `Transfer::id` given.
    ids: u64,
    /// S3: where the next page of a long listing begins (`Cmd::More`).
    more: Option<String>,
    /// How many names the listing can't show (`Fs::page`).
    hidden: usize,
    /// The tab this belongs to is gone (`Browser::close`): nothing it still holds is shown or started.
    closed: bool,
    /// The connection being opened, as long as it is (`Browser::open`).
    opening: Option<tauri::async_runtime::JoinHandle<()>>,
}

/// What the UI's panel shows.
#[derive(Serialize, Clone)]
struct Snapshot<'a> {
    tab: u32,
    connected: bool,
    cwd: &'a str,
    entries: &'a [Entry],
    error: &'a str,
    transfers: Vec<TransferView>,
    /// A listing is on its way: the panel shows it's busy meanwhile.
    listing: bool,
    /// A delete here goes to the system's bin, so it can be put back (`Fs::bins`).
    bin: bool,
    /// There is more of this folder than is shown: the list asks for it (`Cmd::More`).
    more: bool,
    /// What this column's server can't do (`Fs::can`); the page turns those items off.
    cannot: Vec<Can>,
    /// The list shows the buckets of an S3 key: nothing is made or put here.
    buckets: bool,
    /// How many names of the folder this can't show (they stay where they are).
    hidden: usize,
}

/// A transfer's progress alone (`files-progress`): the panel keeps its listing and takes these.
#[derive(Serialize, Clone)]
struct Progress {
    tab: u32,
    transfers: Vec<TransferView>,
}

#[derive(Serialize, Clone)]
struct TransferView {
    id: u64,
    over: bool,
    what: What,
    label: String,
    started: bool,
    done: u64,
    total: u64,
    ok: Option<bool>,
    message: String,
}

/// Every path but a new folder's is a full one, so a folder changed meanwhile can't point a
/// command elsewhere.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Cmd {
    Cd { path: String },
    /// A link: gone into when it leads to a folder, else downloaded.
    Open { path: String },
    Mkdir { name: String },
    Rename { from: String, to: String },
    Delete { paths: Vec<String> },
    /// `to`: a folder on this computer (a Files tab's left column); none is Downloads.
    Download { paths: Vec<String>, #[serde(default)] to: Option<String> },
    Upload { paths: Vec<String>, to: String, #[serde(default)] clash: Clash },
    /// Copies, or with `cut` moves, `paths` on tab `from` into the folder `to` on this one.
    /// Between two tabs it always copies.
    Paste { from: u32, paths: Vec<String>, to: String, cut: bool, #[serde(default)] clash: Clash },
    /// Ends a job that runs, or takes one that waits out of the line.
    Stop { id: u64 },
    /// The next page of a folder with more names than were fetched (S3).
    More,
    Clear,
    Dismiss,
}

/// What happens to something that arrives where its name is taken.
#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Clash {
    /// Both stay: the one arriving becomes "name (1)".
    #[default]
    Keep,
    /// A file is overwritten; a folder takes the arriving one's contents in.
    Replace,
}

/// A name to sort by as a person counts, whatever its case: "log-2" before "log-10". Its runs of
/// digits compare as numbers (of any length), after signs and before letters, as in ASCII.
fn counted(name: &str) -> Vec<(usize, String)> {
    let name = name.to_lowercase();
    let mut parts: Vec<(usize, String)> = vec![];
    let mut rest = name.as_str();
    while let Some(first) = rest.chars().next() {
        let digits = first.is_ascii_digit();
        let (part, after) = rest.split_at(rest.find(|c: char| c.is_ascii_digit() != digits).unwrap_or(rest.len()));
        let number = part.trim_start_matches('0');
        parts.push(match digits {
            true => (1 + number.len(), number.into()),
            false if first < '0' => (0, part.into()),
            false => (usize::MAX, part.into()),
        });
        rest = after;
    }
    parts
}

/// Where the files are.
pub enum Fs {
    /// With a way to run commands on the same connection.
    Sftp(Arc<SftpSession>, crate::ssh::Shell),
    Smb(Box<Smb>),
    /// A bucket (or every bucket of a key) on S3 or what speaks it.
    S3(Box<S3>),
    /// An FTP server, in passive mode, over TLS or told that it has none.
    Ftp(Box<Ftp>),
    /// This computer. There is one, shared by every panel (`this_computer`).
    Local,
}

/// What a backend may not be able to do (`Fs::can`), as the page is told (`Snapshot::cannot`).
#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Can {
    /// It has links, and tells them apart.
    Links,
    /// It keeps Unix permissions.
    Modes,
    /// It renames in place, without a copy.
    Rename,
    /// A folder can be there with nothing in it.
    EmptyFolders,
}

/// This computer, the same `Fs` for every panel and job, so two ends on it are seen to be one
/// (`Arc::ptr_eq`).
fn this_computer() -> Arc<Fs> {
    static LOCAL: std::sync::LazyLock<Arc<Fs>> = std::sync::LazyLock::new(|| Arc::new(Fs::Local));
    LOCAL.clone()
}

/// The drives this computer has, as folders: what Windows lists above `C:\`.
// ponytail: each letter is looked at, so a mapped drive whose server is gone may take a while;
// GetLogicalDrives (one more feature of the `windows` crate) if that's ever felt.
fn drives() -> Vec<Entry> {
    ('A'..='Z')
        .map(|d| format!("{d}:"))
        .filter(|d| Path::new(&format!("{d}\\")).exists())
        .map(|name| Entry { name, dir: true, ..Default::default() })
        .collect()
}

/// Moves one file, folder or link of this computer to the system's bin, whole: a link goes as the
/// link, never what it leads to. Where there is no bin to take it, or it won't, it stays.
async fn to_bin(path: &str) -> Result<(), String> {
    #[cfg(test)]
    if let Some(why) = tests::broken_bin(path) {
        return Err(no_bin(&why));
    }
    let at = PathBuf::from(path);
    // Off the async threads: the system's bin may be on a slow or a network drive.
    tokio::task::spawn_blocking(move || trash::delete(at))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| match e {
            trash::Error::Os { description, .. } | trash::Error::Unknown { description } => no_bin(&description),
            e => no_bin(&e.to_string()),
        })
}

/// What a delete that the bin wouldn't take says: the file is still there.
fn no_bin(why: &str) -> String {
    format!("this place has no bin that takes it, so it was left where it is: {why}")
}

/// An SMB session to one server, with the shares it has opened.
pub struct Smb {
    inner: tokio::sync::Mutex<(SmbClient, HashMap<String, Tree>)>,
    /// The SSH gateway's forwarded port, while the shares are reached through it.
    _gateway: Option<crate::ssh::Forward>,
}

const CHUNK: u64 = 1 << 20;
/// The biggest text file an assistant reads in one go (`Browser::text`).
const TEXT_MAX: u64 = 1 << 20;

/// Takes a file's bytes until there are more than its limit, then refuses the rest.
struct Capped<'a>(&'a mut Vec<u8>, u64);

impl AsyncWrite for Capped<'_> {
    fn poll_write(mut self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>, b: &[u8]) -> std::task::Poll<std::io::Result<usize>> {
        if self.0.len() as u64 > self.1 {
            return std::task::Poll::Ready(Err(std::io::Error::other("too big")));
        }
        self.0.extend_from_slice(b);
        std::task::Poll::Ready(Ok(b.len()))
    }
    fn poll_flush(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

impl Smb {
    /// `user` may be `DOMAIN\user`.
    /// `via`: the RDP session's SSH gateway (its login's), which port 445 is reached through.
    pub async fn connect(
        host: &str,
        user: &str,
        password: &Secret,
        via: Option<(Endpoint, Prompter)>,
    ) -> Result<Self, String> {
        let gateway = match &via {
            Some((gw, prompt)) => Some(crate::ssh::forward(gw, Some((host.into(), 445)), prompt).await.map_err(|e| format!("{e:#}"))?),
            None => None,
        };
        let (domain, username) = crate::rdp::split_user(user);
        let config = ClientConfig {
            addr: gateway.as_ref().map_or(format!("{host}:445"), |f| format!("127.0.0.1:{}", f.port)),
            timeout: Duration::from_secs(10),
            username,
            // (The library keeps a copy of its own, to connect again.)
            password: password.open()?.to_string(),
            domain,
            auto_reconnect: true,
            ..Default::default()
        };
        let client = SmbClient::connect(config).await.map_err(|e| format!("SMB to {host}: {e}"))?;
        Ok(Self { inner: tokio::sync::Mutex::new((client, HashMap::new())), _gateway: gateway })
    }

    /// Runs `f` on the share's tree, opening the share on first use.
    async fn on<R>(
        &self,
        share: &str,
        f: impl AsyncFnOnce(&mut SmbClient, &mut Tree) -> smb2::Result<R>,
    ) -> Result<R, String> {
        let mut g = self.inner.lock().await;
        let (client, trees) = &mut *g;
        if !trees.contains_key(share) {
            let t = client.connect_share(share).await.map_err(|e| format!("{share}: {e}"))?;
            trees.insert(share.into(), t);
        }
        f(client, trees.get_mut(share).unwrap()).await.map_err(|e| e.to_string())
    }
}

/// `/share/dir/file` → ("share", "dir/file"); None for `/` (the list of shares).
fn split_share(path: &str) -> Option<(&str, &str)> {
    let p = path.trim_matches('/');
    (!p.is_empty()).then(|| p.split_once('/').unwrap_or((p, "")))
}

fn in_share(path: &str) -> Result<(&str, &str), String> {
    split_share(path).ok_or_else(|| "Open a share first.".into())
}

impl Fs {
    async fn home(&self) -> String {
        match self {
            Fs::Sftp(s, _) => s.canonicalize(".").await.unwrap_or_else(|_| "/".into()),
            Fs::Smb(_) | Fs::S3(_) => "/".into(),
            Fs::Ftp(f) => Some(f.home()).filter(|p| p.starts_with('/')).unwrap_or_else(|| "/".into()),
            Fs::Local => directories::UserDirs::new()
                .map_or_else(|| if cfg!(windows) { "" } else { "/" }.into(), |d| d.home_dir().to_string_lossy().into_owned()),
        }
    }

    /// Whether a delete here goes to the system's bin and can be put back. Only this computer has
    /// one; on a server a delete is for good, which the panel asks about.
    pub fn bins(&self) -> bool {
        matches!(self, Fs::Local)
    }

    /// Whether it can do `what`.
    pub fn can(&self, what: Can) -> bool {
        match what {
            // A share keeps none; Windows keeps access lists instead.
            Can::Modes => matches!(self, Fs::Sftp(..)) || (cfg!(unix) && matches!(self, Fs::Local)),
            // A bucket has none, and a move there is a copy and then a delete.
            Can::Links => !matches!(self, Fs::S3(_) | Fs::Ftp(_)),
            Can::Rename => !matches!(self, Fs::S3(_)),
            Can::EmptyFolders => true,
        }
    }

    /// Everything this can't do.
    fn cannot(&self) -> Vec<Can> {
        [Can::Links, Can::Modes, Can::Rename, Can::EmptyFolders].into_iter().filter(|c| !self.can(*c)).collect()
    }

    /// `name` in the folder `dir`.
    pub fn join(&self, dir: &str, name: &str) -> String {
        match self {
            // A drive alone (`C:`) would be the folder Windows was last in on it.
            Fs::Local if dir.is_empty() && cfg!(windows) => format!("{name}\\"),
            // Elsewhere the top is `/`: a path relative to the folder xtermium runs in is no place.
            Fs::Local if dir.is_empty() => format!("/{name}"),
            Fs::Local => Path::new(dir).join(name).to_string_lossy().into_owned(),
            _ => join(dir, name),
        }
    }

    /// The folder `path` is in: above a drive (or a `\\server\share`), the drives.
    pub fn parent(&self, path: &str) -> String {
        match self {
            Fs::Local => match Path::new(path).parent() {
                Some(p) if !p.as_os_str().is_empty() => p.to_string_lossy().into_owned(),
                _ if cfg!(windows) => String::new(),
                _ => "/".into(),
            },
            _ => parent(path).into(),
        }
    }

    /// The last part of `path`.
    fn name(&self, path: &str) -> String {
        match self {
            Fs::Local => file_name(path),
            _ => last(path).into(),
        }
    }

    /// Whether two names that differ only in case are one here.
    fn any_case(&self) -> bool {
        matches!(self, Fs::Smb(_)) || (cfg!(windows) && matches!(self, Fs::Local))
    }

    /// Where `name`, from a listing on another `Fs`, goes in `dir` here: it may be taken, which
    /// `place_top` and `copy_tree` look at, as on a server.
    pub fn place(&self, dir: &str, name: &str) -> Result<String, String> {
        match self {
            Fs::Local if dir.is_empty() => Err("open a folder first".into()),
            // Never outside `dir`. (Two names that become one here are refused by `copy_tree`.)
            Fs::Local => Ok(Path::new(dir).join(local_name(name)).to_string_lossy().into_owned()),
            // (A colon would name a stream of another file there, not a file.)
            Fs::Smb(_) if name.contains(['\\', ':']) => Err("a Windows share can't hold a name with a \\ or a : in it".into()),
            Fs::S3(s3) => {
                // The top of a key that sees every bucket is the buckets: nothing goes there.
                if s3.split(dir).0.is_empty() {
                    return Err("open a bucket first".into());
                }
                if name.is_empty() || matches!(name, "." | "..") || name.contains('/') || name.chars().any(char::is_control) {
                    return Err("S3 can't hold a name like that".into());
                }
                Ok(join(dir, name))
            }
            // A name with a line break or a NUL can't be sent as a command; a `\` may be a folder's separator there.
            Fs::Ftp(_) if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\']) || name.chars().any(char::is_control) => {
                Err("an FTP server can't be given a name like that".into())
            }
            _ => Ok(join(dir, name)),
        }
    }

    /// `place`, asking a server too: on a Windows one (`/C:/…`) a `\` separates folders, so a name
    /// from elsewhere that holds one could lead out of `dir`. On other servers it is a letter. A Windows
    /// server that keeps its people inside one folder shows no drive, so a name that would lead out there
    /// (`..\x`, `C:\x`) goes to no server at all.
    async fn place_on(&self, dir: &str, name: &str) -> Result<String, String> {
        let leads_out = || name.split('\\').any(|p| p.trim_end() == "..") || name.get(1..3) == Some(":\\");
        if let Fs::Sftp(s, _) = self
            && name.contains('\\')
            && (leads_out()
                || s.canonicalize(dir).await.unwrap_or_else(|_| dir.into()).as_bytes().get(2) == Some(&b':'))
        {
            return Err("a Windows server can't hold a name with a \\ in it".into());
        }
        self.place(dir, name)
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>, String> {
        let mut entries: Vec<Entry> = match self {
            Fs::Sftp(s, _) => s
                .read_dir(path)
                .await
                .map_err(|e| e.to_string())?
                .filter(|e| e.file_name() != "." && e.file_name() != "..")
                .map(|e| Entry::sftp(e.file_name(), &e.metadata()))
                .collect(),
            Fs::Smb(smb) => match split_share(path) {
                None => {
                    let mut g = smb.inner.lock().await;
                    let (client, trees) = &mut *g;
                    let mut names: Vec<String> =
                        client.list_shares().await.map_err(|e| e.to_string())?.into_iter().map(|s| s.name).collect();
                    // smb2 leaves out administrative shares (C$, D$), often all a Windows host has
                    // for an admin: find the drives by opening them (kept open for browsing).
                    // ponytail: C$ to H$ only; a drive past H is reachable by typing /I$ in the path.
                    for d in 'C'..='H' {
                        let share = format!("{d}$");
                        if !trees.contains_key(&share)
                            && let Ok(t) = client.connect_share(&share).await
                        {
                            trees.insert(share.clone(), t);
                        }
                        if trees.contains_key(&share) {
                            names.push(share);
                        }
                    }
                    names.into_iter().map(|name| Entry { name, dir: true, ..Default::default() }).collect()
                }
                Some((share, rest)) => smb
                    .on(share, async |c, t| c.list_directory(t, rest).await)
                    .await?
                    .into_iter()
                    .filter(|e| e.name != "." && e.name != "..")
                    .map(|e| Entry::dated(e.is_link(), e.name, e.is_directory, e.size, e.modified.to_system_time()))
                    .collect(),
            },
            Fs::Ftp(f) => f.list(path).await?.0.into_iter().map(Entry::ftp).collect(),
            Fs::S3(s3) => {
                let (bucket, key) = s3.split(path);
                let items = if bucket.is_empty() { s3.buckets().await? } else { s3.list_all(&bucket, &folder(&key), MOST).await?.0 };
                let mut all: Vec<Entry> = items.into_iter().map(Entry::s3).collect();
                fold_names(&mut all);
                all
            }
            Fs::Local => {
                // Off the async threads: a big folder, or one on a network drive, takes a while,
                // and so does looking at each drive letter.
                let path = path.to_string();
                let read = move || {
                    if path.is_empty() && cfg!(windows) {
                        return Ok(drives());
                    }
                    std::fs::read_dir(&path).map(|all| all.flatten().filter_map(|e| local_entry(&e.path(), false)).collect())
                };
                tokio::task::spawn_blocking(read).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?
            }
        };
        // A name with a `/` in it can't be one thing in this folder, whatever a hostile server
        // says: let through, a recursive delete or copy would work on a path outside it.
        entries.retain(|e| !e.name.is_empty() && !e.name.contains(['/', '\0']));
        entries.sort_by_cached_key(|e| (!e.dir, counted(&e.name)));
        Ok(entries)
    }

    /// What the column shows of a folder: all of it, but on S3 one page (1,000 names) with where
    /// the next begins, since a bucket can hold millions.
    /// The third is how many names it can't show (S3: an empty part, `.` or `..`, bytes that aren't
    /// text, a file with the name of a folder beside it).
    async fn page(&self, path: &str, after: Option<String>) -> Result<(Vec<Entry>, Option<String>, usize), String> {
        if let Fs::Ftp(f) = self {
            let (items, hidden) = f.list(path).await?;
            let mut entries: Vec<Entry> = items.into_iter().map(Entry::ftp).collect();
            entries.sort_by_cached_key(|e| (!e.dir, counted(&e.name)));
            return Ok((entries, None, hidden));
        }
        let Fs::S3(s3) = self else { return Ok((self.list(path).await?, None, 0)) };
        let (bucket, key) = s3.split(path);
        if bucket.is_empty() {
            return Ok((self.list(path).await?, None, 0));
        }
        let page = s3.list(&bucket, &folder(&key), after).await?;
        let mut entries: Vec<Entry> = page.items.into_iter().map(Entry::s3).collect();
        let hidden = page.hidden + fold_names(&mut entries);
        entries.sort_by_cached_key(|e| (!e.dir, counted(&e.name)));
        Ok((entries, page.more, hidden))
    }

    /// Makes a folder. `mode`: the permissions of the one it copies (0: none), which an SFTP
    /// server gives it, as private as that one but ours to write in.
    async fn mkdir(&self, path: &str, mode: u32) -> Result<(), String> {
        match self {
            Fs::Sftp(s, _) => {
                s.create_dir(path).await.map_err(|e| e.to_string())?;
                if mode != 0 {
                    // A server that won't is fine.
                    let _ = s.set_metadata(path, permissions(mode | 0o700)).await;
                }
                Ok(())
            }
            Fs::Smb(smb) => {
                let (share, p) = in_share(path)?;
                smb.on(share, async |c, t| c.create_directory(t, p).await).await
            }
            Fs::S3(s3) => {
                let (bucket, key) = s3.split(path);
                if key.is_empty() {
                    return Err(if bucket.is_empty() { "open a bucket first" } else { "that is the bucket itself" }.into());
                }
                // A folder where a file is would make the mix of a file and a folder of one name.
                if s3.head(&bucket, &key).await?.is_some() {
                    return Err(format!("{} is a file there: a folder can't have its name", last(path)));
                }
                // A folder with nothing in it is an object of that name, an empty one.
                s3.put(&bucket, &format!("{key}/"), &b""[..], &|_| Ok(())).await.map(drop)
            }
            Fs::Ftp(f) => f.mkdir(path).await,
            Fs::Local => tokio::fs::create_dir(path).await.map_err(|e| e.to_string()),
        }
    }

    async fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        match self {
            Fs::Sftp(s, _) => s.rename(from, to).await.map_err(|e| e.to_string()),
            Fs::Smb(smb) => {
                let ((share, a), (_, b)) = (in_share(from)?, in_share(to)?);
                smb.on(share, async |c, t| c.rename(t, a, b).await).await
            }
            Fs::S3(_) => Err("S3 can't rename in place: a move copies, and then deletes".into()),
            Fs::Ftp(f) => f.rename(from, to).await,
            Fs::Local => tokio::fs::rename(from, to).await.map_err(|e| e.to_string()),
        }
    }

    /// One file, empty folder or link on a server: a link goes itself, never what it leads to.
    /// On this computer it goes to the system's bin, and a folder goes with all that is in it.
    async fn delete(&self, path: &str, dir: bool, link: bool) -> Result<(), String> {
        match self {
            Fs::Sftp(s, _) if dir && !link => s.remove_dir(path).await.map_err(|e| e.to_string()),
            Fs::Sftp(s, _) => s.remove_file(path).await.map_err(|e| e.to_string()),
            Fs::Smb(smb) => {
                let (share, p) = in_share(path)?;
                smb.on(share, async |c, t| match (link, dir) {
                    (true, _) => c.delete_link(t, p).await,
                    (_, true) => c.delete_directory(t, p).await,
                    _ => c.delete_file(t, p).await,
                })
                .await
            }
            Fs::S3(s3) => {
                let (bucket, key) = s3.split(path);
                // Never a bucket, and never the top of one: its names would all go with it.
                if key.is_empty() {
                    return Err("a bucket isn't deleted from here".into());
                }
                s3.delete(&bucket, &if dir { format!("{key}/") } else { key }).await
            }
            // A link goes itself, never what it leads to; a folder only if nothing is in it.
            Fs::Ftp(f) if dir && !link => f.rmdir(path).await,
            Fs::Ftp(f) => f.remove(path).await,
            Fs::Local => to_bin(path).await,
        }
    }

    /// Removes the folder `path` only if nothing is in it: one that holds something stays, as
    /// `rmdir` leaves it on a server. A folder a move emptied goes this way and never to the bin,
    /// since a folder that still holds something would go there with it.
    async fn delete_empty_dir(&self, path: &str) -> Result<(), String> {
        match self {
            Fs::Local => {
                let path = path.to_string();
                tokio::task::spawn_blocking(move || std::fs::remove_dir(path)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
            }
            _ => self.delete(path, true, false).await,
        }
    }

    /// What is at `path`, None for nothing. `follow`: a link counts as what it leads to.
    async fn stat(&self, path: &str, follow: bool) -> Result<Option<Entry>, String> {
        let name = last(path).to_string();
        match self {
            Fs::Sftp(s, _) => match if follow { s.metadata(path).await } else { s.symlink_metadata(path).await } {
                Ok(m) => Ok(Some(Entry::sftp(name, &m))),
                Err(SftpError::Status(e)) if e.status_code == StatusCode::NoSuchFile => Ok(None),
                Err(e) => Err(e.to_string()),
            },
            Fs::Smb(smb) => {
                let (share, p) = in_share(path)?;
                if p.is_empty() {
                    return Ok(Some(Entry { name, dir: true, ..Default::default() }));
                }
                let info = smb
                    .on(share, async |c, t| match c.stat(t, p).await {
                        Ok(i) => Ok(Some(i)),
                        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                        Err(e) => Err(e),
                    })
                    .await?;
                let Some(i) = info else { return Ok(None) };
                let mut e = Entry::dated(i.is_link(), name, i.is_directory, i.size, i.modified.to_system_time());
                if follow && e.link {
                    // Samba calls a link a file whichever way it leads: one that lists is a folder.
                    e.dir = e.dir || smb.on(share, async |c, t| c.list_directory(t, p).await).await.is_ok();
                    e.link = false;
                }
                Ok(Some(e))
            }
            Fs::S3(s3) => self.s3_stat(s3, path, name, false).await,
            // A link is a link here too (`follow` finds out nothing more): an FTP server can't say where it leads.
            // The name the server found, which may differ by case from the one asked for (`same_file` looks).
            Fs::Ftp(f) => Ok(f.stat(path, !follow).await?.map(|i| Entry { name: if i.name.is_empty() { name } else { i.name.clone() }, ..Entry::ftp(i) })),
            Fs::Local => {
                let path = path.to_string();
                tokio::task::spawn_blocking(move || local_entry(Path::new(&path), follow)).await.map_err(|e| e.to_string())
            }
        }
    }

    /// `stat` for the name something is to be written onto: the same as `stat_root`, so that a
    /// name that is a file and a folder at once (S3) is refused, not answered with the file.
    async fn stat_dest(&self, path: &str, follow: bool) -> Result<Option<Entry>, String> {
        self.stat_root(path, follow).await
    }

    /// A folder's entries as they are, a file and a folder of one name both in it (S3; `list` shows the folder).
    async fn list_raw(&self, path: &str) -> Result<Vec<Entry>, String> {
        let Fs::S3(s3) = self else { return self.list(path).await };
        let (bucket, key) = s3.split(path);
        let items = if bucket.is_empty() { s3.buckets().await? } else { s3.list_all(&bucket, &folder(&key), MOST).await?.0 };
        Ok(items.into_iter().map(Entry::s3).collect())
    }

    /// `stat` for what an action is about (a delete, a move, a copy, a download): on S3 a file and a
    /// folder may have one name, and then the answer is that they do, since acting on one of them
    /// would be taken for acting on the other. (One check for the root, not for each file of a walk.)
    async fn stat_root(&self, path: &str, follow: bool) -> Result<Option<Entry>, String> {
        match self {
            Fs::S3(s3) => self.s3_stat(s3, path, last(path).to_string(), true).await,
            _ => self.stat(path, follow).await,
        }
    }

    async fn s3_stat(&self, s3: &S3, path: &str, name: String, both: bool) -> Result<Option<Entry>, String> {
        let (bucket, key) = s3.split(path);
        if key.is_empty() {
            return Ok(Some(Entry { name, dir: true, ..Default::default() }));
        }
        let file = s3.head(&bucket, &key).await?;
        // A file found is the answer, unless the caller needs to know whether a folder is there too.
        if let (Some(h), false) = (&file, both) {
            return Ok(Some(Entry::s3(s3::Item { name, dir: false, size: h.size, secs: h.secs })));
        }
        let dir = s3.any_under(&bucket, &folder(&key)).await?;
        match (file, dir) {
            (Some(_), true) => Err(same_name(&name)),
            (Some(h), false) => Ok(Some(Entry::s3(s3::Item { name, dir: false, size: h.size, secs: h.secs }))),
            (None, true) => Ok(Some(Entry { name, dir: true, ..Default::default() })),
            (None, false) => Ok(None),
        }
    }

    /// Whether everything under the folder `path` can be copied or moved by name: S3 keeps names the
    /// listing can't show (an empty part, `.` or `..`) and may hold a file and a folder of one name.
    /// Refused here, before anything is written or deleted, naming the first. Nothing to check elsewhere.
    async fn names_ok(&self, path: &str, m: &Meter<'_>) -> Result<(), String> {
        let Fs::S3(s3) = self else { return Ok(()) };
        let (bucket, key) = s3.split(path);
        if key.is_empty() {
            return Ok(());
        }
        let prefix = folder(&key);
        let keys = s3.keys_under(&bucket, &prefix, MOST, &|| m.go()).await?;
        match s3::first_odd(&keys, &prefix) {
            Some(why) => Err(format!("{why}: {path} was left as it is")),
            None => Ok(()),
        }
    }

    /// A folder's entries for something recursive. One left with `link` is not to be gone into:
    /// with `follow` a link to a file counts as that file, and only links to folders (and broken
    /// ones) stay links, so a loop of links is never walked. On SMB, with the file numbers of the
    /// folder (`.`) and of the one it's in (`..`): see `walk`.
    async fn children(&self, path: &str, follow: bool) -> Result<(Vec<Entry>, Ids), String> {
        let Fs::Smb(smb) = self else {
            // A folder with names that can't be read isn't walked: half of it would be done.
            let mut all = if let Fs::Ftp(f) = self { f.walk(path).await?.into_iter().map(Entry::ftp).collect() } else { self.list(path).await? };
            for e in all.iter_mut().filter(|e| follow && e.link) {
                if let Ok(Some(to)) = self.stat(&self.join(path, &e.name), true).await
                    && !to.dir
                {
                    *e = to;
                }
            }
            return Ok((all, [None; 2]));
        };
        let (share, p) = in_share(path)?;
        let numbered = smb2::ListOptions::new().index_numbers(true);
        let all = smb.on(share, async |c, t| c.list_directory_with(t, p, numbered).await).await?;
        let id = |n: &str| all.iter().find(|e| e.name == n).and_then(|e| e.index_number);
        let ids = [id("."), id("..")];
        let all = all
            .into_iter()
            .filter(|e| e.name != "." && e.name != ".." && !e.name.is_empty() && !e.name.contains(['/', '\0']))
            .map(|e| Entry { id: e.index_number, ..Entry::dated(e.is_link(), e.name, e.is_directory, e.size, e.modified.to_system_time()) })
            .collect();
        Ok((all, ids))
    }

    /// The path with every link in it followed, to tell whether two paths are one place.
    async fn real(&self, path: &str) -> String {
        match self {
            Fs::Sftp(s, _) => s.canonicalize(path).await.unwrap_or_else(|_| path.into()),
            // Windows names are the same in any case.
            Fs::Smb(_) => format!("/{}", path.trim_matches('/').to_lowercase()),
            Fs::S3(_) | Fs::Ftp(_) => format!("/{}", path.trim_matches('/')),
            // `dunce`: Windows' `\\?\` only where a path needs it, so it compares with the others.
            Fs::Local => {
                let real = dunce::canonicalize(path).map_or_else(|_| path.into(), |p| p.to_string_lossy().into_owned());
                if self.any_case() { real.to_lowercase() } else { real }
            }
        }
    }

    /// Renames, or says (false) that the server can't between these two places: other shares, or
    /// other file systems on an SFTP server, which answers those with a plain "failure".
    async fn rename_across(&self, from: &str, to: &str) -> Result<bool, String> {
        match self {
            Fs::Sftp(s, _) => match s.rename(from, to).await {
                Ok(()) => Ok(true),
                Err(SftpError::Status(e)) if matches!(e.status_code, StatusCode::Failure | StatusCode::OpUnsupported) => Ok(false),
                Err(e) => Err(e.to_string()),
            },
            Fs::Smb(_) => self.rename_smb(from, to, RenameOptions::new()).await,
            // A bucket renames nothing: the caller copies and deletes.
            Fs::S3(_) => Ok(false),
            // The caller looked first: nothing is there under the new name.
            Fs::Ftp(f) => f.rename(from, to).await.map(|()| true),
            // (Tests have no second drive: the one they ask for is told to be across one.)
            #[cfg(test)]
            Fs::Local if tests::crosses_drives(from) => Ok(false),
            Fs::Local => match tokio::fs::rename(from, to).await {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => Ok(false),
                Err(e) => Err(e.to_string()),
            },
        }
    }

    async fn rename_smb(&self, from: &str, to: &str, how: RenameOptions) -> Result<bool, String> {
        let Fs::Smb(smb) = self else { return Ok(false) };
        let ((share, a), (other, b)) = (in_share(from)?, in_share(to)?);
        if !share.eq_ignore_ascii_case(other) {
            return Ok(false);
        }
        smb.on(share, async |c, t| match c.rename_with(t, a, b, how).await {
            Ok(()) => Ok(true),
            // STATUS_NOT_SAME_DEVICE: another volume under one share.
            Err(e) if e.status().is_some_and(|s| s.0 == 0xC000_00D4) => Ok(false),
            Err(e) => Err(e),
        })
        .await
    }

    /// The same onto a file that is there, which is gone only once that worked.
    async fn rename_over(&self, from: &str, to: &str) -> Result<bool, String> {
        match self {
            Fs::Sftp(s, _) => {
                match s.posix_rename(from, to).await {
                    Ok(true) => return Ok(true),
                    Ok(false) => {}
                    Err(SftpError::Status(e)) if e.status_code == StatusCode::Failure => return Ok(false),
                    Err(e) => return Err(e.to_string()),
                }
                let aside = format!("{to}.xtermium-old");
                s.rename(to, &aside).await.map_err(|e| e.to_string())?;
                match self.rename_across(from, to).await {
                    Ok(true) => s.remove_file(&aside).await.map(|()| true).map_err(|e| e.to_string()),
                    no => {
                        let _ = s.rename(&aside, to).await;
                        no
                    }
                }
            }
            Fs::Smb(_) => self.rename_smb(from, to, RenameOptions::new().replace_if_exists(true)).await,
            Fs::S3(_) => Ok(false),
            // Servers differ on a rename onto a name that is there: the old one is put aside, and gone only once the new one is in.
            Fs::Ftp(f) => {
                // A name that is taken is never used: the next free one.
                let mut aside = None;
                for i in 0..10 {
                    let name = if i == 0 { format!("{to}.xtermium-old") } else { format!("{to}.xtermium-old{i}") };
                    if f.stat(&name, false).await?.is_none() {
                        aside = Some(name);
                        break;
                    }
                }
                let aside = aside.ok_or_else(|| format!("{to}.xtermium-old and the next nine names are taken: delete them first"))?;
                f.rename(to, &aside).await?;
                match f.rename(from, to).await {
                    Ok(()) => match f.remove(&aside).await {
                        Ok(()) => Ok(true),
                        Err(e) => Err(format!("{to} was replaced, but the old file couldn't be removed: it is left as {aside} ({e})")),
                    },
                    Err(e) => match f.rename(&aside, to).await {
                        Ok(()) => Err(e),
                        Err(back) => Err(format!("{e}. The old file couldn't be put back either: it is now {aside} ({back})")),
                    },
                }
            }
            // A rename here takes the place of a file that is there, on every system.
            Fs::Local => self.rename_across(from, to).await,
        }
    }

    async fn download(&self, remote: &str, local: &Path, m: &Meter<'_>) -> Result<u64, String> {
        let dst = tokio::fs::File::create(local).await.map_err(|e| e.to_string())?;
        self.read_into(remote, Hashed(tokio::io::BufWriter::with_capacity(4 << 20, dst), m.sha), m).await
    }

    async fn upload(&self, local: &Path, remote: &str, m: &Meter<'_>) -> Result<u64, String> {
        let src = tokio::fs::File::open(local).await.map_err(|e| e.to_string())?;
        // A private file (a key, 0600) arrives as private as it is here.
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&src.metadata().await.map_err(|e| e.to_string())?.permissions()) & 0o777;
        #[cfg(not(unix))]
        let mode = 0;
        // An object is whole or not there at all, so a file that changes while it is read is
        // refused before the end, not noticed after.
        if matches!(self, Fs::S3(_)) {
            let size = src.metadata().await.map_err(|e| e.to_string())?.len();
            s3::fits(size)?;
            return self.write_from(Whole::new(Hashed(src, m.sha), size), remote, mode, m).await;
        }
        self.write_from(Hashed(src, m.sha), remote, mode, m).await
    }

    /// Reads the file `remote` into `dst`: how many bytes it was.
    async fn read_into(&self, remote: &str, mut dst: impl AsyncWrite + Unpin, m: &Meter<'_>) -> Result<u64, String> {
        match self {
            Fs::Sftp(s, _) => {
                let src = s.open(remote).await.map_err(|e| e.to_string())?;
                copy(src, dst, m).await.map_err(|e| e.to_string())
            }
            Fs::Smb(smb) => {
                let (share, p) = in_share(remote)?;
                // The reader doesn't hold the session: browsing goes on during the download.
                let r = smb.on(share, async |c, t| c.open_file_reader(t, p).await).await?;
                let (size, mut at) = (r.size(), 0u64);
                'file: while at < size {
                    // Four reads in flight hide most of the round trip on distant links.
                    let base = at;
                    let o = move |i: u64| base + i * CHUNK;
                    let (a, b, c, d) = tokio::join!(
                        r.read_at(o(0), CHUNK),
                        r.read_at(o(1), CHUNK),
                        r.read_at(o(2), CHUNK),
                        r.read_at(o(3), CHUNK)
                    );
                    for (i, part) in [a, b, c, d].into_iter().enumerate() {
                        if o(i as u64) >= size {
                            break;
                        }
                        let part = part.map_err(|e| e.to_string())?;
                        if part.is_empty() {
                            break 'file;
                        }
                        dst.write_all(&part).await.map_err(|e| e.to_string())?;
                        m.add(part.len() as u64);
                        m.go()?;
                        at = o(i as u64) + part.len() as u64;
                    }
                }
                let _ = r.close().await;
                dst.shutdown().await.map_err(|e| e.to_string())?;
                Ok(at)
            }
            Fs::Ftp(f) => f.get(remote, dst, &|n| {
                m.add(n);
                m.go()
            })
            .await,
            Fs::S3(s3) => {
                let (bucket, key) = s3.split(remote);
                let mut body = s3.get(&bucket, &key).await?;
                let mut all = 0;
                while let Some(chunk) = body.chunk().await? {
                    dst.write_all(&chunk).await.map_err(|e| e.to_string())?;
                    all += chunk.len() as u64;
                    m.add(chunk.len() as u64);
                    m.go()?;
                }
                dst.shutdown().await.map_err(|e| e.to_string())?;
                Ok(all)
            }
            Fs::Local => {
                let src = tokio::fs::File::open(remote).await.map_err(|e| e.to_string())?;
                copy(src, dst, m).await.map_err(|e| e.to_string())
            }
        }
    }

    /// Writes all of `src` to the file `remote`. `mode`: the permissions a new one gets (0: the
    /// server's usual ones), from the start, so a private file's copy is never open to others.
    async fn write_from(&self, mut src: impl AsyncRead + Unpin, remote: &str, mode: u32, m: &Meter<'_>) -> Result<u64, String> {
        match self {
            Fs::Sftp(s, _) => {
                let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
                let dst = s.open_with_flags_and_attributes(remote, flags, permissions(mode)).await.map_err(|e| e.to_string())?;
                copy(src, dst, m).await.map_err(|e| match e.to_string() {
                    // All SFTP has to say about a full disk or a quota.
                    e if e == "Failure" => format!("{remote}: the server couldn't write it (its disk may be full)"),
                    e => e,
                })
            }
            Fs::Smb(smb) => {
                let (share, p) = in_share(remote)?;
                let mut w = smb.on(share, async |c, t| c.create_file_writer(t, p).await).await?;
                let mut buf = vec![0u8; CHUNK as usize];
                loop {
                    let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
                    if n == 0 {
                        break;
                    }
                    w.write_chunk(&buf[..n]).await.map_err(|e| e.to_string())?;
                    m.add(n as u64);
                    m.go()?;
                }
                w.finish().await.map_err(|e| e.to_string())
            }
            Fs::Ftp(f) => {
                f.put(remote, src, &|n| {
                    m.add(n);
                    m.go()
                })
                .await
            }
            Fs::S3(s3) => {
                let (bucket, key) = s3.split(remote);
                s3.put(&bucket, &key, src, &|n| {
                    m.add(n);
                    m.go()
                })
                .await
            }
            Fs::Local => {
                let mut open = tokio::fs::OpenOptions::new();
                open.write(true).create(true).truncate(true);
                #[cfg(unix)]
                if mode != 0 {
                    open.mode(mode & 0o777);
                }
                let dst = open.open(remote).await.map_err(|e| e.to_string())?;
                copy(src, dst, m).await.map_err(|e| e.to_string())
            }
        }
    }

    /// Copies the file `path` on `from` to `remote`. If one is there already, all of the new one goes to a
    /// file beside it first (`beside`), and only then into the old one: a connection lost on the way leaves
    /// the old text or a whole copy of the new one there. The old file is written, never replaced by another,
    /// so what the server keeps with it stays: its owner, permissions, access lists, labels and links.
    ///
    /// The server copies it itself, where the account may run commands; else it is sent a second time.
    /// ponytail: on a share (SMB), a Windows server, and where nothing can be made beside it, it's written
    /// straight away, as before: a connection lost then costs the old text, and so does a stop, which
    /// the panel therefore asks about (`there`: a file is at `remote` already).
    async fn over(&self, remote: &str, from: &Fs, path: &str, mode: u32, m: &Meter<'_>, there: bool) -> Result<u64, String> {
        let (Fs::Sftp(_, shell), Some(new)) = (self, self.beside(remote).await) else {
            // (An object is replaced whole, or not at all: a stop there costs nothing.)
            m.writes_over(there && !matches!(self, Fs::S3(_)));
            let r = self.take(remote, from, path, mode, m).await;
            m.writes_over(false);
            return r;
        };
        let n = match self.take(&new, from, path, 0o600, m).await {
            Ok(n) => n,
            Err(e) => {
                self.tidy(&new).await;
                return Err(e);
            }
        };
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let copied = shell.copy_over(&new, remote).await && self.whole(remote, n).await.is_ok();
        if !copied && let Err(e) = self.take(remote, from, path, mode, &quiet).await {
            return Err(format!("{e}. All of the new file is in {new}"));
        }
        let _ = self.delete(&new, false, false).await;
        Ok(n)
    }

    /// Writes all of the file `path` on `from` to the file `to` here. From a server it's checked to be whole.
    async fn take(&self, to: &str, from: &Fs, path: &str, mode: u32, m: &Meter<'_>) -> Result<u64, String> {
        if let Fs::Local = from {
            return self.upload(Path::new(path), to, m).await;
        }
        // One FTP connection can't read a file and write another at once: the write would wait for
        // the read, which waits for the write.
        if matches!(self, Fs::Ftp(_)) && std::ptr::eq(from, self) {
            return self.take_by_file(to, from, path, m).await;
        }
        let (w, r) = tokio::io::duplex(1 << 20);
        let (done, total) = Default::default();
        // An object is whole or not there at all, so its writer can hear a stop too: while a part
        // is sent the reader only waits for it.
        let quiet = Meter { stop: m.stop.filter(|_| matches!(self, Fs::S3(_))), ..Meter::new(&done, &total, &|| {}) };
        // A read that fails ends both: the writer alone would take it for the file's end.
        let size = tokio::try_join!(from.read_into(path, w, m), self.write_from(r, to, mode, &quiet))?.0;
        self.whole(to, size).await
    }

    /// The same where `from` is this very connection (a copy inside one FTP column): all of the file
    /// comes to a file of ours in this run's folder for passing data first, and goes from there. Stop
    /// is asked in both halves, and the file is gone at the end of either way. The row counts the two
    /// halves (`copy_tree` doubles its total). Until the second half starts the old file is not
    /// touched, so a stop in the first costs nothing (`over` is told only for the second).
    // ponytail: no look at the free room first (no call for it without a new dependency); a full disk
    // fails the job with the system's words, and the file is removed.
    async fn take_by_file(&self, to: &str, from: &Fs, path: &str, m: &Meter<'_>) -> Result<u64, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        /// Removes the file when it goes out of scope, however the job ended, or if it was cut off.
        struct Held(PathBuf);
        impl Drop for Held {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let dir = crate::config::temp().ok_or("there is no folder to hold the file meanwhile")?;
        let held = Held(dir.join(format!("copy-{}", NEXT.fetch_add(1, Relaxed))));
        let was = m.over.is_some_and(|o| o.load(Relaxed));
        m.writes_over(false);
        let got = from.download(path, &held.0, m).await?;
        m.writes_over(was);
        let sent = self.upload(&held.0, to, m).await?;
        if sent != got {
            return Err(format!("only {sent} of {got} bytes arrived"));
        }
        self.whole(to, got).await
    }

    /// Whether the file `to` has all `size` bytes.
    async fn whole(&self, to: &str, size: u64) -> Result<u64, String> {
        match self.stat(to, true).await?.map_or(0, |e| e.size) {
            there if there == size => Ok(size),
            there => Err(format!("only {there} of {size} bytes arrived")),
        }
    }

    /// Makes an empty file beside `remote`, for us alone, to hold the new contents until the old ones are
    /// written over (`over`), and says where; None: it can't be made, or there is nothing to lose.
    async fn beside(&self, remote: &str) -> Option<String> {
        let Fs::Sftp(s, _) = self else { return None };
        let old = s.metadata(remote).await.ok()?;
        if old.permissions? & 0o170000 != 0o100000 || old.size == Some(0) {
            return None;
        }
        // A Windows server (`/C:/…`).
        if s.canonicalize(remote).await.ok()?.as_bytes().get(2) == Some(&b':') {
            return None;
        }
        // One we may not write is refused now, not after all of the new one was sent.
        let _ = s.open_with_flags(remote, OpenFlags::WRITE).await.ok()?.close().await;
        self.fresh(remote, "xtermium-new", 0o600).await
    }

    /// Deletes what a stopped or failed copy left. Over a link that says nothing it isn't waited for: the
    /// server gets it when the link comes back.
    async fn tidy(&self, path: &str) {
        let _ = tokio::time::timeout(Duration::from_secs(5), self.delete(path, false, false)).await;
    }

    /// Makes a new empty file beside `remote`, its name ending in `ext`; None where it can't.
    async fn fresh(&self, remote: &str, ext: &str, mode: u32) -> Option<String> {
        let Fs::Sftp(s, _) = self else { return None };
        // (Names have 255 bytes at most.) Never one that's there: what a lost connection left may be all there
        // is of a file.
        let remote = room(remote);
        for i in 0..10 {
            let new = if i == 0 { format!("{remote}.{ext}") } else { format!("{remote}.{ext}{i}") };
            match s.symlink_metadata(&new).await {
                Ok(_) => continue,
                Err(SftpError::Status(e)) if e.status_code == StatusCode::NoSuchFile => {}
                Err(_) => return None,
            }
            let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
            let f = s.open_with_flags_and_attributes(&new, flags, permissions(mode)).await.ok()?;
            let _ = f.close().await;
            return Some(new);
        }
        None
    }

    /// Writes an editor's text to the file `remote`, in place, so whatever the server keeps with it
    /// stays (its owner, its access list, its links). What it held is kept beside it meanwhile, for us
    /// alone, on an SFTP server: put back if the write fails, and left there if the connection is lost.
    /// Where no file can be made there, or the old text is over `TEXT_MAX`, it's written without.
    async fn save(&self, remote: &str, bytes: &[u8]) -> Result<u64, String> {
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let old = match self {
            Fs::Sftp(..) => self.held(remote).await.filter(|b| !b.is_empty()),
            Fs::Smb(_) | Fs::Local | Fs::S3(_) | Fs::Ftp(_) => None,
        };
        let kept = match &old {
            Some(old) => self.keep(remote, old).await,
            None => None,
        };
        let r = self.write_from(bytes, remote, 0, &quiet).await;
        let (Some(old), Some(kept)) = (old, kept) else { return r };
        // It may never have been opened (we may only read it): then there is nothing to put back.
        let whole = r.is_ok() || self.held(remote).await.as_ref() == Some(&old) || self.write_from(&old[..], remote, 0, &quiet).await.is_ok();
        if whole {
            let _ = self.delete(&kept, false, false).await;
            return r;
        }
        r.map_err(|e| format!("{e}. What the file held before is in {kept}"))
    }

    /// `old`, what the file `remote` holds, in a new file beside it that only we can read.
    async fn keep(&self, remote: &str, old: &[u8]) -> Option<String> {
        let (done, total) = Default::default();
        let kept = self.fresh(remote, "xtermium-old", 0o600).await?;
        if self.write_from(old, &kept, 0o600, &Meter::new(&done, &total, &|| {})).await.is_err() {
            let _ = self.delete(&kept, false, false).await;
            return None;
        }
        Some(kept)
    }

    /// What the file `remote` holds, up to `TEXT_MAX`; None when it can't be read, or is more.
    async fn held(&self, remote: &str) -> Option<Vec<u8>> {
        let e = self.stat(remote, true).await.ok()??;
        if e.dir || e.special() || e.size > TEXT_MAX {
            return None;
        }
        let (mut buf, done, total) = (vec![], AtomicU64::new(0), AtomicU64::new(0));
        let (mut dst, quiet) = (Capped(&mut buf, TEXT_MAX), Meter::new(&done, &total, &|| {}));
        let read = tokio::time::timeout(Duration::from_secs(30), self.read_into(remote, &mut dst, &quiet)).await;
        (matches!(read, Ok(Ok(_))) && buf.len() as u64 <= TEXT_MAX).then_some(buf)
    }

    /// Downloads `remote` to `local`, over a file that's there only once all of it is here: a
    /// download that fails leaves that one as it was, and nothing of its own. `mode`: the permissions
    /// it gets here, as private or as runnable as there. None: a file that's there keeps its own, and
    /// a new one gets the server's (SFTP; the others tell none, 0).
    async fn fetch(&self, remote: &str, local: &Path, mode: Option<u32>, m: &Meter<'_>) -> Result<u64, String> {
        // A link stays, and the file it leads to is the one replaced. (`dunce`: a message names it
        // without Windows' `\\?\`, unless the path is long enough to need it.)
        let local = dunce::canonicalize(local).unwrap_or_else(|_| local.to_path_buf());
        let old = std::fs::metadata(&local).ok();
        if old.as_ref().is_some_and(|o| !o.is_file()) {
            return self.download(remote, &local, m).await;
        }
        if old.as_ref().is_some_and(|o| o.permissions().readonly()) {
            return Err(format!("{} is read-only", local.display()));
        }
        // A name may have 255 bytes on most disks: room is left for `.part` and a number.
        let name = local.file_name().unwrap_or_default().to_string_lossy();
        let part = local.with_file_name(format!("{}.part", &name[..name.floor_char_boundary(240)]));
        let (part, _claim) = unique(part, false);
        let r = async {
            let n = self.download(remote, &part, m).await?;
            let mode = match mode {
                None if old.is_none() && cfg!(unix) => self.stat(remote, true).await.ok().flatten().map_or(0, |e| e.mode),
                m => m.unwrap_or_default(),
            } & 0o777;
            if let Some(o) = old {
                let _ = std::fs::set_permissions(&part, o.permissions());
            }
            #[cfg(unix)]
            if mode != 0 {
                let _ = std::fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(mode));
            }
            #[cfg(not(unix))]
            let _ = mode;
            std::fs::rename(&part, &local).map_err(|e| format!("{}: {e}", local.display()))?;
            Ok(n)
        }
        .await;
        if r.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        r
    }

    /// Copies a file within the server, its bytes never coming here. None: it can't.
    // ponytail: SMB and S3 only (S3 up to 5 GB, which is one `CopyObject`). SFTP has `copy-data` (OpenSSH 9), which russh-sftp's session doesn't
    // offer, so those copies come through this computer until it does.
    async fn copy_inside(&self, from: &str, to: &str, m: &Meter<'_>) -> Result<Option<u64>, String> {
        if let Fs::S3(s3) = self {
            let ((fb, fk), (tb, tk)) = (s3.split(from), s3.split(to));
            return match s3.copy((&fb, &fk), (&tb, &tk)).await? {
                Some(n) => {
                    m.add(n);
                    Ok(Some(n))
                }
                None => Ok(None),
            };
        }
        let Fs::Smb(smb) = self else { return Ok(None) };
        let ((share, a), (other, b)) = (in_share(from)?, in_share(to)?);
        if !share.eq_ignore_ascii_case(other) {
            return Ok(None);
        }
        // A connection handle of its own, so browsing goes on meanwhile.
        let (mut conn, tree) = smb.on(share, async |c, t| Ok((c.connection_for(t)?, t.clone()))).await?;
        match tree.server_side_copy_file(&mut conn, a, b).await {
            Ok(n) => {
                m.add(n);
                Ok(Some(n))
            }
            Err(e) if e.kind() == ErrorKind::Unsupported => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Attributes that set only the permissions, or nothing for 0.
fn permissions(mode: u32) -> FileAttributes {
    FileAttributes { permissions: (mode != 0).then_some(mode & 0o777), ..Default::default() }
}

/// How far a job is, and whom to tell, at most every 100 ms.
struct Meter<'a> {
    done: &'a AtomicU64,
    total: &'a AtomicU64,
    tick: &'a (dyn Fn() + Send + Sync),
    last: Mutex<Instant>,
    /// Set once the person stops the job; None for work that must run to its end.
    stop: Option<&'a AtomicBool>,
    /// Set while a file that was there is written straight into (`Transfer::over`).
    over: Option<&'a AtomicBool>,
    /// Told every byte of this computer's file as it streams (`Hashed`), for a tool's `sha256`.
    sha: Option<&'a Mutex<Sha256>>,
}

/// A local file being read or written that tells `Meter::sha`, if there is one, what passes through: no second read.
struct Hashed<'a, T>(T, Option<&'a Mutex<Sha256>>);

impl<T: AsyncRead + Unpin> AsyncRead for Hashed<'_, T> {
    fn poll_read(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = std::pin::Pin::new(&mut self.0).poll_read(cx, buf);
        if let (std::task::Poll::Ready(Ok(())), Some(sha)) = (&r, self.1) {
            sha.lock().unwrap().update(&buf.filled()[before..]);
        }
        r
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Hashed<'_, T> {
    fn poll_write(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, b: &[u8]) -> std::task::Poll<std::io::Result<usize>> {
        let r = std::pin::Pin::new(&mut self.0).poll_write(cx, b);
        if let (std::task::Poll::Ready(Ok(n)), Some(sha)) = (&r, self.1) {
            sha.lock().unwrap().update(&b[..*n]);
        }
        r
    }
    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// The finished hash of a transfer, as `sha256sum` writes it.
fn hex_of(sha: Mutex<Sha256>) -> String {
    crate::vault::hex(&sha.into_inner().unwrap().finalize())
}

/// What a stopped job's row says.
const STOPPED: &str = "stopped";

impl<'a> Meter<'a> {
    fn new(done: &'a AtomicU64, total: &'a AtomicU64, tick: &'a (dyn Fn() + Send + Sync)) -> Self {
        Self { done, total, tick, last: Mutex::new(Instant::now()), stop: None, over: None, sha: None }
    }

    /// The same, for a job the person can stop; `over` is told while a stop would cost a file.
    fn until(self, stop: &'a AtomicBool, over: &'a AtomicBool) -> Self {
        Self { stop: Some(stop), over: Some(over), ..self }
    }

    /// The same, hashing what streams.
    fn hashing(self, sha: &'a Mutex<Sha256>) -> Self {
        Self { sha: Some(sha), ..self }
    }

    /// Says whether a file that was there is being written straight into just now.
    fn writes_over(&self, on: bool) {
        if let Some(o) = self.over
            && o.swap(on, Relaxed) != on
        {
            (self.tick)();
        }
    }

    /// Whether the person stopped the job. Asked between files and between chunks, so a stop goes
    /// the way of any failure: half a file is cleaned up, and what must finish (a quiet meter's
    /// work: the last step of a replace, a move's originals) is never cut short.
    fn stopped(&self) -> bool {
        self.stop.is_some_and(|s| s.load(Relaxed))
    }

    fn go(&self) -> Result<(), String> {
        if self.stopped() { Err(STOPPED.into()) } else { Ok(()) }
    }

    fn add(&self, n: u64) {
        self.done.fetch_add(n, Relaxed);
        {
            let mut last = self.last.lock().unwrap();
            if last.elapsed() <= Duration::from_millis(100) {
                return;
            }
            *last = Instant::now();
        }
        (self.tick)();
    }
}

/// What is at `path` on this computer. What's neither a file nor a folder (a link when not
/// followed, a pipe, which would hang a read) counts as a link: not to be gone into.
fn local_entry(path: &Path, follow: bool) -> Option<Entry> {
    let m = if follow { std::fs::metadata(path) } else { std::fs::symlink_metadata(path) }.ok()?;
    Some(Entry::dated(!m.is_dir() && !m.is_file(), file_name(&path.to_string_lossy()), m.is_dir(), m.len(), m.modified().ok()))
}

/// The deepest a recursive job goes, and the most it takes in: past any real tree, so a server
/// that makes up folders without end runs out of them.
const DEEPEST: usize = 64;
const MOST: usize = 1_000_000;

struct Node {
    /// The index of the folder it's in (the first node's own: itself).
    parent: usize,
    depth: usize,
    path: String,
    e: Entry,
    /// A folder's file number, where the server says.
    id: Option<u64>,
}

/// A folder's file number (`.`) and the one of the folder it's in (`..`), where the server says.
type Ids = [Option<u64>; 2];

/// Something and everything under it, each folder before what's in it, and what couldn't be listed.
struct Walked {
    nodes: Vec<Node>,
    failed: Vec<String>,
}

/// Samba before 4.23 lists a link to a folder as that folder, and says nothing of it asked about
/// it alone; walking through one, a delete would empty a folder somewhere else. A folder's `..` is
/// the folder it's in, unless it was reached through a link: where the server numbers its files,
/// that tells, but for a link beside what it leads to; so without `follow`, the folder the walk
/// starts in counts as a link if another beside it has its number.
async fn walk(fs: &Fs, path: &str, e: Entry, follow: bool, m: &Meter<'_>) -> Result<Walked, String> {
    let mut first = Node { parent: 0, depth: 0, path: path.into(), e, id: None };
    if !follow && first.e.dir && matches!(fs, Fs::Smb(_)) && !in_share(path)?.1.is_empty() {
        let (all, [dot, _]) = fs.children(parent(path), false).await?;
        let me = all.iter().find(|e| e.name == first.e.name).and_then(|e| e.id);
        first.e.link |= me.is_some() && all.iter().filter(|e| e.id == me).count() > 1;
        first.id = dot;
    }
    let mut nodes = vec![first];
    let mut failed = vec![];
    let mut i = 0;
    while i < nodes.len() {
        m.go()?;
        let n = &nodes[i];
        if n.e.dir && !n.e.link {
            let (at, depth) = (n.path.clone(), n.depth + 1);
            if depth > DEEPEST {
                return Err(format!("folders more than {DEEPEST} deep"));
            }
            // The first node's `id` is the number of the folder it's in.
            let above = if i == 0 { n.id } else { nodes[n.parent].id };
            match fs.children(&at, follow).await {
                Ok((_, [_, Some(up)])) if above.is_some_and(|a| a != up) => nodes[i].e.link = true,
                Ok((all, [id, _])) => {
                    nodes[i].id = id;
                    let own = |e: Entry| Node { parent: i, depth, path: fs.join(&at, &e.name), e, id: None };
                    nodes.extend(all.into_iter().map(own));
                }
                Err(e) => failed.push(format!("{at}: {e}")),
            }
            if nodes.len() > MOST {
                return Err(format!("more than {MOST} files and folders"));
            }
        }
        i += 1;
    }
    Ok(Walked { nodes, failed })
}

/// How a copy went; what failed is in `from.failed`.
struct Copied {
    from: Walked,
    /// Links to folders, and things that are no files, left out.
    skipped: usize,
    /// Files whose size changed while they were read.
    changed: usize,
}

impl Copied {
    /// What the job's row says: `ok`, or what failed.
    fn verdict(&self, ok: String) -> Result<String, String> {
        match (self.from.failed.len(), self.skipped) {
            (0, 0) => Ok(ok),
            (0, n) => Ok(format!("{ok}; {n} left out (links to folders, or no files)")),
            _ => Err(failures(&self.from.failed)),
        }
    }
}

/// The first few of them, and how many more.
fn failures(all: &[String]) -> String {
    let more = all.len().saturating_sub(3);
    let first = all[..all.len() - more].join("; ");
    if more > 0 { format!("{first}; and {more} more") } else { first }
}

/// Copies `path`, a file or a folder with everything in it, to `target`. One failure doesn't stop
/// the rest. `replace`: `target` may be there, and files in it are overwritten and folders merged;
/// otherwise the caller made sure it isn't.
async fn copy_tree(from: &Arc<Fs>, to: &Arc<Fs>, path: &str, target: &str, replace: bool, m: &Meter<'_>) -> Result<Copied, String> {
    let root = from.stat_root(path, true).await?.ok_or("it isn't there any more")?;
    if root.link || root.special() {
        return Err("it is neither a file nor a folder".into());
    }
    if root.dir {
        from.names_ok(path, m).await?;
    }
    let mut r = Copied { from: walk(from, path, root, true, m).await?, skipped: 0, changed: 0 };
    let left_out = |e: &Entry| e.link || e.special();
    // Inside one FTP column each file goes down and up again (`Fs::take_by_file`): the row counts both.
    let twice = if Arc::ptr_eq(from, to) && matches!(**to, Fs::Ftp(_)) { 2 } else { 1 };
    m.total.store(twice * r.from.nodes.iter().filter(|n| !n.e.dir && !left_out(&n.e)).map(|n| n.e.size).sum::<u64>(), Relaxed);
    (m.tick)();
    // Where each went (None: it didn't), and whether it's a folder that was there before.
    let mut at: Vec<Option<(String, bool)>> = vec![];
    let mut taken = HashSet::new();
    // On S3 a folder is only what its names say: one with something in it needs no object of its own.
    let kids: HashSet<usize> = r.from.nodes.iter().skip(1).map(|n| n.parent).collect();
    // The listing of each folder written into, for what is there under a name (one request for a folder).
    let mut listed: HashMap<String, Vec<Entry>> = HashMap::new();
    for (i, n) in r.from.nodes.iter().enumerate() {
        // What has arrived stays; the file on its way was cleaned up as any that fails.
        if m.stopped() {
            r.from.failed.push(STOPPED.into());
            break;
        }
        let (dst, look) = match at.get(n.parent) {
            None => (Ok(target.to_string()), replace),
            Some(Some((dir, was))) => (to.place_on(dir, &n.e.name).await, *was),
            // Its folder failed, and that was said.
            Some(None) => {
                at.push(None);
                continue;
            }
        };
        if left_out(&n.e) {
            r.skipped += 1;
            at.push(None);
            continue;
        }
        let put = async {
            let dst = dst?;
            // A Windows share or drive takes "A" and "a" for one name: the second would overwrite the
            // first. So would two names this computer cleans into one (`local_name`).
            if !taken.insert(if to.any_case() { dst.to_lowercase() } else { dst.clone() }) {
                return Err("another file has that name there".to_string());
            }
            // The top is looked at by itself (a file and a folder of one name is refused there); what is
            // inside a folder merged into is found in that folder's listing.
            let old = match (look, i) {
                (false, _) => None,
                (true, 0) => to.stat_dest(&dst, true).await?,
                (true, _) => dest_stat(to, &dst, true, &mut listed).await?,
            };
            // A folder there, and the one thing that was asked about, go by the name found (`named_there`),
            // which nothing else here may take. A file inside keeps its own: nobody was asked about it.
            let asked = dst;
            let dst = match &old {
                Some(o) if i == 0 || n.e.dir => named_there(to, &asked, &o.name),
                _ => asked.clone(),
            };
            if dst != asked && !taken.insert(dst.clone()) {
                return Err("another file has that name there".to_string());
            }
            // A link there to a folder elsewhere isn't gone into: a merge would write outside.
            if old.as_ref().is_some_and(|o| o.dir) && to.stat(&dst, false).await?.is_some_and(|e| e.link) {
                return Err(format!("{dst} is a link to a folder there"));
            }
            match &old {
                Some(o) if o.dir != n.e.dir => Err(format!("{dst} is a {} there", if o.dir { "folder" } else { "file" })),
                Some(_) if n.e.dir => Ok((dst, true, n.e.size)),
                None if n.e.dir && matches!(**to, Fs::S3(_)) && kids.contains(&i) => Ok((dst, false, n.e.size)),
                None if n.e.dir => to.mkdir(&dst, n.e.mode).await.map(|()| (dst, false, n.e.size)),
                // Opened for writing, the source itself would be emptied before it was read.
                Some(o) if same_file(from, to, &n.path, &n.e, &asked, o).await => {
                    Err("the same file is there already".into())
                }
                _ => match copy_file(from, to, n, &dst, m, old.is_some()).await {
                    Ok(size) => Ok((dst, false, size)),
                    Err(e) => {
                        // Half a file is nothing to keep, but what was there before isn't ours.
                        // (On this computer `fetch` leaves nothing of one that failed.)
                        if old.is_none() && !matches!(**to, Fs::Local) {
                            to.tidy(&dst).await;
                        }
                        Err(e)
                    }
                },
            }
        };
        match put.await {
            Ok((dst, was, size)) => {
                r.changed += usize::from(size != n.e.size);
                at.push(Some((dst, was)));
            }
            // Stopped in the middle of this one: what there was of it is gone again.
            Err(_) if m.stopped() => {
                r.from.failed.push(STOPPED.into());
                break;
            }
            Err(e) => {
                r.from.failed.push(if i == 0 { e } else { format!("{}: {e}", n.path) });
                at.push(None);
            }
        }
    }
    Ok(r)
}

/// Whether the file `e` at `path` is the file `there` at `dst`, reached by another path: through a
/// link, another share or another tab on the same host, or because the server is this computer. Two
/// ends that can't be told apart so count a file of the same name, size and time as the same.
async fn same_file(from: &Arc<Fs>, to: &Arc<Fs>, path: &str, e: &Entry, dst: &str, there: &Entry) -> bool {
    // Two columns, or one, on one FTP server, whoever they log in as. A server that ignores case has the
    // very file there under a path that differs only by case (in the name or in any folder), and writing it
    // would empty what is read. Nothing tells a server that ignores case from one that doesn't, so paths
    // equal but for case are the same file: a refusal too many on a server that tells them apart is
    // better than a file lost. Their time is often unknown, so size and time tell nothing: the path does.
    if let (Fs::Ftp(a), Fs::Ftp(b)) = (&**from, &**to)
        && (Arc::ptr_eq(from, to) || a.server() == b.server())
    {
        let (a, b) = (path.trim_matches('/'), dst.trim_matches('/'));
        return a.to_lowercase() == b.to_lowercase();
    }
    // From anywhere else, onto an FTP server that found a name that differs only by case: that is a
    // clash, never an unchanged file.
    if matches!(**to, Fs::Ftp(_)) && there.name != last(dst) {
        return false;
    }
    match (&**from, &**to) {
        (a, _) if Arc::ptr_eq(from, to) => match a {
            Fs::Sftp(..) | Fs::Local | Fs::S3(_) => a.real(path).await == a.real(dst).await,
            Fs::Smb(smb) => {
                let id = async |path: &str| {
                    let (share, p) = in_share(path).ok()?;
                    smb.on(share, async |c, t| c.stat_with_identity(t, p).await).await.ok()?.1
                };
                let one = id(path).await;
                one.is_some() && one == id(dst).await
            }
            // (Told above.)
            Fs::Ftp(_) => false,
        },
        (_, Fs::Local) => false,
        // (A time that isn't known, as an FTP listing's often isn't, tells nothing.)
        _ => there.secs != 0 && (there.size, there.secs) == (e.size, e.secs),
    }
}

/// Copies one file: how many bytes it was. A copy on a server is checked to be whole; one to this
/// computer arrives in a `.part` file first (`fetch`), so a failed one leaves nothing.
async fn copy_file(from: &Arc<Fs>, to: &Arc<Fs>, n: &Node, dst: &str, m: &Meter<'_>, there: bool) -> Result<u64, String> {
    if let Fs::Local = **to {
        return from.fetch(&n.path, Path::new(dst), Some(n.e.mode), m).await;
    }
    // Said before the first part, not after 156 GB of them.
    if let Fs::S3(_) = **to {
        s3::fits(n.e.size)?;
    }
    let inside = if Arc::ptr_eq(from, to) { from.copy_inside(&n.path, dst, m).await? } else { None };
    match inside {
        Some(size) => to.whole(dst, size).await,
        None => to.over(dst, from, &n.path, n.e.mode, m, there).await,
    }
}

/// Deletes these, what's in a folder before the folder, and returns what wouldn't go. On this
/// computer the bin takes the first one, the thing the person picked, whole: one call for it, not
/// one for each file in it, so what goes in is one item to put back.
async fn delete_nodes(fs: &Fs, nodes: &[Node], m: &Meter<'_>) -> Vec<String> {
    let nodes = if fs.bins() { &nodes[..nodes.len().min(1)] } else { nodes };
    let mut failed = vec![];
    // Folders something stayed in: they can't go either, and needn't be reported too.
    let mut kept = HashSet::new();
    for (i, n) in nodes.iter().enumerate().rev() {
        if m.stopped() {
            failed.push(STOPPED.into());
            break;
        }
        if kept.contains(&i) {
            kept.insert(n.parent);
        } else if let Err(e) = fs.delete(&n.path, n.e.dir, n.e.link).await {
            failed.push(format!("{}: {e}", n.path));
            kept.insert(n.parent);
        }
        m.add(1);
    }
    failed
}

/// Deletes the folder on S3 with every key under its exact prefix, one by one: a flat listing, so
/// names the folder view can't show (`a//b`) go too, and `site2/` is not under `site/`. A name that
/// isn't text, or that this can't send, is refused before anything is deleted.
async fn delete_prefix(s3: &S3, path: &str, m: &Meter<'_>) -> Result<(), String> {
    let (bucket, key) = s3.split(path);
    let keys = s3.keys_under(&bucket, &folder(&key), MOST, &|| m.go()).await?;
    if let Some((bad, why)) = keys.iter().find_map(|k| s3::sendable(k).err().map(|e| (k, e))) {
        return Err(format!("{bad:?}: {why}; nothing was deleted"));
    }
    m.total.store(keys.len() as u64, Relaxed);
    (m.tick)();
    let mut failed = vec![];
    for k in &keys {
        if m.stopped() {
            failed.push(STOPPED.into());
            break;
        }
        if let Err(e) = s3.delete(&bucket, k).await {
            failed.push(format!("{k}: {e}"));
        }
        m.add(1);
    }
    if failed.is_empty() { Ok(()) } else { Err(failures(&failed)) }
}

async fn delete_tree(fs: &Arc<Fs>, path: &str, m: &Meter<'_>) -> Result<(), String> {
    not_a_share(fs, path)?;
    let root = fs.stat_root(path, false).await?.ok_or("it isn't there any more")?;
    if let (Fs::S3(s3), true) = (&**fs, root.dir) {
        return delete_prefix(s3, path, m).await;
    }
    // The bin takes a folder whole, so there is no tree to walk first: that would only count what
    // it holds, and fail on one too deep or too big to list, which the bin takes all the same.
    let w = if fs.bins() {
        Walked { nodes: vec![Node { parent: 0, depth: 0, path: path.into(), e: root, id: None }], failed: vec![] }
    } else {
        walk(fs, path, root, false, m).await?
    };
    m.total.store(w.nodes.len() as u64, Relaxed);
    let mut failed = w.failed;
    failed.extend(delete_nodes(fs, &w.nodes, m).await);
    if failed.is_empty() { Ok(()) } else { Err(failures(&failed)) }
}

/// Moves `from` to `to` on one server. `replace`: a file at `to` gives way, and a folder there
/// takes the other's contents in.
async fn move_tree(fs: &Arc<Fs>, from: &str, to: &str, replace: bool, m: &Meter<'_>) -> Result<(), String> {
    not_a_share(fs, from)?;
    // What a move would leave behind or fold together is found before anything moves.
    if matches!(**fs, Fs::S3(_)) && fs.stat_root(from, false).await?.is_some_and(|e| e.dir) {
        fs.names_ok(from, m).await?;
    }
    let mut todo = vec![(from.to_string(), to.to_string())];
    let (mut merged, mut failed) = (vec![], vec![]);
    let mut listed: HashMap<String, Vec<Entry>> = HashMap::new();
    // The names on an FTP server moved onto: two that differ only by case don't both go onto one.
    let mut taken = HashSet::new();
    while let Some((a, b)) = todo.pop() {
        if m.stopped() {
            failed.push(STOPPED.into());
            break;
        }
        let one = async {
            let src = fs.stat(&a, false).await?.ok_or("it isn't there any more")?;
            // The name moved to: the top by itself, what is inside a merged folder by its listing.
            let old = if a == from { fs.stat_dest(&b, false).await? } else { dest_stat(fs, &b, false, &mut listed).await? };
            // (As in `copy_tree`: the name found is for the top and for folders.)
            let b = match &old {
                Some(o) if a == from || (src.dir && !src.link) => named_there(fs, &b, &o.name),
                _ => b.clone(),
            };
            if matches!(**fs, Fs::Ftp(_)) && !taken.insert(b.clone()) {
                return Err("another file has that name there".to_string());
            }
            let Some(old) = old else { return move_one(fs, &a, &b, false, m).await };
            let folder = |e: &Entry| e.dir && !e.link;
            match (folder(&src), folder(&old)) {
                _ if !replace => Err("there is something of that name there".to_string()),
                (true, true) => {
                    todo.extend(fs.list(&a).await?.iter().map(|e| (fs.join(&a, &e.name), fs.join(&b, &e.name))));
                    merged.push(a.clone());
                    Ok(())
                }
                (false, false) => move_one(fs, &a, &b, true, m).await,
                (_, dir) => Err(format!("{b} is a {} there", if dir { "folder" } else { "file" })),
            }
        };
        if let Err(e) = one.await {
            failed.push(format!("{a}: {e}"));
        }
        if merged.len() > MOST {
            return Err(format!("more than {MOST} folders"));
        }
    }
    // The folders emptied into others, the deepest first; one something stayed in stays too,
    // whichever the place (`delete_empty_dir`), so a move that failed or was stopped leaves every
    // file that didn't move where it was.
    for dir in merged.iter().rev() {
        if let Err(e) = fs.delete_empty_dir(dir).await
            && failed.is_empty()
        {
            failed.push(format!("{dir}: {e}"));
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(failures(&failed)) }
}

/// Moves one thing to a name that's free, or a file onto another (`over`): a rename, or where the
/// server can't, a copy whose source goes only once all of it has arrived.
async fn move_one(fs: &Arc<Fs>, from: &str, to: &str, over: bool, m: &Meter<'_>) -> Result<(), String> {
    if fs.can(Can::Rename) && if over { fs.rename_over(from, to).await? } else { fs.rename_across(from, to).await? } {
        return Ok(());
    }
    // The copy would go into what a link leads to, and the delete after it would empty that.
    if fs.can(Can::Links) && fs.stat(from, false).await?.is_some_and(|e| e.link) {
        return Err("a link can't be moved to another drive or share".into());
    }
    let r = copy_tree(fs, fs, from, to, over, m).await?;
    let why = match (&r.from.failed[..], r.skipped, r.changed) {
        ([], 0, 0) => None,
        ([], 0, _) => Some("it changed while it was copied".to_string()),
        ([], n, _) => Some(format!("{n} links to folders (or no files) in it can't be moved there")),
        (all, ..) => Some(failures(all)),
    };
    let (done, total) = Default::default();
    let quiet = Meter::new(&done, &total, &|| {});
    if let Some(why) = why {
        // If `to` was free, what's there now is this copy. On this computer it goes to the bin
        // whole, like any delete there, and never for good: anything that arrived in it
        // meanwhile goes with it, and can be put back from there.
        if !over {
            let _ = delete_tree(fs, to, &quiet).await;
        }
        return Err(why);
    }
    // Exactly what was copied, file by file, where a server has no bin: a file that came meanwhile
    // stays, and its folder with it. On this computer the original goes to the bin whole, one item
    // to put back (the same as any delete there, and as the spec says of a move out of the left
    // column); a file that came meanwhile goes with it, and is in the bin.
    let left = delete_nodes(fs, &r.from.nodes, &quiet).await;
    if left.is_empty() { Ok(()) } else { Err(format!("copied, but not all of the original would go: {}", failures(&left))) }
}

/// A whole share is never deleted, moved or renamed: its path inside the share is empty, which
/// would mean everything in it.
fn not_a_share(fs: &Fs, path: &str) -> Result<(), String> {
    match fs {
        Fs::Smb(_) if in_share(path)?.1.is_empty() => Err("that is a whole share".into()),
        // Nor a bucket, nor the list of them.
        Fs::S3(s3) if s3.split(path).1.is_empty() => Err("that is a whole bucket".into()),
        Fs::Ftp(_) if path.trim_matches('/').is_empty() => Err("that is the top of the server".into()),
        _ => Ok(()),
    }
}

/// Copies (or with `cut`, on one server, moves) `path` into the folder `to`: where it ended up.
async fn paste(from: &Arc<Fs>, fs: &Arc<Fs>, path: &str, to: &str, cut: bool, mut clash: Clash, m: &Meter<'_>) -> Result<String, String> {
    let (same, name) = (Arc::ptr_eq(from, fs), from.name(path));
    if same {
        let (dir, into) = (fs.real(&fs.parent(path)).await, fs.real(to).await);
        // A link can be moved into the folder it leads to; copied, it is that folder.
        let me = if cut { fs.join(&dir, &name) } else { fs.real(path).await };
        let me = if fs.any_case() { me.to_lowercase() } else { me };
        let sep = if matches!(**fs, Fs::Local) { std::path::MAIN_SEPARATOR } else { '/' };
        if into == me || into.starts_with(&format!("{me}{sep}")) {
            return Err("a folder can't go into itself".into());
        }
        if into == dir {
            if cut {
                return Err("it is in that folder already".into());
            }
            clash = Clash::Keep;
        }
    }
    let (target, replace, _claim) = place_top(fs, to, &name, clash).await?;
    if same && cut {
        return move_tree(fs, path, &target, replace, m).await.map(|()| format!("moved to {target}"));
    }
    let r = copy_tree(from, fs, path, &target, replace, m).await?;
    r.verdict(format!("copied to {target}"))
}

/// Where `name` goes in the folder `to`, and whether it may replace what's there. On this computer the
/// name is claimed too, for as long as what's returned with it is held.
async fn place_top(fs: &Arc<Fs>, to: &str, name: &str, clash: Clash) -> Result<(String, bool, Option<Claim>), String> {
    let target = fs.place_on(to, name).await?;
    // None: another transfer is writing that name.
    let hold = |t: &str| if matches!(**fs, Fs::Local) { claim(Path::new(t)).map(Some) } else { Some(None) };
    let mine = hold(&target);
    let old = fs.stat_dest(&target, false).await?;
    if old.is_some() && clash == Clash::Replace {
        return Ok((target, true, mine.flatten()));
    }
    if old.is_none()
        && let Some(mine) = mine
    {
        return Ok((target, false, mine));
    }
    let dir = old.is_some_and(|o| o.dir);
    let mut i = 1;
    loop {
        // (`place_on`, not `join`: on this computer the name is cleaned first.)
        let target = fs.place_on(to, &numbered(name, i, dir)).await?;
        // (Free as a file and as a folder: on S3 a name that is either is taken.)
        if let Some(mine) = hold(&target)
            && fs.stat_dest(&target, false).await?.is_none()
        {
            return Ok((target, false, mine));
        }
        i += 1;
    }
}

#[derive(Clone)]
pub struct Browser {
    state: Arc<Mutex<State>>,
    app: AppHandle,
    tab: u32,
}

impl Browser {
    /// Starts opening `fs` and publishes the state once it's there (or failed).
    pub fn new(fs: impl Future<Output = Result<Fs, String>> + Send + 'static, app: AppHandle, tab: u32) -> Self {
        Self::open(async { fs.await.map(Arc::new) }, app, tab, String::new())
    }

    /// This computer's files, from the folder `start` ("": the home folder).
    pub fn local(app: AppHandle, tab: u32, start: String) -> Self {
        Self::open(async { Ok(this_computer()) }, app, tab, start)
    }

    /// Opens `fs` and lists `start` there ("": its home folder).
    fn open(fs: impl Future<Output = Result<Arc<Fs>, String>> + Send + 'static, app: AppHandle, tab: u32, start: String) -> Self {
        let b = Self { state: Default::default(), app, tab };
        let b2 = b.clone();
        let opening = tauri::async_runtime::spawn(async move {
            match fs.await {
                Ok(fs) => {
                    let home = if start.is_empty() { fs.home().await } else { start };
                    b2.state.lock().unwrap().fs = Some(fs.clone());
                    b2.list(&fs, home).await;
                }
                Err(e) => b2.state.lock().unwrap().error = e,
            }
            b2.publish();
        });
        b.state.lock().unwrap().opening = Some(opening);
        b
    }

    /// The tab this belongs to is gone (closed, connected again, xtermium quits): what it was doing
    /// ends the way a Stop ends it, partial files cleaned up and nothing new started, the
    /// connection being opened is given up, and with it the question it was waiting for an answer
    /// to (the page takes a question away once nothing waits for it). A tab that only moves to
    /// another window never calls this. It is the one place every way of ending a tab goes through.
    pub fn close(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.closed = true;
            if let Some(opening) = st.opening.take() {
                opening.abort();
            }
        }
        self.stop_all();
    }

    /// Stops every transfer, those that run and those that wait, as a Stop on each would.
    pub fn stop_all(&self) {
        for t in &self.state.lock().unwrap().transfers {
            let mut t = t.lock().unwrap();
            t.stop.store(true, Relaxed);
            // One that waits for its turn never gets one.
            if !t.started && t.result.is_none() {
                t.result = Some(Err(STOPPED.into()));
            }
        }
    }

    /// Whether a transfer runs or waits that nobody has stopped.
    pub fn working(&self) -> bool {
        self.running().0 > 0
    }

    /// How many transfers run or wait that nobody has stopped, and the file name of the one that is
    /// written straight over a file that was there ("" when none): what closing the tab would cost.
    pub fn running(&self) -> (usize, String) {
        let st = self.state.lock().unwrap();
        let live: Vec<_> = st.transfers.iter().map(|t| t.lock().unwrap()).filter(|t| t.result.is_none() && !t.stop.load(Relaxed)).collect();
        (live.len(), live.iter().find(|t| t.over.load(Relaxed)).map(|t| t.label.clone()).unwrap_or_default())
    }

    fn closed(&self) -> bool {
        self.state.lock().unwrap().closed
    }

    /// SFTP over an SSH tab's connection.
    pub fn sftp(tx: &UnboundedSender<Ctl>, app: AppHandle, tab: u32) -> Self {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let ok = tx.send(Ctl::Sftp(reply)).is_ok();
        let fs = async move {
            match rx.await {
                Ok(Ok((s, shell))) => Ok(Fs::Sftp(Arc::new(s), shell)),
                Ok(Err(e)) => Err(format!("SFTP: {e:#}")),
                Err(_) if !ok => Err("session is not connected".into()),
                Err(_) => Err("SSH session not ready yet; reopen the panel once logged in".into()),
            }
        };
        Self::new(fs, app, tab)
    }

    /// SFTP on an SSH connection of its own, through `jump`, from the folder `start` ("": the home
    /// folder): a VNC tab's, to the desktop's host (`target`, as its shared login's user, through
    /// the login's gateway), and a Files tab's server column.
    pub fn sftp_alone(target: Endpoint, jump: Option<Endpoint>, start: String, prompt: Prompter, app: AppHandle, tab: u32) -> Self {
        let fs = async move {
            let (s, shell) = crate::ssh::sftp_alone(&target, jump.as_ref(), &prompt).await.map_err(|e| format!("SFTP: {e:#}"))?;
            Ok(Arc::new(Fs::Sftp(Arc::new(s), shell)))
        };
        Self::open(fs, app, tab, start)
    }

    /// A bucket, or every bucket of a key, on S3 or what speaks it (`start`: a path in it, "": the
    /// top). The secret key is the shared login's, a remembered one, or asked for (and kept, if
    /// the person says so) like a password; one the server refuses is forgotten.
    #[allow(clippy::too_many_arguments)]
    pub fn s3(target: Endpoint, endpoint: String, region: String, bucket: String, path_style: bool, start: String, prompt: Prompter, app: AppHandle, tab: u32) -> Self {
        let fs = async move {
            let place = s3::place(&endpoint, &region, "").map_or_else(String::new, |(h, p)| format!("{h}:{p}"));
            // A session with no access key ID asks for it, as the palette's `s3://bucket` does.
            let user = match target.user.trim() {
                "" => prompt.ask("Access key ID", format!("Access key ID for {place}:"), false).await.map(|(u, _)| u.trim().to_string()).filter(|u| !u.is_empty()).ok_or("cancelled")?,
                u => u.to_string(),
            };
            let id = format!("s3:{user}@{place}");
            let mut shared = target.password.clone();
            let mut stored = if shared.is_some() { None } else { crate::config::login(&id)? };
            let mut note = String::new();
            let mut last = String::new();
            for _ in 0..3 {
                let (secret, remember, kept) = match (shared.take(), stored.take()) {
                    (Some(p), _) => (p, false, false),
                    (None, Some(p)) => (p, false, true),
                    (None, None) => {
                        let text = format!("{note}Secret key for {user} at {place}:");
                        match prompt.ask_remember("Secret key", text, true, "Remember the secret key").await {
                            Some((p, r)) => (p.into(), r, false),
                            None => return Err("cancelled".to_string()),
                        }
                    }
                };
                let s3 = S3::new(&endpoint, &region, &bucket, path_style, user.clone(), secret.clone())?;
                match s3.check().await {
                    Ok(()) => {
                        if remember {
                            let _ = crate::config::remember(&id, secret);
                        }
                        return Ok(Arc::new(Fs::S3(Box::new(s3))));
                    }
                    // A shared login's secret isn't ours to ask for again.
                    Err(e) if s3.refused() && !target.credential.is_empty() => return Err(e),
                    // One that isn't right is forgotten, and asked for again.
                    Err(e) if s3.refused() => {
                        if kept {
                            crate::config::forget(&id);
                        }
                        note = format!("{e}.
");
                        last = e;
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(last)
        };
        let start = if start.trim().is_empty() { String::new() } else { format!("/{}", start.trim().trim_matches('/')) };
        Self::open(fs, app, tab, start)
    }

    /// An FTP server (`start`: a folder on it, "": where it begins). Whether to send a password
    /// unencrypted is asked first, before the password; then the user (when the session has none)
    /// and the password are the shared login's, a remembered one, or asked (and kept, if the
    /// person says so); one the server refuses is forgotten and asked again.
    pub fn ftp(target: Endpoint, tls: FtpTls, start: String, prompt: Prompter, app: AppHandle, tab: u32) -> Self {
        let fs = async move {
            let place = format!("{}:{}", target.host.trim().to_lowercase(), target.port);
            // Said, and asked, before anything is: a session that can't open says so here.
            Ftp::new(&target.host, target.port, tls, "u", Secret::default())?.agree(&prompt).await?;
            // No user is not anonymous: the person says so, as the account, with any password.
            let user = match target.user.trim() {
                "" => prompt.ask("FTP user", format!("User name at {place}:"), false).await.map(|(u, _)| u.trim().to_string()).filter(|u| !u.is_empty()).ok_or("cancelled")?,
                u => u.to_string(),
            };
            let id = format!("ftp:{user}@{place}");
            let mut shared = target.password.clone();
            let mut stored = if shared.is_some() { None } else { crate::config::login(&id)? };
            let mut note = String::new();
            let mut last = String::new();
            for _ in 0..3 {
                let (secret, remember, kept) = match (shared.take(), stored.take()) {
                    (Some(p), _) => (p, false, false),
                    (None, Some(p)) => (p, false, true),
                    (None, None) => match prompt.ask_remember("FTP password", format!("{note}Password for {user} at {place}:"), true, "Remember the password").await {
                        Some((p, r)) => (p.into(), r, false),
                        None => return Err("cancelled".to_string()),
                    },
                };
                let ftp = Ftp::new(&target.host, target.port, tls, &user, secret.clone())?;
                match ftp.start(&prompt).await {
                    Ok(()) => {
                        if remember {
                            let _ = crate::config::remember(&id, secret);
                        }
                        return Ok(Arc::new(Fs::Ftp(Box::new(ftp))));
                    }
                    // A shared login's password isn't ours to ask for again.
                    Err(e) if ftp.refused() && !target.credential.is_empty() => return Err(e),
                    Err(e) if ftp.refused() => {
                        if kept {
                            crate::config::forget(&id);
                        }
                        note = format!("{e}.\n");
                        last = e;
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(last)
        };
        let start = if start.trim().is_empty() { String::new() } else { format!("/{}", start.trim().trim_matches('/')) };
        Self::open(fs, app, tab, start)
    }

    /// It couldn't open: opening again may work (the server is up now, the login was mistyped).
    pub fn failed(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.fs.is_none() && !st.error.is_empty()
    }

    /// Whether the tab has another file panel by now (SFTP for SMB, another account): what this one
    /// still does, a slow sign-in or a job, isn't the panel's any more.
    fn replaced(&self) -> bool {
        self.closed() || crate::files_of(&self.app.state::<crate::App>(), self.tab).is_some_and(|b| !Arc::ptr_eq(&b.state, &self.state))
    }

    /// Send the current state to the UI. (Not with the tabs' lock held: `replaced` takes it.)
    pub fn publish(&self) {
        if self.replaced() {
            return;
        }
        let st = self.state.lock().unwrap();
        let snap = Snapshot {
            tab: self.tab,
            connected: st.fs.is_some(),
            cwd: &st.cwd,
            entries: &st.entries,
            error: &st.error,
            transfers: Self::transfers(&st),
            listing: st.listing > 0,
            bin: st.fs.as_ref().is_some_and(|fs| fs.bins()),
            more: st.more.is_some(),
            hidden: st.hidden,
            cannot: st.fs.as_ref().map(|fs| fs.cannot()).unwrap_or_default(),
            buckets: matches!(st.fs.as_deref(), Some(Fs::S3(s3)) if s3.split(&st.cwd).0.is_empty()),
        };
        let _ = self.app.emit("files", snap);
    }

    /// Send the transfers alone, as one moves along: up to ten times a second, so the listing
    /// (thousands of entries on a big folder) isn't serialized and redrawn each time.
    pub fn publish_progress(&self) {
        if self.replaced() {
            return;
        }
        let st = self.state.lock().unwrap();
        let _ = self.app.emit("files-progress", Progress { tab: self.tab, transfers: Self::transfers(&st) });
    }

    /// Every transfer as the UI shows it.
    fn transfers(st: &State) -> Vec<TransferView> {
        st.transfers
            .iter()
            .map(|t| {
                let t = t.lock().unwrap();
                let (ok, message) = match &t.result {
                    None => (None, String::new()),
                    Some(Ok(m)) => (Some(true), m.clone()),
                    Some(Err(m)) => (Some(false), m.clone()),
                };
                TransferView {
                    id: t.id,
                    over: t.over.load(Relaxed),
                    what: t.what,
                    label: t.label.clone(),
                    started: t.started,
                    done: t.done.load(Relaxed),
                    total: t.total.load(Relaxed),
                    ok,
                    message,
                }
            })
            .collect()
    }

    /// Automation (the `files`, `upload` and `download` tools) works on the file system the
    /// panel shows without moving the panel's folder: it waits for it to open first.
    async fn fs(&self) -> Result<Arc<Fs>, String> {
        for _ in 0..400 {
            {
                let st = self.state.lock().unwrap();
                if let Some(fs) = &st.fs {
                    return Ok(fs.clone());
                }
                if !st.error.is_empty() {
                    return Err(st.error.clone());
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err("the files didn't open in time".into())
    }

    /// The login's desktop folder there, else its home folder: where files dropped on a VNC desktop
    /// go. Waits for the sign-in as long as its questions take (`fs` gives up after 20 seconds).
    pub async fn desktop(&self) -> Result<String, String> {
        loop {
            {
                let st = self.state.lock().unwrap();
                if st.fs.is_some() || !st.error.is_empty() {
                    break;
                }
            }
            if self.closed() {
                return Err("the tab was closed".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let fs = self.fs().await?;
        let home = fs.home().await;
        let dirs = self.text(&fs.join(&home, ".config/user-dirs.dirs")).await.unwrap_or_default();
        let desktop = desktop_in(&dirs, &home).unwrap_or_else(|| fs.join(&home, "Desktop"));
        Ok(if fs.stat(&desktop, true).await?.is_some_and(|e| e.dir) { desktop } else { home })
    }

    /// A folder's entries (the home folder for ""), at most `limit` of them.
    pub async fn listed(&self, path: &str, limit: usize) -> Result<serde_json::Value, String> {
        let fs = self.fs().await?;
        let path = if path.is_empty() { fs.home().await } else { path.to_string() };
        let entries = fs.list(&path).await?;
        Ok(serde_json::json!({ "path": path, "total": entries.len(), "entries": &entries[..entries.len().min(limit)] }))
    }

    /// Uploads `local` to `remote`: a file path, a folder ending in "/", or "" for the home
    /// folder. It shows among the panel's transfers.
    pub async fn put(&self, local: &Path, remote: &str) -> Result<serde_json::Value, String> {
        let fs = self.fs().await?;
        let name = local.file_name().ok_or("name a file to upload")?.to_string_lossy().to_string();
        let size = std::fs::metadata(local).map_err(|e| format!("{}: {e}", local.display()))?.len();
        let remote = match remote {
            "" => fs.join(&fs.home().await, &name),
            r if r.ends_with('/') => fs.join(r, &name),
            r => r.to_string(),
        };
        let from = this_computer();
        // One look at the name: a folder there, or a file and a folder of that name (S3), is no place to write.
        let there = fs.stat_dest(&remote, true).await?;
        if there.as_ref().is_some_and(|e| e.dir) {
            return Err(format!("{remote} is a folder there"));
        }
        if let (Some(e), Some(there)) = (local_entry(local, true), &there)
            && same_file(&from, &fs, &local.to_string_lossy(), &e, &remote, there).await
        {
            return Err("the same file is there already".into());
        }
        let fresh = there.is_none();
        // The folders the path names that aren't there. (A bucket has none to make.)
        let mut missing = vec![];
        if !matches!(*fs, Fs::S3(_)) {
            let mut dir = fs.parent(&remote);
            while dir != fs.parent(&dir) && matches!(fs.stat_dest(&dir, true).await, Ok(None)) {
                missing.push(dir.clone());
                dir = fs.parent(&dir);
            }
        }
        if !missing.is_empty() && remote.starts_with("~/") {
            return Err("~ isn't expanded: give the path without it (a relative path starts in the home folder)".into());
        }
        // One that can't be made shows in the upload's own error.
        let mut made = vec![];
        for dir in missing.into_iter().rev() {
            if fs.mkdir(&dir, 0).await.is_ok() {
                made.push(dir);
            }
        }
        let (t, ..) = self.transfer(What::Upload, name, size);
        t.lock().unwrap().started = true;
        let tick = || self.publish_progress();
        let sha = Mutex::new(Sha256::new());
        let r = send(&fs, &local.to_string_lossy(), &remote, fresh, &t, &tick, &sha).await;
        t.lock().unwrap().result = Some(r.clone().map(|()| format!("uploaded to {remote}")));
        self.publish();
        r.map(|()| {
            let mut v = serde_json::json!({ "uploaded": remote, "bytes": size, "sha256": hex_of(sha) });
            if !made.is_empty() {
                v["made_folders"] = serde_json::json!(made);
            }
            v
        })
    }

    /// The text of a file there, up to `TEXT_MAX`.
    pub async fn text(&self, remote: &str) -> Result<String, String> {
        String::from_utf8(self.bytes(remote).await?.0).map_err(|_| format!("{remote} isn't text: download it"))
    }

    /// When a file there last changed, in Unix seconds; None when it isn't there.
    pub async fn changed(&self, remote: &str) -> Result<Option<u64>, String> {
        Ok(self.fs().await?.stat(remote, true).await?.map(|e| e.secs))
    }

    /// A file's bytes there, up to `TEXT_MAX`, and when it last changed (an editor tab's file, and
    /// what `text` reads).
    pub async fn bytes(&self, remote: &str) -> Result<(Vec<u8>, u64), String> {
        self.bytes_to(remote, TEXT_MAX).await
    }

    /// The file `remote`, if it is no more than `most` bytes, and when it last changed.
    pub async fn bytes_to(&self, remote: &str, most: u64) -> Result<(Vec<u8>, u64), String> {
        let fs = self.fs().await?;
        let big = || format!("{remote} is over the {} MB this reads: download it", most >> 20);
        let secs = match fs.stat(remote, true).await? {
            None => return Err(format!("{remote}: no such file")),
            Some(e) if e.dir => return Err(format!("{remote} is a folder: list it with files")),
            Some(e) if e.size > most => return Err(big()),
            Some(e) => e.secs,
        };
        let mut buf = Vec::new();
        let (done, total) = (AtomicU64::new(0), AtomicU64::new(0));
        // Some files say they're empty and never end (/dev/zero, a pipe): no more is read than this takes.
        let (mut dst, meter) = (Capped(&mut buf, most), Meter::new(&done, &total, &|| {}));
        let read = tokio::time::timeout(Duration::from_secs(30), fs.read_into(remote, &mut dst, &meter)).await.map_err(|_| format!("{remote} took too long to read"))?;
        if buf.len() as u64 > most {
            return Err(big());
        }
        read?;
        Ok((buf, secs))
    }

    /// Writes `text` to a file there, over what it had; its permissions stay.
    pub async fn set_text(&self, remote: &str, text: &str) -> Result<u64, String> {
        self.set_bytes(remote, text.as_bytes()).await
    }

    /// Writes `bytes` to a file there, over what it had; its permissions stay.
    pub async fn set_bytes(&self, remote: &str, bytes: &[u8]) -> Result<u64, String> {
        let fs = self.fs().await?;
        // (Saving from the editor too: it can't tell which of a file and a folder of one name it holds.)
        if matches!(fs.stat_dest(remote, true).await?, Some(e) if e.dir) {
            return Err(format!("{remote} is a folder"));
        }
        let n = fs.save(remote, bytes).await?;
        self.refresh(&fs).await;
        Ok(n)
    }

    /// Makes a folder, moves something, or deletes a file or an empty folder (a link goes itself).
    pub async fn manage(&self, what: &str, remote: &str, to: &str) -> Result<(), String> {
        let fs = self.fs().await?;
        match what {
            "folder" => fs.mkdir(remote, 0).await?,
            "move" if to.is_empty() => return Err("say where to: \"to\"".into()),
            "move" => {
                if fs.stat_dest(to, false).await?.is_some() {
                    return Err(format!("{to} is there already: delete it first, or pick another name"));
                }
                if fs.can(Can::Rename) {
                    fs.rename(remote, to).await?;
                } else {
                    let (done, total) = Default::default();
                    move_tree(&fs, remote, to, false, &Meter::new(&done, &total, &|| {})).await?;
                }
            }
            "delete" => {
                let e = fs.stat_root(remote, false).await?.ok_or_else(|| format!("{remote}: no such file or folder"))?;
                // The tool takes away a file or an empty folder; a bucket's folder with names under it isn't empty.
                if let (true, Fs::S3(s3)) = (e.dir, &*fs) {
                    let (bucket, key) = s3.split(remote);
                    let keys = s3.keys_under(&bucket, &folder(&key), MOST, &|| Ok(())).await?;
                    if keys.iter().any(|k| *k != folder(&key)) {
                        return Err(format!("{remote} isn't empty: delete what is in it first"));
                    }
                }
                fs.delete(remote, e.dir, e.link).await?;
            }
            other => return Err(format!("\"do\" is folder, move or delete, not {other}")),
        }
        self.refresh(&fs).await;
        Ok(())
    }

    /// Downloads `remote` to `local`: a file path, or a folder there is (the file keeps its name).
    pub async fn get(&self, remote: &str, local: &Path) -> Result<serde_json::Value, String> {
        let fs = self.fs().await?;
        let name = remote.rsplit('/').next().unwrap_or(remote);
        let local = if local.is_dir() { local.join(local_name(name)) } else { local.to_path_buf() };
        let (t, done, total) = self.transfer(What::Download, name.to_string(), 0);
        let (stop, over) = {
            let mut t = t.lock().unwrap();
            t.started = true;
            (t.stop.clone(), t.over.clone())
        };
        let tick = || self.publish_progress();
        let sha = Mutex::new(Sha256::new());
        let r = fs
            .fetch(remote, &local, None, &Meter::new(&done, &total, &tick).hashing(&sha).until(&stop, &over))
            .await
            .map(drop);
        let r = if r.is_err() && stop.load(Relaxed) { Err(STOPPED.into()) } else { r };
        t.lock().unwrap().result = Some(r.clone().map(|()| format!("saved to {}", local.display())));
        self.publish();
        r.map(|()| serde_json::json!({ "saved": local, "bytes": done.load(Relaxed), "sha256": hex_of(sha) }))
    }

    /// The names among `paths` that are taken in the folder `to`: the panel asks before anything
    /// is replaced. `local`: the paths are this computer's.
    pub async fn clashes(&self, to: &str, paths: &[String], local: bool) -> Result<Vec<String>, String> {
        clashing(&*self.fs().await?, to, paths, local).await
    }

    /// `from`: the panel a paste takes its files from, when that isn't this one.
    pub fn cmd(&self, c: Cmd, from: Option<Browser>) {
        match c {
            Cmd::Cd { path } => {
                // Looking again (Refresh is a Cd) is how a column that was told the server is busy comes back.
                {
                    let mut st = self.state.lock().unwrap();
                    if st.error.ends_with(ftp::BUSY_SAYS) {
                        st.error.clear();
                    }
                }
                self.run(|_, _| async { Ok(()) }, Some(path))
            }
            Cmd::Open { path } => {
                let Some(fs) = self.state.lock().unwrap().fs.clone() else { return };
                let b = self.clone();
                tauri::async_runtime::spawn(async move {
                    let why = match fs.stat(&path, true).await {
                        Ok(Some(e)) if e.dir => return b.cmd(Cmd::Cd { path }, None),
                        // A file on this computer is where it is: "downloading" it would copy it into Downloads.
                        Ok(Some(_)) if matches!(*fs, Fs::Local) => return,
                        Ok(Some(_)) => return b.cmd(Cmd::Download { paths: vec![path], to: None }, None),
                        Ok(None) => "the link leads nowhere".into(),
                        Err(e) => e,
                    };
                    b.state.lock().unwrap().error = format!("{path}: {why}");
                    b.publish();
                });
            }
            Cmd::Mkdir { name } => self.run(move |fs, cwd| async move { fs.mkdir(&fs.join(&cwd, &name), 0).await }, None),
            // Where a rename is a copy and a delete, it is a job of its own, with a row to watch and to stop.
            Cmd::Rename { from, to } if self.state.lock().unwrap().fs.as_ref().is_some_and(|fs| !fs.can(Can::Rename)) => self.jobs(Job::Rename { to }, vec![from]),
            Cmd::Rename { from, to } => self.run(
                move |fs, _| async move {
                    not_a_share(&fs, &from)?;
                    // Some servers rename over what's there without a word.
                    if fs.stat(&to, false).await?.is_some() && !only_case_changes(&fs, &from, &to).await? {
                        return Err(format!("{} is there already", fs.name(&to)));
                    }
                    fs.rename(&from, &to).await
                },
                None,
            ),
            Cmd::Delete { paths } => self.jobs(Job::Delete, paths),
            // Whoever asks: nothing on this computer is downloaded, which would only copy it into another folder here.
            Cmd::Download { .. } if self.state.lock().unwrap().fs.as_deref().is_some_and(|fs| matches!(fs, Fs::Local)) => {
                self.state.lock().unwrap().error = "These files are on this computer already: copy them to a folder with Paste, or drag them there.".into();
                self.publish();
            }
            Cmd::Download { paths, to } => self.jobs(Job::Download { to }, paths),
            Cmd::Upload { paths, to, clash } => self.jobs(Job::Upload { to, clash }, paths),
            Cmd::Paste { paths, to, cut, clash, .. } => {
                let fs = from.as_ref().unwrap_or(self).state.lock().unwrap().fs.clone();
                // Between two tabs the originals stay: whether both are one and the same machine
                // can't be told for sure, and then a move could delete its own copy.
                let cut = cut && from.is_none();
                if let Some(fs) = fs {
                    self.jobs(Job::Paste { fs, to, cut, clash }, paths);
                }
            }
            Cmd::More => {
                let (fs, cwd, after) = {
                    let mut st = self.state.lock().unwrap();
                    let Some(after) = st.more.take() else { return };
                    st.listing += 1;
                    (st.fs.clone(), st.cwd.clone(), after)
                };
                let (b, fs) = (self.clone(), fs);
                self.publish();
                tauri::async_runtime::spawn(async move {
                    let Some(fs) = fs else { return };
                    let r = fs.page(&cwd, Some(after.clone())).await;
                    {
                        let mut st = b.state.lock().unwrap();
                        st.listing -= 1;
                        match r {
                            // The folder was left meanwhile: what came is for another.
                            Ok(_) if st.cwd != cwd => {}
                            Ok((more, next, hidden)) => {
                                st.entries.extend(more);
                                // (A file and a folder of one name may have come on two pages.)
                                st.hidden += hidden + fold_names(&mut st.entries);
                                st.entries.sort_by_cached_key(|e| (!e.dir, counted(&e.name)));
                                st.more = next;
                            }
                            Err(e) => {
                                st.more = Some(after);
                                st.error = format!("{cwd}: {e}");
                            }
                        }
                    }
                    b.publish();
                });
            }
            Cmd::Stop { id } => {
                let st = self.state.lock().unwrap();
                if let Some(t) = st.transfers.iter().find(|t| t.lock().unwrap().id == id) {
                    let mut t = t.lock().unwrap();
                    t.stop.store(true, Relaxed);
                    // One that waits says so now; its turn then passes it by.
                    if !t.started && t.result.is_none() {
                        t.result = Some(Err(STOPPED.into()));
                    }
                }
                drop(st);
                self.publish_progress();
            }
            Cmd::Clear => {
                self.state.lock().unwrap().transfers.retain(|t| t.lock().unwrap().result.is_none());
                self.publish();
            }
            Cmd::Dismiss => {
                self.state.lock().unwrap().error.clear();
                self.publish();
            }
        }
    }

    /// Run an operation in the background, then list `path` (default: the current folder).
    fn run<F, Fut>(&self, f: F, path: Option<String>)
    where
        F: FnOnce(Arc<Fs>, String) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send,
    {
        let Some(fs) = self.state.lock().unwrap().fs.clone() else { return };
        let cwd = {
            let mut st = self.state.lock().unwrap();
            st.listing += 1;
            st.cwd.clone()
        };
        self.publish();
        let b = self.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = f(fs.clone(), cwd.clone()).await {
                b.state.lock().unwrap().error = e;
            }
            b.list(&fs, path.unwrap_or(cwd)).await;
            b.state.lock().unwrap().listing -= 1;
            b.publish();
        });
    }

    async fn list(&self, fs: &Fs, path: String) {
        match fs.page(&path, None).await {
            Ok((entries, more, hidden)) => {
                let mut st = self.state.lock().unwrap();
                st.entries = entries;
                st.more = more;
                st.hidden = hidden;
                st.cwd = path;
            }
            Err(e) => {
                let mut st = self.state.lock().unwrap();
                // Its SSH connection is gone, and with it this way to the files: the panel offers to try again.
                if matches!(fs, Fs::Sftp(..)) && gone(&e) {
                    st.fs = None;
                    st.error = "The connection was lost.".into();
                } else {
                    st.error = format!("{path}: {e}");
                }
            }
        }
    }

    /// Lists the folder on screen again, unless the panel has left it by the time that's here.
    async fn refresh(&self, fs: &Fs) {
        let cwd = self.state.lock().unwrap().cwd.clone();
        if let Ok((entries, more, hidden)) = fs.page(&cwd, None).await {
            let mut st = self.state.lock().unwrap();
            if st.cwd == cwd {
                st.entries = entries;
                st.more = more;
                st.hidden = hidden;
            }
        }
        self.publish();
    }

    /// Adds a row to the panel's transfers, with its `done` and `total`.
    fn transfer(&self, what: What, label: String, total: u64) -> (Arc<Mutex<Transfer>>, Arc<AtomicU64>, Arc<AtomicU64>) {
        let (done, total) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(total)));
        let mut st = self.state.lock().unwrap();
        st.ids += 1;
        let t = Transfer { id: st.ids, stop: Default::default(), over: Default::default(), what, label, started: false, done: done.clone(), total: total.clone(), result: None };
        let t = Arc::new(Mutex::new(t));
        st.transfers.push(t.clone());
        drop(st);
        (t, done, total)
    }

    /// Does `job` with each of `paths`, one after another, once the jobs before are done. Each has
    /// a row of its own; one that fails doesn't stop the next.
    fn jobs(&self, job: Job, paths: Vec<String>) {
        let (fs, queue) = {
            let st = self.state.lock().unwrap();
            let Some(fs) = st.fs.clone() else { return };
            if st.closed {
                return;
            }
            (fs, st.queue.clone())
        };
        let what = match &job {
            Job::Download { .. } => What::Download,
            Job::Upload { .. } => What::Upload,
            Job::Delete => What::Delete,
            Job::Paste { cut: true, .. } | Job::Rename { .. } => What::Move,
            Job::Paste { .. } => What::Copy,
        };
        // (A path on this computer is named by its own separators, a server's by "/".)
        let label = |p: &String| match &job {
            Job::Upload { .. } => file_name(p),
            Job::Paste { fs: from, .. } => from.name(p),
            _ => fs.name(p),
        };
        let rows: Vec<_> = paths.iter().map(|p| self.transfer(what, label(p), 0)).collect();
        self.publish_progress();
        let b = self.clone();
        tauri::async_runtime::spawn(async move {
            let _turn = queue.lock().await;
            for (path, (t, done, total)) in paths.iter().zip(rows) {
                let (stop, over) = {
                    let mut t = t.lock().unwrap();
                    // Stopped while it waited.
                    if t.result.is_some() {
                        continue;
                    }
                    t.started = true;
                    (t.stop.clone(), t.over.clone())
                };
                // The tab went while it waited (or between this and the sweep that stops what runs).
                if b.closed() {
                    t.lock().unwrap().result = Some(Err(STOPPED.into()));
                    continue;
                }
                let tick = || b.publish_progress();
                tick();
                let r = ftp::JOB.scope(true, job.run(&fs, path, &Meter::new(&done, &total, &tick).until(&stop, &over))).await;
                // One word, whatever else went wrong on the way.
                let r = if r.is_err() && stop.load(Relaxed) { Err(STOPPED.into()) } else { r };
                // What's gone, or has moved, is seen in the listing: only a failure keeps its row.
                if r.is_ok() && matches!(what, What::Delete | What::Move) {
                    b.state.lock().unwrap().transfers.retain(|o| !Arc::ptr_eq(o, &t));
                }
                t.lock().unwrap().result = Some(r);
                tick();
            }
            if what != What::Download && !b.closed() {
                b.refresh(&fs).await;
            }
        });
    }
}

/// A tool's upload under its row `t`: Stop on the row, or closing the tab, ends it. `fresh`: nothing was
/// at `remote`, so half a file left there is nothing to keep.
async fn send(
    fs: &Fs,
    local: &str,
    remote: &str,
    fresh: bool,
    t: &Mutex<Transfer>,
    tick: &(dyn Fn() + Send + Sync),
    sha: &Mutex<Sha256>,
) -> Result<(), String> {
    let (stop, over, done, total) = {
        let t = t.lock().unwrap();
        (t.stop.clone(), t.over.clone(), t.done.clone(), t.total.clone())
    };
    let m = Meter::new(&done, &total, tick).hashing(sha).until(&stop, &over);
    // A link that leads nowhere is nothing to `fresh`, which follows it, and is not ours to delete.
    let ours = fresh && matches!(fs.stat(remote, false).await, Ok(None));
    let r = fs.over(remote, &this_computer(), local, 0, &m, !fresh).await.map(drop);
    // (An object is there whole or not at all.)
    if r.is_err() && ours {
        match fs {
            Fs::Local => drop(tokio::fs::remove_file(remote).await),
            Fs::S3(_) => {}
            _ => fs.tidy(remote).await,
        }
    }
    if r.is_err() && stop.load(Relaxed) { Err(STOPPED.into()) } else { r }
}

/// What `Browser::jobs` does with each path.
enum Job {
    /// `to`: the folder on this computer it goes to; None: Downloads.
    Download { to: Option<String> },
    Upload { to: String, clash: Clash },
    Delete,
    /// A new full path for the one path: moved by a copy and a delete, where the server can't rename.
    Rename { to: String },
    /// `fs`: where the paths are, the panel's own or another's.
    Paste { fs: Arc<Fs>, to: String, cut: bool, clash: Clash },
}

impl Job {
    /// With one path, on the panel's `fs`: what its row says once it's done.
    async fn run(&self, fs: &Arc<Fs>, path: &str, m: &Meter<'_>) -> Result<String, String> {
        match self {
            Job::Download { to } => {
                let dir = match to {
                    Some(dir) => PathBuf::from(dir),
                    None => directories::UserDirs::new()
                        .and_then(|d| d.download_dir().map(|p| p.to_path_buf()).or(Some(d.home_dir().to_path_buf())))
                        .unwrap_or_else(|| PathBuf::from(".")),
                };
                let here = this_computer();
                // A download never goes over a file that's there: it lands beside it.
                let folder = fs.stat(path, true).await.ok().flatten().is_some_and(|e| e.dir);
                let (at, _claim) = unique(here.place(&dir.to_string_lossy(), &fs.name(path))?.into(), folder);
                let at = at.to_string_lossy().into_owned();
                let r = copy_tree(fs, &here, path, &at, false, m).await?;
                r.verdict(format!("saved to {at}"))
            }
            Job::Upload { to, clash } => {
                let (target, replace, _claim) = place_top(fs, to, &file_name(path), *clash).await?;
                let r = copy_tree(&this_computer(), fs, path, &target, replace, m).await?;
                r.verdict(format!("uploaded to {target}"))
            }
            Job::Delete => delete_tree(fs, path, m).await.map(|()| "deleted".into()),
            Job::Rename { to } => {
                not_a_share(fs, path)?;
                if fs.stat_dest(to, false).await?.is_some() {
                    return Err(format!("{} is there already", last(to)));
                }
                move_tree(fs, path, to, false, m).await.map(|()| "renamed".into())
            }
            Job::Paste { fs: from, to, cut, clash } => paste(from, fs, path, to, *cut, *clash, m).await,
        }
    }
}

/// `remote` with its last part cut to what leaves room for an ending. A path without a folder stays one of the
/// home folder.
fn room(remote: &str) -> &str {
    let name = remote.rfind('/').map_or(0, |i| i + 1);
    &remote[..name + remote[name..].floor_char_boundary(230)]
}

/// Whether an SFTP error says that the connection under it has ended (russh-sftp's words).
fn gone(e: &str) -> bool {
    e.contains("session closed") || e.contains("sender dropped")
}

/// Copy with a live byte counter: how many bytes it was. Transfers are binary,
/// byte for byte, both ways: SFTP 3 has no text mode, and nothing here touches line endings
/// (ssh.rs tests send every byte value through and back).
async fn copy(mut r: impl AsyncRead + Unpin, mut w: impl AsyncWrite + Unpin, m: &Meter<'_>) -> std::io::Result<u64> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut all = 0;
    loop {
        let n = heard(m, r.read(&mut buf)).await?;
        if n == 0 {
            break;
        }
        heard(m, w.write_all(&buf[..n])).await?;
        all += n as u64;
        m.add(n as u64);
        m.go().map_err(std::io::Error::other)?;
    }
    heard(m, w.shutdown()).await?;
    Ok(all)
}

/// `step` of a copy, given up when the person stops it: on a slow or silent link one may take minutes.
async fn heard<T>(m: &Meter<'_>, step: impl Future<Output = std::io::Result<T>>) -> std::io::Result<T> {
    let mut step = std::pin::pin!(step);
    loop {
        match tokio::time::timeout(Duration::from_millis(200), &mut step).await {
            Ok(done) => return done,
            Err(_) => m.go().map_err(std::io::Error::other)?,
        }
    }
}

/// Whether renaming `from` to `to` only changes the case of its name, and the folder holds nothing else
/// under that name in any case: a place that ignores case (a Windows drive or share, many FTP servers)
/// finds the file itself under the new name, which is no clash. Another file there (a place that tells
/// the cases apart, with both) is one, and the rename is refused.
async fn only_case_changes(fs: &Fs, from: &str, to: &str) -> Result<bool, String> {
    let (a, b) = (fs.name(from), fs.name(to));
    if a == b || a.to_lowercase() != b.to_lowercase() || fs.parent(from) != fs.parent(to) {
        return Ok(false);
    }
    let same: Vec<Entry> = fs.list(&fs.parent(from)).await?.into_iter().filter(|e| e.name.to_lowercase() == a.to_lowercase()).collect();
    Ok(matches!(&same[..], [one] if one.name == a))
}

/// `dst` under the name found there: an FTP server is looked at without regard to case (`Ftp::stat`), and
/// one that tells the cases apart has only that name, not the one asked for.
fn named_there(fs: &Fs, dst: &str, found: &str) -> String {
    match fs {
        Fs::Ftp(_) if found != last(dst) => fs.join(&fs.parent(dst), found),
        _ => dst.into(),
    }
}

/// What is said where a name is a file and a folder at once (S3), whichever way it is met.
fn same_name(name: &str) -> String {
    format!("a file and a folder are both called {name} there, so it can't tell which you mean: nothing was done")
}

/// What is at `dst` on a destination that a copy or a move writes into, found in the listing of its
/// folder (`cache`, one listing for each folder, not one request for each file): on S3 a name that is a
/// file and a folder at once is an error, so nothing is written onto either. Elsewhere, `stat`.
async fn dest_stat(fs: &Fs, dst: &str, follow: bool, cache: &mut HashMap<String, Vec<Entry>>) -> Result<Option<Entry>, String> {
    let Fs::S3(_) = fs else { return fs.stat(dst, follow).await };
    let dir = fs.parent(dst);
    if !cache.contains_key(&dir) {
        cache.insert(dir.clone(), fs.list_raw(&dir).await?);
    }
    let name = last(dst);
    let all = &cache[&dir];
    let (file, folder) = (all.iter().find(|e| e.name == name && !e.dir), all.iter().find(|e| e.name == name && e.dir));
    match (file, folder) {
        (Some(_), Some(_)) => Err(same_name(name)),
        (Some(e), None) | (None, Some(e)) => Ok(Some(e.clone())),
        (None, None) => Ok(None),
    }
}

/// The names among `paths` that are taken in the folder `to`. On S3 one that is a file and a folder at
/// once is an error: Replace would be asked about, and then refused.
async fn clashing(fs: &Fs, to: &str, paths: &[String], local: bool) -> Result<Vec<String>, String> {
    // A Windows share's names are the same in any case, and an FTP server's may be (IIS): taken there.
    let key = |n: &str| if fs.any_case() || matches!(fs, Fs::Ftp(_)) { n.to_lowercase() } else { n.to_string() };
    let all = fs.list_raw(to).await.map_err(|e| format!("{to}: {e}"))?;
    let there: HashSet<String> = all.iter().map(|e| key(&e.name)).collect();
    let names: Vec<String> = paths.iter().map(|p| if local { file_name(p) } else { last(p).to_string() }).collect();
    if matches!(fs, Fs::S3(_)) && let Some(n) = names.iter().find(|n| all.iter().any(|e| e.dir && e.name == **n) && all.iter().any(|e| !e.dir && e.name == **n)) {
        return Err(same_name(n));
    }
    Ok(names.into_iter().filter(|n| there.contains(&key(n))).collect())
}

/// A file of the name of a folder beside it can't be told from it in a list (and the list is keyed
/// by name): the folder is shown, the file isn't. How many files that left out.
fn fold_names(entries: &mut Vec<Entry>) -> usize {
    let dirs: HashSet<String> = entries.iter().filter(|e| e.dir).map(|e| e.name.clone()).collect();
    let before = entries.len();
    entries.retain(|e| e.dir || !dirs.contains(&e.name));
    before - entries.len()
}

/// What a key's names are under in a listing: the key and a slash, or nothing for the top.
fn folder(key: &str) -> String {
    if key.is_empty() { String::new() } else { format!("{key}/") }
}

/// Reads a file that must have exactly `size` bytes: one that is shorter or longer by the end
/// (it changed while it was read) is an error, so what it feeds is never taken for whole.
struct Whole<R> {
    r: R,
    size: u64,
    seen: u64,
    /// The one byte read beyond `size`, to tell a file that grew from one that ended.
    probed: bool,
}

impl<R> Whole<R> {
    fn new(r: R, size: u64) -> Self {
        Self { r, size, seen: 0, probed: false }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for Whole<R> {
    fn poll_read(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> std::task::Poll<std::io::Result<()>> {
        use std::task::Poll::{Pending, Ready};
        let me = &mut *self;
        // Once it has all of `size`, ask for one more byte: there must be none.
        let mut one = [0u8; 1];
        let mut probe = tokio::io::ReadBuf::new(&mut one);
        let before = buf.filled().len();
        let r = if me.seen >= me.size {
            me.probed = true;
            std::pin::Pin::new(&mut me.r).poll_read(cx, &mut probe)
        } else {
            let room = ((me.size - me.seen).min(buf.remaining() as u64)) as usize;
            let mut limited = tokio::io::ReadBuf::new(buf.initialize_unfilled_to(room));
            let r = std::pin::Pin::new(&mut me.r).poll_read(cx, &mut limited);
            let n = limited.filled().len();
            buf.advance(n);
            r
        };
        match r {
            Pending => Pending,
            Ready(Err(e)) => Ready(Err(e)),
            Ready(Ok(())) if me.probed => Ready(if probe.filled().is_empty() { Ok(()) } else { Err(std::io::Error::other("the file changed while it was read")) }),
            Ready(Ok(())) => {
                let n = buf.filled().len() - before;
                me.seen += n as u64;
                if n == 0 && me.seen < me.size {
                    return Ready(Err(std::io::Error::other("the file changed while it was read")));
                }
                Ready(Ok(()))
            }
        }
    }
}

/// A server path's last part.
fn last(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

/// The folder a server path is in.
fn parent(path: &str) -> &str {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir,
        _ => "/",
    }
}

/// The last part of a path on this computer.
fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.into(), |n| n.to_string_lossy().into_owned())
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

/// A name from the server's listing, made safe to save under here: only its last part, without
/// characters Windows refuses, and not a device name (`CON`, `NUL`…). A hostile server listing
/// `..\..\Startup\x.bat` or `C:\Windows\…` still only writes into the downloads folder.
fn local_name(name: &str) -> String {
    cleaned(name, cfg!(windows))
}

fn cleaned(name: &str, windows: bool) -> String {
    // What only Windows refuses stays as it is elsewhere: `10:30.log` is a file's name on Linux.
    let last = if windows { name.rsplit(['/', '\\']).next() } else { name.rsplit('/').next() }.unwrap_or_default();
    let clean: String =
        last.chars().map(|c| if c.is_control() || (windows && r#"<>:"|?*"#.contains(c)) { '_' } else { c }).collect();
    // Windows drops trailing dots and spaces, which would make ".." the folder above.
    let clean = if windows { clean.trim_end_matches(['.', ' ']) } else { &clean };
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = windows
        && (["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit()));
    match clean {
        "" | "." | ".." => "download".into(),
        _ if device => format!("_{clean}"),
        _ => clean.into(),
    }
}

/// Names on this computer that a transfer under way is going to write. Each panel has a queue of its own,
/// and a file is under its final name only once all of it has arrived, so a look at the disk doesn't tell.
static CLAIMED: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

/// One transfer's hold on a name, until dropped.
#[derive(Debug)]
struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        CLAIMED.lock().unwrap().remove(&self.0);
    }
}

/// None: another transfer has the name.
fn claim(p: &Path) -> Option<Claim> {
    let key = p.to_string_lossy();
    let key = if cfg!(any(windows, target_os = "macos")) { key.to_lowercase() } else { key.into_owned() };
    CLAIMED.lock().unwrap().insert(key.clone()).then(|| Claim(key))
}

/// Don't overwrite an existing download, or one on its way: `a.txt` → `a (1).txt`. `dir`: a folder goes there.
fn unique(p: PathBuf, dir: bool) -> (PathBuf, Claim) {
    let (name, dir) = (file_name(&p.to_string_lossy()), dir || p.is_dir());
    std::iter::once(p.clone())
        .chain((1..).map(|i| p.with_file_name(numbered(&name, i, dir))))
        // (Claimed first, then looked for: one that finishes in between is on the disk by then.)
        .find_map(|c| claim(&c).filter(|_| !c.exists()).map(|k| (c, k)))
        .unwrap()
}

/// `a.txt` → `a (1).txt`. A folder's dot starts no extension: `v1.2` → `v1.2 (1)`.
pub(crate) fn numbered(name: &str, i: u32, dir: bool) -> String {
    match name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty() && !dir) {
        Some((stem, ext)) => format!("{stem} ({i}).{ext}"),
        None => format!("{name} ({i})"),
    }
}

/// Unix seconds → `YYYY-MM-DD HH:MM` (UTC).
/// `YYYY-MM-DD HH:MM`, UTC.
pub fn date(secs: u32) -> String {
    let (days, rem) = (secs as i64 / 86400, secs as i64 % 86400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

/// The desktop folder a Linux login's `~/.config/user-dirs.dirs` names (`XDG_DESKTOP_DIR="$HOME/Bureau"`).
fn desktop_in(dirs: &str, home: &str) -> Option<String> {
    let v = dirs.lines().rev().find_map(|l| l.trim().strip_prefix("XDG_DESKTOP_DIR="))?.trim().trim_matches('"');
    match v.strip_prefix("$HOME") {
        Some(rest) => Some(format!("{}{rest}", home.trim_end_matches('/'))),
        None => v.starts_with('/').then(|| v.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_leaves_room_for_an_ending() {
        assert_eq!([room("notes.txt"), room("dir/x"), room("/x")], ["notes.txt", "dir/x", "/x"]);
        assert_eq!(room(&format!("/a/{}", "x".repeat(255))).len(), 233);
        assert_eq!(room(&"\u{e9}".repeat(127)).len(), 230);
    }

    #[test]
    fn a_login_names_its_desktop_folder() {
        assert_eq!(desktop_in("# comment\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\nXDG_MUSIC_DIR=\"$HOME/Musik\"\n", "/home/me").as_deref(), Some("/home/me/Schreibtisch"));
        assert_eq!(desktop_in("XDG_DESKTOP_DIR=\"/data/desk\"", "/home/me").as_deref(), Some("/data/desk"));
        assert_eq!((desktop_in("", "/home/me"), desktop_in("XDG_DESKTOP_DIR=\"desk\"", "/home/me")), (None, None));
    }

    #[test]
    fn names_sort_as_a_person_counts() {
        let sorted = [
            ".bashrc",
            "1.txt",
            "2.txt",
            "10.txt",
            "a",
            "a1",
            "A2",
            "a10",
            "a10b",
            "ab",
            "log-9",
            "log-010",
            "log-99999999999999999999999",
            "log-100000000000000000000000",
            "\u{3b6}1",
        ];
        let mut names = sorted;
        names.reverse();
        names.sort_by_cached_key(|n| counted(n));
        assert_eq!(names, sorted);
    }

    #[test]
    fn paths_and_dates() {
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/home/me", "a"), "/home/me/a");
        assert_eq!(date(0), "1970-01-01 00:00");
        assert_eq!(date(951_782_400), "2000-02-29 00:00");
        assert_eq!(date(1_791_000_000), "2026-10-03 04:00");
    }

    #[test]
    fn downloads_stay_in_their_folder() {
        let cleaned_win = |name: &str| cleaned(name, true);
        assert_eq!(cleaned_win("report.pdf"), "report.pdf");
        assert_eq!(cleaned_win(r"..\..\AppData\Roaming\Startup\x.bat"), "x.bat");
        assert_eq!(cleaned_win("../../.bashrc"), ".bashrc");
        assert_eq!(cleaned_win(r"C:\Windows\System32\evil.dll"), "evil.dll");
        assert_eq!(cleaned_win(".."), "download");
        assert_eq!(cleaned_win("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(cleaned_win("con.txt"), "_con.txt");
        assert_eq!(cleaned_win("COM1"), "_COM1");
        assert_eq!(cleaned_win("console.log"), "console.log");
        assert_eq!(cleaned_win("name. . "), "name");
        let dir = PathBuf::from("downloads");
        for hostile in [r"..\x", "/etc/passwd", r"\\server\share\x", "C:x"] {
            assert_eq!(dir.join(cleaned_win(hostile)).parent(), Some(dir.as_path()), "{hostile}");
        }
    }

    /// Elsewhere than Windows, a name only Windows refuses is a file's name like any other.
    #[test]
    fn names_only_windows_refuses_stay_elsewhere() {
        for name in ["aux.c", "con.conf", "nul", "COM1", "notes.", "a ", "10:30?.log", "..."] {
            assert_eq!(cleaned(name, false), name);
        }
        for name in ["", ".", "..", "a/.."] {
            assert_eq!(cleaned(name, false), "download", "{name:?}");
        }
    }

    #[test]
    fn share_paths() {
        assert_eq!(split_share("/"), None);
        assert_eq!(split_share("/C$"), Some(("C$", "")));
        assert_eq!(split_share("/Users/me/Desktop/a.txt"), Some(("Users", "me/Desktop/a.txt")));
        assert_eq!(in_share("/").unwrap_err(), "Open a share first.");
    }

    /// `/src` holds files, folders, links (to a file, to a folder elsewhere, round to itself) and
    /// what `/else` has must outlive everything done to `/src`.
    async fn tree() -> Arc<Fs> {
        let mut m = crate::ssh::tests::MemFs::default();
        for d in ["/src", "/src/sub", "/src/sub/deep", "/else", "/to", "/to/src", "/mnt"] {
            m.dirs.insert(d.into());
        }
        for (f, data) in [("/src/a.txt", "a"), ("/src/sub/b", "bb"), ("/src/sub/deep/c", "ccc"), ("/else/keep", "keep"), ("/to/src/a.txt", "old!"), ("/to/src/mine", "m"), ("/lie", "lie")] {
            m.files.insert(f.into(), data.into());
        }
        for (l, to) in
            [("/src/out", "/else"), ("/src/loop", "/src"), ("/src/file", "/else/keep"), ("/dangling", "/gone")]
        {
            m.links.insert(l.into(), to.into());
        }
        Arc::new(Fs::Sftp(Arc::new(crate::ssh::tests::mem_sftp(m).await), Default::default()))
    }

    /// Every file under `path` (links not gone into), with what's in it.
    async fn held(fs: &Arc<Fs>, path: &str) -> Vec<(String, String)> {
        let Some(root) = fs.stat(path, false).await.unwrap() else { return vec![] };
        let mut all = vec![];
        for n in walk(fs, path, root, false, &Meter::new(&Default::default(), &Default::default(), &|| {})).await.unwrap().nodes {
            let Fs::Sftp(s, _) = &**fs else { unreachable!() };
            let what = if n.e.link { "->".into() } else if n.e.dir { "/".into() } else { String::from_utf8(s.read(&n.path).await.unwrap()).unwrap() };
            all.push((n.path[path.len()..].to_string(), what));
        }
        all.sort();
        all
    }

    fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
        all.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    /// What `tree`'s /src becomes when it's copied: the link to a file is that file, the links to
    /// folders are left out.
    const COPIED: [(&str, &str); 7] = [("", "/"), ("/a.txt", "a"), ("/file", "keep"), ("/sub", "/"), ("/sub/b", "bb"), ("/sub/deep", "/"), ("/sub/deep/c", "ccc")];

    #[tokio::test]
    async fn a_folder_downloads_whole_and_uploads_again() {
        let fs = tree().await;
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let dir = crate::config::dir().join("files-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.to_string_lossy();
        let local = this_computer().place(&at, "src").unwrap();
        let (here, there) = (this_computer(), fs.clone());
        let r = copy_tree(&there, &here, "/src", &local, false, &m).await.unwrap();
        assert!(r.verdict("saved".into()).unwrap().starts_with("saved; 2 left out"));
        assert_eq!((done.load(Relaxed), total.load(Relaxed)), (10, 10));
        assert_eq!(std::fs::read(dir.join("src/sub/deep/c")).unwrap(), b"ccc");
        assert!(!dir.join("src/out").exists() && !dir.join("src/loop").exists());
        // Again: beside the first, not over it.
        assert!(place_top(&here, &at, "src", Clash::Keep).await.unwrap().0.ends_with("src (1)"));
        // And back up, under a free name and then into a folder that's there.
        let (target, replace, _) = place_top(&fs, "/to", "src", Clash::Keep).await.unwrap();
        assert_eq!((target.as_str(), replace), ("/to/src (1)", false));
        copy_tree(&here, &there, &local, &target, replace, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(held(&fs, "/to/src (1)").await, pairs(&COPIED));
        copy_tree(&here, &there, &local, "/to/src", true, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(held(&fs, "/to/src/a.txt").await, pairs(&[("", "a")]));
        assert_eq!(held(&fs, "/to/src/mine").await, pairs(&[("", "m")]), "a merge leaves the rest alone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Stopped, a job does nothing more: a download makes nothing here, a delete leaves the rest,
    /// and a move leaves the original where it was.
    #[tokio::test]
    async fn a_stopped_job_does_nothing_more() {
        let fs = tree().await;
        let (done, total) = Default::default();
        let (stop, over) = (AtomicBool::new(true), AtomicBool::new(false));
        let m = Meter::new(&done, &total, &|| {}).until(&stop, &over);
        let dir = crate::config::dir().join("stop-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let local = this_computer().place(&dir.to_string_lossy(), "src").unwrap();
        let there = fs.clone();
        assert_eq!(walk(&there, "/src", fs.stat("/src", false).await.unwrap().unwrap(), false, &m).await.err().unwrap(), STOPPED);
        // Stopped once the folder is listed: the first tick comes then.
        stop.store(false, Relaxed);
        let tick = || stop.store(true, Relaxed);
        let late = Meter::new(&done, &total, &tick).until(&stop, &over);
        let r = copy_tree(&there, &this_computer(), "/src", &local, false, &late).await.unwrap();
        assert_eq!(r.verdict("saved".into()).unwrap_err(), STOPPED);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let before = held(&fs, "/src").await;
        assert_eq!(delete_tree(&fs, "/src", &late).await.unwrap_err(), STOPPED);
        assert_eq!(move_tree(&fs, "/src", "/to/src", true, &m).await.unwrap_err(), STOPPED);
        assert_eq!(held(&fs, "/src").await, before);
        // Stopped in the middle of a file (the second tick comes with its first bytes, a tenth of a
        // second after the meter was made): the row says so, and nothing of the file stays.
        stop.store(false, Relaxed);
        let ticks = AtomicU64::new(0);
        let tick = || stop.store(ticks.fetch_add(1, Relaxed) > 0, Relaxed);
        let mid = Meter::new(&done, &total, &tick).until(&stop, &over);
        tokio::time::sleep(Duration::from_millis(120)).await;
        let one = dir.join("a.txt");
        let r = copy_tree(&there, &this_computer(), "/src/a.txt", &one.to_string_lossy(), false, &mid).await.unwrap();
        assert_eq!(r.verdict("saved".into()).unwrap_err(), STOPPED);
        assert!(!one.exists());
        // A file written straight into (here an empty one, which has nothing to keep beside it)
        // says so while it is, for the panel to ask before a stop; one kept beside first never does.
        stop.store(false, Relaxed);
        std::fs::write(&one, "new").unwrap();
        let mut held = crate::ssh::tests::MemFs::default();
        held.files.insert("/empty".into(), "".into());
        held.files.insert("/full".into(), "old".into());
        let fs = mem(held).await;
        let said = AtomicBool::new(false);
        let tick = || {
            said.fetch_or(over.load(Relaxed), Relaxed);
        };
        let m = Meter::new(&done, &total, &tick).until(&stop, &over);
        fs.over("/full", &Fs::Local, &one.to_string_lossy(), 0, &m, true).await.unwrap();
        assert!(!said.load(Relaxed));
        fs.over("/empty", &Fs::Local, &one.to_string_lossy(), 0, &m, true).await.unwrap();
        assert!(said.load(Relaxed) && !over.load(Relaxed));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    async fn mem(m: crate::ssh::tests::MemFs) -> Arc<Fs> {
        Arc::new(Fs::Sftp(Arc::new(crate::ssh::tests::mem_sftp(m).await), Default::default()))
    }

    /// A download is as private, or as runnable, as the file is there; one over a file here keeps that one's.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_download_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let mut m = crate::ssh::tests::MemFs::default();
        for (f, mode) in [("/run.sh", 0o100750), ("/key", 0o100600)] {
            m.files.insert(f.into(), "x".into());
            m.modes.insert(f.into(), mode);
        }
        let fs = mem(m).await;
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let dir = crate::config::dir().join("mode-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (run, key) = (dir.join("run.sh"), dir.join("key"));
        let of = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        fs.fetch("/run.sh", &run, None, &quiet).await.unwrap();
        fs.fetch("/key", &key, None, &quiet).await.unwrap();
        assert_eq!((of(&run), of(&key)), (0o750, 0o600));
        fs.fetch("/run.sh", &key, None, &quiet).await.unwrap();
        assert_eq!(of(&key), 0o600, "the one here keeps its own");
        fs.fetch("/run.sh", &key, Some(0o100750), &quiet).await.unwrap();
        assert_eq!(of(&key), 0o750, "unless told which");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_failed_download_leaves_the_file_here() {
        let mut m = crate::ssh::tests::MemFs::default();
        m.files.insert("/new".into(), "new".into());
        let fs = mem(m).await;
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let dir = crate::config::dir().join("fetch-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("notes.txt");
        std::fs::write(&local, "mine").unwrap();
        fs.fetch("/none", &local, None, &quiet).await.unwrap_err();
        assert_eq!(std::fs::read(&local).unwrap(), b"mine");
        fs.fetch("/none", &dir.join("other"), None, &quiet).await.unwrap_err();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing of a failed one stays");
        fs.fetch("/new", &local, None, &quiet).await.unwrap();
        assert_eq!(std::fs::read(&local).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The server is this computer: a file sent onto itself would be emptied before it was read.
    #[tokio::test]
    async fn a_file_isnt_uploaded_onto_itself() {
        let e = |size, secs| Entry { name: "a".into(), size, secs, ..Default::default() };
        let (from, to) = (this_computer(), tree().await);
        assert!(same_file(&from, &to, "a", &e(4, 9), "/a", &e(4, 9)).await);
        assert!(!same_file(&from, &to, "a", &e(4, 9), "/a", &e(4, 8)).await);
    }

    /// Lost after any number of changes, the connection leaves the old file or the new one, whole;
    /// not lost, nothing but the new one, with the permissions the old one had.
    #[tokio::test]
    async fn a_lost_connection_leaves_a_whole_file() {
        let dir = crate::config::dir().join("over-test");
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("f");
        std::fs::write(&local, "new text").unwrap();
        for save in [false, true] {
            let mut lost = 0;
            loop {
                let mut m = crate::ssh::tests::MemFs::default();
                (m.user, m.cut) = (Some(7), Some(lost));
                m.files.insert("/f".into(), "old".into());
                m.modes.insert("/f".into(), 0o640);
                let left = m.left.clone();
                let fs = mem(m).await;
                let (done, total) = Default::default();
                let quiet = Meter::new(&done, &total, &|| {});
                let r = if save {
                    fs.save("/f", b"new text").await.map(drop)
                } else {
                    copy_tree(&this_computer(), &fs, &local.to_string_lossy(), "/f", true, &quiet).await.and_then(|r| r.verdict(String::new())).map(drop)
                };
                // Once more, for a connection lost right after the last change.
                let _ = fs.stat("/f", false).await;
                let left = std::mem::take(&mut *left.lock().unwrap());
                if left.is_empty() {
                    r.unwrap();
                    let Fs::Sftp(s, _) = &*fs else { unreachable!() };
                    let mode = s.metadata("/f").await.unwrap().permissions;
                    assert_eq!((s.read("/f").await.unwrap(), mode), (b"new text".to_vec(), Some(0o100640)));
                    assert_eq!(fs.list("/").await.unwrap().len(), 1, "nothing stays beside it");
                    break;
                }
                assert!(left.values().any(|f| f == b"old" || f == b"new text"), "save {save}, lost after {lost}: {left:?}");
                lost += 1;
            }
            assert!(lost > 3);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The old file is written, not replaced by another: a link stays one, and somebody else's file theirs.
    #[tokio::test]
    async fn an_overwritten_file_stays_the_same_file() {
        let mut m = crate::ssh::tests::MemFs::default();
        m.user = Some(7);
        m.files.extend(["/f", "/theirs", "/ours"].map(|f| (f.into(), b"old".to_vec())));
        m.links.insert("/link".into(), "/f".into());
        m.owners.insert("/theirs".into(), 0);
        let fs = mem(m).await;
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let local = crate::config::dir().join("in-place-test");
        std::fs::write(&local, "new").unwrap();
        for f in ["/link", "/theirs"] {
            fs.over(f, &Fs::Local, &local.to_string_lossy(), 0, &quiet, true).await.unwrap();
        }
        std::fs::remove_file(&local).unwrap();
        let Fs::Sftp(s, _) = &*fs else { unreachable!() };
        assert!(s.symlink_metadata("/link").await.unwrap().is_symlink());
        assert_eq!((s.read("/f").await.unwrap(), s.read("/theirs").await.unwrap()), (b"new".to_vec(), b"new".to_vec()));
        assert_eq!(s.metadata("/theirs").await.unwrap().uid, Some(0));
        // A write that fails with the connection still there leaves the old one, and nothing else.
        fs.over("/ours", &Fs::Local, &local.to_string_lossy(), 0, &quiet, true).await.unwrap_err();
        assert_eq!(s.read("/ours").await.unwrap(), b"old");
        assert_eq!(fs.list("/").await.unwrap().len(), 4);
    }

    /// A name with a `\` in it goes to a server where that is a letter, not to a Windows one.
    #[tokio::test]
    async fn a_backslash_name_stays_off_a_windows_server() {
        let server = async |m| Arc::new(Fs::Sftp(Arc::new(crate::ssh::tests::mem_sftp(m).await), Default::default()));
        let mut m = crate::ssh::tests::MemFs::default();
        m.dirs.insert("/src".into());
        m.files.insert(r"/src/a\b".into(), vec![1]);
        let from = server(m).await;
        let mut m = crate::ssh::tests::MemFs::default();
        m.dirs.extend(["/C:".into(), "/C:/in".into(), "/in".into()]);
        let to = server(m).await;
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let r = copy_tree(&from, &to, "/src", "/C:/in/src", false, &quiet).await.unwrap();
        assert!(r.from.failed.len() == 1 && r.from.failed[0].contains("Windows server"), "{:?}", r.from.failed);
        assert!(to.list("/C:/in/src").await.unwrap().is_empty());
        assert!(place_top(&to, "/C:/in", r"a\b", Clash::Keep).await.is_err());
        // (Whatever the server says it is.)
        for name in [r"..\x", r"a\.. \x", r"C:\x"] {
            assert!(place_top(&to, "/in", name, Clash::Keep).await.is_err(), "{name}");
        }
        copy_tree(&from, &to, "/src", "/in/src", false, &quiet).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(to.list("/in/src").await.unwrap().len(), 1);
    }

    /// A server that lists `..\..\x`, `C:\x` or `../x` still writes only inside the new folder,
    /// and one thing that can't be read doesn't stop the rest.
    #[tokio::test]
    async fn hostile_names_stay_inside_at_every_level() {
        let mut m = crate::ssh::tests::MemFs::default();
        m.dirs.extend(["/src".into(), "/src/sub".into()]);
        m.files.extend([("/lie".into(), vec![1]), ("/up".into(), vec![2]), ("/src/sub/good".into(), vec![3])]);
        let lies = ["../up", r"..\..\evil.bat", r"C:\evil.dll", "/up", "..", "nul"];
        m.lies = lies.iter().flat_map(|n| [("/src".to_string(), n.to_string()), ("/src/sub".to_string(), n.to_string())]).collect();
        let fs = Arc::new(Fs::Sftp(Arc::new(crate::ssh::tests::mem_sftp(m).await), Default::default()));
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let dir = crate::config::dir().join("hostile-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("in")).unwrap();
        let local = dir.join("in/src").to_string_lossy().into_owned();
        let r = copy_tree(&fs, &this_computer(), "/src", &local, false, &quiet).await.unwrap();
        // The made-up names can't be opened: said, three by name and the rest counted.
        let said = r.verdict(String::new()).unwrap_err();
        assert!(said.ends_with("and 3 more"), "{said}");
        assert_eq!(std::fs::read(dir.join("in/src/sub/good")).unwrap(), [3]);
        let names = |p: PathBuf| std::fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(names(dir.clone()), ["in"]);
        assert_eq!(names(dir.join("in")), ["src"]);
        // Deleting the folder never reaches the paths outside it either.
        let _ = delete_tree(&fs, "/src", &quiet).await;
        assert!(fs.stat("/up", false).await.unwrap().is_some() && fs.stat("/lie", false).await.unwrap().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_delete_takes_links_not_what_they_lead_to() {
        let fs = tree().await;
        let (done, total) = Default::default();
        delete_tree(&fs, "/src", &Meter::new(&done, &total, &|| {})).await.unwrap();
        assert!(fs.stat("/src", false).await.unwrap().is_none());
        assert_eq!(held(&fs, "/else").await, pairs(&[("", "/"), ("/keep", "keep")]));
        assert_eq!((done.load(Relaxed), total.load(Relaxed)), (9, 9));
    }

    #[tokio::test]
    async fn copies_and_moves_on_the_server() {
        let fs = tree().await;
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let go = async |path: &str, to: &str, cut, clash| paste(&fs, &fs, path, to, cut, clash, &m).await;
        // Into itself, by its own path or through a link, or where it is: no.
        assert!(go("/src", "/src/sub", false, Clash::Keep).await.unwrap_err().contains("itself"));
        assert!(go("/src", "/src/loop/sub", true, Clash::Keep).await.unwrap_err().contains("itself"));
        assert!(go("/src/a.txt", "/src/loop", true, Clash::Replace).await.unwrap_err().contains("already"));
        // Copied where it is, it gets a name of its own, even told to replace.
        assert_eq!(go("/src/a.txt", "/src/loop", false, Clash::Replace).await.unwrap(), "copied to /src/loop/a (1).txt");
        fs.delete("/src/a (1).txt", false, false).await.unwrap();
        // Copied beside another of its name, then moved in, taking that one's place.
        assert!(go("/src", "/to", false, Clash::Keep).await.unwrap().starts_with("copied to /to/src (1)"));
        assert_eq!(held(&fs, "/to/src (1)").await, pairs(&COPIED));
        go("/src/a.txt", "/to/src", true, Clash::Replace).await.unwrap();
        assert_eq!(held(&fs, "/to/src/a.txt").await, pairs(&[("", "a")]));
        assert!(fs.stat("/src/a.txt", false).await.unwrap().is_none());
        // A folder moved onto a folder goes in with what's there, and is gone.
        go("/to/src (1)", "/else", true, Clash::Keep).await.unwrap();
        fs.rename("/else/src (1)", "/else/src").await.unwrap();
        go("/else/src", "/to", true, Clash::Replace).await.unwrap();
        assert!(fs.stat("/else/src", false).await.unwrap().is_none());
        assert_eq!(held(&fs, "/to/src").await.len(), COPIED.len() + 1);
        // Across file systems it copies, and deletes the original only with all of it there.
        go("/to/src", "/mnt", true, Clash::Keep).await.unwrap();
        go("/else/keep", "/mnt/src", false, Clash::Keep).await.unwrap();
        fs.rename("/mnt/src/keep", "/mnt/src/b").await.unwrap();
        go("/src/sub/b", "/mnt/src", true, Clash::Replace).await.unwrap();
        assert_eq!(held(&fs, "/mnt/src/b").await, pairs(&[("", "bb")]), "over a file there too");
        assert!(fs.stat("/src/sub/b", false).await.unwrap().is_none());
        delete_tree(&fs, "/mnt/src/b", &m).await.unwrap();
        assert!(fs.stat("/to/src", false).await.unwrap().is_none());
        assert_eq!(held(&fs, "/mnt/src").await.len(), COPIED.len() + 1);
        let before = held(&fs, "/src").await;
        assert!(go("/src", "/mnt/src/sub", true, Clash::Keep).await.unwrap_err().contains("links to folders"));
        assert_eq!(held(&fs, "/src").await, before, "what can't all be moved stays");
        assert!(fs.stat("/mnt/src/sub/src", false).await.unwrap().is_none(), "and leaves no half of it there");
        assert_eq!(held(&fs, "/else").await, pairs(&[("", "/"), ("/keep", "keep")]));
    }

    /// An empty scratch folder of this name.
    fn scratch(name: &str) -> PathBuf {
        let dir = crate::config::dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Folders in which a test has the bin refuse (`to_bin`), and in which a rename says it would
    /// cross to another drive (`rename_across`). By folder, so tests that run together never see
    /// each other's.
    static BROKEN_BINS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static OTHER_DRIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    fn within(folders: &Mutex<Vec<PathBuf>>, path: &str) -> bool {
        folders.lock().unwrap().iter().any(|d| Path::new(path).starts_with(d))
    }

    /// Why the bin won't take `path` in this test, if it is under a folder that has it refuse.
    pub(super) fn broken_bin(path: &str) -> Option<String> {
        within(&BROKEN_BINS, path).then(|| "the bin is full".into())
    }

    /// Whether `from` is under a folder a test calls another drive.
    pub(super) fn crosses_drives(from: &str) -> bool {
        within(&OTHER_DRIVE, from)
    }

    /// What this test put in the bin from under a folder, found through the crate's listing where the
    /// system gives one (Windows and the freedesktop ones), and taken out again when it goes out of
    /// scope, even if the test failed. Only items that came from under that folder: never the rest.
    // (Where the system gives no list the folder is never looked at.)
    #[cfg_attr(not(any(windows, all(unix, not(target_os = "macos")))), allow(dead_code))]
    struct Bin(PathBuf);

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    impl Bin {
        fn items(&self) -> Vec<trash::TrashItem> {
            let key = |p: &Path| if cfg!(windows) { p.to_string_lossy().to_lowercase() } else { p.to_string_lossy().into_owned() };
            // A folder that is gone has nothing of ours in the bin to take out.
            let Ok(dir) = dunce::canonicalize(&self.0) else { return vec![] };
            let dir = key(&dir);
            let mut all = trash::os_limited::list().unwrap();
            all.retain(|i| key(&i.original_path()).starts_with(&format!("{dir}{}", std::path::MAIN_SEPARATOR)));
            all
        }

        /// Where each came from, below the folder, `/`-separated and sorted.
        fn held(&self) -> Option<Vec<String>> {
            let Ok(dir) = dunce::canonicalize(&self.0) else { return Some(vec![]) };
            let dir = dir.to_string_lossy().len();
            let mut all: Vec<String> =
                self.items().iter().map(|i| i.original_path().to_string_lossy()[dir + 1..].replace('\\', "/")).collect();
            if cfg!(windows) {
                all.iter_mut().for_each(|n| *n = n.to_lowercase());
            }
            all.sort();
            Some(all)
        }

        /// Puts the item that came from `name` back where it was.
        fn restore(&self, name: &str) {
            let item = self.items().into_iter().find(|i| i.name == name).unwrap();
            trash::os_limited::restore_all([item]).unwrap();
        }
    }

    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    impl Drop for Bin {
        fn drop(&mut self) {
            let _ = trash::os_limited::purge_all(self.items());
        }
    }

    /// (No list to look in: the tests then see only that the call worked, and that nothing was
    /// deleted another way.)
    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    impl Bin {
        fn held(&self) -> Option<Vec<String>> {
            None
        }
        fn restore(&self, _: &str) {}
    }

    /// A delete on this computer goes to the bin, a folder as one item with all in it, and a
    /// thing put back is as it was.
    #[tokio::test]
    async fn a_local_delete_can_be_put_back() {
        let here = this_computer();
        let dir = scratch("bin-test");
        let bin = Bin(dir.clone());
        std::fs::create_dir_all(dir.join("folder/sub")).unwrap();
        std::fs::write(dir.join("folder/sub/inner"), "inner").unwrap();
        std::fs::write(dir.join("folder/top"), "top").unwrap();
        std::fs::write(dir.join("one.txt"), "one").unwrap();
        for name in ["one.txt", "folder"] {
            let (done, total) = Default::default();
            delete_tree(&here, &dir.join(name).to_string_lossy(), &Meter::new(&done, &total, &|| {})).await.unwrap();
            assert!(std::fs::symlink_metadata(dir.join(name)).is_err(), "{name} is still there");
            assert_eq!((done.load(Relaxed), total.load(Relaxed)), (1, 1), "one call for what was picked, not for what is in it");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        if let Some(held) = bin.held() {
            assert_eq!(held, ["folder", "one.txt"], "the folder is one item, not its files");
            bin.restore("folder");
            assert_eq!(std::fs::read(dir.join("folder/sub/inner")).unwrap(), b"inner");
            assert_eq!(std::fs::read(dir.join("folder/top")).unwrap(), b"top");
            // Put back, it is no longer in the bin.
            assert_eq!(bin.held().unwrap(), ["one.txt"]);
        }
        drop(bin);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Where the bin won't take a thing, a delete says so and leaves it: never deleted for good.
    #[tokio::test]
    async fn a_place_without_a_bin_refuses() {
        let here = this_computer();
        let dir = scratch("no-bin-test");
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("folder/inner"), "inner").unwrap();
        std::fs::write(dir.join("one.txt"), "one").unwrap();
        BROKEN_BINS.lock().unwrap().push(dir.clone());
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        for name in ["one.txt", "folder"] {
            let said = delete_tree(&here, &dir.join(name).to_string_lossy(), &m).await.unwrap_err();
            assert!(said.contains("has no bin"), "{said}");
        }
        assert_eq!(std::fs::read(dir.join("one.txt")).unwrap(), b"one");
        assert_eq!(std::fs::read(dir.join("folder/inner")).unwrap(), b"inner");
        BROKEN_BINS.lock().unwrap().retain(|d| *d != dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A move to another drive copies first, and the original goes to the bin only once the copy is
    /// whole: with a bin that refuses it stays, and both are there.
    #[tokio::test]
    async fn a_move_across_drives_ends_with_one_whole_copy() {
        let here = this_computer();
        let dir = scratch("across-test");
        let bin = Bin(dir.clone());
        let at = dir.to_string_lossy().into_owned();
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        std::fs::create_dir_all(dir.join("to")).unwrap();
        for name in ["gone", "stays"] {
            std::fs::create_dir_all(dir.join(name).join("sub")).unwrap();
            std::fs::write(dir.join(name).join("a"), "a").unwrap();
            std::fs::write(dir.join(name).join("sub/b"), "bb").unwrap();
            OTHER_DRIVE.lock().unwrap().push(dir.join(name));
        }
        let to = dir.join("to").to_string_lossy().into_owned();
        let go = async |name: &str| paste(&here, &here, &here.join(&at, name), &to, true, Clash::Keep, &m).await;
        go("gone").await.unwrap();
        assert!(!dir.join("gone").exists(), "the original is gone");
        assert_eq!(std::fs::read(dir.join("to/gone/a")).unwrap(), b"a");
        assert_eq!(std::fs::read(dir.join("to/gone/sub/b")).unwrap(), b"bb");
        if let Some(held) = bin.held() {
            assert_eq!(held, ["gone"], "the original went to the bin whole");
        }
        BROKEN_BINS.lock().unwrap().push(dir.join("stays"));
        let said = go("stays").await.unwrap_err();
        assert!(said.contains("copied, but") && said.contains("has no bin"), "{said}");
        assert_eq!(std::fs::read(dir.join("stays/sub/b")).unwrap(), b"bb", "the original is where it was");
        assert_eq!(std::fs::read(dir.join("to/stays/sub/b")).unwrap(), b"bb", "and the copy is whole");
        BROKEN_BINS.lock().unwrap().retain(|d| *d != dir.join("stays"));
        OTHER_DRIVE.lock().unwrap().retain(|d| !d.starts_with(&dir));
        drop(bin);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Where the server can't rename across, a link isn't copied through: the delete after would
    /// empty what it leads to.
    #[tokio::test]
    async fn a_link_is_not_moved_by_copying_what_it_leads_to() {
        let fs = tree().await;
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let said = paste(&fs, &fs, "/src/out", "/mnt", true, Clash::Keep, &m).await.unwrap_err();
        assert!(said.contains("a link can't be moved"), "{said}");
        assert_eq!(held(&fs, "/else").await, pairs(&[("", "/"), ("/keep", "keep")]));
        assert!(fs.stat("/src/out", false).await.unwrap().unwrap().link);
        assert!(fs.stat("/mnt/out", false).await.unwrap().is_none());
    }

    /// Two panels, two queues: the second download lands beside the first, not on it.
    #[tokio::test]
    async fn downloads_of_one_name_at_once_both_arrive() {
        let dir = scratch("claim-test");
        let of = async |data: &str| {
            let mut m = crate::ssh::tests::MemFs::default();
            m.files.insert("/app.log".into(), data.into());
            mem(m).await
        };
        let (a, b) = (of("one").await, of("two").await);
        let job = Job::Download { to: Some(dir.to_string_lossy().into_owned()) };
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let (x, y) = tokio::join!(job.run(&a, "/app.log", &m), job.run(&b, "/app.log", &m));
        x.unwrap();
        y.unwrap();
        let mut got: Vec<String> =
            std::fs::read_dir(&dir).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
        got.sort();
        assert_eq!(got, ["one", "two"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_stopped_tool_upload_leaves_nothing() {
        let fs = tree().await;
        let dir = scratch("tool-stop-test");
        std::fs::write(dir.join("big"), "big").unwrap();
        let t = Mutex::new(Transfer {
            id: 1,
            stop: Default::default(),
            over: Default::default(),
            what: What::Upload,
            label: "big".into(),
            started: true,
            done: Default::default(),
            total: Default::default(),
            result: None,
        });
        t.lock().unwrap().stop.store(true, Relaxed);
        let r = send(&fs, &dir.join("big").to_string_lossy(), "/to/big", true, &t, &|| {}, &Mutex::new(Sha256::new()))
            .await;
        assert_eq!(r.unwrap_err(), STOPPED);
        assert!(fs.stat("/to/big", false).await.unwrap().is_none());
        // A link that was there, leading nowhere, is not half a file.
        let r =
            send(&fs, &dir.join("big").to_string_lossy(), "/dangling", true, &t, &|| {}, &Mutex::new(Sha256::new()))
                .await;
        assert_eq!(r.unwrap_err(), STOPPED);
        assert!(fs.stat("/dangling", false).await.unwrap().unwrap().link);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A move that fails or is stopped leaves its folders where they were: one still holding
    /// something is neither removed nor put in the bin, and everything that didn't move is where it was.
    #[tokio::test]
    async fn a_stopped_or_failed_merge_move_keeps_what_did_not_move() {
        let here = this_computer();
        let dir = scratch("merge-move-test");
        let bin = Bin(dir.clone());
        let make = |folder: &str, files: &[&str]| {
            for f in files {
                let path = dir.join(folder).join(f);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, f).unwrap();
            }
        };
        let (done, total) = Default::default();
        let (stop, over) = (AtomicBool::new(false), AtomicBool::new(false));
        let tick = || stop.store(true, Relaxed);
        let quiet = Meter::new(&done, &total, &|| {});
        let stops = Meter::new(&done, &total, &tick).until(&stop, &over);
        // (Straight to `move_tree`, the merge itself.)
        let to = dir.join("to/src").to_string_lossy().into_owned();
        let from = |name: &str| dir.join(name).join("src").to_string_lossy().into_owned();

        // A child that can't go (a folder of its name is there): the rest goes, it stays, and so do
        // the folders it is in.
        make("fail/src", &["a", "b", "sub/x", "sub/c"]);
        make("to/src", &["b/inside", "sub/c/inside"]);
        let said = move_tree(&here, &from("fail"), &to, true, &quiet).await.unwrap_err();
        assert!(said.contains("is a folder there"), "{said}");
        for kept in ["b", "sub/c"] {
            assert_eq!(std::fs::read(dir.join("fail/src").join(kept)).unwrap(), kept.as_bytes(), "{kept} stays");
        }
        assert!(!dir.join("fail/src/a").exists() && !dir.join("fail/src/sub/x").exists());
        assert_eq!(std::fs::read(dir.join("to/src/a")).unwrap(), b"a");
        assert_eq!(std::fs::read(dir.join("to/src/sub/x")).unwrap(), b"sub/x");

        // Stopped after the folders are merged, before the files have moved: nothing is lost.
        make("stop/src", &["a", "b", "sub/x"]);
        OTHER_DRIVE.lock().unwrap().push(dir.join("stop"));
        let said = move_tree(&here, &from("stop"), &to, true, &stops).await.unwrap_err();
        OTHER_DRIVE.lock().unwrap().retain(|d| *d != dir.join("stop"));
        assert!(said.contains(STOPPED), "{said}");
        for kept in ["a", "b", "sub/x"] {
            assert_eq!(std::fs::read(dir.join("stop/src").join(kept)).unwrap(), kept.as_bytes(), "{kept} stays");
        }
        if let Some(held) = bin.held() {
            assert!(held.is_empty(), "nothing of it went to the bin: {held:?}");
        }
        drop(bin);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A rename that changes only the case of a name is allowed where the folder holds the file itself
    /// under that name and nothing else (this computer on Windows, whose stat finds the file under
    /// the new name), and refused where another file has the new name.
    #[tokio::test]
    async fn a_rename_of_case_alone_is_allowed_where_nothing_else_has_the_name() {
        let here = this_computer();
        let dir = scratch("case-rename-test");
        let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
        std::fs::write(p("a.txt"), "a").unwrap();
        assert!(only_case_changes(&here, &p("a.txt"), &p("A.txt")).await.unwrap());
        // Another name, another folder, or the same name are no change of case.
        assert!(!only_case_changes(&here, &p("a.txt"), &p("b.txt")).await.unwrap());
        assert!(!only_case_changes(&here, &p("a.txt"), &p("a.txt")).await.unwrap());
        assert!(!only_case_changes(&here, &p("a.txt"), &dir.join("sub").join("A.txt").to_string_lossy()).await.unwrap());
        // Where the two names are two files, it is the other file that is in the way.
        #[cfg(target_os = "linux")]
        {
            std::fs::write(p("A.txt"), "A").unwrap();
            assert!(!only_case_changes(&here, &p("a.txt"), &p("A.txt")).await.unwrap());
        }
        // And on Windows the rename itself goes through, keeping the contents.
        #[cfg(windows)]
        {
            here.rename(&p("a.txt"), &p("A.txt")).await.unwrap();
            assert_eq!(here.list(&dir.to_string_lossy()).await.unwrap().iter().map(|e| e.name.clone()).collect::<Vec<_>>(), ["A.txt"]);
            assert_eq!(std::fs::read_to_string(p("A.txt")).unwrap(), "a");
        }
    }

    /// This computer is a backend like a server: its folders list as a server's do, and a tree
    /// copied to it and back, or within it, is the same tree.
    #[tokio::test]
    async fn local_lists_and_copies() {
        let (fs, here) = (tree().await, this_computer());
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let dir = scratch("local-test");
        let at = dir.to_string_lossy().into_owned();
        let src = here.place(&at, "src").unwrap();
        assert_eq!(here.parent(&src), at);
        assert_eq!(here.join(&at, "src"), src);
        copy_tree(&fs, &here, "/src", &src, false, &m).await.unwrap();
        let listed = here.list(&src).await.unwrap();
        let shape: Vec<_> = listed.iter().map(|e| (e.name.as_str(), e.dir, e.link)).collect();
        assert_eq!(shape, [("sub", true, false), ("a.txt", false, false), ("file", false, false)]);
        assert_eq!(listed.iter().filter(|e| !e.dir).map(|e| e.size).collect::<Vec<_>>(), [1, 4]);
        assert!(listed.iter().all(|e| e.secs > 0), "every entry has its time");
        copy_tree(&here, &fs, &src, "/to/back", false, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(held(&fs, "/to/back").await, pairs(&COPIED));
        // Within this computer, and up again to compare.
        let again = here.place(&at, "again").unwrap();
        copy_tree(&here, &here, &src, &again, false, &m).await.unwrap().verdict(String::new()).unwrap();
        copy_tree(&here, &fs, &again, "/to/again", false, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(held(&fs, "/to/again").await, pairs(&COPIED));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no .part file stays");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A Replace into this computer does what it does on a server: a file there is written over (by
    /// a `.part` file renamed onto it at the end), a folder there takes the other's contents in, and
    /// what else it held stays. Keep still puts the new one beside.
    #[tokio::test]
    async fn a_replace_into_this_computer_replaces() {
        let (fs, here) = (tree().await, this_computer());
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let dir = scratch("replace-here-test");
        let at = dir.to_string_lossy().into_owned();
        std::fs::create_dir_all(dir.join("src/sub")).unwrap();
        for (f, text) in [("src/a.txt", "old"), ("src/sub/b", "old"), ("src/mine", "m")] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let src = here.join(&at, "src");
        let said = paste(&fs, &here, "/src", &at, false, Clash::Replace, &m).await.unwrap();
        assert!(said.starts_with(&format!("copied to {src}")), "{said}");
        for (f, text) in [("src/a.txt", "a"), ("src/sub/b", "bb"), ("src/sub/deep/c", "ccc"), ("src/file", "keep"), ("src/mine", "m")] {
            assert_eq!(std::fs::read_to_string(dir.join(f)).unwrap(), text, "{f}");
        }
        let names = |p: PathBuf| std::fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(names(dir.clone()), ["src"], "nothing beside it");
        let mut inside = names(dir.join("src"));
        inside.sort();
        assert_eq!(inside, ["a.txt", "file", "mine", "sub"], "no .part file stays");
        // One file alone, and Keep.
        std::fs::write(dir.join("src/a.txt"), "old").unwrap();
        paste(&fs, &here, "/src/a.txt", &src, false, Clash::Replace, &m).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("src/a.txt")).unwrap(), "a");
        assert!(paste(&fs, &here, "/src", &at, false, Clash::Keep, &m).await.unwrap().starts_with(&format!("copied to {src} (1)")));
        // A link there to a folder elsewhere isn't merged into: nothing goes out of the folder.
        std::fs::create_dir_all(dir.join("linked/src")).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        link_folder(&dir.join("outside"), &dir.join("linked").join("src").join("sub"));
        let said = paste(&fs, &here, "/src", &dir.join("linked").to_string_lossy(), false, Clash::Replace, &m).await.unwrap_err();
        assert!(said.contains("is a link to a folder there"), "{said}");
        assert_eq!(std::fs::read_dir(dir.join("outside")).unwrap().count(), 0);
        assert_eq!(std::fs::read_to_string(dir.join("linked/src/a.txt")).unwrap(), "a", "the rest arrives");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What a server and this computer can do, and the top of this computer's folders.
    #[tokio::test]
    async fn what_each_place_can_do() {
        let (sftp, here) = (tree().await, this_computer());
        assert!(sftp.can(Can::Modes) && sftp.can(Can::Rename) && sftp.can(Can::Links));
        assert_eq!(here.can(Can::Modes), cfg!(unix), "Windows keeps access lists, not modes");
        assert!(here.can(Can::Links) && here.can(Can::Rename) && here.can(Can::EmptyFolders));
        // Above every folder: the drives on Windows, `/` elsewhere; never a path of the folder the app runs in.
        assert_eq!(here.join("", "C:"), if cfg!(windows) { r"C:\" } else { "/C:" });
        assert!(Path::new(&here.join("", "x")).is_absolute() || cfg!(windows));
        assert!(here.place("", "x").is_err());
    }

    /// A link (a junction on Windows) to a folder elsewhere at `at`.
    fn link_folder(to: &Path, at: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).unwrap();
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(at).arg(to).output().unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        }
    }

    /// A link to a folder outside is listed as a link, never walked, and left out of a copy,
    /// wherever the copy goes.
    #[tokio::test]
    async fn local_links_are_not_followed() {
        let here = this_computer();
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let dir = scratch("links-test");
        let bin = Bin(dir.clone());
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        std::fs::write(dir.join("outside/secret"), "s").unwrap();
        std::fs::create_dir_all(dir.join("inside")).unwrap();
        std::fs::write(dir.join("inside/mine"), "m").unwrap();
        // (mklink takes `\` alone.)
        link_folder(&dir.join("outside"), &dir.join("inside").join("out"));
        let inside = dir.join("inside").to_string_lossy().into_owned();
        let listed = here.list(&inside).await.unwrap();
        let out = listed.iter().find(|e| e.name == "out").unwrap();
        assert!(out.link && !out.dir);
        for follow in [false, true] {
            let root = here.stat(&inside, follow).await.unwrap().unwrap();
            let w = walk(&here, &inside, root, follow, &quiet).await.unwrap();
            assert_eq!(w.nodes.len(), 3, "the folder, its file and the link");
            assert!(w.nodes.iter().all(|n| !n.path.contains("secret")));
        }
        let fs = tree().await;
        let r = copy_tree(&here, &fs, &inside, "/to/inside", false, &quiet).await.unwrap();
        assert!(r.verdict("ok".into()).unwrap().contains("1 left out"));
        assert_eq!(held(&fs, "/to/inside").await, pairs(&[("", "/"), ("/mine", "m")]));
        let again = dir.join("again");
        copy_tree(&here, &here, &inside, &again.to_string_lossy(), false, &quiet).await.unwrap();
        assert!(again.join("mine").exists() && std::fs::symlink_metadata(again.join("out")).is_err());
        assert_eq!(std::fs::read(dir.join("outside/secret")).unwrap(), b"s");
        // Deleted, the link goes to the bin as the link, and what it leads to stays.
        let out = dir.join("inside").join("out");
        delete_tree(&here, &out.to_string_lossy(), &quiet).await.unwrap();
        assert!(std::fs::symlink_metadata(&out).is_err(), "the link is gone");
        assert_eq!(std::fs::read(dir.join("outside/secret")).unwrap(), b"s");
        if let Some(held) = bin.held() {
            assert_eq!(held, ["inside/out"]);
        }
        // Taken out of the bin again, it is the link that goes, not what it led to.
        drop(bin);
        assert_eq!(std::fs::read(dir.join("outside/secret")).unwrap(), b"s", "emptying the bin spares it too");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Above `C:\` are the drives, and a path past Windows' old 260 characters lists and copies.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_roots_and_long_paths() {
        let here = this_computer();
        assert!(here.list("").await.unwrap().iter().any(|e| e.name == "C:" && e.dir));
        assert_eq!(here.join("", "C:"), r"C:\");
        assert!(here.list(&here.join("", "C:")).await.unwrap().iter().any(|e| e.dir));
        assert_eq!((here.parent(r"C:\Users"), here.parent(r"C:\")), (r"C:\".to_string(), String::new()));
        assert_eq!((here.parent(r"\\nas\share\x"), here.parent(r"\\nas\share\")), (r"\\nas\share\".to_string(), String::new()));
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let dir = scratch("long-test");
        let deep = (0..6).fold(dir.clone(), |p, i| p.join(format!("{i}{}", "x".repeat(49))));
        assert!(deep.as_os_str().len() > 300);
        std::fs::create_dir_all(&deep).unwrap();
        let sub = here.join(&deep.to_string_lossy(), "sub");
        let fs = tree().await;
        copy_tree(&fs, &here, "/src/sub", &sub, false, &quiet).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(here.list(&sub).await.unwrap().iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["deep", "b"]);
        copy_tree(&here, &fs, &sub, "/to/long", false, &quiet).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(held(&fs, "/to/long").await, pairs(&[("", "/"), ("/b", "bb"), ("/deep", "/"), ("/deep/c", "ccc")]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The recursive jobs on SMB, against a Samba behind an SSH server (so any port will do), with
    /// two shares `files` and `other` the same login writes to:
    /// `XT_SMB_VIA=<user>:<password>@<host>:<port> cargo test smb_folders_live -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn smb_folders_live() {
        let home = crate::ssh::tests::test_home();
        let via = std::env::var("XT_SMB_VIA").expect("set XT_SMB_VIA");
        let (login, at) = via.rsplit_once('@').unwrap();
        let ((user, password), (host, port)) = (login.split_once(':').unwrap(), at.rsplit_once(':').unwrap());
        let (prompter, rx) = Prompter::new();
        let typed = password.to_string();
        std::thread::spawn(move || {
            for req in rx {
                let _ = req.reply.send(match req.title.as_str() {
                    "Unknown host key" => Some((String::new(), false)),
                    "Password" => Some((typed.clone(), false)),
                    _ => None,
                });
            }
        });
        let gw = Endpoint { host: host.into(), port: port.parse().unwrap(), user: user.into(), ..Default::default() };
        let fs = Arc::new(Fs::Smb(Box::new(
            Smb::connect("127.0.0.1", user, &password.into(), Some((gw, prompter))).await.unwrap(),
        )));
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let go = async |path: &str, to: &str, cut, clash| paste(&fs, &fs, path, to, cut, clash, &m).await;
        let names = async |path: &str| fs.list(path).await.unwrap().into_iter().map(|e| e.name).collect::<Vec<_>>();
        let dir = home.join("smb-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("xt/Sub/deep")).unwrap();
        let data: Vec<u8> = (0..5u32 << 20).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        std::fs::write(dir.join("xt/Sub/deep/big.bin"), &data).unwrap();
        std::fs::write(dir.join("xt/a.txt"), "a").unwrap();
        for old in ["/files/xt", "/files/xt (1)", "/other/xt"] {
            if fs.stat(old, false).await.unwrap().is_some() {
                delete_tree(&fs, old, &m).await.unwrap();
            }
        }
        let (here, there) = (this_computer(), fs.clone());
        copy_tree(&here, &there, &dir.join("xt").to_string_lossy(), "/files/xt", false, &m).await.unwrap().verdict(String::new()).unwrap();
        // Beside itself (within the server), into itself whatever the case, and to the other share.
        assert_eq!(go("/files/xt", "/files", false, Clash::Keep).await.unwrap(), "copied to /files/xt (1)");
        assert!(go("/files/xt", "/Files/XT/sub", true, Clash::Keep).await.unwrap_err().contains("itself"));
        go("/files/xt (1)", "/other", true, Clash::Keep).await.unwrap();
        assert!(!names("/files").await.contains(&"xt (1)".to_string()));
        fs.rename("/other/xt (1)", "/other/xt").await.unwrap();
        // Merged into one of its name: a file over a file, a folder into a folder.
        go("/files/xt/a.txt", "/other/xt", true, Clash::Replace).await.unwrap();
        assert_eq!(names("/files/xt").await, ["Sub"]);
        go("/files/xt", "/other", true, Clash::Replace).await.unwrap();
        assert!(!names("/files").await.contains(&"xt".to_string()));
        let back = copy_tree(&there, &here, "/other/xt", &dir.join("back").to_string_lossy(), false, &m).await.unwrap();
        back.verdict(String::new()).unwrap();
        assert!(std::fs::read(dir.join("back/Sub/deep/big.bin")).unwrap() == data, "what came back differs");
        // A whole share never goes; a folder goes with all in it.
        assert!(delete_tree(&fs, "/other", &m).await.unwrap_err().contains("whole share"));
        delete_tree(&fs, "/other/xt", &m).await.unwrap();
        assert!(!names("/other").await.contains(&"xt".to_string()));
        // Links, where the server has some: `latest` and `projects/web/current` lead to `releases`,
        // `projects/web/loop` to `projects`. Neither a delete nor a copy goes through them. (Samba
        // before 4.23 deletes what a link to a file leads to, `readme` here, and won't say which
        // files are links: nothing here can tell.)
        if fs.stat("/files/latest", false).await.unwrap().is_some() {
            let r = copy_tree(&there, &here, "/files/projects", &dir.join("p").to_string_lossy(), false, &m).await.unwrap();
            println!("copied: {:?}", r.verdict(String::new()));
            assert!(!dir.join("p/web/current").exists() && !dir.join("p/web/loop").exists());
            println!("delete the link alone: {:?}", delete_tree(&fs, "/files/latest", &m).await);
            println!("delete the folder: {:?}", delete_tree(&fs, "/files/projects", &m).await);
            assert_eq!(names("/files/releases").await, ["keep.txt", "notes.txt"]);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Against a real Windows host, with the login of its saved RDP session (user from the
    /// session, its saved password, never printed). Writes, reads back, renames and
    /// deletes one file in C:\Windows\Temp:
    /// `XT_SMB_HOST=<host> cargo test smb_live -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn smb_live() {
        let host = std::env::var("XT_SMB_HOST").expect("set XT_SMB_HOST");
        assert!(matches!(crate::config::init_key(), crate::config::KeyState::Ready), "data is locked");
        let store = crate::config::Store::load().unwrap();
        // The session for this host, by name or address; saved passwords are keyed by address.
        let (user, addr, port) = store
            .sessions
            .iter()
            .find_map(|s| match &s.kind {
                crate::config::Kind::Rdp { host: h, port, user, .. }
                    if h.eq_ignore_ascii_case(&host) || s.name.eq_ignore_ascii_case(&host) =>
                {
                    Some((user.clone(), h.clone(), *port))
                }
                _ => None,
            })
            .expect("no saved RDP session named or addressed like XT_SMB_HOST");
        let user = if user.is_empty() { "Administrator".to_string() } else { user };
        let password = crate::config::login(&format!("rdp:{user}@{addr}:{port}"))
            .unwrap()
            .expect("no saved password for that login");
        println!("login: {user}@{host} (saved password)");
        let fs = Fs::Smb(Box::new(Smb::connect(&host, &user, &password, None).await.unwrap()));
        let shares = fs.list("/").await.unwrap();
        println!("shares: {:?}", shares.iter().map(|e| &e.name).collect::<Vec<_>>());
        let root = fs.list("/C$").await.unwrap();
        println!("C$: {} entries, e.g. {:?}", root.len(), root.iter().take(8).map(|e| &e.name).collect::<Vec<_>>());

        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let data: Vec<u8> = (0..8u32 << 20).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        let dir = std::env::temp_dir();
        let (src, back) = (dir.join("xtermium-smb-up.bin"), dir.join("xtermium-smb-down.bin"));
        std::fs::write(&src, &data).unwrap();
        let name = format!("xtermium-smb-test-{}.bin", std::process::id());
        let remote = format!("/C$/Windows/Temp/{name}");
        let t = Instant::now();
        fs.upload(&src, &remote, &quiet).await.unwrap();
        let up = t.elapsed();
        let listed = fs.list("/C$/Windows/Temp").await.unwrap();
        assert!(listed.iter().any(|e| e.name == name && e.size == data.len() as u64), "uploaded file not listed");
        let t = Instant::now();
        fs.download(&remote, &back, &quiet).await.unwrap();
        let down = t.elapsed();
        assert!(std::fs::read(&back).unwrap() == data, "downloaded bytes differ");
        let renamed = format!("{remote}.renamed");
        fs.rename(&remote, &renamed).await.unwrap();
        fs.delete(&renamed, false, false).await.unwrap();
        assert!(!fs.list("/C$/Windows/Temp").await.unwrap().iter().any(|e| e.name.starts_with(&name)), "not deleted");
        let _ = (std::fs::remove_file(src), std::fs::remove_file(back));
        let mbs = |d: Duration| 8.0 / d.as_secs_f64();
        println!("8 MiB up {up:?} ({:.1} MB/s), down {down:?} ({:.1} MB/s); renamed and deleted", mbs(up), mbs(down));
    }
}

/// S3 as a `Fs`, against the in-memory server of `s3::stub`: the shared jobs (copy, move, delete,
/// download) over it, and what only a bucket needs.
#[cfg(test)]
mod s3_tests {
    use super::*;
    use crate::s3::stub::{Store, mem, serve};

    async fn bucket(session_bucket: &str) -> (Arc<Fs>, Store) {
        let (store, handler) = mem();
        let (url, _) = serve(handler).await;
        let s3 = S3::new(&url, "", session_bucket, true, "AKIAFAKEFAKEFAKE".into(), "fake-secret-key".into()).unwrap();
        (Arc::new(Fs::S3(Box::new(s3))), store)
    }

    fn put(store: &Store, keys: &[(&str, &str)]) {
        store.lock().unwrap().extend(keys.iter().map(|(k, v)| (k.to_string(), v.as_bytes().to_vec())));
    }

    fn keys(store: &Store) -> Vec<String> {
        store.lock().unwrap().keys().cloned().collect()
    }

    fn names(all: &[Entry]) -> Vec<(String, bool)> {
        all.iter().map(|e| (e.name.clone(), e.dir)).collect()
    }

    #[tokio::test]
    async fn s3_refuses_a_file_over_the_part_limit_before_sending() {
        let (from, store) = bucket("b").await;
        put(&store, &[("b/big", "x")]);
        let (store, handler) = mem();
        let (url, seen) = serve(handler).await;
        let to = Arc::new(Fs::S3(Box::new(
            S3::new(&url, "", "b", true, "AKIAFAKEFAKEFAKE".into(), "fake-secret-key".into()).unwrap(),
        )));
        let mut e = from.stat("/big", false).await.unwrap().unwrap();
        e.size = 157 << 30;
        let n = Node { parent: 0, depth: 0, path: "/big".into(), e, id: None };
        let (done, total) = Default::default();
        let said = copy_file(&from, &to, &n, "/big", &Meter::new(&done, &total, &|| {}), false).await.unwrap_err();
        assert!(said.contains("156 GB"), "{said}");
        assert!(seen.lock().unwrap().is_empty() && store.lock().unwrap().is_empty());
    }

    /// From a server, the reader only waits while a part is sent: the writer has to hear the stop.
    #[tokio::test(flavor = "multi_thread")]
    async fn s3_a_stop_is_heard_while_a_copy_is_sent() {
        let (from, store) = bucket("b").await;
        put(&store, &[("b/a", "x")]);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (url, _) = serve(move |_| {
            flag.store(true, Relaxed);
            // Off this worker: one asleep may be the one that runs the timers, and the stop would be
            // asked about only after the answer.
            tokio::task::block_in_place(|| std::thread::sleep(Duration::from_secs(3)));
            crate::s3::stub::Reply::ok("")
        })
        .await;
        let to = Arc::new(Fs::S3(Box::new(
            S3::new(&url, "", "b", true, "AKIAFAKEFAKEFAKE".into(), "fake-secret-key".into()).unwrap(),
        )));
        let e = from.stat("/a", false).await.unwrap().unwrap();
        let n = Node { parent: 0, depth: 0, path: "/a".into(), e, id: None };
        let ((done, total), over) = (Default::default(), AtomicBool::new(false));
        let m = Meter::new(&done, &total, &|| {}).until(&stop, &over);
        assert_eq!(copy_file(&from, &to, &n, "/a", &m, false).await, Err(STOPPED.to_string()));
    }

    #[tokio::test]
    async fn s3_lists_buckets_and_folders() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/a/x.txt", "x"), ("b/a/s/y", "yy"), ("b/top", "t")]);
        assert_eq!(names(&fs.list("/").await.unwrap()), [("b".to_string(), true)], "the buckets");
        assert_eq!(names(&fs.list("/b").await.unwrap()), [("a".to_string(), true), ("top".to_string(), false)]);
        assert!(fs.stat("/b/a", false).await.unwrap().unwrap().dir);
        assert_eq!(fs.stat("/b/top", false).await.unwrap().unwrap().size, 1);
        assert!(fs.stat("/b/none", false).await.unwrap().is_none());
        // With the bucket in the session, the path is the key.
        let (fs, store) = bucket("b").await;
        put(&store, &[("b/a/x.txt", "x")]);
        assert_eq!(names(&fs.list("/").await.unwrap()), [("a".to_string(), true)]);
        assert_eq!(fs.stat("/a/x.txt", true).await.unwrap().unwrap().size, 1);
        assert_eq!(fs.cannot().len(), 3, "no links, modes or rename in place");
    }

    /// A long folder is shown a page at a time, and listed whole when a job needs it.
    #[tokio::test]
    async fn s3_pages_a_long_folder() {
        let (fs, store) = bucket("b").await;
        let many: Vec<(String, String)> = (0..2500).map(|i| (format!("b/k{i:04}"), "x".to_string())).collect();
        store.lock().unwrap().extend(many.into_iter().map(|(k, v)| (k, v.into_bytes())));
        let (first, more, _) = fs.page("/", None).await.unwrap();
        assert_eq!((first.len(), first[0].name.as_str()), (1000, "k0000"));
        let (second, more, _) = fs.page("/", more).await.unwrap();
        let (third, last, _) = fs.page("/", more).await.unwrap();
        assert_eq!((second[0].name.as_str(), third.len(), last), ("k1000", 500, None));
        assert_eq!(fs.list("/").await.unwrap().len(), 2500);
    }

    /// Names with a space, a plus, a percent or an accent go up and come back as themselves, and
    /// copy inside the bucket without leaving it.
    #[tokio::test]
    async fn s3_names_round_trip() {
        let (fs, store) = bucket("").await;
        let dir = crate::config::dir().join("s3-names");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let odd = ["a b", "a+b", "a%b", "é", "a&b=c", "x#y"];
        for n in odd {
            std::fs::write(dir.join("src").join(n), n).unwrap();
        }
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let (here, src) = (this_computer(), dir.join("src").to_string_lossy().into_owned());
        copy_tree(&here, &fs, &src, "/b/up", false, &m).await.unwrap().verdict(String::new()).unwrap();
        let mut want: Vec<String> = odd.iter().map(|n| format!("b/up/{n}")).collect();
        want.sort();
        assert_eq!(keys(&store), want, "no marker where there are names");
        let listed = fs.list("/b/up").await.unwrap();
        assert_eq!(listed.len(), odd.len());
        copy_tree(&fs, &fs, "/b/up", "/b/up2", false, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(keys(&store).len(), odd.len() * 2);
        assert_eq!(store.lock().unwrap()["b/up2/a%b"], b"a%b");
        let back = dir.join("back").to_string_lossy().into_owned();
        copy_tree(&fs, &here, "/b/up2", &back, false, &m).await.unwrap().verdict(String::new()).unwrap();
        for n in odd {
            assert_eq!(std::fs::read_to_string(dir.join("back").join(n)).unwrap(), n, "{n}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A move is a copy and then a delete of each object: one that fails leaves every original,
    /// and what was copied is taken away again.
    #[tokio::test]
    async fn s3_moves_by_copy_then_delete() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/src/a", "1"), ("b/src/sub/c", "2"), ("b/src/bad1", "3"), ("b/ok/a", "4"), ("b/ok/sub/c", "5")]);
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let said = move_tree(&fs, "/b/src", "/b/dst", false, &m).await.unwrap_err();
        assert!(said.contains("it broke"), "{said}");
        assert_eq!(keys(&store), ["b/ok/a", "b/ok/sub/c", "b/src/a", "b/src/bad1", "b/src/sub/c"], "all there, and nothing of the copy");
        move_tree(&fs, "/b/ok", "/b/moved", false, &m).await.unwrap();
        assert_eq!(keys(&store), ["b/moved/a", "b/moved/sub/c", "b/src/a", "b/src/bad1", "b/src/sub/c"]);
        assert_eq!(store.lock().unwrap()["b/moved/sub/c"], b"5");
        // The same through the rename job's path: a name that is taken is refused.
        assert!(Job::Rename { to: "/b/moved".into() }.run(&fs, "/b/src", &m).await.unwrap_err().contains("there already"));
        Job::Rename { to: "/b/renamed.txt".into() }.run(&fs, "/b/moved/a", &m).await.unwrap();
        assert!(keys(&store).contains(&"b/renamed.txt".to_string()) && !keys(&store).contains(&"b/moved/a".to_string()));
    }

    /// A folder goes with what is under its prefix and nothing beside it; a bucket never goes.
    #[tokio::test]
    async fn s3_deletes_a_prefix_and_never_a_bucket() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/d/x", "1"), ("b/d/s/y", "2"), ("b/d/", ""), ("b/d2/z", "3"), ("b/top", "4")]);
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        delete_tree(&fs, "/b/d", &m).await.unwrap();
        assert_eq!(keys(&store), ["b/d2/z", "b/top"]);
        for whole in ["/b", "/", "/b/"] {
            assert!(delete_tree(&fs, whole, &m).await.unwrap_err().contains("whole bucket"), "{whole}");
        }
        assert!(move_tree(&fs, "/b", "/c", false, &m).await.is_err());
        let (fs, _) = bucket("b").await;
        assert!(delete_tree(&fs, "/", &m).await.is_err() && Job::Rename { to: "/x".into() }.run(&fs, "/", &m).await.is_err());
        assert_eq!(keys(&store).len(), 2);
    }

    #[tokio::test]
    async fn s3_places_and_new_folders() {
        let (fs, store) = bucket("").await;
        assert_eq!(fs.place("/", "x").unwrap_err(), "open a bucket first");
        assert_eq!(fs.place("/b/d", "x").unwrap(), "/b/d/x");
        for bad in ["", ".", "..", "a/b", "a\nb"] {
            assert!(fs.place("/b", bad).is_err(), "{bad:?}");
        }
        assert!(fs.mkdir("/b", 0).await.is_err() && fs.mkdir("/", 0).await.is_err());
        fs.mkdir("/b/new", 0).await.unwrap();
        assert_eq!(keys(&store), ["b/new/"]);
        // An empty folder lists as a folder, with nothing in it.
        assert_eq!(names(&fs.list("/b").await.unwrap()), [("new".to_string(), true)]);
        assert!(fs.list("/b/new").await.unwrap().is_empty());
        assert!(fs.stat("/b/new", false).await.unwrap().unwrap().dir);
        // A name that would go up is never asked for.
        assert!(fs.stat("/b/a/../x", false).await.is_err());
    }

    /// A download that ends short leaves nothing, and the file that was there stays.
    #[tokio::test]
    async fn s3_a_short_download_leaves_nothing() {
        let (fs, store) = bucket("b").await;
        put(&store, &[("b/short", "0123456789"), ("b/whole", "whole")]);
        let dir = crate::config::dir().join("s3-fetch");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let mine = dir.join("mine.txt");
        std::fs::write(&mine, "mine").unwrap();
        assert!(fs.fetch("/short", &mine, None, &m).await.is_err());
        assert!(fs.fetch("/short", &dir.join("new"), None, &m).await.is_err());
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no .part and no half file");
        fs.fetch("/whole", &mine, None, &m).await.unwrap();
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "whole");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A replace is one put: a stop there costs nothing, so the panel is never told to ask.
    #[tokio::test]
    async fn s3_a_replace_never_asks() {
        let (fs, store) = bucket("b").await;
        put(&store, &[("b/f", "old")]);
        let dir = crate::config::dir().join("s3-over");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("f");
        std::fs::write(&src, "new text").unwrap();
        let (done, total) = Default::default();
        let (stop, over) = (AtomicBool::new(false), AtomicBool::new(false));
        let said = AtomicBool::new(false);
        let tick = || {
            said.fetch_or(over.load(Relaxed), Relaxed);
        };
        let m = Meter::new(&done, &total, &tick).until(&stop, &over);
        fs.over("/f", &Fs::Local, &src.to_string_lossy(), 0, &m, true).await.unwrap();
        assert!(!said.load(Relaxed) && !over.load(Relaxed));
        assert_eq!(store.lock().unwrap()["b/f"], b"new text");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file that is shorter or longer by the end than it was when it was opened is an error, so
    /// the object isn't taken for whole.
    #[tokio::test]
    async fn s3_a_changed_source_is_refused() {
        for (data, size, ok) in [(&b"abcde"[..], 5, true), (&b"abc"[..], 5, false), (&b"abcdefg"[..], 5, false), (&b""[..], 0, true), (&b"x"[..], 0, false)] {
            let mut got = vec![];
            let r = Whole::new(data, size).read_to_end(&mut got).await;
            assert_eq!(r.is_ok(), ok, "{data:?} of {size}");
            if ok {
                assert_eq!(got, data);
            }
        }
    }

    fn quiet() -> (AtomicU64, AtomicU64) {
        Default::default()
    }

    /// A folder goes with every key under its exact prefix, the ones the folder view can't show too;
    /// the folder beside it with a longer name stays; a stop leaves everything.
    #[tokio::test]
    async fn s3_deletes_every_key_under_the_exact_prefix() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/site/a", "1"), ("b/site//b", "2"), ("b/site/x/y", "3"), ("b/site/", ""), ("b/site/s/", ""), ("b/site2/z", "4"), ("b/site2//w", "5"), ("b/top", "6")]);
        let (done, total) = quiet();
        let (stop, over) = (AtomicBool::new(true), AtomicBool::new(false));
        let stopped = Meter::new(&done, &total, &|| {}).until(&stop, &over);
        assert_eq!(delete_tree(&fs, "/b/site", &stopped).await.unwrap_err(), STOPPED);
        assert_eq!(keys(&store).len(), 8, "a stop leaves everything");
        let m = Meter::new(&done, &total, &|| {});
        delete_tree(&fs, "/b/site", &m).await.unwrap();
        assert_eq!(keys(&store), ["b/site2//w", "b/site2/z", "b/top"]);
        assert_eq!(total.load(Relaxed), 5, "the count is of the keys, not of what the view showed");
    }

    /// A folder that holds a name the view can't show is refused by a copy, a download, a move and a
    /// rename before anything is written or deleted, naming the name; the list says how many it left out.
    #[tokio::test]
    async fn s3_refuses_to_copy_or_move_what_hides_names() {
        let (fs, store) = bucket("").await;
        let dir = crate::config::dir().join("s3-hidden");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let here = this_computer();
        let (done, total) = quiet();
        let m = Meter::new(&done, &total, &|| {});
        for odd in ["b/c//b", "b/c/../b", "b/c/./b"] {
            put(&store, &[("b/c/a", "1"), (odd, "2")]);
            let before = keys(&store);
            let down = dir.join("out").to_string_lossy().into_owned();
            let said = copy_tree(&fs, &here, "/b/c", &down, false, &m).await.err().unwrap();
            assert!(said.contains(&odd[2..]) && said.contains("was left as it is"), "{said}");
            assert!(!dir.join("out").exists(), "nothing was written");
            assert!(copy_tree(&fs, &fs, "/b/c", "/b/copy", false, &m).await.is_err());
            assert!(move_tree(&fs, "/b/c", "/b/moved", false, &m).await.unwrap_err().contains(&odd[2..]));
            assert!(Job::Rename { to: "/b/renamed".into() }.run(&fs, "/b/c", &m).await.is_err());
            assert_eq!(keys(&store), before, "nothing was written or deleted: {odd}");
            store.lock().unwrap().remove(odd);
        }
        // The view counts what it leaves out.
        put(&store, &[("b/c/a", "1"), ("b/c//b", "2"), ("b/c/../b", "3")]);
        let (shown, _, hidden) = fs.page("/b/c", None).await.unwrap();
        assert_eq!((names(&shown), hidden), ([("a".to_string(), false)].to_vec(), 2));
        let (top, _, hidden) = fs.page("/b", None).await.unwrap();
        assert_eq!((names(&top), hidden), ([("c".to_string(), true)].to_vec(), 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file `site` beside a folder `site/`: any action on the name is refused, and nothing is done;
    /// the folder is browsed, and what is inside is acted on as usual.
    #[tokio::test]
    async fn s3_a_file_and_a_folder_of_one_name_are_never_mixed_up() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/site", "file"), ("b/site/x", "1"), ("b/site2/y", "2")]);
        let before = keys(&store);
        let (done, total) = quiet();
        let m = Meter::new(&done, &total, &|| {});
        let dir = crate::config::dir().join("s3-same");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let down = dir.join("out").to_string_lossy().into_owned();
        let both = |e: String| e.contains("both called site") && e.contains("nothing was done");
        assert!(both(delete_tree(&fs, "/b/site", &m).await.unwrap_err()));
        assert!(both(move_tree(&fs, "/b/site", "/b/moved", false, &m).await.unwrap_err()));
        assert!(both(Job::Rename { to: "/b/renamed".into() }.run(&fs, "/b/site", &m).await.unwrap_err()));
        assert!(both(copy_tree(&fs, &this_computer(), "/b/site", &down, false, &m).await.err().unwrap()));
        assert!(both(copy_tree(&fs, &fs, "/b/site", "/b/copy", false, &m).await.err().unwrap()));
        assert!(both(fs.stat_root("/b/site", true).await.err().unwrap()));
        assert!(!dir.join("out").exists());
        assert_eq!(keys(&store), before, "nothing was done");
        // The list shows the folder, and says one name is left out.
        let (shown, _, hidden) = fs.page("/b", None).await.unwrap();
        assert_eq!((names(&shown), hidden), ([("site".to_string(), true), ("site2".to_string(), true)].to_vec(), 1));
        // Inside, as usual.
        assert_eq!(names(&fs.list("/b/site").await.unwrap()), [("x".to_string(), false)]);
        delete_tree(&fs, "/b/site/x", &m).await.unwrap();
        assert_eq!(keys(&store), ["b/site", "b/site2/y"]);
        // Alone, each is itself.
        delete_tree(&fs, "/b/site", &m).await.unwrap();
        assert_eq!(keys(&store), ["b/site2/y"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder holding both `x` and `x/…` goes whole; copied or moved, it is refused and nothing is lost.
    #[tokio::test]
    async fn s3_a_folder_holding_x_and_x_slash_goes_whole_or_not_at_all() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/d/x", "file"), ("b/d/x/y", "1"), ("b/d/z", "2")]);
        let before = keys(&store);
        let (done, total) = quiet();
        let m = Meter::new(&done, &total, &|| {});
        let said = copy_tree(&fs, &fs, "/b/d", "/b/copy", false, &m).await.err().unwrap();
        assert!(said.contains("d/x") && said.contains("a file and a folder"), "{said}");
        assert!(move_tree(&fs, "/b/d", "/b/moved", false, &m).await.unwrap_err().contains("d/x"));
        assert_eq!(keys(&store), before);
        delete_tree(&fs, "/b/d", &m).await.unwrap();
        assert!(keys(&store).is_empty(), "{:?}", keys(&store));
    }

    const BOTH: &str = "both called";

    /// What a copy says of a refusal: its own error, or the one it names in its verdict.
    fn told(r: Result<Copied, String>) -> String {
        match r {
            Err(e) => e,
            Ok(c) => c.verdict(String::new()).unwrap_err(),
        }
    }

    /// A Replace, a Keep both, a move and a rename onto a name that is a file and a folder at once write
    /// nothing, with the plain message; the one in a merged folder is counted and named, the rest copied.
    #[tokio::test]
    async fn s3_never_writes_onto_a_name_that_is_a_file_and_a_folder() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/site", "file"), ("b/site/x", "1"), ("b/src/a", "a"), ("b/one", "one"), ("b/m/site", "mf"), ("b/m/site/z", "mz"), ("b/m/keep", "k")]);
        let before = keys(&store);
        let dir = crate::config::dir().join("s3-dest");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("up/site")).unwrap();
        std::fs::write(dir.join("up/site/in"), "in").unwrap();
        std::fs::write(dir.join("up/fresh"), "fresh").unwrap();
        std::fs::write(dir.join("f.txt"), "f").unwrap();
        let (done, total) = quiet();
        let m = Meter::new(&done, &total, &|| {});
        let here = this_computer();
        let from = dir.join("f.txt").to_string_lossy().into_owned();
        // Replace and Keep both: refused where the name is looked for.
        for clash in [Clash::Replace, Clash::Keep] {
            assert!(place_top(&fs, "/b", "site", clash).await.unwrap_err().contains(BOTH), "{}", clash == Clash::Replace);
        }
        // Upload, paste, drag and F5 are copy_tree onto the name; a move and a rename are move_tree.
        assert!(told(copy_tree(&here, &fs, &from, "/b/site", true, &m).await).contains(BOTH));
        assert!(told(copy_tree(&fs, &fs, "/b/one", "/b/site", true, &m).await).contains(BOTH));
        assert!(move_tree(&fs, "/b/one", "/b/site", true, &m).await.unwrap_err().contains(BOTH));
        assert!(Job::Rename { to: "/b/site".into() }.run(&fs, "/b/one", &m).await.unwrap_err().contains(BOTH));
        assert_eq!(keys(&store).len(), before.len());
        std::fs::remove_dir_all(dir.join("up/site")).unwrap();
        assert!(store.lock().unwrap().contains_key("b/site") && store.lock().unwrap()["b/site"] == b"file");
        // A merged folder: the child that is both is refused, counted and named; the others are copied.
        std::fs::create_dir_all(dir.join("up/site")).unwrap();
        std::fs::write(dir.join("up/site/in"), "in").unwrap();
        let up = dir.join("up").to_string_lossy().into_owned();
        let r = copy_tree(&here, &fs, &up, "/b/m", true, &m).await.unwrap();
        let said = r.verdict(String::new()).unwrap_err();
        assert!(said.contains(BOTH) && said.contains("site"), "{said}");
        assert_eq!(store.lock().unwrap()["b/m/fresh"], b"fresh", "the others are copied");
        assert_eq!(store.lock().unwrap()["b/m/site"], b"mf", "nothing was written to the name");
        assert!(!keys(&store).contains(&"b/m/site/in".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Writing a file to a name that is only a folder, or a folder to a name that is only a file, is refused.
    #[tokio::test]
    async fn s3_never_makes_the_mix() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/dironly/k", "k"), ("b/fileonly", "f"), ("b/src/a", "a"), ("b/site", "file"), ("b/site/x", "1")]);
        let dir = crate::config::dir().join("s3-mix");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("folder/in"), "in").unwrap();
        std::fs::write(dir.join("file.txt"), "t").unwrap();
        let (done, total) = quiet();
        let m = Meter::new(&done, &total, &|| {});
        let here = this_computer();
        let (file, folder) = (dir.join("file.txt").to_string_lossy().into_owned(), dir.join("folder").to_string_lossy().into_owned());
        assert!(told(copy_tree(&here, &fs, &file, "/b/dironly", true, &m).await).contains("folder there"));
        assert!(told(copy_tree(&here, &fs, &folder, "/b/fileonly", true, &m).await).contains("file there"));
        assert!(move_tree(&fs, "/b/src", "/b/fileonly", true, &m).await.unwrap_err().contains("file"));
        // A new folder where a file is: refused, whether the name is only a file or both.
        for name in ["/b/fileonly", "/b/site"] {
            assert!(fs.mkdir(name, 0).await.unwrap_err().contains("file"), "{name}");
        }
        assert!(!keys(&store).contains(&"b/fileonly/".to_string()) && !keys(&store).contains(&"b/site/".to_string()));
        fs.mkdir("/b/fresh", 0).await.unwrap();
        assert!(keys(&store).contains(&"b/fresh/".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What the page is told before it asks: a name that is a file and a folder gives no Replace question.
    #[tokio::test]
    async fn s3_clashes_are_told_before_the_question() {
        let (fs, store) = bucket("").await;
        put(&store, &[("b/site", "file"), ("b/site/x", "1"), ("b/one", "o"), ("b/dir/k", "k")]);
        let paths = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(clashing(&fs, "/b", &paths(&["/e/one", "/e/new", "/e/dir"]), false).await.unwrap(), ["one", "dir"]);
        let said = clashing(&fs, "/b", &paths(&["/e/new", "/e/site"]), false).await.unwrap_err();
        assert!(said.contains("both called site"), "{said}");
        // Names from this computer are the same, written the way this system writes a path.
        let mine = if cfg!(windows) { "C:\\x\\site" } else { "/x/site" };
        let said = clashing(&fs, "/b", &paths(&[mine]), true).await.unwrap_err();
        assert!(said.contains("both called site"), "{said}");
        assert_eq!(clashing(&fs, "/b", &paths(&[mine.replace("site", "one").as_str()]), true).await.unwrap(), ["one"]);
    }

    /// A merge looks at one listing of the folder it writes into, not at each file.
    #[tokio::test]
    async fn s3_a_merge_looks_at_a_listing_not_at_each_file() {
        let (store, handler) = mem();
        let counted = Arc::new(Mutex::new(0usize));
        let c = counted.clone();
        let (url, _) = serve(move |r| {
            if r.method == "GET" && r.has("list-type") {
                *c.lock().unwrap() += 1;
            }
            handler(r)
        })
        .await;
        let fs = Arc::new(Fs::S3(Box::new(S3::new(&url, "", "", true, "AKIAFAKEFAKEFAKE".into(), "fake-secret-key".into()).unwrap())));
        put(&store, &[("b/m/keep", "k"), ("b/m/f07.txt", "old")]);
        let dir = crate::config::dir().join("s3-merge");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..30 {
            std::fs::write(dir.join(format!("f{i:02}.txt")), format!("new{i}")).unwrap();
        }
        let (done, total) = quiet();
        let m = Meter::new(&done, &total, &|| {});
        copy_tree(&this_computer(), &fs, &dir.to_string_lossy(), "/b/m", true, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(store.lock().unwrap()["b/m/f07.txt"], b"new7");
        assert_eq!(keys(&store).len(), 31);
        assert!(*counted.lock().unwrap() <= 3, "{} listings for 30 files", counted.lock().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The shared set against a real server (MinIO, Garage): upload with a part of 16 MB, copy, move,
    /// delete, download back, a stopped upload that leaves the old object, a wrong secret.
    /// `XT_S3=<key>:<secret>@<endpoint>/<bucket> cargo test s3_live -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn s3_live() {
        let env = std::env::var("XT_S3").expect("set XT_S3");
        let (key, rest) = env.split_once(':').unwrap();
        let (secret, at) = rest.split_once('@').unwrap();
        let (endpoint, bucket) = at.rsplit_once('/').unwrap();
        let open = |bucket: &str, secret: &str| Arc::new(Fs::S3(Box::new(S3::new(endpoint, "garage", bucket, true, key.into(), secret.into()).unwrap())));
        // A wrong secret is told, and a key that isn't asked for is a mistake the server names.
        let wrong = S3::new(endpoint, "garage", bucket, true, key.into(), "not-the-secret".into()).unwrap();
        println!("wrong secret: {:?}", wrong.check().await);
        assert!(wrong.check().await.is_err() && wrong.refused());
        let fs = open("", secret);
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        assert!(names(&fs.list("/").await.unwrap()).contains(&(bucket.to_string(), true)));
        let top = format!("/{bucket}/xt-live");
        if fs.stat(&top, false).await.unwrap().is_some() {
            delete_tree(&fs, &top, &m).await.unwrap();
        }
        let dir = crate::config::dir().join("s3-live");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/Sub/deep")).unwrap();
        let data = |n: usize| (0..n as u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect::<Vec<u8>>();
        let big = data(20 << 20);
        std::fs::write(dir.join("src/Sub/deep/big.bin"), &big).unwrap();
        for n in ["a b", "a+b", "a%b", "é", "a&b=c"] {
            std::fs::write(dir.join("src").join(n), n).unwrap();
        }
        let (here, src) = (this_computer(), dir.join("src").to_string_lossy().into_owned());
        let up = format!("{top}/up");
        copy_tree(&here, &fs, &src, &up, false, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(fs.stat(&format!("{up}/Sub/deep/big.bin"), false).await.unwrap().unwrap().size, big.len() as u64);
        // Copied inside, moved, and downloaded back whole.
        copy_tree(&fs, &fs, &up, &format!("{top}/copy"), false, &m).await.unwrap().verdict(String::new()).unwrap();
        move_tree(&fs, &format!("{top}/copy"), &format!("{top}/moved"), false, &m).await.unwrap();
        assert!(fs.stat(&format!("{top}/copy"), false).await.unwrap().is_none());
        let back = dir.join("back").to_string_lossy().into_owned();
        copy_tree(&fs, &here, &format!("{top}/moved"), &back, false, &m).await.unwrap().verdict(String::new()).unwrap();
        assert!(std::fs::read(dir.join("back/Sub/deep/big.bin")).unwrap() == big, "what came back differs");
        for n in ["a b", "a+b", "a%b", "é", "a&b=c"] {
            assert_eq!(std::fs::read_to_string(dir.join("back").join(n)).unwrap(), n);
        }
        // An empty folder, a folder under a session with the bucket in it, and a delete of a prefix.
        fs.mkdir(&format!("{top}/empty"), 0).await.unwrap();
        assert!(fs.list(&format!("{top}/empty")).await.unwrap().is_empty() && names(&fs.list(&top).await.unwrap()).contains(&("empty".to_string(), true)));
        let inside = open(bucket, secret);
        assert!(names(&inside.list("/xt-live").await.unwrap()).contains(&("up".to_string(), true)));
        // A replace stopped in the middle leaves the old object, and no parts.
        let stopped = format!("{top}/stopped.bin");
        copy_tree(&here, &fs, &dir.join("src/a b").to_string_lossy(), &stopped, false, &m).await.unwrap().verdict(String::new()).unwrap();
        let huge = dir.join("huge.bin");
        std::fs::write(&huge, data(96 << 20)).unwrap();
        let (stop, over) = (Arc::new(AtomicBool::new(false)), AtomicBool::new(false));
        let flag = stop.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            flag.store(true, Relaxed);
        });
        let (done2, total2) = Default::default();
        let m2 = Meter::new(&done2, &total2, &|| {}).until(&stop, &over);
        let r = copy_tree(&here, &fs, &huge.to_string_lossy(), &stopped, true, &m2).await.unwrap();
        println!("stopped: {:?}, after {} bytes", r.verdict(String::new()), done2.load(Relaxed));
        assert!(stop.load(Relaxed) && done2.load(Relaxed) < 96 << 20, "the stop came in time");
        assert_eq!(fs.stat(&stopped, false).await.unwrap().unwrap().size, "a b".len() as u64, "the old object stays");
        // Names the folder view can't show: counted, refused by a copy, taken by a delete; the
        // folder beside it with a longer name stays; a stop in the middle leaves the rest.
        let Fs::S3(raw) = &*fs else { unreachable!() };
        let put = async |key: &str| raw.put(bucket, key, &b"x"[..], &|_| Ok(())).await.unwrap();
        for k in ["xt-live/odd/a", "xt-live/odd//b", "xt-live/odd/c//d", "xt-live/odd2/keep"] {
            put(k).await;
        }
        let (shown, _, hidden) = fs.page(&format!("{top}/odd/c"), None).await.unwrap();
        println!("odd/c shows {} and leaves out {hidden}", shown.len());
        assert_eq!((shown.len(), hidden), (0, 1));
        let said = copy_tree(&fs, &here, &format!("{top}/odd"), &dir.join("odd").to_string_lossy(), false, &m).await.err().unwrap();
        println!("copy of odd: {said}");
        assert!(said.contains("odd//b") && !dir.join("odd").exists());
        delete_tree(&fs, &format!("{top}/odd"), &m).await.unwrap();
        assert!(raw.keys_under(bucket, "xt-live/odd/", 100, &|| Ok(())).await.unwrap().is_empty(), "every key under the prefix went");
        assert_eq!(raw.keys_under(bucket, "xt-live/odd2/", 100, &|| Ok(())).await.unwrap(), ["xt-live/odd2/keep"]);
        for i in 0..400 {
            put(&format!("xt-live/many/k{i:03}")).await;
        }
        let (stop2, over2) = (Arc::new(AtomicBool::new(false)), AtomicBool::new(false));
        let flag2 = stop2.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            flag2.store(true, Relaxed);
        });
        let (d3, t3) = Default::default();
        let m3 = Meter::new(&d3, &t3, &|| {}).until(&stop2, &over2);
        let said = delete_tree(&fs, &format!("{top}/many"), &m3).await.unwrap_err();
        let left = raw.keys_under(bucket, "xt-live/many/", 1000, &|| Ok(())).await.unwrap().len();
        println!("stopped delete: {said}, {left} of 400 left");
        assert!(said == STOPPED && left > 0 && left < 400);
        // A file and a folder of one name: nothing is done to either.
        put("xt-live/same").await;
        put("xt-live/same/in").await;
        let said = delete_tree(&fs, &format!("{top}/same"), &m).await.unwrap_err();
        println!("same name: {said}");
        assert!(said.contains("both called same"));
        // A Replace onto that name writes nothing either (the file that was there is still the one byte it was).
        let said = told(copy_tree(&here, &fs, &dir.join("src/a b").to_string_lossy(), &format!("{top}/same"), true, &m).await);
        println!("replace onto it: {said}");
        assert!(said.contains("both called same"));
        assert_eq!(raw.head(bucket, "xt-live/same").await.unwrap().unwrap().size, 1);
        assert!(place_top(&fs, &top, "same", Clash::Keep).await.is_err());
        assert!(raw.head(bucket, "xt-live/same").await.unwrap().is_some() && raw.head(bucket, "xt-live/same/in").await.unwrap().is_some());
        delete_tree(&fs, &top, &m).await.unwrap();
        assert!(fs.stat(&top, false).await.unwrap().is_none());
        assert!(delete_tree(&fs, &format!("/{bucket}"), &m).await.is_err(), "a bucket never goes");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// FTP as a `Fs`: what it can't do, and a live run against a server (`ftp_live`, ignored).
#[cfg(test)]
mod ftp_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn ftp_has_no_modes_or_links_and_refuses_odd_names() {
        let f = Fs::Ftp(Box::new(Ftp::new("h", 21, FtpTls::Explicit, "u", "".into()).unwrap()));
        assert!(!f.can(Can::Modes) && !f.can(Can::Links) && f.can(Can::Rename) && f.can(Can::EmptyFolders));
        assert_eq!(f.cannot(), [Can::Links, Can::Modes]);
        assert_eq!(f.place("/a", "x y").unwrap(), "/a/x y");
        for bad in ["", ".", "..", "a/b", "a\\b", "a\r\nDELE b", "a\0b"] {
            assert!(f.place("/a", bad).is_err(), "{bad:?}");
        }
        assert!(not_a_share(&f, "/").is_err() && not_a_share(&f, "/a").is_ok());
    }

    async fn on_stub(o: crate::ftp::tests::Opts) -> Arc<Fs> {
        use crate::ftp::tests::{answers, ftp, stub};
        let s = stub(o).await;
        let (p, _) = answers(vec![true]);
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        Arc::new(Fs::Ftp(Box::new(f)))
    }

    #[tokio::test]
    async fn a_replace_says_where_the_old_file_is_when_it_cannot_put_it_back() {
        use std::sync::atomic::AtomicUsize;
        // Worked, but the old file wouldn't go: said, with where it is.
        let fs = on_stub(crate::ftp::tests::Opts { dele_fails: true, ..Default::default() }).await;
        let e = fs.rename_over("/a", "/b").await.unwrap_err();
        assert!(e.contains("/b was replaced") && e.contains("left as /b.xtermium-old"), "{e}");
        // The rename fails and the old file goes back: only the rename's own failure.
        let fs = on_stub(crate::ftp::tests::Opts { rnto_b_fails: Arc::new(AtomicUsize::new(1)), ..Default::default() }).await;
        assert_eq!(fs.rename_over("/a", "/b").await.unwrap_err(), "Rename failed.");
        // The rename fails and the old file can't go back: where it is now.
        let fs = on_stub(crate::ftp::tests::Opts { rnto_b_fails: Arc::new(AtomicUsize::new(9)), ..Default::default() }).await;
        let e = fs.rename_over("/a", "/b").await.unwrap_err();
        assert!(e.contains("couldn't be put back") && e.contains("it is now /b.xtermium-old"), "{e}");
        // A name taken by an earlier aside file is never used.
        let fs = on_stub(crate::ftp::tests::Opts { list_lines: vec!["-rw-r--r-- 1 u g 7 Jan  5 12:01 b.xtermium-old".into()], ..Default::default() }).await;
        assert!(fs.rename_over("/a", "/b").await.unwrap());
        let fs = on_stub(crate::ftp::tests::Opts { list_lines: vec!["-rw-r--r-- 1 u g 7 Jan  5 12:01 b.xtermium-old".into()], dele_fails: true, ..Default::default() }).await;
        assert!(fs.rename_over("/a", "/b").await.unwrap_err().contains("left as /b.xtermium-old1"));
    }

    /// Two files of one FTP column: `a.bin` is read, `b.bin` is written over.
    async fn column_with(retr_len: usize, pause: u64, stored: &Arc<AtomicUsize>) -> Arc<Fs> {
        let size = retr_len;
        let lines = vec![format!("-rw-r--r-- 1 u g {size} Jan  5 12:01 a.bin"), format!("-rw-r--r-- 1 u g {size} Jan  5 12:01 b.bin")];
        on_stub(crate::ftp::tests::Opts { list_lines: lines, retr_len, retr_pause: Duration::from_millis(pause), stored: stored.clone(), ..Default::default() }).await
    }

    /// What of a copy inside one column is left in this run's folder for passing data.
    fn left_in_temp() -> Vec<String> {
        let dir = crate::config::temp().unwrap();
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("copy-")).collect()
    }

    /// One connection can't read a file while it writes another: a copy inside one column (a job of
    /// the Transfers list, which queues for the connection as long as it takes) hung for good over about 1 MiB.
    #[tokio::test]
    async fn ftp_a_copy_inside_one_column_goes_by_a_file_ends_and_can_be_stopped() {
        let stored = Arc::new(AtomicUsize::new(0));
        let big = 3 << 20;
        let fs = column_with(big, 0, &stored).await;
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let r = crate::ftp::JOB.scope(true, tokio::time::timeout(Duration::from_secs(20), copy_tree(&fs, &fs, "/a.bin", "/b.bin", true, &m))).await;
        let r = r.expect("the copy hung").unwrap();
        assert_eq!(r.verdict("ok".into()).unwrap(), "ok");
        assert_eq!(stored.load(Relaxed), big);
        // The bar counts the file twice (down, then up), and ends full.
        assert_eq!((done.load(Relaxed), total.load(Relaxed)), (2 * big as u64, 2 * big as u64));
        assert!(left_in_temp().is_empty(), "{:?}", left_in_temp());

        // A Stop during the download of such a copy gets in; nothing was written to the old file, so no
        // question. (One test: both look at the same folder for what is left.)
        let stored = Arc::new(AtomicUsize::new(0));
        let fs = column_with(8 << 20, 20, &stored).await;
        let (stop, over) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (flag, seen) = (stop.clone(), over.clone());
        let watcher = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let asked = seen.load(Relaxed);
            flag.store(true, Relaxed);
            asked
        });
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {}).until(&stop, &over);
        let r = crate::ftp::JOB.scope(true, tokio::time::timeout(Duration::from_secs(20), copy_tree(&fs, &fs, "/a.bin", "/b.bin", true, &m))).await;
        let r = r.expect("a stop didn't get in").unwrap();
        assert_eq!(r.verdict("ok".into()).unwrap_err(), STOPPED);
        assert!(!watcher.await.unwrap(), "nothing was being written over the old file yet");
        assert_eq!(stored.load(Relaxed), 0);
        assert!(done.load(Relaxed) < 8 << 20);
        assert!(left_in_temp().is_empty(), "{:?}", left_in_temp());
        // The connection is in step after it.
        assert_eq!(fs.list("/").await.unwrap().len(), 2);
    }

    /// The server finds `raw` for `Raw`, and tells the cases apart: what goes into `Raw` goes into `raw`.
    #[tokio::test]
    async fn ftp_a_merge_uses_the_folder_name_that_is_there() {
        let lines = ["proj", "raw"].map(|n| format!("drwxr-xr-x 2 u g 4096 Jan  5 12:01 {n}")).to_vec();
        let fs = on_stub(crate::ftp::tests::Opts {
            list_lines: lines,
            cwd_refuses: vec!["/up/proj/Raw".into()],
            ..Default::default()
        })
        .await;
        let dir = crate::config::temp().unwrap().join("ftp-case-test");
        std::fs::create_dir_all(dir.join("Raw")).unwrap();
        std::fs::write(dir.join("Raw/a.jpg"), "").unwrap();
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let r = copy_tree(&this_computer(), &fs, &dir.to_string_lossy(), "/up/proj", true, &m).await.unwrap();
        assert_eq!(r.verdict("ok".into()).unwrap(), "ok");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Nobody is asked about a file inside a merged folder: `Readme` does not go over `README`.
    #[tokio::test]
    async fn ftp_a_merge_leaves_a_file_of_another_case_alone() {
        use crate::ftp::tests::{answers, ftp, stub};
        let lines =
            vec!["drwxr-xr-x 2 u g 4096 Jan  5 12:01 proj".into(), "-rw-r--r-- 1 u g 5 Jan  5 12:01 README".into()];
        let s = stub(crate::ftp::tests::Opts { list_lines: lines, ..Default::default() }).await;
        let f = ftp(&s, FtpTls::None);
        f.start(&answers(vec![true]).0).await.unwrap();
        let fs = Arc::new(Fs::Ftp(Box::new(f)));
        let dir = crate::config::temp().unwrap().join("ftp-case-file-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Readme"), "").unwrap();
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        // (The stub keeps nothing, so how the copy ends says nothing: what was asked of it does.)
        let _ = copy_tree(&this_computer(), &fs, &dir.to_string_lossy(), "/up/proj", true, &m).await.unwrap();
        assert_eq!((s.said("STOR /up/proj/Readme"), s.said("STOR /up/proj/README")), (1, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn ftp_a_name_that_differs_by_case_is_asked_about() {
        let fs = on_stub(crate::ftp::tests::Opts {
            list_lines: vec!["-rw-r--r-- 1 u g 5 Jan  5 12:01 report.txt".into()],
            ..Default::default()
        })
        .await;
        assert_eq!(
            clashing(&fs, "/", &["/here/Report.txt".into(), "/here/new".into()], false).await.unwrap(),
            ["Report.txt"]
        );
    }

    /// A file found under a name that differs only by case is a clash, never the same file unchanged.
    #[tokio::test]
    async fn ftp_a_case_only_match_is_not_the_same_file() {
        let fs = on_stub(crate::ftp::tests::Opts { list_lines: vec!["-rw-r--r-- 1 u g 5 Jan  5 12:01 FILE.txt".into()], ..Default::default() }).await;
        let found = fs.stat("/file.txt", true).await.unwrap().unwrap();
        assert_eq!(found.name, "FILE.txt", "the name the server found, not the one asked for");
        let from = this_computer();
        let e = Entry { name: "file.txt".into(), size: 5, secs: 7, ..Default::default() };
        let like = |name: &str| Entry { name: name.into(), size: 5, secs: 7, ..Default::default() };
        assert!(!same_file(&from, &fs, "file.txt", &e, "/file.txt", &like("FILE.txt")).await, "a case-only match goes on being a clash");
        assert!(same_file(&from, &fs, "file.txt", &e, "/file.txt", &like("file.txt")).await, "the exact name, size and time are the same file");
        assert!(!same_file(&from, &fs, "file.txt", &e, "/file.txt", &Entry { size: 6, ..like("file.txt") }).await);
    }

    /// With the same server at both ends, `/a/File.txt` onto `/a/file.txt` is one file on a server that
    /// ignores case: read and written at once, it would be lost.
    #[tokio::test]
    async fn ftp_one_server_that_ignores_case_has_one_file_under_two_cases() {
        let one = |user: &str| {
            Arc::new(Fs::Ftp(Box::new(Ftp::new("Same.example", 21, FtpTls::Explicit, user, "".into()).unwrap())))
        };
        let (a, b) = (one("x"), one("y"));
        let e = Entry { name: "File.txt".into(), size: 5, ..Default::default() };
        let like = |name: &str| Entry { name: name.into(), size: 5, ..Default::default() };
        // The server found the old name under the one asked for: the same file, by one login or two.
        assert!(same_file(&a, &a, "/a/File.txt", &e, "/a/file.txt", &like("File.txt")).await);
        assert!(same_file(&a, &b, "/a/File.txt", &e, "/a/file.txt", &like("File.txt")).await);
        // A folder that differs by case, the name the same: the same file too.
        assert!(same_file(&a, &b, "/A/x", &e, "/a/x", &like("x")).await);
        assert!(same_file(&a, &a, "/A/x", &e, "/a/x", &like("x")).await);
        // Nothing says the server tells the cases apart, so listing both names changes nothing.
        assert!(same_file(&a, &a, "/a/File.txt", &e, "/a/file.txt", &like("file.txt")).await);
        // Other folders or names stay other files.
        assert!(!same_file(&a, &a, "/a/File.txt", &e, "/b/file.txt", &like("File.txt")).await);
        // Another server: size and time decide (unknown time tells nothing).
        let other =
            Arc::new(Fs::Ftp(Box::new(Ftp::new("Other.example", 21, FtpTls::Explicit, "x", "".into()).unwrap())));
        assert!(!same_file(&a, &other, "/a/File.txt", &e, "/a/file.txt", &like("File.txt")).await);
    }

    /// On an FTP server that ignores case, `File.txt` to `file.txt` is the file itself under another case.
    #[tokio::test]
    async fn ftp_a_rename_of_case_alone_is_the_file_itself_unless_another_has_the_name() {
        let one = |lines: &[&str]| on_stub(crate::ftp::tests::Opts { list_lines: lines.iter().map(|l| format!("-rw-r--r-- 1 u g 5 Jan  5 12:01 {l}")).collect(), ..Default::default() });
        let fs = one(&["File.txt"]).await;
        assert!(only_case_changes(&fs, "/File.txt", "/file.txt").await.unwrap());
        assert!(!only_case_changes(&fs, "/File.txt", "/Other.txt").await.unwrap());
        assert!(!only_case_changes(&fs, "/File.txt", "/sub/file.txt").await.unwrap());
        // A server that tells the cases apart, with both there: the other one is in the way.
        let fs = one(&["File.txt", "file.txt"]).await;
        assert!(!only_case_changes(&fs, "/File.txt", "/file.txt").await.unwrap());
    }

    #[test]
    fn two_columns_on_one_ftp_server_are_told_by_their_path() {
        let one = |user: &str| {
            Arc::new(Fs::Ftp(Box::new(Ftp::new("Same.example", 21, FtpTls::Explicit, user, "".into()).unwrap())))
        };
        let (a, b) = (one("x"), one("y"));
        let e = Entry { name: "f".into(), size: 5, ..Default::default() };
        let there = Entry { name: "f".into(), size: 5, ..Default::default() };
        let run = |a: Arc<Fs>, b: Arc<Fs>, p: &'static str, q: &'static str| {
            let (e, there) = (e.clone(), there.clone());
            async move { same_file(&a, &b, p, &e, q, &there).await }
        };
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert!(rt.block_on(run(a.clone(), b.clone(), "/d/f", "/d/f")), "one file by two logins");
        assert!(!rt.block_on(run(a, b, "/d/f", "/d/g")));
    }

    /// `XT_FTP=<user>:<password>@<host>:<port> XT_FTP_TLS=explicit|implicit|none XT_FTP_ROOT=<the server's folder>
    /// cargo test ftp_live -- --ignored --nocapture`. The server's folder holds `real/precious` and `walk/` with a
    /// link `lnk` to `../real` and a file `f.txt`; a wrong password is tried too.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn ftp_live() {
        let env = std::env::var("XT_FTP").expect("set XT_FTP");
        let tls = match std::env::var("XT_FTP_TLS").unwrap_or_default().as_str() {
            "implicit" => FtpTls::Implicit,
            "explicit" => FtpTls::Explicit,
            _ => FtpTls::None,
        };
        let (user, rest) = env.split_once(':').unwrap();
        let (password, at) = rest.split_once('@').unwrap();
        let (host, port) = at.rsplit_once(':').unwrap();
        let port: u16 = port.parse().unwrap();
        crate::config::set_key([7; 32]);
        // Yes to every question, remembered in what they say.
        let (prompt, rx) = Prompter::new();
        let questions: Arc<Mutex<Vec<String>>> = Default::default();
        let q = questions.clone();
        std::thread::spawn(move || {
            while let Ok(r) = rx.recv() {
                q.lock().unwrap().push(r.title.clone());
                let _ = r.reply.send(Some((String::new(), false)));
            }
        });
        let wrong = Ftp::new(host, port, tls, user, "not-the-password".into()).unwrap();
        let e = wrong.start(&prompt).await.unwrap_err();
        println!("wrong password: {e}");
        assert!(wrong.refused() && !e.contains("not-the-password"));
        let ftp = Ftp::new(host, port, tls, user, password.into()).unwrap();
        ftp.start(&prompt).await.unwrap();
        println!("questions: {:?}", questions.lock().unwrap());
        let fs = Arc::new(Fs::Ftp(Box::new(ftp)));
        let (done, total) = Default::default();
        let m = Meter::new(&done, &total, &|| {});
        let home = fs.home().await;
        let home = home.trim_end_matches('/');
        let top = format!("{home}/xt-live");
        let top = top.as_str();
        if fs.stat(top, false).await.unwrap().is_some() {
            delete_tree(&fs, top, &m).await.unwrap();
        }
        let names = |v: &[Entry]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        println!("home {} lists {:?}", fs.home().await, names(&fs.list("/").await.unwrap()));
        let dir = crate::config::dir().join("ftp-live");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/Sub/deep")).unwrap();
        let data = |n: usize| (0..n as u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect::<Vec<u8>>();
        // (pyftpdlib's TLS stalls on a burst of records: XT_FTP_BIG=0 for a small one there.)
        let big = data(if std::env::var("XT_FTP_BIG").is_ok_and(|v| v == "0") { 32 << 10 } else { 8 << 20 });
        std::fs::write(dir.join("src/Sub/deep/big.bin"), &big).unwrap();
        for n in ["a b", "a+b", "a%b", "é", "a;b", "-dash"] {
            std::fs::write(dir.join("src").join(n), n).unwrap();
        }
        let (here, src) = (this_computer(), dir.join("src").to_string_lossy().into_owned());
        fs.mkdir(top, 0).await.unwrap();
        let up = format!("{top}/up");
        copy_tree(&here, &fs, &src, &up, false, &m).await.unwrap().verdict(String::new()).unwrap();
        let shown = fs.list(&up).await.unwrap();
        println!("up lists {:?}", names(&shown));
        assert!(fs.stat(&format!("{up}/nowhere/x"), false).await.unwrap().is_none() && fs.stat(&format!("{up}/nothing"), false).await.unwrap().is_none());
        assert_eq!(fs.stat(&format!("{up}/Sub/deep/big.bin"), false).await.unwrap().unwrap().size, big.len() as u64);
        // A name that differs only by case counts as taken, whatever the server does.
        assert!(fs.stat(&format!("{top}/UP"), false).await.unwrap().is_some());
        let back = dir.join("back").to_string_lossy().into_owned();
        copy_tree(&fs, &here, &up, &back, false, &m).await.unwrap().verdict(String::new()).unwrap();
        assert!(std::fs::read(dir.join("back/Sub/deep/big.bin")).unwrap() == big, "what came back differs");
        for n in ["a b", "a+b", "a%b", "é", "a;b", "-dash"] {
            assert_eq!(std::fs::read_to_string(dir.join("back").join(n)).unwrap(), n);
        }
        // Rename, and a rename never over a name.
        fs.rename(&format!("{up}/a b"), &format!("{up}/c d")).await.unwrap();
        assert!(fs.stat(&format!("{up}/a b"), false).await.unwrap().is_none() && fs.stat(&format!("{up}/c d"), false).await.unwrap().is_some());
        assert!(fs.rename_over(&format!("{up}/a+b"), &format!("{up}/c d")).await.unwrap());
        assert_eq!(fs.stat(&format!("{up}/c d"), false).await.unwrap().unwrap().size, 3);
        assert!(fs.stat(&format!("{up}/c d.xtermium-old"), false).await.unwrap().is_none());
        // A stopped upload of a new file leaves nothing; a stopped replace leaves half and says so first.
        let huge = dir.join("huge.bin");
        std::fs::write(&huge, data(300 << 20)).unwrap();
        for (target, replace) in [(format!("{top}/new.bin"), false), (format!("{up}/c d"), true)] {
            let (stop, over) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let (flag, seen) = (stop.clone(), over.clone());
            let watcher = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(60)).await;
                let asked = seen.load(Relaxed);
                flag.store(true, Relaxed);
                asked
            });
            let (d2, t2) = Default::default();
            let m2 = Meter::new(&d2, &t2, &|| {}).until(&stop, &over);
            let r = copy_tree(&here, &fs, &huge.to_string_lossy(), &target, replace, &m2).await.unwrap();
            println!("stopped {target}: {:?} after {} bytes, over was {}", r.verdict(String::new()), d2.load(Relaxed), watcher.await.unwrap());
            assert!(d2.load(Relaxed) < 300 << 20);
            if replace {
                assert!(fs.stat(&target, false).await.unwrap().is_some());
            } else {
                assert!(fs.stat(&target, false).await.unwrap().is_none(), "a stopped new upload is deleted");
            }
        }
        // The connection is in step after those.
        assert!(!fs.list(&up).await.unwrap().is_empty());
        // A folder holding a link: the link goes, what it leads to stays.
        if std::env::var("XT_FTP_ROOT").is_ok() {
            let list = fs.list(&format!("{home}/walk")).await.unwrap();
            println!("walk lists {:?}", list.iter().map(|e| (e.name.clone(), e.dir, e.link)).collect::<Vec<_>>());
            delete_tree(&fs, &format!("{home}/walk"), &m).await.unwrap();
            assert!(fs.stat(&format!("{home}/walk"), false).await.unwrap().is_none());
            assert!(fs.stat(&format!("{home}/real/precious"), false).await.unwrap().is_some(), "what the link led to is still there");
        }
        // A folder with something in it never reports success with it left.
        assert!(fs.delete(&up, true, false).await.is_err());
        assert!(fs.stat(&up, false).await.unwrap().is_some());
        delete_tree(&fs, top, &m).await.unwrap();
        assert!(fs.stat(top, false).await.unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

