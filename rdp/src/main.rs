//! xtermium RDP helper: runs one IronRDP session and streams changed screen areas to xtermium
//! over stdout; input and control arrive on stdin (see `rdp_proto.rs`).
//! It is a separate process because IronRDP's crypto stack can't share a lockfile with russh.

#[allow(dead_code)] // each binary uses one direction
#[path = "../../src/rdp_proto.rs"]
mod proto;
mod clip;
mod drive;
mod reach;
mod h264;
mod sound;
#[cfg(target_os = "macos")]
mod videotoolbox;
#[cfg(windows)]
mod ole;

use anyhow::{Context, Result, bail};
use ironrdp_connector::connection_activation::ConnectionActivationState;
use ironrdp_connector::{self as connector, Sequence as _, BitmapConfig, ClientConnector, ConnectionOutcome, Credentials, DesktopSize, ServerName};
use ironrdp_core::WriteBuf;
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_displaycontrol::pdu::MonitorLayoutEntry;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::gcc::{self, KeyboardType};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags};
use ironrdp_pdu::nego::SecurityProtocol;
use ironrdp_pdu::rdp::capability_sets::{InputFlags, MajorPlatformType, client_codecs_capabilities};
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_pdu::rdp::server_redirection::{ServerRedirectionFlags, ServerRedirectionPdu};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput, GracefulDisconnectReason};
use ironrdp_tokio::{FramedWrite, TokioFramed};
use proto::{FromHelper, ToHelper};
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};

/// Changed areas are collected this long and sent as one frame: far fewer messages to relay
/// and draw, and an area that changes twice is copied once. The UI draws at most once per
/// display refresh anyway.
const BATCH: Duration = Duration::from_millis(5);

/// A frame bigger than this is sent in parts (the protocol caps a message at 64 MiB).
const MAX_FRAME: usize = 32 << 20;

/// Frames on their way to the window at most: the next one waits for `ToHelper::Drawn`, and the
/// changes meanwhile merge into it. Without this a window that draws slower than the desktop
/// changes (dragging a window, video) gets a growing backlog, and the picture falls behind.
const IN_FLIGHT: u8 = 2;
/// A frame still goes this long after the last one when no `Drawn` came: a window that's gone
/// (the tab moving to another) or never answers mustn't stop the picture.
const STALL: Duration = Duration::from_millis(250);

/// A desktop that is connected and has sent no picture for this long is said to be waiting: the
/// tab would else read "up" over a black pane (GNOME shares no screen while it is locked).
const NO_PICTURE: Duration = Duration::from_secs(5);

/// Typed text goes one character per this on average, a few at a time at most. A desktop fed a
/// paste's worth of characters at once garbles them: Windows Terminal reorders and drops some.
/// ponytail: a fixed pace, so 4 KB of text takes about 16 s; a clipboard channel would be instant.
const PACE: Duration = Duration::from_millis(4);
/// How far typing may catch up at once: timers wake about every 15 ms on Windows, so one
/// character per wake-up would be four times slower than `PACE`.
const BURST: u32 = 4;

/// What is typed or clicked waits this long at most for the desktop to take what the clipboard here
/// holds: pressed at once, Ctrl+V would paste what was copied before.
const TAKE: Duration = Duration::from_secs(1);
/// And a drop this long: a desktop that hasn't taken the files by then gets no click and no paste.
const TAKE_DROP: Duration = Duration::from_secs(5);
/// Between a drop's click and its Ctrl+V: the window clicked comes to the front first.
const FRONT: Duration = Duration::from_millis(250);

/// A connection lost on the network is tried again this many times, after these waits (seconds).
const RETRY: [u64; 6] = [1, 2, 4, 8, 15, 30];

/// Connecting gives up after this long: a server that takes the TCP connection, then says nothing.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Server redirections followed in a row at most, so two servers sending the client to each
/// other end with an error.
const MAX_REDIRECTS: usize = 8;

/// Ctrl, Alt and the Windows keys (scancodes).
const MODIFIERS: [u16; 6] = [0x1D, 0xE01D, 0x38, ALT_GR, 0xE05B, 0xE05C];
/// The right Alt's scancode: AltGr where a layout has it.
const ALT_GR: u16 = 0xE038;

fn main() {
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        while let Ok(m) = ToHelper::read(&mut stdin) {
            if in_tx.send(m).is_err() {
                break;
            }
        }
        // stdin closed = xtermium went away; the dropped sender ends the session.
    });
    // For finding out why a desktop misbehaves: what IronRDP's crates say as they work, written
    // to the file `XTERMIUM_RDP_TRACE` names (nothing without it). It can hold file names and
    // what was typed: for the person's own eyes.
    if let Some(file) = std::env::var_os("XTERMIUM_RDP_TRACE").and_then(|p| std::fs::File::create(p).ok()) {
        let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::DEBUG).with_ansi(false).with_writer(std::sync::Mutex::new(file)).try_init();
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let reason = match rt.block_on(run(in_rx)) {
        Ok(r) => r,
        Err(e) => format!("{e:#}"),
    };
    let _ = send(&FromHelper::Closed(reason));
    // Everything said goes out before the process ends.
    if let Some((tx, thread)) = OUT.lock().unwrap_or_else(|e| e.into_inner()).take() {
        drop(tx);
        let _ = thread.join();
    }
}

/// Signed out, or chose Disconnect, from inside the session. IronRDP passes the server's
/// reason on as text only, so compare with its own text for those codes.
fn signed_out(reason: &GracefulDisconnectReason) -> bool {
    use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode as Code};
    let GracefulDisconnectReason::Other(text) = reason else { return false };
    [Code::LogoffByUser, Code::RpcInitiatedDisconnectByuser]
        .into_iter()
        .any(|c| *text == ErrorInfo::ProtocolIndependentCode(c).description())
}

/// Why the server ended the session, as the tab says it: plain words for the usual ends (the UI
/// translates these sentences, `SAID` in Rdp.svelte), the server's own text for the rest.
fn ended(reason: &GracefulDisconnectReason) -> String {
    use ironrdp_pdu::rdp::server_error_info::{
        ErrorInfo, ProtocolIndependentCode as Code, ProtocolIndependentLicensingCode as Licence,
    };
    let GracefulDisconnectReason::Other(text) = reason else {
        // The server hung up saying no more (xrdp, when the desktop's session ends).
        return "The server ended the session.".into();
    };
    let code = |c| ErrorInfo::ProtocolIndependentCode(c).description();
    let licence = |c| ErrorInfo::ProtocolIndependentLicensingCode(c).description();
    let plain = [
        (code(Code::LogoffByUser), "You signed out of the desktop."),
        (code(Code::RpcInitiatedDisconnectByuser), "You disconnected from inside the desktop."),
        (code(Code::RpcInitiatedLogoff), "An administrator signed you out on the server."),
        (code(Code::RpcInitiatedDisconnect), "An administrator disconnected this session."),
        (code(Code::DisconnectedByOtherconnection), "Another connection signed in and took over the desktop."),
        (code(Code::IdleTimeout), "The server ended the session because it sat idle too long."),
        (code(Code::LogonTimeout), "The session reached the server's time limit."),
        (code(Code::ServerShutdown), "The server is shutting down."),
        (code(Code::ServerReboot), "The server is restarting."),
        (code(Code::ServerDeniedConnection), "The server refused the connection."),
        (code(Code::ServerInsufficientPrivileges), "This user isn't allowed to sign in over Remote Desktop."),
        (licence(Licence::NoLicenseServer), "The server found no Remote Desktop licence server."),
        (licence(Licence::NoLicense), "The server has no Remote Desktop licence left for this connection."),
        (licence(Licence::NoRemoteConnections), "The server isn't licensed for remote connections."),
    ];
    plain.into_iter().find(|(said, _)| said == text).map_or_else(|| text.clone(), |(_, plain)| plain.into())
}

/// What goes to xtermium, in order, written by a thread of its own: a full-screen frame takes several
/// milliseconds to go through the pipe, and the session meanwhile reads the next and answers.
/// (`IN_FLIGHT` keeps frames from piling up here.)
static OUT: std::sync::Mutex<Option<(Parts, std::thread::JoinHandle<()>)>> = std::sync::Mutex::new(None);
/// Messages to the thread, each in its parts.
type Parts = std::sync::mpsc::Sender<Vec<Vec<u8>>>;

fn send(m: &FromHelper) -> std::io::Result<()> {
    let mut bytes = vec![];
    m.write(&mut bytes)?;
    put(vec![bytes])
}

/// Hands over a message, in as many parts as it is in. Fails once xtermium stopped listening.
fn put(parts: Vec<Vec<u8>>) -> std::io::Result<()> {
    let mut out = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let (tx, _) = out.get_or_insert_with(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<Vec<u8>>>();
        let thread = std::thread::spawn(move || {
            use std::io::Write as _;
            for parts in rx {
                let mut stdout = std::io::stdout().lock();
                if parts.iter().try_for_each(|p| stdout.write_all(p)).and_then(|()| stdout.flush()).is_err() {
                    return;
                }
            }
        });
        (tx, thread)
    });
    tx.send(parts).map_err(|_| std::io::ErrorKind::BrokenPipe.into())
}

/// `sleep_until`, but at once for a time that has come: a timer wakes up to 15 ms late on Windows,
/// which every typed letter's echo would wait.
async fn until(t: Instant) {
    if t > Instant::now() {
        sleep_until(t).await;
    }
}

/// An error with what is behind it: IronRDP names the step alone ("custom error"), which says nothing.
fn with_causes(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        // A cause that only repeats its wrapper adds nothing.
        if !text.ends_with(&c.to_string()) {
            text += &format!(": {c}");
        }
        cause = c.source();
    }
    text
}

/// What to sign in with, from `ToHelper::Connect`.
#[derive(Clone)]
struct Login {
    host: String,
    port: u16,
    user: String,
    domain: String,
    password: String,
    quality: u8,
    /// Where the desktop's sound plays, as `ToHelper::Connect`'s `sound`.
    sound: u8,
    /// The folder the desktop gets as a drive, "" for none.
    folder: String,
    /// The desktop hears this computer's microphone.
    microphone: bool,
    /// The domain controller Kerberos signs in through, "" for NTLM.
    kdc: String,
    /// The RD Gateway the server is reached through, "" for none.
    gateway: String,
}

/// The keys the user trusted in this run: a reconnection must find the same ones.
#[derive(Default)]
struct Trusted {
    server: Option<Vec<u8>>,
    /// The RD Gateway's, when its certificate is one this computer doesn't trust by itself.
    gateway: Option<Vec<u8>>,
}

/// Asks the user `question` about a key, and waits for the answer.
async fn trusts(question: FromHelper, rx: &mut mpsc::UnboundedReceiver<ToHelper>, kit: &clip::Kit) -> Result<bool> {
    send(&question)?;
    loop {
        match rx.recv().await {
            Some(ToHelper::Trust(yes)) => return Ok(yes),
            None | Some(ToHelper::Close) => return Ok(false),
            Some(ToHelper::ClipVirtual) => kit.look(),
            Some(ToHelper::Drop { .. }) => send(&FromHelper::Dropped(false))?,
            Some(m) => _ = take_offer(m, kit),
        }
    }
}

async fn run(mut rx: mpsc::UnboundedReceiver<ToHelper>) -> Result<String> {
    let Some(ToHelper::Connect { host, port, user, domain, password, width, height, quality, sound, scale, folder, microphone, kdc, gateway }) = rx.recv().await else {
        bail!("expected Connect");
    };
    let login = Login { host, port, user, domain, password, quality, sound, folder, microphone, kdc, gateway };
    // The desktop size and scaling the pane last asked for: a reconnection asks for them again.
    let mut size = (width, height, scale);
    let mut trusted = Trusted::default();
    // The shared clipboard: what this side offers outlives a connection.
    let mut kit = clip::Kit::new();
    let mut tries = 0;
    loop {
        let mut up = false;
        let err = match session(&login, &mut size, &mut rx, &mut trusted, &mut up, &mut kit).await {
            Ok(reason) => return Ok(reason),
            Err(e) => e,
        };
        if up {
            tries = 0;
        }
        // Only a connection that worked and then broke on the network is tried again: a wrong
        // password or a changed certificate stays an error.
        if trusted.server.is_none() || !lost(&err) || tries == RETRY.len() {
            return Err(err);
        }
        let until = Instant::now() + Duration::from_secs(RETRY[tries]);
        tries += 1;
        send(&FromHelper::Status(format!("connection lost, reconnecting ({tries} of {})…", RETRY.len())))?;
        loop {
            tokio::select! {
                _ = sleep_until(until) => break,
                msg = rx.recv() => match msg {
                    None | Some(ToHelper::Close) => return Ok("disconnected".into()),
                    Some(ToHelper::Resize { width, height, scale }) => size = (width, height, scale),
                    Some(ToHelper::ClipVirtual) => kit.look(),
                    Some(ToHelper::Drop { .. }) => send(&FromHelper::Dropped(false))?,
                    Some(m) => _ = take_offer(m, &kit),
                },
                Some(e) = kit.events.recv() => match e {
                    // A paste here of the lost connection's files: it can't be read any more.
                    clip::Event::Read(r) => _ = r.reply.send(None),
                    clip::Event::Found(Some((id, files))) => kit.set(clip::Offer::Virtual(id, files)),
                    _ => {}
                },
            }
        }
    }
}

/// Notes what this side's clipboard offers from now on, if that's what `m` says (else it's input,
/// given back).
fn take_offer(m: ToHelper, kit: &clip::Kit) -> Option<ToHelper> {
    kit.set(match m {
        ToHelper::ClipText(t) if !t.is_empty() && t.len() <= clip::MAX_TEXT => clip::Offer::Text(t),
        ToHelper::ClipFiles(f) => clip::Offer::Files(f.into_iter().map(Into::into).collect()),
        ToHelper::ClipImage { dib, png } if dib.len().max(png.len()) <= clip::MAX_IMAGE => clip::Offer::Image { dib, png },
        ToHelper::ClipText(_) | ToHelper::ClipImage { .. } => clip::Offer::Nothing,
        m => return Some(m),
    });
    None
}

/// The network failed (as opposed to the server or the login saying no).
fn lost(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<std::io::Error>())
}

/// `fut`, or an error once it has taken `CONNECT_TIMEOUT`.
async fn within<T>(fut: impl Future<Output = T>) -> Result<T> {
    timeout(CONNECT_TIMEOUT, fut)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "the server stopped answering").into())
}

/// One session: connects to `login`, then to wherever the server redirects it (GNOME's Remote
/// Login hands the signed-in user to their own session this way), until it ends. A reconnection
/// starts again at `login`: an RDSTLS redirection's password works once, and the first server
/// gives a fresh one.
async fn session(
    login: &Login,
    size: &mut (u16, u16, u16),
    rx: &mut mpsc::UnboundedReceiver<ToHelper>,
    trusted: &mut Trusted,
    up: &mut bool,
    kit: &mut clip::Kit,
) -> Result<String> {
    let mut hop: Option<Hop> = None;
    for _ in 0..=MAX_REDIRECTS {
        match connect(login, hop.as_ref(), size, rx, trusted, up, kit).await? {
            Next::Done(reason) => return Ok(reason),
            Next::Redirect(pdu) => {
                let next = Hop::new(&pdu, hop.as_ref().map_or(login, |h| &h.login))?;
                send(&FromHelper::Status(format!("redirected to {}…", next.login.host)))?;
                hop = Some(next);
            }
        }
    }
    bail!("the server redirected the connection more than {MAX_REDIRECTS} times")
}

/// How one connection ended.
enum Next {
    /// For good, with this reason.
    Done(String),
    /// The server sent a Server Redirection PDU: connect to its target instead.
    Redirect(Box<ServerRedirectionPdu>),
}

/// The target of a Server Redirection PDU ([MS-RDPBCGR] 2.2.13.1) and what to present there.
struct Hop {
    /// The target's address, with the user name and domain the redirection gave.
    login: Login,
    session_id: u32,
    /// The load-balancing information, sent back as the X.224 routing token.
    routing: Option<String>,
    /// The password cookie for the Client Info PDU.
    cookie: Option<Vec<u8>>,
    /// The `RedirectionGuid` when the cookie is encrypted for the target: it goes through RDSTLS.
    guid: Option<Vec<u8>>,
    /// The target's certificate (DER) as the redirecting server, already trusted, reported it.
    cert: Vec<u8>,
}

impl Hop {
    /// Where `pdu` sends a connection that went to `from`.
    fn new(pdu: &ServerRedirectionPdu, from: &Login) -> Result<Hop> {
        // The target is trusted because the server the user trusted names its certificate: RDSTLS
        // doesn't tie the password to the target's key, so anything else could take it.
        // ponytail: no certificate, no redirection (no trust prompt for the target); brokers that
        // leave it out would need one.
        let Some(cert) = pdu.target_certificate.as_ref().and_then(|c| c.certificate_der()) else {
            bail!("the server redirected the connection without naming the target's certificate");
        };
        let guid = if pdu.flags.contains(ServerRedirectionFlags::PASSWORD_IS_PK_ENCRYPTED) && pdu.password.is_some() {
            let Some(guid) = pdu.redirection_guid.clone().filter(|g| !g.is_empty()) else {
                bail!("the server's redirection has an encrypted password but no RedirectionGuid");
            };
            Some(guid)
        } else {
            None
        };
        // The redirection's strings as plain ones; an empty one is none.
        let text = |s: &dyn std::fmt::Display| Some(s.to_string()).filter(|s| !s.is_empty());
        let named = |s: Option<&dyn std::fmt::Display>| s.and_then(text);
        // An address first, as mstsc does; no target at all means the same server, which routes
        // the connection by the load-balancing information.
        let host = named(pdu.target_net_address.as_ref().map(|a| a as _))
            .or_else(|| pdu.target_net_addresses.iter().flatten().find_map(|a| text(a)))
            .or_else(|| named(pdu.target_fqdn.as_ref().map(|a| a as _)))
            .unwrap_or_else(|| from.host.clone());
        let routing = pdu.load_balance_info.as_deref().map(|lb| {
            let lb = lb.strip_suffix(b"\r\n").unwrap_or(lb);
            String::from_utf8_lossy(lb.strip_suffix(b"\0").unwrap_or(lb)).into_owned()
        });
        Ok(Hop {
            login: Login {
                host,
                user: named(pdu.username.as_ref().map(|a| a as _)).unwrap_or_else(|| from.user.clone()),
                domain: pdu.domain.as_ref().map_or_else(|| from.domain.clone(), ToString::to_string),
                ..from.clone()
            },
            session_id: pdu.session_id,
            routing: routing.filter(|r| !r.is_empty()),
            cookie: pdu.password.clone(),
            guid,
            cert: cert.to_vec(),
        })
    }
}

/// One connection: signs in (asking to trust the server's key the first time, or checking the
/// key a redirection named), then shows the desktop until it ends. `up` turns true once the
/// desktop shows.
async fn connect(
    login: &Login,
    hop: Option<&Hop>,
    size: &mut (u16, u16, u16),
    rx: &mut mpsc::UnboundedReceiver<ToHelper>,
    trusted: &mut Trusted,
    up: &mut bool,
    kit: &mut clip::Kit,
) -> Result<Next> {
    let Login { host, port, user, domain, password, quality, sound, folder, microphone, kdc, gateway } = hop.map_or(login, |h| &h.login);
    // Through an RD Gateway the bytes travel in its tunnel (HTTPS, signed in to as the desktop
    // is); the gateway opens the connection to the server on its side.
    let tunnel = if gateway.trim().is_empty() {
        None
    } else {
        let target = ironrdp_mstsgu::GwConnectTarget {
            gw_endpoint: gateway.trim().to_string(),
            gw_user: if domain.is_empty() { user.clone() } else { format!("{domain}\\{user}") },
            gw_pass: password.clone(),
            smart_card: None,
            sspi_backend: ironrdp_mstsgu::GwSspiBackend::Sspi,
            send_channel_binding: true,
            server: host.clone(),
        };
        loop {
            let (made, doubt) = within(reach::gateway(&target, *port, trusted.gateway.as_deref())).await?;
            let Some(reach::Doubt { key, why }) = doubt else {
                break Some(made.map_err(|e| anyhow::anyhow!("the RD Gateway {gateway}: {}", with_causes(&e)))?);
            };
            if trusted.server.is_some() {
                bail!("the RD Gateway's certificate changed while reconnecting");
            }
            if !trusts(FromHelper::Gateway { key: key.clone(), why }, rx, kit).await? {
                return Ok(Next::Done("certificate rejected".into()));
            }
            trusted.gateway = Some(key);
        }
    };
    let tcp = match &tunnel {
        Some(_) => None,
        None => Some(
            within(TcpStream::connect((host.as_str(), *port)))
                .await
                .and_then(|r| Ok(r?))
                .with_context(|| format!("connecting to {host}:{port}"))?,
        ),
    };
    // A connection that died without a word (the laptop slept, a router restarted) is noticed
    // in about a minute instead of hanging forever.
    let keepalive = socket2::TcpKeepalive::new().with_time(Duration::from_secs(15)).with_interval(Duration::from_secs(5));
    if let Some(tcp) = &tcp {
        let _ = socket2::SockRef::from(tcp).set_tcp_keepalive(&keepalive);
        // A key or a pointer move is a few bytes: it goes now, not once the packet before it was
        // acknowledged (tens of milliseconds, on Wi-Fi more).
        let _ = tcp.set_nodelay(true);
    }
    let (wire, client_addr) = match (tcp, tunnel) {
        (Some(tcp), _) => {
            let from = tcp.local_addr()?;
            (reach::Wire::Tcp(tcp), from)
        }
        (None, Some((tunnel, from))) => (reach::Wire::Gateway(Box::new(tunnel)), from),
        (None, None) => unreachable!("one of the two ways was opened"),
    };
    let mut framed = TokioFramed::new(wire);
    // Dynamic channels: Display Control resizes the remote desktop with the pane; the graphics
    // pipeline (MS-RDPEGFX) carries the picture as Windows' own clients get it, 32-bit and well
    // compressed whatever colour depth the server allows old bitmap updates. The session
    // composites its output into `image` (ActiveStage::process).
    let mut cfg = config(user.clone(), password.clone(), domain.clone(), *size, *quality, *sound);
    // An RDSTLS redirection's password signs the user in on the target, as FreeRDP does.
    cfg.autologon |= hop.is_some_and(|h| h.guid.is_some());
    let mut dynamic = DrdynvcClient::new()
        .with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())))
        .with_dynamic_channel(h264::channel());
    // Sound played here: its channels, static (xrdp, older Windows) and dynamic (Windows 8 on).
    let playback = (*sound == 0).then(sound::Playback::new);
    if let Some(p) = &playback {
        dynamic = p.dynamic(dynamic);
    }
    // This computer's microphone for the desktop: what it records comes from another thread,
    // and goes out with the session's other messages (`heard`, below).
    let (hears, mut heard) = mpsc::unbounded_channel();
    cfg.enable_audio_capture = *microphone;
    if *microphone {
        dynamic = dynamic.with_dynamic_channel(sound::microphone(hears));
    }
    let mut connector = ClientConnector::new(cfg, client_addr).with_static_channel(dynamic).with_static_channel(kit.channel());
    if let Some(p) = &playback {
        connector = connector.with_static_channel(p.channel());
    }
    // A folder of this computer as a drive on the desktop.
    match drive::channel(folder) {
        Ok(Some(d)) => connector = connector.with_static_channel(d),
        Ok(None) => {}
        Err(e) => send(&FromHelper::Status(format!("the shared folder isn't shared: {e}")))?,
    }
    // Redirections are followed (`session`), so say so, as mstsc always does; a redirected
    // connection names the session it goes to.
    let mut flags = gcc::RedirectionFlags::REDIRECTION_SUPPORTED;
    if hop.is_some() {
        flags |= gcc::RedirectionFlags::REDIRECTED_SESSION_FIELD_VALID;
    }
    connector = connector.with_cluster_data(gcc::ClientClusterData {
        flags,
        redirection_version: gcc::RedirectionVersion::V5,
        redirected_session_id: hop.map_or(0, |h| h.session_id),
    });
    if let Some(h) = hop {
        if let Some(r) = &h.routing {
            connector = connector.with_load_balance_info(r.clone());
        }
        connector = match (&h.guid, &h.cookie) {
            (Some(g), Some(c)) => connector.with_rdstls_redirection(g.clone(), c.clone()),
            (None, Some(c)) => connector.with_redirection_password_cookie(c.clone()),
            _ => connector,
        };
    }
    let should_upgrade = within(begin(&mut framed, &mut connector)).await??;

    let (tls, cert) = within(reach::tls(framed.into_inner_no_leftover(), host)).await?.context("TLS")?;
    let server_key = ironrdp_tls::extract_tls_server_public_key(&cert).context("server public key")?.to_vec();
    match &trusted.server {
        // Checked before the password goes (connect_finalize).
        _ if let Some(h) = hop => {
            use x509_cert::der::Encode;
            if cert.to_der().context("server certificate")? != h.cert {
                bail!("the server redirected the connection to a server with another certificate than it named");
            }
        }
        Some(k) if *k == server_key => {}
        Some(_) => bail!("the server's certificate changed while reconnecting"),
        None => {
            if !trusts(FromHelper::Certificate(server_key.clone()), rx, kit).await? {
                return Ok(Next::Done("certificate rejected".into()));
            }
            trusted.server = Some(server_key.clone());
        }
    }

    let kerberos = match kdc.trim() {
        "" => None,
        kdc => Some(
            connector::credssp::KerberosConfig::new_with_kdc_url(Some(reach::kdc_url(kdc)), "xtermium".into())
                .map_err(|e| anyhow::anyhow!("the domain controller's address {kdc}: {e}"))?,
        ),
    };
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut framed = TokioFramed::new(tls);
    let res = within(ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut reach::Kdc,
        ServerName::new(host),
        server_key,
        // A domain controller named in the session: Kerberos, through it. None: NTLM, as before.
        kerberos,
    ))
    .await?
    .map_err(|e| {
        // CredSSP rejections are the server saying no to the credentials.
        if format!("{e:?}").contains("CredSSP") {
            anyhow::anyhow!("login failed: wrong username or password")
        } else {
            anyhow::anyhow!("RDP login: {}", with_causes(&e))
        }
    })?;
    let res = match res {
        ConnectionOutcome::Connected(res) => res,
        ConnectionOutcome::Redirected(pdu) => return Ok(Next::Redirect(pdu)),
    };

    let mut keys = Keys { takes: takes(res.selected_protocol, res.server_rdp_version, res.input_flags), layout: keyboard_layout(), dead: false };
    tracing::debug!(takes = ?keys.takes, protocol = ?res.selected_protocol, version = ?res.server_rdp_version, input = ?res.input_flags, "keys");
    let (w, h) = (res.desktop_size.width, res.desktop_size.height);
    send(&FromHelper::Size { width: w, height: h })?;
    *up = true;
    let mut image = DecodedImage::new(PixelFormat::RgbA32, w, h);
    // The size the window was last told.
    let mut shown = (w, h);
    let (io_channel_id, user_channel_id) = (res.io_channel_id, res.user_channel_id);
    let activation = res.activation_factory;
    let mut stage: ActiveStage = ActiveStageBuilder {
        static_channels: res.static_channels,
        user_channel_id,
        io_channel_id,
        message_channel_id: res.message_channel_id,
        share_id: res.share_id,
        compression_type: res.compression_type,
        enable_server_pointer: res.enable_server_pointer,
        pointer_software_rendering: res.pointer_software_rendering,
    }
    .build();
    if keys.takes == Takes::ItsLayout {
        clip::plain(&mut stage);
    }
    let mut input = Database::new();
    // Input waiting its turn behind typed text, which goes at `PACE`; and when the next
    // character may go (or what follows a drop's click).
    let mut queue: VecDeque<Step> = VecDeque::new();
    let mut next_char = Instant::now();
    // The desktop was just told of a new clipboard: the queue waits for its answer, until then.
    let mut held: Option<Instant> = None;
    // Changed areas not sent yet, and when they go.
    let mut dirty: Vec<InclusiveRectangle> = vec![];
    let mut due = Instant::now();
    // Frames the window may still take, and when the last one went (`IN_FLIGHT`, `STALL`).
    let mut credits = IN_FLIGHT;
    let mut sent = Instant::now();
    // No picture came yet, and when that is said (`NO_PICTURE`), once.
    let mut blank = Some(Instant::now() + NO_PICTURE);
    let mut waiting = false;
    // The clipboard lets go of the desktop's copies nobody reads any more (`clip::tick`).
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    // A size the window asked for that the server couldn't be told yet.
    let mut unsent = false;

    loop {
        // Display Control comes up a while after the desktop does.
        if unsent && stage.display_control_capabilities().is_some() {
            unsent = false;
            let (w, h) = MonitorLayoutEntry::adjust_display_size(size.0.into(), size.1.into());
            if let Some(frame) = stage.encode_resize(w, h, scaling(size.2).map(|s| s.0), None) {
                framed.write_all(&frame?).await?;
            }
        }
        let outputs = tokio::select! {
            pdu = framed.read_pdu() => {
                let (action, payload) = pdu.context("connection lost")?;
                let out = stage.process(&mut image, action, &payload, framed.last_read_at())?;
                // The graphics pipeline resets its output (a resize) without the deactivation
                // step: the session resizes `image` itself, and the window follows.
                if (image.width(), image.height()) != shown {
                    shown = (image.width(), image.height());
                    send(&FromHelper::Size { width: shown.0, height: shown.1 })?;
                }
                out
            }
            _ = sleep_until(blank.unwrap_or(due)), if blank.is_some() => {
                blank = None;
                waiting = true;
                send(&FromHelper::Status("connected, waiting for the desktop's picture (a locked GNOME screen shares none: unlock it there)…".into()))?;
                continue;
            }
            _ = until(if credits > 0 { due } else { due.max(sent + STALL) }), if !dirty.is_empty() => {
                tracing::debug!(credits, waited_ms = sent.elapsed().as_millis() as u64, areas = dirty.len(), "frame to the window");
                send_frame(&image, &mut dirty)?;
                credits = credits.saturating_sub(1);
                sent = Instant::now();
                continue;
            }
            _ = sleep_until(held.unwrap_or(next_char).max(next_char)), if !queue.is_empty() => {
                // A desktop that didn't take the dropped files mustn't paste something else.
                if held.take().is_some()
                    && let Some(i) = queue.iter().position(|s| matches!(s, Step::Drop { .. }))
                {
                    let ok = clip::taken(&mut stage);
                    send(&FromHelper::Dropped(ok))?;
                    if !ok {
                        queue.remove(i);
                    }
                }
                let ev = drain(&mut queue, &mut input, &mut keys, &mut next_char, Instant::now());
                if ev.is_empty() {
                    continue;
                }
                stage.process_fastpath_input(&mut image, &ev)?
            }
            Some(e) = kit.events.recv() => {
                let out = if let clip::Event::Found(found) = e {
                    let told = match found {
                        Some((id, files)) => {
                            kit.set(clip::Offer::Virtual(id, files));
                            clip::offer(&mut stage)
                        }
                        None => vec![],
                    };
                    if !told.is_empty() {
                        held = Some(Instant::now() + TAKE);
                    } else if !queue.iter().any(|s| matches!(s, Step::Drop { .. })) {
                        // Nothing to offer: what waited for the look goes now.
                        held = held.map(|_| Instant::now());
                    }
                    told
                } else {
                    clip::event(&mut stage, e)
                };
                for f in out {
                    framed.write_all(&f).await?;
                }
                continue;
            }
            Some(messages) = heard.recv(), if *microphone => {
                let frame = stage.process_svc_processor_messages(ironrdp_svc::SvcProcessorMessages::<DrdynvcClient>::new(messages))?;
                framed.write_all(&frame).await?;
                continue;
            }
            _ = tick.tick() => {
                for f in clip::tick(&mut stage).into_iter().chain(drive::tick(&mut stage)) {
                    framed.write_all(&f).await?;
                }
                continue;
            }
            msg = rx.recv() => match msg {
                None | Some(ToHelper::Close) => {
                    // Tell the server we're leaving instead of just dropping TCP.
                    for o in stage.graceful_shutdown()? {
                        if let ActiveStageOutput::ResponseFrame(f) = o {
                            framed.write_all(&f).await?;
                        }
                    }
                    return Ok(Next::Done("disconnected".into()));
                }
                Some(ToHelper::Resize { width, height, scale }) => {
                    // The same size on a screen scaled otherwise (the window moved to another) is a change too.
                    let rescaled = scale != size.2;
                    *size = (width, height, scale);
                    let (w, h) = MonitorLayoutEntry::adjust_display_size(width.into(), height.into());
                    // Sent at the top of the loop; never, if the server has no Display Control, and
                    // the UI keeps scaling the desktop.
                    unsent |= (w, h) != (image.width().into(), image.height().into()) || rescaled;
                    continue;
                }
                Some(ToHelper::Connect { .. } | ToHelper::Trust(_)) => continue,
                Some(ToHelper::Drawn) => {
                    tracing::debug!(credits, since_frame_ms = sent.elapsed().as_millis() as u64, "the window drew a frame");
                    credits = (credits + 1).min(IN_FLIGHT);
                    continue;
                }
                Some(ToHelper::ClipVirtual) => {
                    kit.look();
                    held = Some(Instant::now() + TAKE);
                    continue;
                }
                Some(ToHelper::Drop { x, y, paths }) => {
                    kit.set(clip::Offer::Files(paths.into_iter().map(Into::into).collect()));
                    let told = clip::drop(&mut stage);
                    if told.is_empty() {
                        send(&FromHelper::Dropped(false))?;
                        continue;
                    }
                    for f in told {
                        framed.write_all(&f).await?;
                    }
                    queue.push_back(Step::Drop { x, y });
                    held = Some(Instant::now() + TAKE_DROP);
                    continue;
                }
                Some(ToHelper::ClipFetch) => {
                    for f in clip::fetch(&mut stage) {
                        framed.write_all(&f).await?;
                    }
                    continue;
                }
                Some(m) => {
                    let Some(m) = take_offer(m, kit) else {
                        let told = clip::offer(&mut stage);
                        if !told.is_empty() {
                            held = Some(Instant::now() + TAKE);
                        }
                        for f in told {
                            framed.write_all(&f).await?;
                        }
                        continue;
                    };
                    queue.push_back(Step::Input(m));
                    if held.is_some() {
                        continue;
                    }
                    let ev = drain(&mut queue, &mut input, &mut keys, &mut next_char, Instant::now());
                    // Nothing changed (a release of a key that isn't down): nothing to send.
                    if ev.is_empty() {
                        continue;
                    }
                    stage.process_fastpath_input(&mut image, &ev)?
                }
            },
        };
        // A pointer picture replaces the one before: the "hidden" that comes with a cached one
        // would only make the pointer blink.
        let picture = outputs.iter().any(|o| matches!(o, ActiveStageOutput::PointerBitmap(_)));
        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(f) => framed.write_all(&f).await?,
                ActiveStageOutput::GraphicsUpdate(r) => {
                    blank = None;
                    // The picture came after all: the size again takes the notice away.
                    if std::mem::take(&mut waiting) {
                        send(&FromHelper::Size { width: shown.0, height: shown.1 })?;
                    }
                    if dirty.is_empty() {
                        // With nothing on its way the first change goes at once (a typed letter's
                        // echo); behind a frame, changes are collected.
                        due = Instant::now() + if credits == IN_FLIGHT { Duration::ZERO } else { BATCH };
                    }
                    dirty.push(r);
                }
                // The server changes the desktop (after a resize, say): run the reactivation
                // sequence, then carry on at the new size.
                ActiveStageOutput::DeactivateAll => {
                    let mut seq = activation.create();
                    let mut buf = WriteBuf::new();
                    let size = loop {
                        buf.clear();
                        let written = if let Some(hint) = seq.next_pdu_hint() {
                            let pdu = framed.read_by_hint(hint).await.context("connection lost")?;
                            // The sequence takes everything for its own, and would end the session over a
                            // clipboard or sound message: the session has those (drawing waits for the
                            // sequence's end, so answers are all that comes of them).
                            if other_channel(&pdu, io_channel_id) {
                                for o in stage.process(&mut image, ironrdp_pdu::Action::X224, &pdu, framed.last_read_at())? {
                                    if let ActiveStageOutput::ResponseFrame(f) = o {
                                        framed.write_all(&f).await?;
                                    }
                                }
                                continue;
                            }
                            seq.step(&pdu, framed.last_read_at(), &mut buf)?
                        } else {
                            seq.step_no_input(&mut buf)?
                        };
                        if written.size().is_some() {
                            framed.write_all(buf.filled()).await?;
                        }
                        if let ConnectionActivationState::Finalized {
                            desktop_size,
                            share_id,
                            static_channel_chunk_size,
                            enable_server_pointer,
                            pointer_software_rendering,
                            ..
                        } = seq.connection_activation_state()
                        {
                            if !stage.reactivate(
                                io_channel_id,
                                user_channel_id,
                                share_id,
                                enable_server_pointer,
                                pointer_software_rendering,
                                static_channel_chunk_size,
                            ) {
                                bail!("the server reactivated the session with settings it can't take");
                            }
                            break desktop_size;
                        }
                    };
                    image = DecodedImage::new(PixelFormat::RgbA32, size.width, size.height);
                    dirty.clear();
                    shown = (size.width, size.height);
                    send(&FromHelper::Size { width: size.width, height: size.height })?;
                }
                ActiveStageOutput::Terminate(reason) => {
                    if signed_out(&reason) {
                        send(&FromHelper::Ended)?;
                    }
                    return Ok(Next::Done(ended(&reason)));
                }
                // GNOME's Remote Login sends it once the user signed in at its login screen.
                ActiveStageOutput::ServerRedirection(pdu) => return Ok(Next::Redirect(pdu)),
                ActiveStageOutput::PointerDefault => send(&FromHelper::PointerDefault)?,
                ActiveStageOutput::PointerHidden if !picture => send(&FromHelper::PointerHidden)?,
                ActiveStageOutput::PointerBitmap(p) => send(&FromHelper::PointerBitmap {
                    width: p.width,
                    height: p.height,
                    hot_x: p.hotspot_x,
                    hot_y: p.hotspot_y,
                    rgba: p.bitmap_data.clone(),
                })?,
                _ => {}
            }
        }
        // What the clipboard's backend asked for while that was processed.
        for f in clip::flush(&mut stage) {
            framed.write_all(&f).await?;
        }
        if held.is_some() && clip::answered(&mut stage) {
            held = Some(Instant::now());
        }
    }
}

/// `connect_begin`, reading in the server's answer whether it has the graphics pipeline: RemoteFX
/// is then offered at every quality.
async fn begin<S>(framed: &mut ironrdp_tokio::Framed<S>, connector: &mut ClientConnector) -> Result<ironrdp_tokio::ShouldUpgrade>
where
    S: ironrdp_tokio::FramedRead + FramedWrite,
{
    let mut buf = WriteBuf::new();
    while !connector.should_perform_security_upgrade() {
        buf.clear();
        let written = if let Some(hint) = connector.next_pdu_hint() {
            let pdu = framed.read_by_hint(hint).await.context("connection lost")?;
            if has_graphics(&pdu)
                && let Some(b) = &mut connector.config.bitmap
            {
                b.codecs = client_codecs_capabilities(&[]).expect("codec list");
            }
            connector.step(&pdu, framed.last_read_at(), &mut buf)?
        } else {
            connector.step_no_input(&mut buf)?
        };
        if written.size().is_some() {
            framed.write_all(buf.filled()).await?;
        }
    }
    Ok(ironrdp_tokio::skip_connect_begin(connector))
}

/// The server's connection confirm says it has the graphics pipeline. Its pictures are lossy at any
/// quality, and FreeRDP's shadow server without H.264 picks its codec by the RemoteFX offer: with it,
/// 28 frames a second instead of 11 and a key shown in 30 ms instead of 89, as sharp (2026-12-29).
fn has_graphics(confirm: &[u8]) -> bool {
    use ironrdp_pdu::{nego::{ConnectionConfirm, ResponseFlags}, x224::X224};
    matches!(ironrdp_core::decode::<X224<ConnectionConfirm>>(confirm), Ok(X224(ConnectionConfirm::Response { flags, .. })) if flags.contains(ResponseFlags::DYNVC_GFX_PROTOCOL_SUPPORTED))
}

/// A message for another channel than the session's own (`io`): the clipboard's, sound's, the
/// network measurement's.
fn other_channel(frame: &[u8], io: u16) -> bool {
    let other = ironrdp_pdu::mcs::decode_send_data_indication(frame).ok().map(|m| m.channel_id).filter(|c| *c != io);
    if let Some(channel) = other {
        tracing::debug!(channel, "a message for another channel during the reactivation");
    }
    other.is_some()
}

/// What waits in the input queue.
enum Step {
    Input(ToHelper),
    /// Paste the files the desktop just took where they were dropped.
    Drop { x: u16, y: u16 },
    /// Hold what comes after for `FRONT` from when it's reached.
    Wait(Option<Instant>),
}

/// A drop as a desktop knows it: a click where it was made, then Ctrl+V. Ctrl is down for the click
/// too: file managers then select what is under the pointer, and open nothing even when they are
/// set to open on one click. Whatever is held here (Shift, say, or a Windows key) is let go first.
fn paste_at(x: u16, y: u16) -> [Step; 9] {
    const CTRL: u16 = 0x1D;
    const V: u16 = 0x2F;
    let key = |scancode, pressed| Step::Input(ToHelper::Key { scancode, pressed });
    let button = |pressed| Step::Input(ToHelper::MouseButton { button: 0, pressed });
    let at = Step::Input(ToHelper::MouseMove { x, y });
    [Step::Input(ToHelper::ReleaseAll), at, key(CTRL, true), button(true), button(false), Step::Wait(None), key(V, true), key(V, false), key(CTRL, false)]
}

/// What a server types from.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Takes {
    /// Any character.
    Characters,
    /// xrdp: the characters of the layout announced, and keys.
    ItsLayout,
    /// FreeRDP's shadow server: keys alone. It says it takes characters and drops every one.
    Keys,
}

/// How a typed key goes to this server.
#[derive(Clone, Copy)]
struct Keys {
    takes: Takes,
    layout: Layout,
    /// The last typed key was a dead one sent as a key: the server composes with the next.
    dead: bool,
}

impl Keys {
    /// Whether the key that typed `c` goes, rather than the character ('\0': a dead key).
    /// Windows and GNOME type any character. xrdp looks one up in the keymap of the layout
    /// announced at the connect (US if it has none for it) and drops it if it isn't there: so
    /// what that keymap lacks goes as its key, as mstsc sends every key, and the desktop's own
    /// layout says what it types. That is another script than Latin, or, with a non-Latin
    /// layout announced, ASCII too. The rest of Latin goes as the character, which stays right
    /// when the server has no such keymap or the layout here has been switched since. Unannounced
    /// (Linux, macOS) only another script goes as its key; and nothing does for a Latin variant
    /// (Dvorak, US-International), whose keys type something else there.
    fn as_key(self, c: char) -> bool {
        let other_script = ('\u{370}'..'\u{2000}').contains(&c);
        let Layout { id, plain } = self.layout;
        // The space bar is one on every layout, and Windows' buttons and boxes (and Shift+Space)
        // act on the key, not on the character.
        if c == ' ' {
            return true;
        }
        match self.takes {
            Takes::Characters => false,
            // A variant's letters go as US keys (`us_key`): its own keys type others there.
            Takes::Keys => plain || us_key(c).is_none(),
            Takes::ItsLayout => match id {
                0 => other_script,
                _ if !latin(id) => plain || c.is_ascii(),
                _ => plain && (other_script || c == '\0' || self.dead),
            },
        }
    }
}

/// Whether a layout (Windows' identifier) types Latin letters: by its language, the Cyrillic
/// Serbian apart.
fn latin(id: u32) -> bool {
    const OTHERS: [u32; 17] = [0x01, 0x02, 0x08, 0x0D, 0x19, 0x1E, 0x20, 0x22, 0x23, 0x29, 0x2B, 0x2F, 0x37, 0x39, 0x3F, 0x40, 0x50];
    id != 0x0C1A && !OTHERS.contains(&(id & 0x3FF))
}

/// xrdp as it shows itself: TLS without NLA, the server version RDP 5 to 8.1 have, which it
/// hardcodes, and fast-path input. A Windows that old with NLA off would pass too, and be typed
/// on as mstsc types: no harm. FreeRDP's shadow server repeats the version it is told (ours, the
/// same) and has one flag xrdp lacks. With NLA it can't be told from GNOME, which takes characters.
fn takes(protocol: SecurityProtocol, version: gcc::RdpVersion, input: InputFlags) -> Takes {
    if protocol != SecurityProtocol::SSL || version != gcc::RdpVersion::V5_PLUS || !input.contains(InputFlags::FASTPATH_INPUT) {
        Takes::Characters
    } else if input.contains(InputFlags::TS_QOE_TIMESTAMPS) {
        Takes::Keys
    } else {
        Takes::ItsLayout
    }
}

/// The key of a US keyboard that types `c`, and whether with Shift.
fn us_key(c: char) -> Option<(u16, bool)> {
    const ROWS: [(u16, &str, &str); 4] =
        [(0x02, "1234567890-=", "!@#$%^&*()_+"), (0x10, "qwertyuiop[]", "QWERTYUIOP{}"), (0x1E, "asdfghjkl;'`", "ASDFGHJKL:\"~"), (0x2B, "\\zxcvbnm,./", "|ZXCVBNM<>?")];
    if c == ' ' {
        return Some((0x39, false));
    }
    ROWS.iter().find_map(|&(first, plain, shifted)| {
        let at = |row: &str| row.chars().position(|k| k == c).map(|i| first + i as u16);
        at(plain).map(|k| (k, false)).or_else(|| at(shifted).map(|k| (k, true)))
    })
}

/// The input at the front of the queue that may go `now`: everything up to the next typed
/// character, and that character too if its turn has come. Order is kept: an Enter after a line
/// of text goes after the line.
fn drain(queue: &mut VecDeque<Step>, db: &mut Database, keys: &mut Keys, next_char: &mut Instant, now: Instant) -> Vec<FastPathInputEvent> {
    let mut ev = vec![];
    loop {
        match queue.front_mut() {
            None => break,
            Some(Step::Wait(until)) => {
                let until = *until.get_or_insert(now + FRONT);
                if now < until {
                    *next_char = (*next_char).max(until);
                    break;
                }
                queue.pop_front();
            }
            Some(Step::Input(ToHelper::Unicode(_) | ToHelper::Typed { .. })) if now < *next_char => break,
            Some(Step::Drop { x, y }) => {
                let steps = paste_at(*x, *y);
                queue.pop_front();
                steps.into_iter().rev().for_each(|s| queue.push_front(s));
            }
            Some(Step::Input(_)) => {
                let Some(Step::Input(m)) = queue.pop_front() else { unreachable!("front was input") };
                if matches!(m, ToHelper::Unicode(_) | ToHelper::Typed { .. }) {
                    *next_char = (*next_char).max(now - PACE * BURST) + PACE;
                }
                ev.extend(events(db, keys, m));
            }
        }
    }
    ev
}

/// The RDP events for one input message; `db` keeps what is held down.
fn events(db: &mut Database, keys: &mut Keys, m: ToHelper) -> Vec<FastPathInputEvent> {
    let op = match m {
        ToHelper::Key { scancode, pressed } => {
            let s = Scancode::from_u16(scancode);
            // A held key repeats as presses without a release between, as a keyboard's do: a
            // release would, say, open the menu bar each time a held Alt repeats.
            if pressed && db.is_key_pressed(s) {
                let (extended, code) = s.as_u8();
                let flags = if extended { KeyboardFlags::EXTENDED } else { KeyboardFlags::empty() };
                return vec![FastPathInputEvent::KeyboardEvent(flags, code)];
            }
            if pressed { Operation::KeyPressed(s) } else { Operation::KeyReleased(s) }
        }
        ToHelper::Unicode(c) => {
            // Ctrl, Alt or a Windows key down on the desktop would make the character a shortcut
            // there: AltGr arrives as Ctrl+Alt, and a key's release may have gone elsewhere.
            let mut ops: Vec<Operation> = MODIFIERS
                .iter()
                .map(|&s| Scancode::from_u16(s))
                .filter(|&s| db.is_key_pressed(s))
                .map(Operation::KeyReleased)
                .collect();
            // Pasted, or written by an input method: what a US keyboard has can still be typed.
            // ponytail: right on a desktop whose layout is US just then; the rest is dropped there.
            if keys.takes == Takes::Keys {
                let Some((key, shift)) = us_key(c) else { return db.apply(ops).into_vec() };
                let (key, left, right) = (Scancode::from_u16(key), Scancode::from_u16(0x2A), Scancode::from_u16(0x36));
                ops.extend([left, right].into_iter().filter(|&s| db.is_key_pressed(s)).map(Operation::KeyReleased));
                // One apply would see Shift both let go and pressed; each step goes by itself.
                let mut ev = db.apply(ops).into_vec();
                if shift {
                    ev.extend(db.apply([Operation::KeyPressed(left)]));
                }
                ev.extend(db.apply([Operation::KeyPressed(key)]));
                ev.extend(db.apply([Operation::KeyReleased(key)]));
                if shift {
                    ev.extend(db.apply([Operation::KeyReleased(left)]));
                }
                return ev;
            }
            ops.extend([Operation::UnicodeKeyPressed(c), Operation::UnicodeKeyReleased(c)]);
            return db.apply(ops).into_vec();
        }
        ToHelper::Typed { scancode, c } => {
            // AltGr typed as Ctrl+Alt (the left one): the key alone would be the letter under
            // it, the character is what was meant.
            let ctrl_alt = db.is_key_pressed(Scancode::from_u16(0x38))
                && [0x1D, 0xE01D].iter().any(|&s| db.is_key_pressed(Scancode::from_u16(s)))
                && !db.is_key_pressed(Scancode::from_u16(ALT_GR));
            let as_key = keys.as_key(c) && !(ctrl_alt && c != '\0');
            keys.dead = as_key && c == '\0';
            if !as_key {
                // A dead key types nothing by itself: its character comes with the next one.
                return if c == '\0' { vec![] } else { events(db, keys, ToHelper::Unicode(c)) };
            }
            // Nothing but AltGr's Alt is held for a character: Windows reports AltGr with a
            // Ctrl of its own, which would make a control character of it, and any other is
            // one whose release went missing.
            let held: Vec<Operation> = MODIFIERS
                .iter()
                .filter(|&&s| s != ALT_GR)
                .map(|&s| Scancode::from_u16(s))
                .filter(|&s| db.is_key_pressed(s))
                .map(Operation::KeyReleased)
                .collect();
            let mut ev = db.apply(held).into_vec();
            ev.extend(events(db, keys, ToHelper::Key { scancode, pressed: true }));
            return ev;
        }
        ToHelper::MouseMove { x, y } => Operation::MouseMove(MousePosition { x, y }),
        ToHelper::MouseButton { button, pressed } => {
            // DOM numbering: 0 left, 1 middle, 2 right, 3 back, 4 forward.
            let b = MouseButton::from_web_button(button).unwrap_or(MouseButton::Left);
            if pressed { Operation::MouseButtonPressed(b) } else { Operation::MouseButtonReleased(b) }
        }
        ToHelper::Wheel { vertical, units } => {
            // An event carries at most 255 units: a fast flick goes as several, a notch (120) each.
            let mut left = units.clamp(-1200, 1200);
            let mut ops = vec![];
            while left != 0 {
                let step = left.clamp(-120, 120);
                ops.push(Operation::WheelRotations(WheelRotations { is_vertical: vertical, rotation_units: step }));
                left -= step;
            }
            return db.apply(ops).into_vec();
        }
        ToHelper::ReleaseAll => return db.release_all().into_vec(),
        ToHelper::Sync { caps, num, scroll } => return vec![ironrdp_input::synchronize_event(scroll, num, caps, false)],
        ToHelper::Connect { .. }
        | ToHelper::Trust(_)
        | ToHelper::Close
        | ToHelper::Resize { .. }
        | ToHelper::ClipText(_)
        | ToHelper::ClipFiles(_)
        | ToHelper::ClipImage { .. }
        | ToHelper::ClipVirtual
        | ToHelper::Drop { .. }
        | ToHelper::ClipFetch
        | ToHelper::Drawn => return vec![],
    };
    db.apply([op]).into_vec()
}

/// Sends the changed areas' current pixels as one frame (or a few, if huge).
fn send_frame(image: &DecodedImage, dirty: &mut Vec<InclusiveRectangle>) -> Result<()> {
    let (iw, ih) = (image.width(), image.height());
    // A server that resized the desktop to nothing has nothing to show.
    if iw == 0 || ih == 0 {
        dirty.clear();
        return Ok(());
    }
    let rects = merge(dirty.drain(..).map(|r| (r.left, r.top, r.right.min(iw - 1), r.bottom.min(ih - 1))).collect());
    let stride = iw as usize * 4;
    let size = |&(l, t, r, b): &Rect| 8 + (r as usize + 1 - l as usize) * (b as usize + 1 - t as usize) * 4;
    let mut body = Vec::with_capacity(rects.iter().map(size).sum());
    // (Its pixels go as they are, not copied once more into a message.)
    let frame = |body: Vec<u8>| put(vec![FromHelper::frame_head(body.len()).to_vec(), body]);
    for r in rects {
        copy_area(image.data(), stride, r, &mut body);
        if body.len() > MAX_FRAME {
            frame(std::mem::take(&mut body))?;
        }
    }
    if !body.is_empty() {
        frame(body)?;
    }
    Ok(())
}

/// Appends one changed area, `[x][y][w][h: u16]` then its rows, to `out`. Every pixel goes
/// opaque: a desktop is, but Windows leaves partial alpha where it drew shadows and none on some
/// title bars, with the colours already right, and a canvas that took that alpha would darken
/// them (or show black).
fn copy_area(data: &[u8], stride: usize, (left, top, right, bottom): Rect, out: &mut Vec<u8>) {
    let (w, h) = (right - left + 1, bottom - top + 1);
    for n in [left, top, w, h] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    let from = out.len();
    for row in top..=bottom {
        let start = row as usize * stride + left as usize * 4;
        out.extend_from_slice(&data[start..start + w as usize * 4]);
    }
    out[from..].as_chunks_mut::<4>().0.iter_mut().for_each(|px| px[3] = 0xFF);
}

/// Inclusive (left, top, right, bottom).
type Rect = (u16, u16, u16, u16);

/// Fewer, non-redundant rectangles for the same changes: empty ones and ones inside another are
/// dropped, and everything becomes one bounding box when that copies at most 25% more pixels.
fn merge(mut rects: Vec<Rect>) -> Vec<Rect> {
    let area = |&(l, t, r, b): &Rect| (r as u64 + 1 - l as u64) * (b as u64 + 1 - t as u64);
    rects.retain(|&(l, t, r, b)| l <= r && t <= b);
    rects.sort_by_key(|r| std::cmp::Reverse(area(r)));
    let mut kept: Vec<Rect> = vec![];
    for r in rects {
        if !kept.iter().any(|k| k.0 <= r.0 && k.1 <= r.1 && k.2 >= r.2 && k.3 >= r.3) {
            kept.push(r);
        }
    }
    if kept.len() > 1 {
        let bbox = kept.iter().fold(kept[0], |a, r| (a.0.min(r.0), a.1.min(r.1), a.2.max(r.2), a.3.max(r.3)));
        if area(&bbox) * 4 <= kept.iter().map(area).sum::<u64>() * 5 {
            return vec![bbox];
        }
    }
    kept
}

/// `quality`: how the session trades picture for speed. With the graphics pipeline (Windows, and
/// xrdp built with it) the server picks the codecs; the network profile and the desktop's look
/// still say how hard to try. Without it:
/// - 0, quality (the default): lossless 32-bit bitmaps and the full desktop look.
/// - 1, balanced: RemoteFX (compressed, slightly lossy tiles), no wallpaper or animations.
/// - 2, speed: RemoteFX, 16-bit colour for plain bitmaps, and the plainest desktop.
///
/// `sound`: as `ToHelper::Connect`'s, `.rdp` files' `audiomode` (0 here, 1 on the remote computer,
/// 2 nowhere).
#[allow(deprecated)] // `enable_audio_playback` is still a field; `audio_playback_mode` rules
/// The scale factors a screen at `scale` percent asks the desktop for: the desktop's (100 to
/// 500) and the device's, which RDP has in three steps (100, 140, 180). None at 100: nothing asked.
fn scaling(scale: u16) -> Option<(u32, u32)> {
    let desktop = u32::from(scale).min(500);
    (desktop > 100).then_some((desktop, if desktop >= 180 { 180 } else if desktop >= 140 { 140 } else { 100 }))
}

/// The keyboard layout announced to the server: Windows' identifier for it (0x409 for US), so
/// the desktop's keys are where they are here; 0 leaves it to the server.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    id: u32,
    /// The announced layout is the one typed on, not only its language's stand-in.
    plain: bool,
}

/// What to announce for a Windows layout handle: the layout in its high word (which the
/// language, the low word, may differ from: a US keyboard under Greek is US). A variant
/// (US-International, Dvorak: 0xF...) or an input method (0xE...) has no such number there, and
/// goes as its language's plain layout.
fn announced(handle: u32) -> Layout {
    let (language, layout) = (handle & 0xffff, handle >> 16);
    match layout {
        1..0xE000 => Layout { id: layout, plain: true },
        _ => Layout { id: language, plain: false },
    }
}

/// The layout typed on as the first connection is made; reconnections announce the same one,
/// whatever is in front by then (the desktop keeps the session it started with).
/// `XTERMIUM_RDP_LAYOUT` (a layout handle in hex, which xtermium passes on in test builds
/// alone) stands in for this computer's.
/// ponytail: Windows only; other systems name layouts their own way and would need a table to
/// Windows' identifiers.
fn keyboard_layout() -> Layout {
    static FIRST: OnceLock<Layout> = OnceLock::new();
    *FIRST.get_or_init(|| {
        let test = std::env::var("XTERMIUM_RDP_LAYOUT").ok().and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok());
        let layout = announced(test.unwrap_or_else(typed_on));
        tracing::debug!(?layout, "keyboard layout announced");
        layout
    })
}

/// The handle of the layout of the thread that has the keyboard. Not the window in front's: the
/// keyboard is in the webview's process, whose thread follows Win+Space while xtermium's own
/// may not.
#[cfg(windows)]
fn typed_on() -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
    use windows::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId};
    let mut gui = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: plain queries into a struct of the size it says; thread 0 is the foreground one,
    // and no window at all gives thread 0, this thread's own layout.
    unsafe {
        let focused = GetGUIThreadInfo(0, &mut gui).is_ok() && !gui.hwndFocus.is_invalid();
        let window = if focused { gui.hwndFocus } else { GetForegroundWindow() };
        GetKeyboardLayout(GetWindowThreadProcessId(window, None)).0 as usize as u32
    }
}

#[cfg(not(windows))]
fn typed_on() -> u32 {
    0
}

fn config(user: String, password: String, domain: String, (width, height, scale): (u16, u16, u16), quality: u8, sound: u8) -> connector::Config {
    use PerformanceFlags as F;
    use ironrdp_pdu::gcc::ConnectionType;
    let looks = F::ENABLE_FONT_SMOOTHING | F::ENABLE_DESKTOP_COMPOSITION;
    let lean = F::DISABLE_WALLPAPER | F::DISABLE_FULLWINDOWDRAG | F::DISABLE_MENUANIMATIONS;
    let (remotefx, color_depth, performance_flags, connection_type) = match quality {
        0 => (false, 32, looks, ConnectionType::Lan),
        1 => (true, 32, looks | lean, ConnectionType::BroadbandHigh),
        _ => (true, 16, lean | F::DISABLE_THEMING | F::DISABLE_CURSOR_SHADOW | F::DISABLE_CURSORSETTINGS, ConnectionType::BroadbandLow),
    };
    // xrdp has no NLA and reads the Client Info password only when INFO_AUTOLOGON is set, else it
    // shows its own login screen. Windows authenticates through CredSSP first and accepts it too
    // (mstsc and FreeRDP set it whenever they have a password).
    let autologon = !password.is_empty();
    connector::Config {
        credentials: Credentials::UsernamePassword { username: user, password },
        domain: (!domain.is_empty()).then_some(domain),
        enable_tls: true,
        enable_credssp: true,
        desktop_size: DesktopSize { width, height },
        // A screen scaled here (150% on a dense one) has the desktop draw at that scale too,
        // sharp at the pane's own pixels, where the server can (Windows; not xrdp).
        desktop_scale_factor: scaling(scale).map_or(0, |s| s.0),
        monitor_layout: None,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: scaling(scale).map(|s| s.1),
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_standard_rdp_security: false,
        connection_type,
        remote_application_mode: false,
        rail_support_level: ironrdp_pdu::rdp::capability_sets::RailSupportLevel::empty(),
        enable_audio_capture: false,
        // The graphics pipeline: its channel is registered in `session`.
        support_dyn_vc_gfx_protocol: true,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: keyboard_layout().id,
        keyboard_functional_keys_count: 12,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        // RemoteFX: compressed tiles instead of bitmaps, far less data for video, scrolling and
        // full-screen redraws, at a small cost in sharpness. Without it bitmaps are lossless.
        // A server with the graphics pipeline is offered it anyway (`begin`).
        bitmap: Some(BitmapConfig {
            lossy_compression: remotefx,
            color_depth,
            codecs: client_codecs_capabilities(if remotefx { &[] } else { &["remotefx:off"] }).expect("codec list"),
            // Only servers without the graphics pipeline would use them, and the session must then draw them.
            drawing_orders: false,
        }),
        client_build: 0,
        client_name: "xtermium".into(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".into(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        platform: if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else if cfg!(target_os = "macos") {
            MajorPlatformType::MACINTOSH
        } else {
            MajorPlatformType::UNIX
        },
        hardware_id: None,
        request_data: None,
        autologon,
        enable_audio_playback: sound == 0,
        audio_playback_mode: Some(match sound {
            0 => connector::AudioPlaybackMode::Client,
            1 => connector::AudioPlaybackMode::Server,
            _ => connector::AudioPlaybackMode::Disabled,
        }),
        rdp_version: gcc::RdpVersion::V5_PLUS,
        performance_flags,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        redirect_multiple_audio_devices: false,
        compression_type: None,
        // The desktop's pointer becomes this computer's (`FromHelper::Pointer*`), as mstsc does:
        // painted into the picture instead, it trails the real one by a round trip and shows
        // beside it.
        enable_server_pointer: true,
        pointer_software_rendering: false,
        multitransport_flags: None,
    }
}

#[cfg(test)]
mod tests {
    use super::merge;

    /// A redirection like gnome-remote-desktop's Remote Login sends: no target address, an RDSTLS
    /// password, the user's own name, the target's certificate.
    #[test]
    fn follows_a_gnome_redirection() {
        use super::{Hop, Login};
        use ironrdp_pdu::rdp::server_redirection::{ServerRedirectionFlags as F, ServerRedirectionPdu, TargetCertificateContainer};
        let from = Login { host: "box".into(), port: 3389, user: "me".into(), domain: String::new(), password: "pw".into(), quality: 0, sound: 0, folder: String::new(), microphone: false, kdc: String::new(), gateway: String::new() };
        let mut pdu = ServerRedirectionPdu {
            session_id: 7,
            flags: F::PASSWORD_IS_PK_ENCRYPTED,
            username: Some("sotiris".into()),
            password: Some(vec![1, 2, 3]),
            redirection_guid: Some(vec![9; 16]),
            load_balance_info: Some(b"tok\r\n".to_vec()),
            target_certificate: Some(TargetCertificateContainer::from_certificate_der(vec![0x30, 0x00])),
            ..Default::default()
        };
        let hop = Hop::new(&pdu, &from).unwrap();
        assert_eq!((hop.login.host.as_str(), hop.login.port, hop.login.user.as_str()), ("box", 3389, "sotiris"));
        assert_eq!((hop.session_id, hop.routing.as_deref()), (7, Some("tok")));
        assert_eq!((hop.guid, hop.cookie, hop.cert), (Some(vec![9; 16]), Some(vec![1, 2, 3]), vec![0x30, 0x00]));

        pdu.target_net_address = Some("10.0.0.2".into());
        assert_eq!(Hop::new(&pdu, &from).unwrap().login.host, "10.0.0.2");
        // An encrypted password without its GUID, or no certificate to check the target by: refused.
        assert!(Hop::new(&ServerRedirectionPdu { redirection_guid: None, ..pdu.clone() }, &from).is_err());
        assert!(Hop::new(&ServerRedirectionPdu { target_certificate: None, ..pdu }, &from).is_err());
    }

    #[test]
    fn signing_out_ends_the_tab() {
        use super::{GracefulDisconnectReason as R, signed_out};
        use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode as Code};
        let other = |c| R::Other(ErrorInfo::ProtocolIndependentCode(c).description());
        assert!(signed_out(&other(Code::LogoffByUser)));
        assert!(signed_out(&other(Code::RpcInitiatedDisconnectByuser)));
        assert!(!signed_out(&other(Code::IdleTimeout)));
        assert!(!signed_out(&R::ServerInitiated));
    }

    #[test]
    fn a_session_ends_in_plain_words() {
        use super::{GracefulDisconnectReason as R, ended};
        use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode as Code};
        assert_eq!(ended(&R::UserInitiated), "The server ended the session.");
        let taken = R::Other(ErrorInfo::ProtocolIndependentCode(Code::DisconnectedByOtherconnection).description());
        assert_eq!(ended(&taken), "Another connection signed in and took over the desktop.");
        assert_eq!(ended(&R::Other("[Unknown error info] 0x00000999".into())), "[Unknown error info] 0x00000999");
    }

    /// An area's rows come out in order, each pixel opaque whatever alpha the desktop left.
    #[test]
    fn areas_go_opaque() {
        // A 3x2 image, alpha 0 / 128 / 255 in turn; the area is its right two columns.
        let data: Vec<u8> = (0..6u8).flat_map(|i| [i, i, i, [0, 128, 255][usize::from(i % 3)]]).collect();
        let mut out = vec![];
        super::copy_area(&data, 12, (1, 0, 2, 1), &mut out);
        assert_eq!(out[..8], [1, 0, 0, 0, 2, 0, 2, 0]);
        assert_eq!(out[8..], [1, 1, 1, 255, 2, 2, 2, 255, 4, 4, 4, 255, 5, 5, 5, 255]);
    }

    /// xrdp uses the password only with autologon (else it shows its login screen); without a
    /// password the server's own login screen is the way in, so autologon stays off.
    #[test]
    fn a_password_logs_on_by_itself() {
        let with = super::config("u".into(), "p".into(), String::new(), (1920, 1080, 100), 0, 0);
        assert!(with.autologon);
        let without = super::config("u".into(), String::new(), String::new(), (1920, 1080, 100), 0, 0);
        assert!(!without.autologon);
    }

    #[test]
    fn a_scaled_screen_asks_for_its_scale() {
        assert_eq!([super::scaling(100), super::scaling(150), super::scaling(200), super::scaling(900)], [None, Some((150, 140)), Some((200, 180)), Some((500, 180))]);
        let c = super::config("u".into(), "p".into(), String::new(), (1920, 1080, 150), 0, 0);
        assert_eq!((c.desktop_scale_factor, c.device_scale_factor), (150, Some(140)));
    }

    #[test]
    fn every_quality_level_makes_a_config() {
        for q in 0..=3 {
            let c = super::config("u".into(), "p".into(), String::new(), (1920, 1080, 100), q, 0);
            let codecs = c.bitmap.unwrap().codecs.0.len();
            assert_eq!(codecs > 0, q > 0, "RemoteFX only when trading quality for speed");
        }
    }

    /// The offer of RemoteFX at full quality hangs on this answer of the server's.
    #[test]
    fn a_server_says_it_has_graphics() {
        use ironrdp_pdu::{nego::{ConnectionConfirm, ResponseFlags, SecurityProtocol}, x224::X224};
        for (flags, has) in [(ResponseFlags::DYNVC_GFX_PROTOCOL_SUPPORTED, true), (ResponseFlags::empty(), false)] {
            let confirm = ironrdp_core::encode_vec(&X224(ConnectionConfirm::Response { flags, protocol: SecurityProtocol::SSL })).unwrap();
            assert_eq!(super::has_graphics(&confirm), has);
        }
    }

    /// Settings › Defaults › Remote desktop › Sound reaches the server as `.rdp` files' `audiomode`.
    #[test]
    fn sound_goes_where_the_setting_says() {
        use ironrdp_connector::AudioPlaybackMode as M;
        for (sound, mode) in [(0, M::Client), (1, M::Server), (2, M::Disabled)] {
            let c = super::config("u".into(), "p".into(), String::new(), (1920, 1080, 100), 0, sound);
            assert_eq!(c.audio_playback_mode, Some(mode));
        }
    }

    /// FreeRDP's shadow server talks on other channels while it resizes the desktop: those messages
    /// aren't the reactivation's, which took one for a broken PDU and ended the session.
    #[test]
    fn other_channels_are_not_the_reactivations() {
        use ironrdp_pdu::{mcs::{McsMessage, SendDataIndication}, x224::X224};
        let frame = |channel_id| {
            let user_data = vec![8, 0, 0, 0, 3, 0, 0, 0].into();
            ironrdp_core::encode_vec(&X224(McsMessage::SendDataIndication(SendDataIndication { initiator_id: 1002, channel_id, user_data }))).unwrap()
        };
        assert!(super::other_channel(&frame(1004), 1003));
        assert!(!super::other_channel(&frame(1003), 1003));
    }

    /// xrdp up to 0.10.4 resizes the desktop with a Deactivate All that is only the 6-byte header
    /// (no shareId): it must decode, or every resize ends the session (IronRDP #1719, in
    /// ironrdp-pdu since 0.10).
    #[test]
    fn xrdp_short_deactivate_all_decodes() {
        use ironrdp_core::decode;
        use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu};
        // totalLength 6, Deactivate All with protocol version 1, pduSource 1001.
        let short: ShareControlHeader = decode(&[0x06, 0x00, 0x16, 0x00, 0xE9, 0x03]).expect("header-only PDU");
        assert!(matches!(short.share_control_pdu, ShareControlPdu::ServerDeactivateAll(_)));
        assert_eq!(short.share_id, 0);
        // The full form still carries its shareId.
        let full: ShareControlHeader =
            decode(&[0x0A, 0x00, 0x16, 0x00, 0xE9, 0x03, 0xDD, 0xCC, 0xBB, 0xAA]).expect("full PDU");
        assert_eq!(full.share_id, 0xAABB_CCDD);
    }

    /// A drop is a Ctrl+click where it was made, then, once the window there is in front, V and the
    /// release of Ctrl; input after it waits its turn.
    #[test]
    fn a_drop_clicks_then_pastes() {
        use super::{Database, FRONT, Step, ToHelper, drain};
        let mut keys = windows_server();
        use ironrdp_pdu::input::fast_path::FastPathInputEvent as E;
        use tokio::time::Instant;
        let mut db = Database::new();
        let t0 = Instant::now();
        let mut next = t0;
        let mut q: std::collections::VecDeque<Step> = [Step::Drop { x: 10, y: 20 }, Step::Input(ToHelper::Unicode('z'))].into();
        let first = drain(&mut q, &mut db, &mut keys, &mut next, t0);
        assert!(matches!(first[..], [E::MouseEvent(_), E::KeyboardEvent(_, 0x1D), E::MouseEvent(_), E::MouseEvent(_)]), "{first:?}");
        assert_eq!(next, t0 + FRONT);
        assert!(drain(&mut q, &mut db, &mut keys, &mut next, t0 + FRONT / 2).is_empty(), "the window comes to the front first");
        let rest = drain(&mut q, &mut db, &mut keys, &mut next, t0 + FRONT);
        assert!(matches!(rest[..], [E::KeyboardEvent(_, 0x2F), E::KeyboardEvent(_, 0x2F), E::KeyboardEvent(_, 0x1D), E::UnicodeKeyboardEvent(..), E::UnicodeKeyboardEvent(..)]), "{rest:?}");
        assert!(q.is_empty());
    }

    /// Typed text goes one character per `PACE`, and input after it waits its turn.
    #[test]
    fn typed_text_is_paced_in_order() {
        use super::{Database, PACE, Step, ToHelper, drain};
        let mut keys = windows_server();
        use tokio::time::Instant;
        let mut db = Database::new();
        let t0 = Instant::now();
        let mut next = t0;
        let enter = |pressed| ToHelper::Key { scancode: 0x1C, pressed };
        let mut q: std::collections::VecDeque<Step> =
            [ToHelper::Unicode('a'), ToHelper::Unicode('b'), enter(true), enter(false)].map(Step::Input).into();
        assert_eq!(drain(&mut q, &mut db, &mut keys, &mut next, t0).len(), 2, "a goes (press, release), b waits");
        assert_eq!((q.len(), next), (3, t0 + PACE));
        assert!(drain(&mut q, &mut db, &mut keys, &mut next, t0).is_empty(), "not b's turn yet");
        assert_eq!(drain(&mut q, &mut db, &mut keys, &mut next, t0 + PACE).len(), 4, "b, then Enter down and up");
        assert!(q.is_empty());

        // A late wake-up catches up, a few characters at once and no more.
        q.extend("abcdefghij".chars().map(|c| Step::Input(ToHelper::Unicode(c))));
        let late = t0 + PACE * 100;
        assert_eq!(drain(&mut q, &mut db, &mut keys, &mut next, late).len(), 2 * 5, "five characters");
        assert_eq!(q.len(), 5);
        assert_eq!(drain(&mut q, &mut db, &mut keys, &mut next, late + PACE * 3).len(), 2 * 3, "three more, at the pace");
    }

    /// Characters let go of Ctrl/Alt first; held keys repeat without a release; a big wheel
    /// turn is split; back and forward are their own buttons; releasing lets go of everything.
    #[test]
    fn input_events() {
        use super::{Database, ToHelper, events};
        let mut keys = windows_server();
        use ironrdp_pdu::input::fast_path::{FastPathInputEvent as E, KeyboardFlags as F};
        let mut db = Database::new();
        let ctrl = ToHelper::Key { scancode: 0x1D, pressed: true };
        assert!(matches!(events(&mut db, &mut keys, ctrl)[..], [E::KeyboardEvent(f, 0x1D)] if f.is_empty()));
        let ev = events(&mut db, &mut keys, ToHelper::Unicode('@'));
        assert!(matches!(ev[0], E::KeyboardEvent(f, 0x1D) if f == F::RELEASE), "Ctrl let go first: {ev:?}");
        assert_eq!(ev.len(), 3);

        let alt = || ToHelper::Key { scancode: 0x38, pressed: true };
        events(&mut db, &mut keys, alt());
        assert!(matches!(events(&mut db, &mut keys, alt())[..], [E::KeyboardEvent(f, 0x38)] if f.is_empty()), "a repeat is a press alone");

        let wheel = events(&mut db, &mut keys, ToHelper::Wheel { vertical: true, units: 300 });
        let units: Vec<i16> = wheel
            .iter()
            .map(|e| match e {
                E::MouseEvent(m) => m.number_of_wheel_rotation_units,
                e => panic!("{e:?}"),
            })
            .collect();
        assert_eq!(units, [120, 120, 60]);

        assert!(matches!(events(&mut db, &mut keys, ToHelper::MouseButton { button: 3, pressed: true })[..], [E::MouseEventEx(_)]));
        let released = events(&mut db, &mut keys, ToHelper::ReleaseAll);
        assert_eq!(released.len(), 2, "Alt and the back button: {released:?}");
        assert!(events(&mut db, &mut keys, ToHelper::ReleaseAll).is_empty());
    }

    fn windows_server() -> super::Keys {
        super::Keys { takes: super::Takes::Characters, layout: super::announced(0x0409_0409), dead: false }
    }

    #[test]
    fn a_typed_space_is_the_space_bar() {
        use super::{Database, ToHelper, events};
        use ironrdp_pdu::input::fast_path::FastPathInputEvent as E;
        let (mut db, mut keys) = (Database::new(), windows_server());
        events(&mut db, &mut keys, ToHelper::Key { scancode: 0x2A, pressed: true });
        // With Shift still held: no release of it, only the key.
        let ev = events(&mut db, &mut keys, ToHelper::Typed { scancode: 0x39, c: ' ' });
        assert!(matches!(ev[..], [E::KeyboardEvent(f, 0x39)] if f.is_empty()), "{ev:?}");
    }

    /// The layout announced, what tells xrdp apart, and which of a typed key's character or the
    /// key itself goes to it.
    /// A server that drops characters gets none: a key typed goes as itself, in any language, and
    /// pasted text as a US keyboard would type it.
    #[test]
    fn a_server_of_keys_alone() {
        use super::{Database, Keys, Takes, ToHelper, announced, events, us_key};
        use ironrdp_pdu::input::fast_path::{FastPathInputEvent as E, KeyboardFlags as F};
        assert_eq!(
            [us_key('a'), us_key('A'), us_key('?'), us_key('1'), us_key(' '), us_key('\u{3b1}')],
            [
                Some((0x1E, false)),
                Some((0x1E, true)),
                Some((0x35, true)),
                Some((0x02, false)),
                Some((0x39, false)),
                None
            ]
        );
        assert!((' '..='~').all(|c| us_key(c).is_some()), "all of ASCII");
        for handle in [0x0409_0409, 0x0408_0408, 0x0407_0407] {
            let (mut db, mut keys) = (Database::new(), Keys { takes: Takes::Keys, layout: announced(handle), dead: false });
            for c in ['a', '\u{3b1}', '1', '@'] {
                let ev = events(&mut db, &mut keys, ToHelper::Typed { scancode: 0x1E, c });
                assert!(matches!(ev[..], [E::KeyboardEvent(_, 0x1E)]), "{c} on {handle:x}: {ev:?}");
                events(&mut db, &mut keys, ToHelper::Key { scancode: 0x1E, pressed: false });
            }
            let ev = events(&mut db, &mut keys, ToHelper::Unicode('A'));
            assert!(matches!(ev[..], [E::KeyboardEvent(_, 0x2A), E::KeyboardEvent(_, 0x1E), E::KeyboardEvent(F::RELEASE, 0x1E), E::KeyboardEvent(F::RELEASE, 0x2A)]), "{ev:?}");
            assert!(events(&mut db, &mut keys, ToHelper::Unicode('\u{3b1}')).is_empty(), "no key for it");
        }
    }

    #[test]
    fn typed_keys() {
        use super::{Database, InputFlags as In, Keys, Layout, SecurityProtocol as S, ToHelper, announced, events, gcc::RdpVersion as V, Takes, takes};
        use ironrdp_pdu::input::fast_path::{FastPathInputEvent as E, KeyboardFlags as F};
        let plain = |id| Layout { id, plain: true };
        assert_eq!(announced(0x0409_0409), plain(0x409));
        assert_eq!(announced(0x0408_0408), plain(0x408));
        assert_eq!(announced(0x0409_0408), plain(0x409), "a US keyboard under Greek");
        assert_eq!(announced(0xF001_0409), Layout { id: 0x409, plain: false }, "US-International");
        assert_eq!(announced(0xE001_0411), Layout { id: 0x411, plain: false }, "an input method");
        assert_eq!(announced(0), Layout { id: 0, plain: false });

        let fast = In::SCANCODES | In::FASTPATH_INPUT;
        assert_eq!(takes(S::SSL, V::V5_PLUS, fast), Takes::ItsLayout);
        assert_eq!(takes(S::SSL, V::V5_PLUS, fast | In::TS_QOE_TIMESTAMPS), Takes::Keys, "FreeRDP's shadow server");
        assert_eq!(takes(S::HYBRID_EX, V::V5_PLUS, fast | In::TS_QOE_TIMESTAMPS), Takes::Characters, "NLA");
        assert_eq!(takes(S::SSL, V::V10_12, fast), Takes::Characters, "a newer server");
        assert_eq!(takes(S::SSL, V::V5_PLUS, In::SCANCODES | In::FASTPATH_INPUT_2), Takes::Characters);

        let to = |xrdp, handle| Keys { takes: if xrdp { Takes::ItsLayout } else { Takes::Characters }, layout: announced(handle), dead: false };
        // Which characters go as their keys, by the layout announced: US, Greek, Hungarian (a
        // server without it falls back to US), US-International, none.
        for (c, us, el, hu, intl, none) in [
            ('z', false, true, false, false, false),
            ('7', false, true, false, false, false),
            ('é', false, false, false, false, false),
            ('€', false, false, false, false, false),
            ('\u{3b1}', true, true, true, false, true),
            ('ж', true, true, true, false, true),
        ] {
            assert!(!to(false, 0x0409_0409).as_key(c), "{c}: Windows and GNOME take characters");
            let got = [0x0409_0409, 0x0408_0408, 0x040E_040E, 0xF001_0409, 0].map(|h| to(true, h).as_key(c));
            // A plain non-Latin layout sends every character as its key.
            assert_eq!(got, [us, el || (c != '\0'), hu, intl, none], "{c}");
        }

        let typed = |c| ToHelper::Typed { scancode: 0x12, c };
        let unicode = |ev: &[E]| matches!(ev, [.., E::UnicodeKeyboardEvent(..), E::UnicodeKeyboardEvent(..)]);
        let ev = events(&mut Database::new(), &mut to(false, 0x0409_0409), typed('\u{3b5}'));
        assert!(unicode(&ev) && ev.len() == 2, "{ev:?}");
        assert!(events(&mut Database::new(), &mut to(false, 0x0409_0409), typed('\0')).is_empty(), "a dead key");
        // To xrdp a dead key goes as its key, and so does what it composes, and no more.
        let (mut db, mut de) = (Database::new(), to(true, 0x0407_0407));
        let press = |ev: Vec<E>| matches!(ev[..], [E::KeyboardEvent(f, 0x12)] if f.is_empty());
        assert!(press(events(&mut db, &mut de, typed('\0'))));
        events(&mut db, &mut de, ToHelper::Key { scancode: 0x12, pressed: false });
        assert!(press(events(&mut db, &mut de, typed('é'))));
        events(&mut db, &mut de, ToHelper::Key { scancode: 0x12, pressed: false });
        assert!(unicode(&events(&mut db, &mut de, typed('é'))));
        // AltGr typed as Ctrl+left Alt: the character, with both let go.
        for handle in [0x0407_0407, 0x0408_0408] {
            let (mut db, mut keys) = (Database::new(), to(true, handle));
            for scancode in [0x1D, 0x38] {
                events(&mut db, &mut keys, ToHelper::Key { scancode, pressed: true });
            }
            let ev = events(&mut db, &mut keys, typed('@'));
            assert!(unicode(&ev) && ev.len() == 4, "{ev:?}");
        }
        // AltGr as Windows reports it: its Ctrl goes before the key does, the Alt and Shift stay.
        let (mut db, mut xrdp) = (Database::new(), to(true, 0x0408_0408));
        for scancode in [0x2A, 0x1D, 0xE038] {
            events(&mut db, &mut xrdp, ToHelper::Key { scancode, pressed: true });
        }
        let ev = events(&mut db, &mut xrdp, typed('€'));
        assert!(matches!(ev[..], [E::KeyboardEvent(r, 0x1D), E::KeyboardEvent(f, 0x12)] if r == F::RELEASE && f.is_empty()), "{ev:?}");
        assert!(matches!(events(&mut db, &mut xrdp, typed('€'))[..], [E::KeyboardEvent(f, 0x12)] if f.is_empty()), "a repeat");
        let up = events(&mut db, &mut xrdp, ToHelper::Key { scancode: 0x12, pressed: false });
        assert!(matches!(up[..], [E::KeyboardEvent(f, 0x12)] if f == F::RELEASE), "{up:?}");
    }

    #[test]
    fn merging() {
        // Contained and empty rectangles go.
        assert_eq!(merge(vec![(0, 0, 99, 99), (10, 10, 20, 20), (5, 5, 4, 4)]), vec![(0, 0, 99, 99)]);
        // Neighbours become their bounding box: no extra pixels.
        assert_eq!(merge(vec![(0, 0, 49, 9), (50, 0, 99, 9)]), vec![(0, 0, 99, 9)]);
        // Far apart (a clock and a cursor) stay separate: the box would copy the whole screen.
        assert_eq!(merge(vec![(0, 0, 9, 9), (1900, 1000, 1909, 1009)]).len(), 2);
    }
}
