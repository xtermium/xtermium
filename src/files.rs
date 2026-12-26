//! File browser panel: SFTP for SSH tabs (on the tab's own SSH connection) and VNC tabs (on one
//! of its own to the desktop's host), and SMB for RDP tabs (the Windows host's shares). The UI's panel sends commands; every change is published back
//! as a `files` event carrying the whole state. Paths are `/`-separated; on SMB the first part
//! is the share and `/` lists the shares.
//!
//! Downloads, uploads, copies, moves and deletes are jobs, done one after another in the order
//! they were asked for, whole folders included. `copy_tree` is behind every copy, whichever side
//! (`Side`) each end is on.

use crate::config::Endpoint;
use crate::prompt::Prompter;
use crate::ssh::Ctl;
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use smb2::{ClientConfig, ErrorKind, RenameOptions, SmbClient, Tree};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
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
}

/// A transfer's progress alone (`files-progress`): the panel keeps its listing and takes these.
#[derive(Serialize, Clone)]
struct Progress {
    tab: u32,
    transfers: Vec<TransferView>,
}

#[derive(Serialize, Clone)]
struct TransferView {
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
    Download { paths: Vec<String> },
    Upload { paths: Vec<String>, to: String, #[serde(default)] clash: Clash },
    /// Copies, or with `cut` moves, `paths` on tab `from` into the folder `to` on this one.
    /// Between two tabs it always copies.
    Paste { from: u32, paths: Vec<String>, to: String, cut: bool, #[serde(default)] clash: Clash },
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
    /// With the SSH connection it's on when it has one of its own (a VNC tab's), held only to
    /// keep it open.
    Sftp(Arc<SftpSession>, #[allow(dead_code)] Option<crate::ssh::Conn>),
    Smb(Box<Smb>),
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

/// Takes a file's bytes until there are more than `TEXT_MAX`, then refuses the rest.
struct Capped<'a>(&'a mut Vec<u8>);

impl AsyncWrite for Capped<'_> {
    fn poll_write(mut self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>, b: &[u8]) -> std::task::Poll<std::io::Result<usize>> {
        if self.0.len() as u64 > TEXT_MAX {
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
    pub async fn connect(host: &str, user: &str, password: &str, via: Option<(Endpoint, Prompter)>) -> Result<Self, String> {
        let gateway = match &via {
            Some((gw, prompt)) => Some(crate::ssh::forward(gw, Some((host.into(), 445)), prompt).await.map_err(|e| format!("{e:#}"))?),
            None => None,
        };
        let (domain, username) = crate::rdp::split_user(user);
        let config = ClientConfig {
            addr: gateway.as_ref().map_or(format!("{host}:445"), |f| format!("127.0.0.1:{}", f.port)),
            timeout: Duration::from_secs(10),
            username,
            password: password.into(),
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
            Fs::Smb(_) => "/".into(),
        }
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
        };
        // A name with a `/` in it can't be one thing in this folder, whatever a hostile server
        // says: let through, a recursive delete or copy would work on a path outside it.
        entries.retain(|e| !e.name.is_empty() && !e.name.contains(['/', '\0']));
        entries.sort_by_cached_key(|e| (!e.dir, counted(&e.name)));
        Ok(entries)
    }

    async fn mkdir(&self, path: &str) -> Result<(), String> {
        match self {
            Fs::Sftp(s, _) => s.create_dir(path).await.map_err(|e| e.to_string()),
            Fs::Smb(smb) => {
                let (share, p) = in_share(path)?;
                smb.on(share, async |c, t| c.create_directory(t, p).await).await
            }
        }
    }

    async fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        match self {
            Fs::Sftp(s, _) => s.rename(from, to).await.map_err(|e| e.to_string()),
            Fs::Smb(smb) => {
                let ((share, a), (_, b)) = (in_share(from)?, in_share(to)?);
                smb.on(share, async |c, t| c.rename(t, a, b).await).await
            }
        }
    }

    /// One file, empty folder or link. A link goes itself, never what it leads to.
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
        }
    }

    /// A folder's entries for something recursive. One left with `link` is not to be gone into:
    /// with `follow` a link to a file counts as that file, and only links to folders (and broken
    /// ones) stay links, so a loop of links is never walked. On SMB, with the file numbers of the
    /// folder (`.`) and of the one it's in (`..`): see `walk`.
    async fn children(&self, path: &str, follow: bool) -> Result<(Vec<Entry>, Ids), String> {
        let Fs::Smb(smb) = self else {
            let mut all = self.list(path).await?;
            for e in all.iter_mut().filter(|e| follow && e.link) {
                if let Ok(Some(to)) = self.stat(&join(path, &e.name), true).await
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
        }
    }

    async fn download(&self, remote: &str, local: &Path, m: &Meter<'_>) -> Result<u64, String> {
        let dst = tokio::fs::File::create(local).await.map_err(|e| e.to_string())?;
        self.read_into(remote, tokio::io::BufWriter::with_capacity(4 << 20, dst), m).await
    }

    async fn upload(&self, local: &Path, remote: &str, m: &Meter<'_>) -> Result<u64, String> {
        let src = tokio::fs::File::open(local).await.map_err(|e| e.to_string())?;
        // A private file (a key, 0600) arrives as private as it is here.
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&src.metadata().await.map_err(|e| e.to_string())?.permissions()) & 0o777;
        #[cfg(not(unix))]
        let mode = 0;
        self.write_from(src, remote, mode, m).await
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
                        at = o(i as u64) + part.len() as u64;
                    }
                }
                let _ = r.close().await;
                dst.shutdown().await.map_err(|e| e.to_string())?;
                Ok(at)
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
                copy(src, dst, m).await.map_err(|e| e.to_string())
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
                }
                w.finish().await.map_err(|e| e.to_string())
            }
        }
    }

    /// Copies the file `path` on `from` to `remote`: if one is there already, to a new file beside it
    /// that takes its place once all of it has arrived, so a connection lost halfway leaves the old
    /// one whole.
    ///
    /// The rule: only where the new file can be all the old one was (`beside`): an ordinary file on an
    /// SFTP server, its owner, group and permissions the same. Anything else is written in place, as a
    /// link (the link would go), another user's file, a file on a share (its access list would) or one
    /// in a folder we can't write in. So is one the server won't have replaced (a file mounted by
    /// itself, say).
    /// ponytail: SFTP tells nothing of POSIX access lists, SELinux labels or hard links, so a replaced
    /// file loses those. An editor's save, which mustn't, keeps a copy of the old text instead (`save`).
    async fn over(&self, remote: &str, from: &Side, path: &str, mode: u32, m: &Meter<'_>) -> Result<u64, String> {
        let Some(new) = self.beside(remote).await else { return self.take(remote, from, path, mode, m).await };
        let n = match self.take(&new, from, path, mode, m).await {
            Ok(n) => n,
            Err(e) => {
                let _ = self.delete(&new, false, false).await;
                return Err(e);
            }
        };
        if let Ok(true) = self.rename_over(&new, remote).await {
            return Ok(n);
        }
        let _ = self.delete(&new, false, false).await;
        self.take(remote, from, path, mode, m).await
    }

    /// Writes all of the file `path` on `from` to the file `to` here. From a server it's checked to be whole.
    async fn take(&self, to: &str, from: &Side, path: &str, mode: u32, m: &Meter<'_>) -> Result<u64, String> {
        let Side::Remote(a) = from else { return self.upload(Path::new(path), to, m).await };
        let (w, r) = tokio::io::duplex(1 << 20);
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        // A read that fails ends both: the writer alone would take it for the file's end.
        let size = tokio::try_join!(a.read_into(path, w, m), self.write_from(r, to, mode, &quiet))?.0;
        self.whole(to, size).await
    }

    /// Whether the file `to` has all `size` bytes.
    async fn whole(&self, to: &str, size: u64) -> Result<u64, String> {
        match self.stat(to, true).await?.map_or(0, |e| e.size) {
            there if there == size => Ok(size),
            there => Err(format!("only {there} of {size} bytes arrived")),
        }
    }

    /// Makes an empty file beside `remote` that can take its place unnoticed (`over`), and says where;
    /// None: it can't be done, or there is nothing at `remote`.
    async fn beside(&self, remote: &str) -> Option<String> {
        let Fs::Sftp(s, _) = self else { return None };
        let old = s.symlink_metadata(remote).await.ok()?;
        let mode = old.permissions?;
        // One we may not write to stays refused, though the folder would let us replace it.
        if mode & !0o777 != 0o100000 || mode & 0o200 == 0 || old.uid.is_none() || old.gid.is_none() {
            return None;
        }
        // A Windows server (`/C:/…`) names every file's owner 0 and says nothing of its access list.
        if s.canonicalize(remote).await.ok()?.as_bytes().get(2) == Some(&b':') {
            return None;
        }
        let new = self.fresh(remote, "xtermium-new", mode).await?;
        // The server may have taken permissions off (its umask), or given the file another group.
        let _ = s.set_metadata(&new, permissions(mode)).await;
        let same = s.symlink_metadata(&new).await.is_ok_and(|m| (m.permissions, m.uid, m.gid) == (old.permissions, old.uid, old.gid));
        if !same {
            let _ = self.delete(&new, false, false).await;
        }
        same.then_some(new)
    }

    /// Makes a new empty file beside `remote`, its name ending in `ext`; None where it can't.
    async fn fresh(&self, remote: &str, ext: &str, mode: u32) -> Option<String> {
        let Fs::Sftp(s, _) = self else { return None };
        // Never one that's there: what a lost connection left may be all there is of a file.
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
            Fs::Smb(_) => None,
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
        let (mut dst, quiet) = (Capped(&mut buf), Meter::new(&done, &total, &|| {}));
        let read = tokio::time::timeout(Duration::from_secs(30), self.read_into(remote, &mut dst, &quiet)).await;
        (matches!(read, Ok(Ok(_))) && buf.len() as u64 <= TEXT_MAX).then_some(buf)
    }

    /// Downloads `remote` to `local`, over a file that's there only once all of it is here: a
    /// download that fails leaves that one as it was, and nothing of its own.
    async fn fetch(&self, remote: &str, local: &Path, m: &Meter<'_>) -> Result<u64, String> {
        // A link stays, and the file it leads to is the one replaced.
        let local = std::fs::canonicalize(local).unwrap_or_else(|_| local.to_path_buf());
        let old = std::fs::metadata(&local).ok();
        if old.as_ref().is_some_and(|o| !o.is_file()) {
            return self.download(remote, &local, m).await;
        }
        if old.as_ref().is_some_and(|o| o.permissions().readonly()) {
            return Err(format!("{} is read-only", local.display()));
        }
        let mut part = local.clone().into_os_string();
        part.push(".part");
        let part = unique(part.into());
        let r = async {
            let n = self.download(remote, &part, m).await?;
            if let Some(o) = old {
                let _ = std::fs::set_permissions(&part, o.permissions());
            }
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
    // ponytail: SMB only. SFTP has `copy-data` (OpenSSH 9), which russh-sftp's session doesn't
    // offer, so those copies come through this computer until it does.
    async fn copy_inside(&self, from: &str, to: &str, m: &Meter<'_>) -> Result<Option<u64>, String> {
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
}

impl<'a> Meter<'a> {
    fn new(done: &'a AtomicU64, total: &'a AtomicU64, tick: &'a (dyn Fn() + Send + Sync)) -> Self {
        Self { done, total, tick, last: Mutex::new(Instant::now()) }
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

/// One end of a copy: this computer, or a server. Paths are text on both.
#[derive(Clone)]
enum Side {
    Local,
    Remote(Arc<Fs>),
}

impl Side {
    fn smb(&self) -> bool {
        matches!(self, Side::Remote(fs) if matches!(**fs, Fs::Smb(_)))
    }

    async fn stat(&self, path: &str, follow: bool) -> Result<Option<Entry>, String> {
        match self {
            Side::Local => Ok(local_entry(Path::new(path), follow)),
            Side::Remote(fs) => fs.stat(path, follow).await,
        }
    }

    async fn children(&self, path: &str, follow: bool) -> Result<(Vec<Entry>, Ids), String> {
        match self {
            Side::Local => Ok(std::fs::read_dir(path)
                .map_err(|e| e.to_string())?
                .flatten()
                .filter_map(|e| match local_entry(&e.path(), false)? {
                    l if l.link && follow => local_entry(&e.path(), true).filter(|to| !to.dir).or(Some(l)),
                    l => Some(l),
                })
                .collect::<Vec<_>>())
            .map(|all| (all, [None; 2])),
            Side::Remote(fs) => fs.children(path, follow).await,
        }
    }

    fn join(&self, dir: &str, name: &str) -> String {
        match self {
            Side::Local => Path::new(dir).join(name).to_string_lossy().into_owned(),
            Side::Remote(_) => join(dir, name),
        }
    }

    /// Where `name`, from a listing on the other side, goes in `dir` here.
    fn place(&self, dir: &str, name: &str) -> Result<String, String> {
        match self {
            // Never outside `dir`, and never over another file: two names may become one here.
            Side::Local => Ok(unique(Path::new(dir).join(local_name(name))).to_string_lossy().into_owned()),
            // (A colon would name a stream of another file there, not a file.)
            Side::Remote(_) if self.smb() && name.contains(['\\', ':']) => Err("a Windows share can't hold a name with a \\ or a : in it".into()),
            Side::Remote(_) => Ok(join(dir, name)),
        }
    }

    async fn mkdir(&self, path: &str, mode: u32) -> Result<(), String> {
        match self {
            Side::Local => std::fs::create_dir(path).map_err(|e| e.to_string()),
            Side::Remote(fs) => {
                fs.mkdir(path).await?;
                if let Fs::Sftp(s, _) = &**fs
                    && mode != 0
                {
                    // As private as the original, but ours to write in. A server that won't is fine.
                    let _ = s.set_metadata(path, permissions(mode | 0o700)).await;
                }
                Ok(())
            }
        }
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
async fn walk(side: &Side, path: &str, e: Entry, follow: bool) -> Result<Walked, String> {
    let mut first = Node { parent: 0, depth: 0, path: path.into(), e, id: None };
    if !follow && first.e.dir && side.smb() && !in_share(path)?.1.is_empty() {
        let (all, [dot, _]) = side.children(parent(path), false).await?;
        let me = all.iter().find(|e| e.name == first.e.name).and_then(|e| e.id);
        first.e.link |= me.is_some() && all.iter().filter(|e| e.id == me).count() > 1;
        first.id = dot;
    }
    let mut nodes = vec![first];
    let mut failed = vec![];
    let mut i = 0;
    while i < nodes.len() {
        let n = &nodes[i];
        if n.e.dir && !n.e.link {
            let (at, depth) = (n.path.clone(), n.depth + 1);
            if depth > DEEPEST {
                return Err(format!("folders more than {DEEPEST} deep"));
            }
            // The first node's `id` is the number of the folder it's in.
            let above = if i == 0 { n.id } else { nodes[n.parent].id };
            match side.children(&at, follow).await {
                Ok((_, [_, Some(up)])) if above.is_some_and(|a| a != up) => nodes[i].e.link = true,
                Ok((all, [id, _])) => {
                    nodes[i].id = id;
                    let own = |e: Entry| Node { parent: i, depth, path: side.join(&at, &e.name), e, id: None };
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
async fn copy_tree(from: &Side, to: &Side, path: &str, target: &str, replace: bool, m: &Meter<'_>) -> Result<Copied, String> {
    let root = from.stat(path, true).await?.ok_or("it isn't there any more")?;
    if root.link || root.special() {
        return Err("it is neither a file nor a folder".into());
    }
    let mut r = Copied { from: walk(from, path, root, true).await?, skipped: 0, changed: 0 };
    let left_out = |e: &Entry| e.link || e.special();
    m.total.store(r.from.nodes.iter().filter(|n| !n.e.dir && !left_out(&n.e)).map(|n| n.e.size).sum(), Relaxed);
    (m.tick)();
    // Where each went (None: it didn't), and whether it's a folder that was there before.
    let mut at: Vec<Option<(String, bool)>> = vec![];
    let mut taken = HashSet::new();
    for (i, n) in r.from.nodes.iter().enumerate() {
        let (dst, look) = match at.get(n.parent) {
            None => (Ok(target.to_string()), replace),
            Some(Some((dir, was))) => (to.place(dir, &n.e.name), *was),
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
            // A Windows share takes "A" and "a" for one name: the second would overwrite the first.
            if !taken.insert(if to.smb() { dst.to_lowercase() } else { dst.clone() }) {
                return Err("another file has that name there".to_string());
            }
            let old = if look { to.stat(&dst, true).await? } else { None };
            match &old {
                Some(o) if o.dir != n.e.dir => Err(format!("{dst} is a {} there", if o.dir { "folder" } else { "file" })),
                Some(_) if n.e.dir => Ok((dst, true, n.e.size)),
                None if n.e.dir => to.mkdir(&dst, n.e.mode).await.map(|()| (dst, false, n.e.size)),
                // Opened for writing, the source itself would be emptied before it was read.
                Some(o) if same_file(from, to, &n.path, &n.e, &dst, o).await => Err("the same file is there already".into()),
                _ => match copy_file(from, to, n, &dst, m).await {
                    Ok(size) => Ok((dst, false, size)),
                    Err(e) => {
                        // Half a file is nothing to keep, but what was there before isn't ours.
                        if old.is_none() {
                            let _ = match to {
                                Side::Local => std::fs::remove_file(&dst).map_err(|e| e.to_string()),
                                Side::Remote(fs) => fs.delete(&dst, false, false).await,
                            };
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
async fn same_file(from: &Side, to: &Side, path: &str, e: &Entry, dst: &str, there: &Entry) -> bool {
    match (from, to) {
        (Side::Remote(a), Side::Remote(b)) if Arc::ptr_eq(a, b) => match &**a {
            Fs::Sftp(..) => a.real(path).await == a.real(dst).await,
            Fs::Smb(smb) => {
                let id = async |path: &str| {
                    let (share, p) = in_share(path).ok()?;
                    smb.on(share, async |c, t| c.stat_with_identity(t, p).await).await.ok()?.1
                };
                let one = id(path).await;
                one.is_some() && one == id(dst).await
            }
        },
        (_, Side::Remote(_)) => (there.size, there.secs) == (e.size, e.secs),
        _ => false,
    }
}

/// Copies one file: how many bytes it was. A copy on a server is checked to be whole.
async fn copy_file(from: &Side, to: &Side, n: &Node, dst: &str, m: &Meter<'_>) -> Result<u64, String> {
    let (a, b) = match (from, to) {
        (Side::Remote(a), Side::Local) => {
            let size = a.download(&n.path, Path::new(dst), m).await?;
            // As private, or as runnable, as it is on the server (SFTP; SMB tells no mode).
            #[cfg(unix)]
            if n.e.mode & 0o777 != 0 {
                let _ = std::fs::set_permissions(dst, std::os::unix::fs::PermissionsExt::from_mode(n.e.mode & 0o777));
            }
            return Ok(size);
        }
        (Side::Local, Side::Remote(b)) => return b.over(dst, from, &n.path, n.e.mode, m).await,
        (Side::Remote(a), Side::Remote(b)) => (a, b),
        (Side::Local, Side::Local) => return Err("both ends are this computer".into()),
    };
    let inside = if Arc::ptr_eq(a, b) { a.copy_inside(&n.path, dst, m).await? } else { None };
    match inside {
        Some(size) => b.whole(dst, size).await,
        None => b.over(dst, from, &n.path, n.e.mode, m).await,
    }
}

/// Deletes these, what's in a folder before the folder, and returns what wouldn't go.
async fn delete_nodes(fs: &Fs, nodes: &[Node], m: &Meter<'_>) -> Vec<String> {
    let mut failed = vec![];
    // Folders something stayed in: they can't go either, and needn't be reported too.
    let mut kept = HashSet::new();
    for (i, n) in nodes.iter().enumerate().rev() {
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

async fn delete_tree(fs: &Arc<Fs>, path: &str, m: &Meter<'_>) -> Result<(), String> {
    not_a_share(fs, path)?;
    let root = fs.stat(path, false).await?.ok_or("it isn't there any more")?;
    let w = walk(&Side::Remote(fs.clone()), path, root, false).await?;
    m.total.store(w.nodes.len() as u64, Relaxed);
    let mut failed = w.failed;
    failed.extend(delete_nodes(fs, &w.nodes, m).await);
    if failed.is_empty() { Ok(()) } else { Err(failures(&failed)) }
}

/// Moves `from` to `to` on one server. `replace`: a file at `to` gives way, and a folder there
/// takes the other's contents in.
async fn move_tree(fs: &Arc<Fs>, from: &str, to: &str, replace: bool, m: &Meter<'_>) -> Result<(), String> {
    not_a_share(fs, from)?;
    let mut todo = vec![(from.to_string(), to.to_string())];
    let (mut merged, mut failed) = (vec![], vec![]);
    while let Some((a, b)) = todo.pop() {
        let one = async {
            let src = fs.stat(&a, false).await?.ok_or("it isn't there any more")?;
            let Some(old) = fs.stat(&b, false).await? else { return move_one(fs, &a, &b, false, m).await };
            let folder = |e: &Entry| e.dir && !e.link;
            match (folder(&src), folder(&old)) {
                _ if !replace => Err("there is something of that name there".to_string()),
                (true, true) => {
                    todo.extend(fs.list(&a).await?.iter().map(|e| (join(&a, &e.name), join(&b, &e.name))));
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
    // The folders emptied into others, the deepest first; one something stayed in stays too.
    for dir in merged.iter().rev() {
        if let Err(e) = fs.delete(dir, true, false).await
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
    if if over { fs.rename_over(from, to).await? } else { fs.rename_across(from, to).await? } {
        return Ok(());
    }
    let side = Side::Remote(fs.clone());
    let r = copy_tree(&side, &side, from, to, over, m).await?;
    let why = match (&r.from.failed[..], r.skipped, r.changed) {
        ([], 0, 0) => None,
        ([], 0, _) => Some("it changed while it was copied".to_string()),
        ([], n, _) => Some(format!("{n} links to folders (or no files) in it can't be moved there")),
        (all, ..) => Some(failures(all)),
    };
    let (done, total) = Default::default();
    let quiet = Meter::new(&done, &total, &|| {});
    if let Some(why) = why {
        // If `to` was free, what's there now is this copy.
        if !over {
            let _ = delete_tree(fs, to, &quiet).await;
        }
        return Err(why);
    }
    // Exactly what was copied: a file that came meanwhile stays, and its folder with it.
    let left = delete_nodes(fs, &r.from.nodes, &quiet).await;
    if left.is_empty() { Ok(()) } else { Err(format!("copied, but not all of the original would go: {}", failures(&left))) }
}

/// A whole share is never deleted, moved or renamed: its path inside the share is empty, which
/// would mean everything in it.
fn not_a_share(fs: &Fs, path: &str) -> Result<(), String> {
    match fs {
        Fs::Smb(_) if in_share(path)?.1.is_empty() => Err("that is a whole share".into()),
        _ => Ok(()),
    }
}

/// Copies (or with `cut`, on one server, moves) `path` into the folder `to`: where it ended up.
async fn paste(from: &Arc<Fs>, fs: &Arc<Fs>, path: &str, to: &str, cut: bool, mut clash: Clash, m: &Meter<'_>) -> Result<String, String> {
    let same = Arc::ptr_eq(from, fs);
    if same {
        let (dir, into) = (fs.real(parent(path)).await, fs.real(to).await);
        // A link can be moved into the folder it leads to; copied, it is that folder.
        let me = if cut { join(&dir, last(path)) } else { fs.real(path).await };
        let me = if Side::Remote(fs.clone()).smb() { me.to_lowercase() } else { me };
        if into == me || into.starts_with(&format!("{me}/")) {
            return Err("a folder can't go into itself".into());
        }
        if into == dir {
            if cut {
                return Err("it is in that folder already".into());
            }
            clash = Clash::Keep;
        }
    }
    let (target, replace) = place_top(fs, to, last(path), clash).await?;
    if same && cut {
        return move_tree(fs, path, &target, replace, m).await.map(|()| format!("moved to {target}"));
    }
    let r = copy_tree(&Side::Remote(from.clone()), &Side::Remote(fs.clone()), path, &target, replace, m).await?;
    r.verdict(format!("copied to {target}"))
}

/// Where `name` goes in the folder `to`, and whether it may replace what's there.
async fn place_top(fs: &Arc<Fs>, to: &str, name: &str, clash: Clash) -> Result<(String, bool), String> {
    let target = Side::Remote(fs.clone()).place(to, name)?;
    let Some(old) = fs.stat(&target, false).await? else { return Ok((target, false)) };
    if clash == Clash::Replace {
        return Ok((target, true));
    }
    let mut i = 1;
    loop {
        let target = join(to, &numbered(name, i, old.dir));
        if fs.stat(&target, false).await?.is_none() {
            return Ok((target, false));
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
        let b = Self { state: Default::default(), app, tab };
        let b2 = b.clone();
        tauri::async_runtime::spawn(async move {
            match fs.await {
                Ok(fs) => {
                    let fs = Arc::new(fs);
                    let home = fs.home().await;
                    b2.state.lock().unwrap().fs = Some(fs.clone());
                    b2.list(&fs, home).await;
                }
                Err(e) => b2.state.lock().unwrap().error = e,
            }
            b2.publish();
        });
        b
    }

    /// SFTP over an SSH tab's connection.
    pub fn sftp(tx: &UnboundedSender<Ctl>, app: AppHandle, tab: u32) -> Self {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let ok = tx.send(Ctl::Sftp(reply)).is_ok();
        let fs = async move {
            match rx.await {
                Ok(Ok(s)) => Ok(Fs::Sftp(Arc::new(s), None)),
                Ok(Err(e)) => Err(format!("SFTP: {e:#}")),
                Err(_) if !ok => Err("session is not connected".into()),
                Err(_) => Err("SSH session not ready yet; reopen the panel once logged in".into()),
            }
        };
        Self::new(fs, app, tab)
    }

    /// SFTP on an SSH connection of its own: a VNC tab's, to the desktop's host (`target`, as its
    /// shared login's user), through `jump` (the login's gateway).
    pub fn sftp_alone(target: Endpoint, jump: Option<Endpoint>, prompt: Prompter, app: AppHandle, tab: u32) -> Self {
        let fs = async move {
            let (s, conn) = crate::ssh::sftp_alone(&target, jump.as_ref(), &prompt).await.map_err(|e| format!("SFTP: {e:#}"))?;
            Ok(Fs::Sftp(Arc::new(s), Some(conn)))
        };
        Self::new(fs, app, tab)
    }

    /// It couldn't open: opening again may work (the server is up now, the login was mistyped).
    pub fn failed(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.fs.is_none() && !st.error.is_empty()
    }

    /// Whether the tab has another file panel by now (SFTP for SMB, another account): what this one
    /// still does, a slow sign-in or a job, isn't the panel's any more.
    fn replaced(&self) -> bool {
        crate::files_of(&self.app.state::<crate::App>(), self.tab).is_some_and(|b| !Arc::ptr_eq(&b.state, &self.state))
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
            "" => join(&fs.home().await, &name),
            r if r.ends_with('/') => join(r, &name),
            r => r.to_string(),
        };
        let (from, to) = (Side::Local, Side::Remote(fs.clone()));
        if let (Some(e), Some(there)) = (local_entry(local, true), fs.stat(&remote, true).await?)
            && same_file(&from, &to, &local.to_string_lossy(), &e, &remote, &there).await
        {
            return Err("the same file is there already".into());
        }
        let (t, done, total) = self.transfer(What::Upload, name, size);
        t.lock().unwrap().started = true;
        let tick = || self.publish_progress();
        let m = Meter::new(&done, &total, &tick);
        let r = fs.over(&remote, &from, &local.to_string_lossy(), 0, &m).await.map(drop);
        t.lock().unwrap().result = Some(r.clone().map(|()| format!("uploaded to {remote}")));
        self.publish();
        r.map(|()| serde_json::json!({ "uploaded": remote, "bytes": size }))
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
        let fs = self.fs().await?;
        let big = || format!("{remote} is over the 1 MB this reads: download it");
        let secs = match fs.stat(remote, true).await? {
            None => return Err(format!("{remote}: no such file")),
            Some(e) if e.dir => return Err(format!("{remote} is a folder: list it with files")),
            Some(e) if e.size > TEXT_MAX => return Err(big()),
            Some(e) => e.secs,
        };
        let mut buf = Vec::new();
        let (done, total) = (AtomicU64::new(0), AtomicU64::new(0));
        // Some files say they're empty and never end (/dev/zero, a pipe): no more is read than this takes.
        let (mut dst, meter) = (Capped(&mut buf), Meter::new(&done, &total, &|| {}));
        let read = tokio::time::timeout(Duration::from_secs(30), fs.read_into(remote, &mut dst, &meter)).await.map_err(|_| format!("{remote} took too long to read"))?;
        if buf.len() as u64 > TEXT_MAX {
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
        if matches!(fs.stat(remote, true).await?, Some(e) if e.dir) {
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
            "folder" => Fs::mkdir(&fs, remote).await?,
            "move" if to.is_empty() => return Err("say where to: \"to\"".into()),
            "move" => {
                if fs.stat(to, false).await?.is_some() {
                    return Err(format!("{to} is there already: delete it first, or pick another name"));
                }
                fs.rename(remote, to).await?;
            }
            "delete" => {
                let e = fs.stat(remote, false).await?.ok_or_else(|| format!("{remote}: no such file or folder"))?;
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
        t.lock().unwrap().started = true;
        let tick = || self.publish_progress();
        let r = fs.fetch(remote, &local, &Meter::new(&done, &total, &tick)).await.map(drop);
        t.lock().unwrap().result = Some(r.clone().map(|()| format!("saved to {}", local.display())));
        self.publish();
        r.map(|()| serde_json::json!({ "saved": local, "bytes": done.load(Relaxed) }))
    }

    /// The names among `paths` that are taken in the folder `to`: the panel asks before anything
    /// is replaced. `local`: the paths are this computer's.
    pub async fn clashes(&self, to: &str, paths: &[String], local: bool) -> Result<Vec<String>, String> {
        let fs = self.fs().await?;
        // A Windows share's names are the same in any case.
        let key = |n: &str| if matches!(*fs, Fs::Smb(_)) { n.to_lowercase() } else { n.to_string() };
        let there: HashSet<String> = fs.list(to).await.map_err(|e| format!("{to}: {e}"))?.iter().map(|e| key(&e.name)).collect();
        let names = paths.iter().map(|p| if local { file_name(p) } else { last(p).to_string() });
        Ok(names.filter(|n| there.contains(&key(n))).collect())
    }

    /// `from`: the panel a paste takes its files from, when that isn't this one.
    pub fn cmd(&self, c: Cmd, from: Option<Browser>) {
        match c {
            Cmd::Cd { path } => self.run(|_, _| async { Ok(()) }, Some(path)),
            Cmd::Open { path } => {
                let Some(fs) = self.state.lock().unwrap().fs.clone() else { return };
                let b = self.clone();
                tauri::async_runtime::spawn(async move {
                    let why = match fs.stat(&path, true).await {
                        Ok(Some(e)) if e.dir => return b.cmd(Cmd::Cd { path }, None),
                        Ok(Some(_)) => return b.cmd(Cmd::Download { paths: vec![path] }, None),
                        Ok(None) => "the link leads nowhere".into(),
                        Err(e) => e,
                    };
                    b.state.lock().unwrap().error = format!("{path}: {why}");
                    b.publish();
                });
            }
            Cmd::Mkdir { name } => self.run(move |fs, cwd| async move { fs.mkdir(&join(&cwd, &name)).await }, None),
            Cmd::Rename { from, to } => self.run(
                move |fs, _| async move {
                    not_a_share(&fs, &from)?;
                    // Some servers rename over what's there without a word. A change of case alone
                    // finds the file itself on a Windows share.
                    let case = matches!(*fs, Fs::Smb(_)) && from.to_lowercase() == to.to_lowercase();
                    if !case && fs.stat(&to, false).await?.is_some() {
                        return Err(format!("{} is there already", last(&to)));
                    }
                    fs.rename(&from, &to).await
                },
                None,
            ),
            Cmd::Delete { paths } => self.jobs(Job::Delete, paths),
            Cmd::Download { paths } => self.jobs(Job::Download, paths),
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
        match fs.list(&path).await {
            Ok(entries) => {
                let mut st = self.state.lock().unwrap();
                st.entries = entries;
                st.cwd = path;
            }
            Err(e) => self.state.lock().unwrap().error = format!("{path}: {e}"),
        }
    }

    /// Lists the folder on screen again, unless the panel has left it by the time that's here.
    async fn refresh(&self, fs: &Fs) {
        let cwd = self.state.lock().unwrap().cwd.clone();
        if let Ok(entries) = fs.list(&cwd).await {
            let mut st = self.state.lock().unwrap();
            if st.cwd == cwd {
                st.entries = entries;
            }
        }
        self.publish();
    }

    /// Adds a row to the panel's transfers, with its `done` and `total`.
    fn transfer(&self, what: What, label: String, total: u64) -> (Arc<Mutex<Transfer>>, Arc<AtomicU64>, Arc<AtomicU64>) {
        let (done, total) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(total)));
        let t = Transfer { what, label, started: false, done: done.clone(), total: total.clone(), result: None };
        let t = Arc::new(Mutex::new(t));
        self.state.lock().unwrap().transfers.push(t.clone());
        (t, done, total)
    }

    /// Does `job` with each of `paths`, one after another, once the jobs before are done. Each has
    /// a row of its own; one that fails doesn't stop the next.
    fn jobs(&self, job: Job, paths: Vec<String>) {
        let (fs, queue) = {
            let st = self.state.lock().unwrap();
            let Some(fs) = st.fs.clone() else { return };
            (fs, st.queue.clone())
        };
        let what = match &job {
            Job::Download => What::Download,
            Job::Upload { .. } => What::Upload,
            Job::Delete => What::Delete,
            Job::Paste { cut: true, .. } => What::Move,
            Job::Paste { .. } => What::Copy,
        };
        let label = |p: &String| if what == What::Upload { file_name(p) } else { last(p).to_string() };
        let rows: Vec<_> = paths.iter().map(|p| self.transfer(what, label(p), 0)).collect();
        self.publish_progress();
        let b = self.clone();
        tauri::async_runtime::spawn(async move {
            let _turn = queue.lock().await;
            for (path, (t, done, total)) in paths.iter().zip(rows) {
                t.lock().unwrap().started = true;
                let tick = || b.publish_progress();
                tick();
                let r = job.run(&fs, path, &Meter::new(&done, &total, &tick)).await;
                // What's gone, or has moved, is seen in the listing: only a failure keeps its row.
                if r.is_ok() && matches!(what, What::Delete | What::Move) {
                    b.state.lock().unwrap().transfers.retain(|o| !Arc::ptr_eq(o, &t));
                }
                t.lock().unwrap().result = Some(r);
                tick();
            }
            if what != What::Download {
                b.refresh(&fs).await;
            }
        });
    }
}

/// What `Browser::jobs` does with each path.
enum Job {
    Download,
    Upload { to: String, clash: Clash },
    Delete,
    /// `fs`: where the paths are, the panel's own or another's.
    Paste { fs: Arc<Fs>, to: String, cut: bool, clash: Clash },
}

impl Job {
    /// With one path, on the panel's `fs`: what its row says once it's done.
    async fn run(&self, fs: &Arc<Fs>, path: &str, m: &Meter<'_>) -> Result<String, String> {
        match self {
            Job::Download => {
                let dir = directories::UserDirs::new()
                    .and_then(|d| d.download_dir().map(|p| p.to_path_buf()).or(Some(d.home_dir().to_path_buf())))
                    .unwrap_or_else(|| PathBuf::from("."));
                let local = Side::Local.place(&dir.to_string_lossy(), last(path))?;
                let r = copy_tree(&Side::Remote(fs.clone()), &Side::Local, path, &local, false, m).await?;
                r.verdict(format!("saved to {local}"))
            }
            Job::Upload { to, clash } => {
                let (target, replace) = place_top(fs, to, &file_name(path), *clash).await?;
                let r = copy_tree(&Side::Local, &Side::Remote(fs.clone()), path, &target, replace, m).await?;
                r.verdict(format!("uploaded to {target}"))
            }
            Job::Delete => delete_tree(fs, path, m).await.map(|()| "deleted".into()),
            Job::Paste { fs: from, to, cut, clash } => paste(from, fs, path, to, *cut, *clash, m).await,
        }
    }
}

/// Copy with a live byte counter: how many bytes it was. Transfers are binary,
/// byte for byte, both ways: SFTP 3 has no text mode, and nothing here touches line endings
/// (ssh.rs tests send every byte value through and back).
async fn copy(mut r: impl AsyncRead + Unpin, mut w: impl AsyncWrite + Unpin, m: &Meter<'_>) -> std::io::Result<u64> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut all = 0;
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n]).await?;
        all += n as u64;
        m.add(n as u64);
    }
    w.shutdown().await?;
    Ok(all)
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
    // What only Windows refuses stays as it is elsewhere: `10:30.log` is a file's name on Linux.
    let last = if cfg!(windows) { name.rsplit(['/', '\\']).next() } else { name.rsplit('/').next() }.unwrap_or_default();
    let clean: String = last.chars().map(|c| if c.is_control() || (cfg!(windows) && r#"<>:"|?*"#.contains(c)) { '_' } else { c }).collect();
    // Windows drops trailing dots and spaces, which would make ".." the folder above.
    let clean = clean.trim_end_matches(['.', ' ']);
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    match clean {
        "" => "download".into(),
        _ if device => format!("_{clean}"),
        _ => clean.into(),
    }
}

/// Don't overwrite an existing download: `a.txt` → `a (1).txt`.
fn unique(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let (name, dir) = (file_name(&p.to_string_lossy()), p.is_dir());
    (1..).map(|i| p.with_file_name(numbered(&name, i, dir))).find(|c| !c.exists()).unwrap()
}

/// `a.txt` → `a (1).txt`. A folder's dot starts no extension: `v1.2` → `v1.2 (1)`.
fn numbered(name: &str, i: u32, dir: bool) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_as_a_person_counts() {
        let sorted = [".bashrc", "1.txt", "2.txt", "10.txt", "a", "a1", "A2", "a10", "a10b", "ab", "log-9", "log-010", "log-99999999999999999999999", "log-100000000000000000000000", "ζ1"];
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
        assert_eq!(local_name("report.pdf"), "report.pdf");
        assert_eq!(local_name(r"..\..\AppData\Roaming\Startup\x.bat"), "x.bat");
        assert_eq!(local_name("../../.bashrc"), ".bashrc");
        assert_eq!(local_name(r"C:\Windows\System32\evil.dll"), "evil.dll");
        assert_eq!(local_name(".."), "download");
        assert_eq!(local_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(local_name("con.txt"), "_con.txt");
        assert_eq!(local_name("COM1"), "_COM1");
        assert_eq!(local_name("console.log"), "console.log");
        assert_eq!(local_name("name. . "), "name");
        let dir = PathBuf::from("downloads");
        for hostile in [r"..\x", "/etc/passwd", r"\\server\share\x", "C:x"] {
            assert_eq!(dir.join(local_name(hostile)).parent(), Some(dir.as_path()), "{hostile}");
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
        for (l, to) in [("/src/out", "/else"), ("/src/loop", "/src"), ("/src/file", "/else/keep")] {
            m.links.insert(l.into(), to.into());
        }
        Arc::new(Fs::Sftp(Arc::new(crate::ssh::tests::mem_sftp(m).await), None))
    }

    /// Every file under `path` (links not gone into), with what's in it.
    async fn held(fs: &Arc<Fs>, path: &str) -> Vec<(String, String)> {
        let Some(root) = fs.stat(path, false).await.unwrap() else { return vec![] };
        let mut all = vec![];
        for n in walk(&Side::Remote(fs.clone()), path, root, false).await.unwrap().nodes {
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
        let local = Side::Local.place(&at, "src").unwrap();
        let (here, there) = (Side::Local, Side::Remote(fs.clone()));
        let r = copy_tree(&there, &here, "/src", &local, false, &m).await.unwrap();
        assert!(r.verdict("saved".into()).unwrap().starts_with("saved; 2 left out"));
        assert_eq!((done.load(Relaxed), total.load(Relaxed)), (10, 10));
        assert_eq!(std::fs::read(dir.join("src/sub/deep/c")).unwrap(), b"ccc");
        assert!(!dir.join("src/out").exists() && !dir.join("src/loop").exists());
        // Again: beside the first, not over it.
        assert!(Side::Local.place(&at, "src").unwrap().ends_with("src (1)"));
        // And back up, under a free name and then into a folder that's there.
        let (target, replace) = place_top(&fs, "/to", "src", Clash::Keep).await.unwrap();
        assert_eq!((target.as_str(), replace), ("/to/src (1)", false));
        copy_tree(&here, &there, &local, &target, replace, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(held(&fs, "/to/src (1)").await, pairs(&COPIED));
        copy_tree(&here, &there, &local, "/to/src", true, &m).await.unwrap().verdict(String::new()).unwrap();
        assert_eq!(held(&fs, "/to/src/a.txt").await, pairs(&[("", "a")]));
        assert_eq!(held(&fs, "/to/src/mine").await, pairs(&[("", "m")]), "a merge leaves the rest alone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    async fn mem(m: crate::ssh::tests::MemFs) -> Arc<Fs> {
        Arc::new(Fs::Sftp(Arc::new(crate::ssh::tests::mem_sftp(m).await), None))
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
        fs.fetch("/none", &local, &quiet).await.unwrap_err();
        assert_eq!(std::fs::read(&local).unwrap(), b"mine");
        fs.fetch("/none", &dir.join("other"), &quiet).await.unwrap_err();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing of a failed one stays");
        fs.fetch("/new", &local, &quiet).await.unwrap();
        assert_eq!(std::fs::read(&local).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The server is this computer: a file sent onto itself would be emptied before it was read.
    #[tokio::test]
    async fn a_file_isnt_uploaded_onto_itself() {
        let e = |size, secs| Entry { name: "a".into(), size, secs, ..Default::default() };
        let to = Side::Remote(tree().await);
        assert!(same_file(&Side::Local, &to, "a", &e(4, 9), "/a", &e(4, 9)).await);
        assert!(!same_file(&Side::Local, &to, "a", &e(4, 9), "/a", &e(4, 8)).await);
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
                    copy_tree(&Side::Local, &Side::Remote(fs.clone()), &local.to_string_lossy(), "/f", true, &quiet).await.and_then(|r| r.verdict(String::new())).map(drop)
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

    /// What a new file couldn't be is written in place: through a link, and over somebody else's file.
    #[tokio::test]
    async fn links_and_others_files_are_written_in_place() {
        let mut m = crate::ssh::tests::MemFs::default();
        m.user = Some(7);
        m.files.extend(["/f", "/theirs", "/ours", "/readonly"].map(|f| (f.into(), b"old".to_vec())));
        m.links.insert("/link".into(), "/f".into());
        m.owners.insert("/theirs".into(), 0);
        m.modes.insert("/readonly".into(), 0o444);
        let fs = mem(m).await;
        for f in ["/link", "/theirs", "/readonly"] {
            assert_eq!(fs.beside(f).await, None, "{f}");
        }
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let local = crate::config::dir().join("in-place-test");
        std::fs::write(&local, "new").unwrap();
        for f in ["/link", "/theirs"] {
            fs.over(f, &Side::Local, &local.to_string_lossy(), 0, &quiet).await.unwrap();
        }
        std::fs::remove_file(&local).unwrap();
        let Fs::Sftp(s, _) = &*fs else { unreachable!() };
        assert!(s.symlink_metadata("/link").await.unwrap().is_symlink());
        assert_eq!((s.read("/f").await.unwrap(), s.read("/theirs").await.unwrap()), (b"new".to_vec(), b"new".to_vec()));
        assert_eq!(s.metadata("/theirs").await.unwrap().uid, Some(0));
        // A write that fails with the connection still there leaves the old one, and nothing else.
        fs.over("/ours", &Side::Local, &local.to_string_lossy(), 0, &quiet).await.unwrap_err();
        assert_eq!(s.read("/ours").await.unwrap(), b"old");
        assert_eq!(fs.list("/").await.unwrap().len(), 5);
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
        let fs = Arc::new(Fs::Sftp(Arc::new(crate::ssh::tests::mem_sftp(m).await), None));
        let (done, total) = Default::default();
        let quiet = Meter::new(&done, &total, &|| {});
        let dir = crate::config::dir().join("hostile-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("in")).unwrap();
        let local = dir.join("in/src").to_string_lossy().into_owned();
        let r = copy_tree(&Side::Remote(fs.clone()), &Side::Local, "/src", &local, false, &quiet).await.unwrap();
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
        let fs = Arc::new(Fs::Smb(Box::new(Smb::connect("127.0.0.1", user, password, Some((gw, prompter))).await.unwrap())));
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
        let (here, there) = (Side::Local, Side::Remote(fs.clone()));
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
        assert!(matches!(crate::config::init_key().0, crate::config::KeyState::Ready), "data is locked");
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
        let password = crate::config::login(&format!("rdp:{user}@{addr}:{port}")).expect("no saved password for that login");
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
