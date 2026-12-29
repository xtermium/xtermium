//! The ports of an SSH tab's server opened on this computer, over the tab's own connection.
//!
//! One [`Forwards`] belongs to a tab. While the tab is connected it holds a listener on 127.0.0.1
//! for every port the person ticked, and each connection to one becomes a `direct-tcpip` channel
//! on the tab's connection: no second sign-in. Nothing is opened by itself: a port is here because
//! the person ticked it, now or (for a saved session) before. When the connection ends, however it
//! ends, the listeners go with it ([`Connected`]); the ticks stay for the next one.
//!
//! What the server listens on is asked with one short command ([`SCRIPT`]) on a channel of its
//! own, only of servers that [`crate::stats::supported`] takes, and only while the panel asks. Its
//! answer is bounded and distrusted.

use crate::config;
use crate::flow;
use crate::ssh::{self, Conn, Traffic};
use russh::{ChannelMsg, ChannelOpenFailure};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::net::{TcpListener, TcpSocket};

/// One line with no single quote in it, so any login shell passes it on. `ss`, else `netstat`,
/// else the kernel's own tables, cut there to the listening lines (a busy server's are megabytes of
/// connections); each tool's lines look like no other's, so one parser reads all.
/// Who owns a port is told only for the person's own programs, or to root.
///
/// ponytail: Linux's formats only. A BSD or macOS server's `netstat` lines aren't understood, and
/// its list reads as empty; typed ports work everywhere.
const SCRIPT: &str = r#"exec sh -c 'PATH=$PATH:/usr/sbin:/sbin; echo @ports; echo @ssh $SSH_CONNECTION; ss -ltnp 2>/dev/null || netstat -ltnp 2>/dev/null || grep -h " 0A " /proc/net/tcp /proc/net/tcp6 2>/dev/null; echo; echo @end'"#;

/// The most the answer may take. `ss` writes about 100 bytes a port, and another 24 for each more
/// process holding it: a web server with a worker per core has long lines.
const LIST_CAP: usize = 1024 * 1024;
/// The most ports listed.
const LISTED: usize = 200;
/// The kernel hands these out by itself (Linux's default range): noise more often than a service.
const EPHEMERAL: u16 = 32768;
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// A port the server listens on.
#[derive(serde::Serialize, Clone, PartialEq, Debug)]
pub struct Listening {
    /// What to open to reach it: the port, or `address:port` where it listens on one address only.
    pub to: String,
    pub port: u16,
    /// The program's name; "" where the server doesn't tell.
    pub program: String,
    /// Only the server itself reaches it (a loopback address).
    pub local_only: bool,
}

/// `to` as typed ("8080", "db:5432", "[fd00::1]:80") as a host and a port; the server's own
/// loopback addresses all read as `localhost`.
pub fn parse_to(to: &str) -> Option<(String, u16)> {
    let to = to.trim();
    let (host, port) = match to.rsplit_once(':') {
        None => ("localhost", to),
        Some((host, port)) => {
            let host = match host.strip_prefix('[') {
                Some(h) => h.strip_suffix(']')?,
                None if host.contains(':') => return None,
                None => host,
            };
            (host, port)
        }
    };
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    let ok = !host.is_empty() && host.len() <= 253 && host.chars().all(|c| c.is_ascii_alphanumeric() || "._-:%".contains(c));
    let own = ["localhost", "127.0.0.1", "::1"].iter().any(|h| host.eq_ignore_ascii_case(h));
    ok.then(|| (if own { "localhost".into() } else { host.to_string() }, port))
}

/// The one way `host` and `port` are written, which names an open port everywhere.
pub fn written(host: &str, port: u16) -> String {
    match host {
        "localhost" => port.to_string(),
        h if h.contains(':') => format!("[{h}]:{port}"),
        h => format!("{h}:{port}"),
    }
}

/// What a browser is sent to for remote port `port` opened here on `local`: HTTPS for the ports
/// that are usually it, else HTTP.
pub fn url(port: u16, local: u16) -> String {
    let secure = matches!(port, 443 | 4443 | 5986 | 6443 | 8006 | 8443 | 9443 | 10443);
    format!("http{}://localhost:{local}", if secure { "s" } else { "" })
}

/// A listening address as the tools print it, and whether it is every address or a loopback one.
fn address(a: &str) -> Option<(String, bool)> {
    // `127.0.0.53%lo`, `[::]`, `::ffff:127.0.0.1`, and `*` of a dual-stack socket.
    let a = a.trim_start_matches('[').trim_end_matches(']');
    let a = a.split('%').next()?;
    if a == "*" {
        return Some(("localhost".into(), false));
    }
    let ip: std::net::IpAddr = a.parse().ok()?;
    let ip = ip.to_canonical();
    if ip.is_unspecified() {
        Some(("localhost".into(), false))
    } else if ip == std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) || ip == std::net::IpAddr::V6(Ipv6Addr::LOCALHOST) {
        Some(("localhost".into(), true))
    } else {
        Some((ip.to_string(), ip.is_loopback()))
    }
}

/// The address and port in a /proc/net/tcp column: each 32-bit word of the address is written as
/// the machine holds it, which is little-endian on what this is read from.
fn proc_address(a: &str) -> Option<(String, bool, u16)> {
    let (ip, port) = a.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let mut bytes = vec![];
    for word in ip.as_bytes().chunks(8) {
        let word = std::str::from_utf8(word).ok().filter(|w| w.len() == 8)?;
        bytes.extend_from_slice(&u32::from_str_radix(word, 16).ok()?.to_le_bytes());
    }
    let ip: std::net::IpAddr = match bytes.len() {
        4 => <[u8; 4]>::try_from(bytes).ok()?.into(),
        16 => <[u8; 16]>::try_from(bytes).ok()?.into(),
        _ => return None,
    };
    let (host, local) = address(&ip.to_string())?;
    Some((host, local, port))
}

/// A program's name, short and fit to show.
fn program(name: &str) -> String {
    crate::clean::text(name).chars().take(32).collect()
}

/// The listening ports in what `ss -ltnp`, `netstat -ltnp` or /proc/net/tcp printed. One row a
/// port; the SSH server's own is left out, and the kernel's own range comes last. The server says
/// its port in `$SSH_CONNECTION`; `ssh_port`, the one the session connects to, is only for a server
/// that doesn't, as behind a port map it is another one.
pub fn listeners(text: &str, ssh_port: u16) -> Vec<Listening> {
    let mut ports = BTreeMap::<(bool, u16), Listening>::new();
    let told = text.lines().find_map(|l| l.strip_prefix("@ssh ")?.split_whitespace().nth(3)?.parse().ok());
    let ssh_port = told.unwrap_or(ssh_port);
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let found = match words.as_slice() {
            // ss: State Recv-Q Send-Q Local Peer [users:(("name",pid=1,fd=3),…)]
            ["LISTEN", _, _, local, rest @ ..] => local.rsplit_once(':').and_then(|(a, p)| {
                let (host, local_only) = address(a)?;
                let name = rest.join(" ").split('"').nth(1).map(program).unwrap_or_default();
                Some((host, local_only, p.parse().ok()?, name))
            }),
            // netstat: Proto Recv-Q Send-Q Local Foreign LISTEN pid/name
            [proto, _, _, local, _, "LISTEN", rest @ ..] if proto.starts_with("tcp") => local.rsplit_once(':').and_then(|(a, p)| {
                let (host, local_only) = address(a)?;
                // "812/nginx: master pro", or "-" for another user's.
                let name = rest.join(" ").split_once('/').map(|(_, n)| program(n.split([':', ' ']).next().unwrap_or_default())).unwrap_or_default();
                Some((host, local_only, p.parse().ok()?, name))
            }),
            // /proc/net/tcp: sl local remote state(0A = listening) …
            [_, local, _, "0A", ..] => proc_address(local).map(|(host, local_only, port)| (host, local_only, port, String::new())),
            _ => None,
        };
        let Some((host, local_only, port, name)) = found else { continue };
        let server = matches!(name.as_str(), "sshd" | "sshd-session" | "dropbear") || (name.is_empty() && (port == 22 || port == ssh_port));
        if port == 0 || server {
            continue;
        }
        let new = Listening { to: written(&host, port), port, program: name, local_only };
        let key = (port >= EPHEMERAL, port);
        let room = ports.len() < LISTED;
        match ports.get_mut(&key) {
            // Several addresses, one row: `localhost` reaches it where any of them is that.
            Some(old) => {
                if host == "localhost" && parse_to(&old.to).is_some_and(|(h, _)| h != "localhost") {
                    (old.to, old.local_only) = (new.to, new.local_only);
                } else if old.to == new.to {
                    old.local_only &= new.local_only;
                }
                if old.program.is_empty() {
                    old.program = new.program;
                }
            }
            None if room => drop(ports.insert(key, new)),
            None => {}
        }
    }
    ports.into_values().collect()
}

/// A listener on 127.0.0.1:`port` that nothing else here answers for. Windows lets a program take
/// 127.0.0.1 while another has the port on every address, so that is tried first. `localhost` may
/// mean `::1` to a browser: the same port there stays bound for as long as this one is open, never
/// listened on, so a program started later can't answer in the server's place.
fn listener(port: u16) -> std::io::Result<Here> {
    let socket = |at: SocketAddr| {
        let s = if at.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
        // Elsewhere than Windows this only lets a port whose old connections are still closing be
        // taken again; on Windows it would let us take another program's.
        #[cfg(unix)]
        s.set_reuseaddr(true)?;
        s.bind(at)?;
        std::io::Result::Ok(s)
    };
    if port != 0 {
        for ip in [Ipv4Addr::UNSPECIFIED.into(), Ipv6Addr::UNSPECIFIED.into(), std::net::IpAddr::V6(Ipv6Addr::LOCALHOST)] {
            match socket(SocketAddr::new(ip, port)) {
                Err(e) if matches!(e.kind(), std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied) => return Err(e),
                // A computer without IPv6 has nothing there to clash with.
                _ => {}
            }
        }
    }
    let v4 = socket(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port))?.listen(128)?;
    // Without `reuseaddr`: on Linux two sockets that both set it may share a port until one listens.
    let port = v4.local_addr()?.port();
    let v6 = TcpSocket::new_v6().ok().and_then(|s| s.bind((Ipv6Addr::LOCALHOST, port).into()).is_ok().then_some(s));
    Ok(Here { v4, _v6: v6 })
}

/// A port held on this computer: the listener, and `::1` kept from others.
struct Here {
    v4: TcpListener,
    _v6: Option<TcpSocket>,
}

/// A listener for remote port `port`: on `want`, else the next free one. A port below 1024 that
/// this computer won't give goes 8000 higher (80 to 8080).
fn take_port(want: u16) -> std::io::Result<Here> {
    if let Ok(l) = listener(want) {
        return Ok(l);
    }
    let from = if want < 1024 { want + 8000 } else { want.saturating_add(1) };
    (from..=from.saturating_add(100)).find_map(|p| listener(p).ok()).map_or_else(|| listener(0), Ok)
}

/// What stops a port: the server's settings, or nothing answering there.
fn problem(e: &russh::Error) -> &'static str {
    match e {
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited) => "refused",
        _ => "closed",
    }
}

/// One open port; dropping it closes its listener and its connections.
struct Open {
    local: u16,
    traffic: Arc<Traffic>,
    /// The number the person chose here, if they did.
    chosen: Option<u16>,
    running: flow::Running,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.running.task.abort();
    }
}

/// An open port as the UI shows it.
#[derive(serde::Serialize)]
pub struct View {
    pub to: String,
    pub local: u16,
    /// Not the number asked for, which was taken or not allowed.
    pub moved: bool,
    /// "", "refused" (the server allows no forwarding) or "closed" (nothing answers there).
    pub problem: String,
    pub url: String,
    pub traffic: flow::Stats,
}

/// A tab's ports as the panel shows them.
#[derive(serde::Serialize)]
pub struct State {
    pub connected: bool,
    /// The tab is of a saved session, which can remember them.
    pub saved: bool,
    /// "Open these again next time".
    pub reopen: bool,
    /// "ok" with `listed`; "offline", "unsupported" (not a server that is asked), "off" (the
    /// session says not to ask it), "failed", or "unasked".
    pub listing: &'static str,
    pub listed: Vec<Listening>,
    /// The ticked ports, open or not.
    pub wanted: Vec<String>,
    pub open: Vec<View>,
}

#[derive(Default)]
struct Inner {
    live: Option<Arc<Conn>>,
    /// Counts connections, so an old one that ends late takes nothing of the new one's away.
    epoch: u64,
    /// Why the server isn't asked what it listens on, if it isn't, and the port it's reached on.
    unasked: Option<&'static str>,
    ssh_port: u16,
    listed: Option<Vec<Listening>>,
    /// It was asked once and didn't answer as understood: not again on this connection.
    failed: bool,
    /// The ticks, with the number the person chose here, if any.
    wanted: BTreeMap<String, Option<u16>>,
    open: BTreeMap<String, Open>,
    /// The saved session this tab is of, by its id.
    session: Option<String>,
    reopen: bool,
    /// The tab is closed and waits out its grace time: nothing listens until it's reopened.
    held: bool,
    tell: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub struct Forwards(Mutex<Inner>);

/// Every tab's ports, so the tabs of one saved session can tell what the others have.
static TABS: Mutex<Vec<Weak<Forwards>>> = Mutex::new(Vec::new());
/// Held while ticked ports are opened, so two tabs connecting at once don't both open them.
static OPENING: Mutex<()> = Mutex::new(());

impl Default for Forwards {
    fn default() -> Self {
        Self(Mutex::new(Inner { reopen: true, ..Default::default() }))
    }
}

/// A tab's connection while it is up: dropping it closes every listener.
pub struct Connected {
    of: Arc<Forwards>,
    epoch: u64,
}

impl Drop for Connected {
    fn drop(&mut self) {
        let mut i = self.of.0.lock().unwrap();
        if i.epoch == self.epoch {
            (i.live, i.listed) = (None, None);
            i.open.clear();
            drop(i);
            self.of.changed();
        }
    }
}

impl Forwards {
    /// Says a port opened, closed or ran into something.
    fn changed(&self) {
        let tell = self.0.lock().unwrap().tell.clone();
        if let Some(tell) = tell {
            tell();
        }
    }

    /// What a new tab starts with: the saved session it is of (None: an address that was typed),
    /// that session's switch, and the ports it remembers. `tell` is called at every change.
    pub fn begin(self: &Arc<Self>, session: Option<String>, reopen: bool, ports: &[config::Port], tell: impl Fn() + Send + Sync + 'static) {
        {
            let mut tabs = TABS.lock().unwrap();
            tabs.retain(|t| t.strong_count() > 0);
            tabs.push(Arc::downgrade(self));
        }
        let connected = {
            let mut i = self.0.lock().unwrap();
            i.session = session;
            i.reopen = reopen;
            i.wanted = ports.iter().filter(|_| reopen).filter_map(|p| parse_to(&p.to).map(|(h, n)| (written(&h, n), p.local))).collect();
            i.tell = Some(Arc::new(tell));
            i.live.is_some()
        };
        // The connection may have been quicker than us.
        if connected {
            self.open_wanted();
        }
    }

    /// The tab is connected. `ask` is the server's name for itself (`SSH-2.0-…`), `quiet` the
    /// session's choice not to have it asked things.
    pub fn connected(self: &Arc<Self>, conn: Arc<Conn>, ask: &[u8], quiet: bool, ssh_port: u16) -> Connected {
        let epoch = {
            let mut i = self.0.lock().unwrap();
            i.epoch += 1;
            i.open.clear();
            (i.live, i.listed, i.failed, i.ssh_port) = (Some(conn), None, false, ssh_port);
            i.unasked = match (crate::stats::supported(ask), quiet) {
                (false, _) => Some("unsupported"),
                (true, true) => Some("off"),
                (true, false) => None,
            };
            // Switched off: what was ticked before the drop stays closed.
            if !i.reopen {
                i.wanted.clear();
            }
            i.epoch
        };
        self.open_wanted();
        Connected { of: self.clone(), epoch }
    }

    /// The other tabs of the same saved session.
    fn siblings(&self) -> Vec<Arc<Forwards>> {
        let Some(session) = self.0.lock().unwrap().session.clone() else { return vec![] };
        let all: Vec<_> = TABS.lock().unwrap().iter().filter_map(Weak::upgrade).collect();
        all.into_iter().filter(|t| !std::ptr::eq(t.as_ref(), self) && t.0.lock().unwrap().session.as_ref() == Some(&session)).collect()
    }

    /// Opens what is ticked, but for what another tab of the session has open already: that one is
    /// unticked here (a tick by hand still opens a second one, on another number).
    fn open_wanted(self: &Arc<Self>) {
        let one = OPENING.lock().unwrap();
        let wanted: Vec<_> = {
            let i = self.0.lock().unwrap();
            i.wanted.iter().filter(|_| !i.held).map(|(to, local)| (to.clone(), *local)).collect()
        };
        let others = self.siblings();
        for (to, local) in wanted {
            if others.iter().any(|t| t.0.lock().unwrap().open.contains_key(&to)) {
                self.0.lock().unwrap().wanted.remove(&to);
            } else {
                let _ = self.open(&to, local);
            }
        }
        drop(one);
        self.changed();
    }

    /// The tab was closed and runs on for its grace time (`on`), or was reopened.
    pub fn hold(self: &Arc<Self>, on: bool) {
        {
            let mut i = self.0.lock().unwrap();
            i.held = on;
            if on {
                i.open.clear();
            }
        }
        if on {
            self.changed();
        } else {
            self.open_wanted();
        }
    }

    /// An assistant or a script connects the tab again: what was ticked stays closed, as after its
    /// `reconnect`.
    pub fn leave_closed(&self) {
        self.0.lock().unwrap().wanted.clear();
    }

    /// Ticks `to` and listens for it here: on `local` if the person chose one.
    pub fn open(self: &Arc<Self>, to: &str, local: Option<u16>) -> Result<(), String> {
        let (host, port) = parse_to(to).ok_or("That isn't a port: give a number, or host:port.")?;
        let to = written(&host, port);
        let local = local.filter(|p| *p > 0);
        let (conn, traffic, status) = {
            let mut i = self.0.lock().unwrap();
            let conn = i.live.clone().ok_or("The tab isn't connected.")?;
            if i.open.get(&to).is_some_and(|o| local.is_none_or(|l| l == o.local)) {
                return Ok(());
            }
            // A new number for an open port is that number or none: the old one stays otherwise.
            let listener = match local {
                Some(n) if i.open.contains_key(&to) => listener(n).map_err(|_| "That number isn't free here.".to_string())?,
                _ => take_port(local.unwrap_or(port)).map_err(|e| format!("No port here could be opened: {e}"))?,
            };
            let here = listener.v4.local_addr().map_err(|e| e.to_string())?.port();
            let traffic = Arc::new(Traffic::default());
            let status = Arc::new(Mutex::new(String::new()));
            let task = tauri::async_runtime::spawn(serve(self.clone(), listener, conn.clone(), host.clone(), port, status.clone(), traffic.clone()));
            let running = flow::Running::new(task, status.clone(), traffic.clone(), Arc::new(AtomicBool::new(false)));
            i.open.insert(to.clone(), Open { local: here, traffic: traffic.clone(), chosen: local, running });
            i.wanted.insert(to, local);
            (conn, traffic, status)
        };
        self.probe(conn, host, port, status, traffic);
        self.changed();
        Ok(())
    }

    /// A channel opened and closed at once, to say by the port what stops it: a server that allows
    /// no forwarding says so now, not at the first program that tries.
    fn probe(self: &Arc<Self>, conn: Arc<Conn>, host: String, port: u16, status: Arc<Mutex<String>>, traffic: Arc<Traffic>) {
        let of = self.clone();
        tauri::async_runtime::spawn(async move {
            let before = traffic.total.load(std::sync::atomic::Ordering::Relaxed);
            let found = match conn.handle.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0).await {
                Ok(ch) => {
                    let _ = ch.close().await;
                    ""
                }
                Err(e) => problem(&e),
            };
            // A connection through the port since then has had its say.
            if traffic.total.load(std::sync::atomic::Ordering::Relaxed) == before && std::mem::replace(&mut *status.lock().unwrap(), found.into()) != found {
                of.changed();
            }
        });
    }

    /// Unticks `to`. When this returns, its port here is free again.
    pub async fn close(&self, to: &str) {
        let Some((host, port)) = parse_to(to) else { return };
        let to = written(&host, port);
        let open = {
            let mut i = self.0.lock().unwrap();
            i.wanted.remove(&to);
            i.open.remove(&to)
        };
        if let Some(mut open) = open {
            open.running.task.abort();
            let _ = (&mut open.running.task).await;
        }
        self.changed();
    }

    /// The saved session, if any, and what it should remember: the switch and, while that's on,
    /// the ticks.
    /// The ticks are those of all the session's tabs, this one's numbers first.
    pub fn memory(&self) -> (Option<String>, bool, Vec<config::Port>) {
        let others = self.siblings();
        let (session, reopen, mut ticks) = {
            let i = self.0.lock().unwrap();
            (i.session.clone(), i.reopen, i.wanted.clone())
        };
        for t in others {
            for (to, local) in &t.0.lock().unwrap().wanted {
                ticks.entry(to.clone()).or_insert(*local);
            }
        }
        let ports = ticks.into_iter().filter(|_| reopen).map(|(to, local)| config::Port { to, local }).collect();
        (session, reopen, ports)
    }

    /// The switch is the session's: every tab of it shows the same.
    pub fn set_reopen(&self, on: bool) {
        self.0.lock().unwrap().reopen = on;
        self.changed();
        for t in self.siblings() {
            t.0.lock().unwrap().reopen = on;
            t.changed();
        }
    }

    /// Asks the server what it listens on, unless it isn't one to ask. One that didn't answer as
    /// understood is asked again only when the person asks (`again`), not by the panel's timer.
    /// Ports that nothing answered are tried once more too: the service may have started.
    pub async fn refresh(self: &Arc<Self>, again: bool) {
        let silent: Vec<_> = {
            let i = self.0.lock().unwrap();
            let closed = i.open.iter().filter(|(_, o)| *o.running.status.lock().unwrap() == "closed");
            closed.filter_map(|(to, o)| Some((i.live.clone()?, parse_to(to)?, o.running.status.clone(), o.traffic.clone()))).collect()
        };
        for (conn, (host, port), status, traffic) in silent {
            self.probe(conn, host, port, status, traffic);
        }
        let (conn, ssh_port, epoch) = {
            let mut i = self.0.lock().unwrap();
            i.failed &= !again;
            match &i.live {
                Some(c) if i.unasked.is_none() && !i.failed => (c.clone(), i.ssh_port, i.epoch),
                _ => return,
            }
        };
        let answer = tokio::time::timeout(LIST_TIMEOUT, ask(&conn)).await.ok().flatten();
        let mut i = self.0.lock().unwrap();
        if i.epoch == epoch {
            match answer {
                Some(text) => (i.listed, i.failed) = (Some(listeners(&text, ssh_port)), false),
                None => (i.listed, i.failed) = (None, true),
            }
        }
    }

    /// The ports open now, with their traffic.
    pub fn open_ports(&self) -> Vec<View> {
        let mut i = self.0.lock().unwrap();
        i.open
            .iter_mut()
            .map(|(to, o)| {
                let port = parse_to(to).map_or(0, |(_, p)| p);
                let traffic = o.running.stats();
                let problem = o.running.status.lock().unwrap().clone();
                View { to: to.clone(), local: o.local, moved: o.local != o.chosen.unwrap_or(port), problem, url: url(port, o.local), traffic }
            })
            .collect()
    }

    pub fn state(&self) -> State {
        let open = self.open_ports();
        let i = self.0.lock().unwrap();
        let listing = match (&i.live, i.unasked) {
            (None, _) => "offline",
            (_, Some(why)) => why,
            _ if i.failed => "failed",
            _ if i.listed.is_some() => "ok",
            _ => "unasked",
        };
        State {
            connected: i.live.is_some(),
            saved: i.session.is_some(),
            reopen: i.reopen,
            listing,
            listed: i.listed.clone().unwrap_or_default(),
            wanted: i.wanted.keys().cloned().collect(),
            open,
        }
    }
}

/// What the server answers [`SCRIPT`] with, between its two marks; None for anything else.
async fn ask(conn: &Conn) -> Option<String> {
    let mut ch = conn.session().await.ok()?;
    ch.exec(true, SCRIPT).await.ok()?;
    ch.eof().await.ok()?;
    let mut out = vec![];
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                out.extend_from_slice(&data);
                if out.len() > LIST_CAP {
                    break;
                }
            }
            ChannelMsg::Close | ChannelMsg::Failure => break,
            _ => {}
        }
    }
    let _ = ch.close().await;
    let text = String::from_utf8_lossy(&out);
    let (_, rest) = text.split_once("@ports\n")?;
    Some(rest.split_once("@end")?.0.to_string())
}

/// Each connection to `listener` goes to `host`:`port` as the server reaches it.
async fn serve(of: Arc<Forwards>, listener: Here, conn: Arc<Conn>, host: String, port: u16, status: Arc<Mutex<String>>, traffic: Arc<Traffic>) {
    let _cut = ssh::Cut(traffic.clone());
    loop {
        let Ok((tcp, peer)) = listener.v4.accept().await else {
            // Out of descriptors, or a client gone before it was taken: not the end of the port.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let _ = tcp.set_nodelay(true);
        let (of, conn, host, status, traffic) = (of.clone(), conn.clone(), host.clone(), status.clone(), traffic.clone());
        tokio::spawn(async move {
            let ch = conn.handle.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", peer.port().into()).await;
            let found = ch.as_ref().err().map_or("", problem);
            if std::mem::replace(&mut *status.lock().unwrap(), found.into()) != found {
                of.changed();
            }
            match ch {
                Ok(ch) => ssh::pump(tcp, ch.into_stream(), &traffic).await,
                // A reset, as a closed port answers: not an empty reply that reads as the server's.
                Err(_) => drop(tcp.set_zero_linger()),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::Prompter;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    fn rows(text: &str) -> Vec<(String, String, bool)> {
        listeners(text, 2222).into_iter().map(|l| (l.to, l.program, l.local_only)).collect()
    }

    fn row(to: &str, program: &str, local: bool) -> (String, String, bool) {
        (to.into(), program.into(), local)
    }

    #[test]
    fn ss_is_read() {
        let text = concat!(
            "State  Recv-Q Send-Q Local Address:Port  Peer Address:PortProcess\n",
            "LISTEN 0      511          0.0.0.0:80         0.0.0.0:*    users:((\"nginx\",pid=7,fd=6),(\"nginx\",pid=8,fd=6))\n",
            "LISTEN 0      511             [::]:80            [::]:*    users:((\"nginx\",pid=7,fd=7))\n",
            "LISTEN 0      128          0.0.0.0:22         0.0.0.0:*\n",
            "LISTEN 0      128          0.0.0.0:2200       0.0.0.0:*    users:((\"sshd\",pid=1,fd=3))\n",
            "LISTEN 0      4096   127.0.0.53%lo:53         0.0.0.0:*\n",
            "LISTEN 0      128        127.0.0.1:5432       0.0.0.0:*\n",
            "LISTEN 0      128            [::1]:6379          [::]:*\n",
            "LISTEN 0      128                *:9100             *:*    users:((\"node_exporter\",pid=9,fd=3))\n",
            "LISTEN 0      128         10.0.0.5:8000       0.0.0.0:*\n",
            "LISTEN 0      128        127.0.0.1:40123      0.0.0.0:*\n",
            "LISTEN 0      128               :::8080            :::*\n",
        );
        assert_eq!(
            rows(text),
            [
                row("127.0.0.53:53", "", true),
                row("80", "nginx", false),
                row("5432", "", true),
                row("6379", "", true),
                row("10.0.0.5:8000", "", false),
                row("8080", "", false),
                row("9100", "node_exporter", false),
                row("40123", "", true),
            ]
        );
    }

    #[test]
    fn netstat_is_read_busybox_and_not() {
        let text = concat!(
            "Active Internet connections (only servers)\n",
            "Proto Recv-Q Send-Q Local Address           Foreign Address         State       PID/Program name    \n",
            "tcp        0      0 0.0.0.0:22              0.0.0.0:*               LISTEN      -\n",
            "tcp        0      0 0.0.0.0:80              0.0.0.0:*               LISTEN      812/nginx: master pro\n",
            "tcp        0      0 127.0.0.1:9000          0.0.0.0:*               LISTEN      13/php-fpm\n",
            "tcp        0      0 :::443                  :::*                    LISTEN      -\n",
            "tcp        0      0 :::22                   :::*                    LISTEN      1/sshd\n",
            "tcp6       0      0 ::ffff:127.0.0.1:8005   :::*                    LISTEN      44/java\n",
            "udp        0      0 0.0.0.0:68              0.0.0.0:*                           -\n",
            "tcp        0      0 10.0.0.2:41000          10.0.0.3:443            ESTABLISHED 5/curl\n",
        );
        assert_eq!(rows(text), [row("80", "nginx", false), row("443", "", false), row("8005", "java", true), row("9000", "php-fpm", true)]);
    }

    #[test]
    fn the_kernels_tables_are_read() {
        let text = concat!(
            "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n",
            "   0: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1\n",
            "   1: 0100007F:1538 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 2 1\n",
            "   2: 0100007F:9999 0100007F:1538 01 00000000:00000000 00:00000000 00000000     0        0 3 1\n",
            "   3: 0500000A:1F40 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4 1\n",
            "  sl  local_address                         remote_address                        st\n",
            "   0: 00000000000000000000000000000000:01BB 00000000000000000000000000000000:0000 0A x\n",
            "   1: 00000000000000000000000001000000:18EB 00000000000000000000000000000000:0000 0A x\n",
            "   2: 0000000000000000FFFF00000100007F:1F90 00000000000000000000000000000000:0000 0A x\n",
        );
        assert_eq!(rows(text), [row("80", "", false), row("443", "", false), row("5432", "", true), row("6379", "", true), row("10.0.0.5:8000", "", false), row("8080", "", true)]);
    }

    #[test]
    fn a_hostile_list_is_bounded() {
        let name = format!("LISTEN 0 1 0.0.0.0:80 0.0.0.0:* users:((\"\x1b[31m<img>{}\",pid=1,fd=1))", "x".repeat(200));
        let l = &listeners(&name, 22)[0];
        assert!(l.program.len() == 32 && l.program.starts_with("[31m<img>"), "{:?}", l.program);
        let many: String = (1000..3000).map(|p| format!("LISTEN 0 1 0.0.0.0:{p} 0.0.0.0:*\n")).collect();
        assert_eq!(listeners(&many, 22).len(), LISTED);
        for bad in ["LISTEN", "LISTEN 0 1 nowhere:80 x", "LISTEN 0 1 0.0.0.0:0 x", "LISTEN 0 1 0.0.0.0:99999 x", "0: zz:zz 0 0A", "0: 00:0050 0 0A", "sh: ss: not found"] {
            assert!(listeners(bad, 22).is_empty(), "{bad}");
        }
    }

    #[test]
    fn long_lines_and_the_servers_own_port() {
        let workers: String = (0..200).map(|p| format!("(\"nginx\",pid={p},fd=6),")).collect();
        let text = format!("@ssh 10.0.0.9 50000 10.0.0.2 2200\nLISTEN 0 511 0.0.0.0:80 0.0.0.0:* users:({workers})\nLISTEN 0 1 0.0.0.0:2200 0.0.0.0:*\nLISTEN 0 1 0.0.0.0:8080 0.0.0.0:*\n");
        // Reached through a router's 8080, which is not where the server's SSH listens.
        let ports: Vec<_> = listeners(&text, 8080).into_iter().map(|l| (l.port, l.program)).collect();
        assert_eq!(ports, [(80, "nginx".to_string()), (8080, String::new())]);
    }

    #[test]
    fn typed_ports() {
        for (typed, to) in [(" 8080 ", "8080"), ("localhost:80", "80"), ("127.0.0.1:80", "80"), ("[::1]:80", "80"), ("db:5432", "db:5432"), ("10.0.0.5:80", "10.0.0.5:80"), ("[fd00::1]:80", "[fd00::1]:80")] {
            let (h, p) = parse_to(typed).unwrap();
            assert_eq!(written(&h, p), to, "{typed}");
        }
        for bad in ["", "0", "65536", "abc", "db:", ":80", "::1", "a b:80", "db:80:90", "[db:80", "x;rm:80"] {
            assert_eq!(parse_to(bad), None, "{bad:?}");
        }
        assert_eq!(url(80, 8080), "http://localhost:8080");
        assert_eq!(url(443, 8443), "https://localhost:8443");
        assert_eq!(url(3000, 3000), "http://localhost:3000");
    }

    #[tokio::test]
    async fn a_taken_port_gives_the_next() {
        // Taken on 127.0.0.1, then on every address (which Windows would otherwise let us share).
        for at in ["127.0.0.1:0", "0.0.0.0:0"] {
            let other = std::net::TcpListener::bind(at).unwrap();
            let port = other.local_addr().unwrap().port();
            let got = take_port(port).unwrap().v4.local_addr().unwrap();
            assert!(got.port() != port && got.ip().is_loopback(), "{at}: {got}");
        }
        let low = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        drop(low);
        let other = listener(917).ok();
        let got = take_port(917).unwrap().v4.local_addr().unwrap().port();
        assert!(other.is_none() || got >= 8917, "a low port that can't be had goes high: {got}");
    }

    /// A tab's connection to the in-process server, whose user "noforward" may forward nothing and
    /// whose port 9 is closed; everything else echoes.
    async fn connection(user: &str) -> Arc<Conn> {
        crate::ssh::tests::test_home();
        let port = crate::ssh::tests::echo_server(russh::Preferred::DEFAULT).await;
        let (prompt, rx) = Prompter::new();
        std::thread::spawn(move || {
            for req in rx {
                let answer = (req.title == "Password").then(|| ("pw".into(), false));
                let answer = answer.or_else(|| (req.input.is_none()).then(|| (String::new(), false)));
                let _ = req.reply.send(answer);
            }
        });
        let target = crate::config::Endpoint { host: "127.0.0.1".into(), port, user: user.into(), ..Default::default() };
        Arc::new(ssh::connect(&target, None, &ssh::Options::carrier(), &prompt, None).await.unwrap())
    }

    async fn until(what: impl Fn() -> bool) {
        for _ in 0..500 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it didn't happen");
    }

    async fn through(local: u16) -> std::io::Result<Vec<u8>> {
        let mut c = TcpStream::connect(("127.0.0.1", local)).await?;
        c.write_all(b"over the tab").await?;
        let mut back = vec![0; 12];
        c.read_exact(&mut back).await?;
        Ok(back)
    }

    const OPENSSH: &[u8] = b"SSH-2.0-OpenSSH_9.2";

    #[tokio::test(flavor = "multi_thread")]
    async fn ports_open_close_and_come_back() {
        let conn = connection("tester").await;
        let of = Arc::new(Forwards::default());
        let told = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let t = told.clone();
        of.begin(Some("s1".into()), true, &[config::Port { to: "localhost:7".into(), local: None }], move || {
            t.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        assert!(of.open("8", None).is_err(), "nothing opens without a connection");
        let up = of.connected(conn.clone(), OPENSSH, false, 22);
        // The remembered one is open, and works, many at once.
        let local = of.open_ports()[0].local;
        let all: Vec<_> = (0..50).map(|_| tokio::spawn(through(local))).collect();
        for one in all {
            assert_eq!(one.await.unwrap().unwrap(), b"over the tab");
        }
        assert_eq!(of.open_ports()[0].traffic_total(), 50);
        // A number the person chose, kept with the tick.
        let free = listener(0).unwrap().v4.local_addr().unwrap().port();
        // Nobody takes `::1` behind an open port, or `localhost` would answer with theirs.
        if std::net::TcpListener::bind("[::1]:0").is_ok() {
            assert!(std::net::TcpListener::bind(("::1", local)).is_err());
        }
        of.open("db:5432", Some(free)).unwrap();
        assert_eq!(of.memory().2, [config::Port { to: "7".into(), local: None }, config::Port { to: "db:5432".into(), local: Some(free) }]);
        // A new number that can't be had leaves the port where it is.
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(of.open("db:5432", Some(taken.local_addr().unwrap().port())).is_err());
        assert!(of.open_ports().iter().any(|p| p.to == "db:5432" && p.local == free));
        of.close("db:5432").await;
        assert!(listener(free).is_ok(), "closed, its port is free at once");
        assert_eq!(of.memory().2.len(), 1);
        // The connection ends: nothing listens, the tick stays, and the next one opens it again.
        let mut open = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
        open.write_all(b"x").await.unwrap();
        open.read_exact(&mut [0]).await.unwrap();
        drop(up);
        until(|| listener(local).is_ok()).await;
        assert!(matches!(open.read(&mut [0]).await, Ok(0) | Err(_)), "and its connections end");
        let state = of.state();
        assert!(!state.connected && state.open.is_empty() && state.wanted == ["7"] && state.listing == "offline");
        let up = of.connected(conn.clone(), OPENSSH, false, 22);
        assert_eq!(through(of.open_ports()[0].local).await.unwrap(), b"over the tab");
        // An older connection ending late takes nothing away.
        let again = of.connected(conn.clone(), OPENSSH, false, 22);
        drop(up);
        assert_eq!(of.open_ports().len(), 1);
        // A closed tab listens to nothing until it's reopened.
        of.hold(true);
        assert!(of.open_ports().is_empty() && of.state().wanted == ["7"]);
        of.hold(false);
        assert_eq!(of.open_ports().len(), 1);
        drop(again);
        // Switched off: nothing is remembered, and nothing comes back.
        of.set_reopen(false);
        assert!(of.memory().2.is_empty());
        let _up = of.connected(conn, OPENSSH, false, 22);
        assert!(of.open_ports().is_empty() && of.state().wanted.is_empty());
        // An assistant connecting the tab again opens nothing.
        let _up = of.connected(connection("tester").await, OPENSSH, false, 22);
        of.open("7", None).unwrap();
        of.leave_closed();
        let _up = of.connected(connection("tester").await, OPENSSH, false, 22);
        assert!(of.open_ports().is_empty());
        assert!(told.load(std::sync::atomic::Ordering::Relaxed) > 3);
    }

    impl View {
        fn traffic_total(&self) -> u64 {
            serde_json::to_value(&self.traffic).unwrap()["total"].as_u64().unwrap()
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn tabs_of_one_session_share_the_ticks_and_the_switch() {
        let conn = connection("tester").await;
        let ticked = [config::Port { to: "7".into(), local: None }];
        let (a, b) = (Arc::new(Forwards::default()), Arc::new(Forwards::default()));
        a.begin(Some("twice".into()), true, &ticked, || ());
        let _a = a.connected(conn.clone(), OPENSSH, false, 22);
        b.begin(Some("twice".into()), true, &ticked, || ());
        let _b = b.connected(conn, OPENSSH, false, 22);
        assert!(a.open_ports().len() == 1 && b.open_ports().is_empty() && b.state().wanted.is_empty(), "not opened twice");
        b.open("8", None).unwrap();
        assert_eq!(a.memory().2.len(), 2, "both tabs' ticks are remembered");
        b.set_reopen(false);
        assert!(!a.state().reopen && a.memory().2.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refusals_are_said_by_the_port() {
        for (user, to, why) in [("noforward", "80", "refused"), ("tester", "9", "closed")] {
            let of = Arc::new(Forwards::default());
            let _up = of.connected(connection(user).await, b"SSH-2.0-Cisco-1.25", false, 22);
            of.open(to, None).unwrap();
            until(|| of.open_ports()[0].problem == why).await;
            // The local connection ends as a refused one; the listing of it stays.
            assert!(through(of.open_ports()[0].local).await.is_err());
            assert_eq!(of.open_ports().len(), 1);
            assert_eq!(of.state().listing, "unsupported", "typed ports work on any server");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_not_understood_is_asked_for_once() {
        let conn = connection("tester").await;
        let of = Arc::new(Forwards::default());
        let _up = of.connected(conn.clone(), OPENSSH, true, 22);
        of.refresh(false).await;
        assert_eq!(of.state().listing, "off");
        let _up = of.connected(conn, OPENSSH, false, 22);
        assert_eq!(of.state().listing, "unasked");
        of.refresh(false).await;
        // The test server only repeats the command line.
        assert_eq!(of.state().listing, "failed");
        of.0.lock().unwrap().listed = Some(vec![]);
        of.refresh(false).await;
        assert!(of.0.lock().unwrap().listed.is_some(), "the timer doesn't ask again");
        of.refresh(true).await;
        assert!(of.0.lock().unwrap().listed.is_none(), "the person's Refresh does");
    }
}
