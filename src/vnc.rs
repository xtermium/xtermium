//! Embedded VNC tab (RFB, via vnc-rs). It speaks to the UI like an RDP tab (rdp.rs): the desktop
//! size, changed areas as RGBA, and a status line; and takes the same input, turned into X11
//! keysyms and pointer events.

use crate::config::{self, Session};
use crate::prompt::Prompter;
use crate::rdp::Input;
use crate::shield::Secret;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use vnc::{PixelFormat, Rect, ResizeError, VncConnector, VncEncoding, VncEvent, X11Event};
use zeroize::Zeroizing;

// The same messages as an RDP tab (rdp.rs).
const MSG_SIZE: u8 = 2;
const MSG_FRAME: u8 = 3;
const MSG_STATUS: u8 = 4;
const MSG_POINTER: u8 = 7;
/// A line for the window's status bar; VNC's own.
const MSG_NOTE: u8 = 12;
/// What is copied here couldn't be put on the desktop's clipboard (translated by the UI).
const NOT_SENT: &str = "What's copied here didn't reach the desktop: VNC's clipboard takes only ASCII text up to 1 MB. Ctrl+Shift+V types it.";

/// The least time between two frames for the window, and between two asks for what changed: a
/// picture that comes tile by tile goes on as a few frames, not as a thousand.
const PACE: Duration = Duration::from_millis(8);
/// The window holds this many frames it hasn't drawn; more wait and go as one (`Ctl::Drawn`).
const UNDRAWN: u8 = 2;
/// The longest clipboard text sent to the desktop (the library takes a megabyte).
const CLIP_MAX: usize = 1 << 20;
/// With nothing coming, the server is asked again this often: an update with nothing in it for
/// us would otherwise be the last, and a quiet wireless link falls asleep and wakes late.
const ASK_AGAIN: Duration = Duration::from_millis(48);
/// A server quiet for this long is asked for one pixel, which it has to send whether or not it
/// changed; one that then says nothing for `ANSWER` is gone (a link that dropped tells us nothing
/// by itself for many minutes).
const QUIET: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 20_000 });
const ANSWER: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 25_000 });
/// A window that hasn't said it drew for this long gets the next frame anyway (it may have
/// been swapped for another, `attach`).
const STALL: Duration = Duration::from_millis(500);

/// Whether the server still answers. Timed from the asking, not from its last word, so a computer
/// that slept asks before it gives up.
struct Pulse {
    heard: Instant,
    asked: Option<Instant>,
}

/// What `Pulse::beat` finds due.
#[derive(Debug, PartialEq)]
enum Beat {
    Fine,
    Ask,
    Gone,
}

impl Pulse {
    fn heard(&mut self) {
        (self.heard, self.asked) = (Instant::now(), None);
    }

    fn beat(&mut self, now: Instant) -> Beat {
        match self.asked {
            Some(at) if now.duration_since(at) >= ANSWER => Beat::Gone,
            None if now.duration_since(self.heard) >= QUIET => {
                self.asked = Some(now);
                Beat::Ask
            }
            _ => Beat::Fine,
        }
    }
}

/// The connection, and how many bytes have come over it: a big picture on a slow link is an answer from
/// its first byte on.
struct Heard {
    tcp: tokio::net::TcpStream,
    bytes: Arc<std::sync::atomic::AtomicU64>,
}

impl tokio::io::AsyncRead for Heard {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let done = std::pin::Pin::new(&mut self.tcp).poll_read(cx, buf);
        self.bytes.fetch_add((buf.filled().len() - before) as u64, Relaxed);
        done
    }
}

impl tokio::io::AsyncWrite for Heard {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.tcp).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}

/// What the UI asked for, handed to the session task.
enum Ctl {
    Input(Input),
    /// Automation wants a screenshot: the screen as it is (None before it's connected).
    Shot(tokio::sync::oneshot::Sender<Option<crate::rdp::Picture>>),
    /// Terminal Co-op: a second place the messages go (None stops it), after a catch-up.
    Share(Option<UnboundedSender<Vec<u8>>>),
    /// Another window shows it (`attach`): it gets the whole picture.
    Whole,
    /// The window drew a frame: the next may go.
    Drawn,
    Close,
}

/// Where the messages go: the window showing the tab, another one's after `attach`.
type Out = Arc<Mutex<Channel>>;

/// What the tab keeps for Terminal Co-op, whether or not its session still runs: where the
/// messages go as well, and the last status, for whoever starts showing the tab.
#[derive(Clone, Default)]
struct Ring {
    sink: Arc<Mutex<Option<UnboundedSender<Vec<u8>>>>>,
    status: Arc<Mutex<Vec<u8>>>,
}

impl Ring {
    fn send(&self, m: &[u8]) {
        if let Some(s) = self.sink.lock().unwrap().as_ref() {
            let _ = s.send(m.to_vec());
        }
    }

    /// Shares with `sink` from now (None stops it) while there is no picture to send: it hears the
    /// status at once.
    fn join(&self, sink: Option<UnboundedSender<Vec<u8>>>) {
        if let Some(s) = &sink {
            let status = self.status.lock().unwrap().clone();
            if !status.is_empty() {
                let _ = s.send(status);
            }
        }
        *self.sink.lock().unwrap() = sink;
    }
}

/// A window gone (the tab moving to another) drops messages until `attach`, which sends all.
fn tell(out: &Out, m: Vec<u8>) {
    let _ = out.lock().unwrap().send(InvokeResponseBody::Raw(m));
}

pub struct VncTab {
    pub session: Session,
    tx: UnboundedSender<Ctl>,
    out: Out,
    /// The last status message and the Co-op sink, which outlive the session: an ended tab stays
    /// shared and says how it ended.
    ring: Ring,
    /// Where the file panel's SFTP goes: the desktop's host on port 22, as its shared login's
    /// user, and the login's gateway (main.rs `open_rdp`).
    pub sftp: Option<(config::Endpoint, Option<config::Endpoint>)>,
    pub files: Option<crate::files::Browser>,
}

/// The largest remote desktop taken, in pixels: 8192 × 8192 (three 4K screens fit), 256 MB as RGBA.
const MAX_PIXELS: usize = 1 << 26;

/// The remote screen as RGBA, kept to serve CopyRect and to send changed areas from.
struct Screen {
    w: usize,
    h: usize,
    px: Vec<u8>,
    dirty: Vec<Rect>,
}

impl Screen {
    fn new(w: u16, h: u16) -> Self {
        Self { w: w as usize, h: h as usize, px: vec![0; w as usize * h as usize * 4], dirty: vec![] }
    }

    /// `data`: the rectangle's pixels as R, G, B, unused (the pixel format asked for).
    fn put(&mut self, r: Rect, data: &[u8]) {
        let rw = r.width as usize;
        for row in 0..r.height as usize {
            let (y, x) = (r.y as usize + row, r.x as usize);
            if y >= self.h || x >= self.w {
                continue;
            }
            let n = rw.min(self.w - x);
            let src = data.get(row * rw * 4..(row * rw + n) * 4).unwrap_or(&[]);
            let dst = &mut self.px[(y * self.w + x) * 4..][..src.len()];
            dst.copy_from_slice(src);
            dst.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        }
        self.dirty.push(r);
    }

    fn copy(&mut self, dst: Rect, src: Rect) {
        let rows: Vec<Vec<u8>> = (0..src.height as usize)
            .map(|row| {
                let (y, x) = (src.y as usize + row, src.x as usize);
                let n = (src.width as usize).min(self.w.saturating_sub(x));
                // A source outside the screen (a confused server) copies nothing.
                if y < self.h && x < self.w { self.px[(y * self.w + x) * 4..][..n * 4].to_vec() } else { vec![] }
            })
            .collect();
        for (row, line) in rows.into_iter().enumerate() {
            let (y, x) = (dst.y as usize + row, dst.x as usize);
            if y >= self.h || x >= self.w {
                continue;
            }
            let n = line.len().min((self.w - x) * 4);
            self.px[(y * self.w + x) * 4..][..n].copy_from_slice(&line[..n]);
        }
        self.dirty.push(dst);
    }

    /// The whole screen as one frame, for a Co-op viewer that starts watching.
    fn whole(&self) -> Vec<u8> {
        let mut m = vec![MSG_FRAME];
        for v in [0, 0, self.w as u16, self.h as u16] {
            m.extend_from_slice(&v.to_le_bytes());
        }
        m.extend_from_slice(&self.px);
        m
    }

    /// `[MSG_FRAME]` then each changed area `[x][y][w][h: u16 LE][RGBA]`; None if nothing changed.
    fn frame(&mut self) -> Option<Vec<u8>> {
        if self.dirty.is_empty() {
            return None;
        }
        // Many small areas: one covering them all is cheaper to send and to draw. So is one when
        // together they hold more than the screen: the server decides how often they overlap, and
        // copying each would take many times the screen's memory.
        let area: usize =
            self.dirty.iter().map(|r| (r.width as usize).min(self.w) * (r.height as usize).min(self.h)).sum();
        if self.dirty.len() > 64 || area > self.w * self.h {
            let (x0, y0) = self.dirty.iter().fold((u16::MAX, u16::MAX), |(x, y), r| (x.min(r.x), y.min(r.y)));
            // Wide enough not to overflow on areas reaching past 65535 (the server says where).
            let end = |at: u16, len: u16| u32::from(at) + u32::from(len);
            let (x1, y1) = self.dirty.iter().fold((0, 0), |(x, y), r| (x.max(end(r.x, r.width)), y.max(end(r.y, r.height))));
            let span = |from: u16, to: u32| (to.saturating_sub(from.into())).min(u16::MAX.into()) as u16;
            self.dirty = vec![Rect { x: x0, y: y0, width: span(x0, x1), height: span(y0, y1) }];
        }
        let mut m = vec![MSG_FRAME];
        for r in self.dirty.drain(..) {
            let x = (r.x as usize).min(self.w);
            let y = (r.y as usize).min(self.h);
            let w = (r.width as usize).min(self.w - x);
            let h = (r.height as usize).min(self.h - y);
            if w == 0 || h == 0 {
                continue;
            }
            for v in [x, y, w, h] {
                m.extend_from_slice(&(v as u16).to_le_bytes());
            }
            for row in y..y + h {
                m.extend_from_slice(&self.px[(row * self.w + x) * 4..][..w * 4]);
            }
        }
        (m.len() > 1).then_some(m)
    }
}

impl VncTab {
    /// Connects right away; the UI sees "connecting…", then the desktop.
    /// `password`: a shared login's (Credentials), used instead of the keychain or asking (its
    /// user is the session's by now, `Store::resolve`); `gateway`: its SSH gateway, which the
    /// server is reached through.
    pub fn open(
        session: Session,
        prompt: Prompter,
        out: Channel,
        password: Option<Secret>,
        gateway: Option<config::Endpoint>,
    ) -> Self {
        let (tx, mut rx) = unbounded_channel();
        let config::Kind::Vnc { host, port, user, view_only, tls, jpeg, .. } = session.kind.clone() else { unreachable!("not VNC") };
        let (out, ring): (Out, Ring) = (Arc::new(Mutex::new(out)), Default::default());
        let tab = Self { session, tx, out: out.clone(), ring: ring.clone(), sftp: None, files: None };
        tauri::async_runtime::spawn(async move {
            let status = |s: &str, closed: bool| {
                let mut m = vec![MSG_STATUS, closed as u8];
                m.extend_from_slice(s.as_bytes());
                *ring.status.lock().unwrap() = m.clone();
                ring.send(&m);
                tell(&out, m);
            };
            status("connecting…", false);
            let mut with = With {
                user,
                password,
                saved: false,
                view_only,
                tls,
                jpeg,
                up: false,
                share: ring.clone(),
                monitor: Default::default(),
            };
            let mut tries = 0;
            let end = loop {
                with.up = false;
                let r = run(&host, port, gateway.as_ref(), &mut with, &prompt, &out, &mut rx, &|s| status(s, false)).await;
                // A desktop that was up and went away (the network, the server restarting) is
                // connected to again, with the password that worked; one that never came up, keeps
                // failing or was refused (`Final`) ends with what went wrong.
                tries = if with.up { 1 } else { tries + 1 };
                let Err(e) = r else { break "disconnected".to_string() };
                if e.is::<Final>() || (!with.up && (tries == 1 || tries > RETRIES)) {
                    break format!("{e:#}");
                }
                status("reconnecting…", false);
                // The tab may close meanwhile; what else it's asked waits for the desktop.
                let wait = async {
                    tokio::time::sleep(Duration::from_secs(2 * tries)).await;
                    crate::seal::opened().await;
                };
                tokio::pin!(wait);
                let closed = loop {
                    tokio::select! {
                        _ = &mut wait => break false,
                        ctl = rx.recv() => match ctl {
                            Some(Ctl::Close) | None => break true,
                            Some(Ctl::Share(sink)) => with.share.join(sink),
                            _ => {}
                        },
                    }
                };
                if closed {
                    break "disconnected".to_string();
                }
            };
            status(&end, true);
            // A share asked just as the session ended still hears how; a later one finds the
            // channel closed (`share`).
            rx.close();
            while let Ok(ctl) = rx.try_recv() {
                if let Ctl::Share(sink) = ctl {
                    ring.join(sink);
                }
            }
        });
        tab
    }

    /// Another window shows the tab from now on, on `out`: it gets the status, then the desktop's
    /// size and the whole picture if there is one.
    pub fn attach(&self, out: Channel) {
        *self.out.lock().unwrap() = out;
        let status = self.ring.status.lock().unwrap().clone();
        if !status.is_empty() {
            tell(&self.out, status);
        }
        let _ = self.tx.send(Ctl::Whole);
    }

    pub fn input(&self, ev: Input) {
        let _ = self.tx.send(Ctl::Input(ev));
    }

    /// The window drew a frame: the next may go (main.rs `rdp_drawn`).
    pub fn drawn(&self) {
        let _ = self.tx.send(Ctl::Drawn);
    }

    /// Terminal Co-op: from now on the messages the window gets go to `sink` as well (None stops
    /// it), starting with the desktop's size and the whole picture; a viewer who joins later
    /// gets that again by calling this again. A tab whose session ended says how it ended.
    pub fn share(&self, sink: Option<UnboundedSender<Vec<u8>>>) {
        if let Err(tokio::sync::mpsc::error::SendError(Ctl::Share(sink))) = self.tx.send(Ctl::Share(sink)) {
            self.ring.join(sink);
        }
    }

    /// What the desktop shows now; None before it's connected (or after it closed). The future
    /// doesn't borrow the tab, so the tab list's lock needn't be held while it waits.
    pub fn screenshot(&self) -> impl Future<Output = Option<crate::rdp::Picture>> + use<> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = self.tx.send(Ctl::Shot(tx)).is_ok();
        async move { if sent { rx.await.ok().flatten() } else { None } }
    }
}

impl Drop for VncTab {
    fn drop(&mut self) {
        let _ = self.tx.send(Ctl::Close);
    }
}

/// What the server may send the picture as, best first, and what else we take.
fn encodings<S, F>(connector: VncConnector<S, F>, jpeg: bool) -> VncConnector<S, F>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + Sync + 'static,
    F: Future<Output = Result<String, vnc::VncError>> + Send + Sync + 'static,
{
    let connector = if jpeg {
        // Tight with a JPEG quality, for slow links: busy areas (photos, video) come as JPEG in
        // a fraction of the bytes, and a server like TigerVNC sends them again exactly once the
        // picture rests. 8 of 9 is what TigerVNC's own viewer asks for. Not the default: text
        // with smoothed edges counts as busy, and comes twice (measured: 2.7 times the bytes).
        connector
            .add_encoding(VncEncoding::Tight)
            .add_encoding(VncEncoding::JpegQualityPseudo(8))
            .add_encoding(VncEncoding::CompressLevelPseudo(2))
            .add_encoding(VncEncoding::Zrle)
    } else {
        connector.add_encoding(VncEncoding::Zrle).add_encoding(VncEncoding::Tight)
    };
    connector
        .add_encoding(VncEncoding::Trle)
        .add_encoding(VncEncoding::CopyRect)
        .add_encoding(VncEncoding::Raw)
        // The pointer's shape comes by itself and becomes this computer's pointer: it moves at once.
        .add_encoding(VncEncoding::CursorPseudo)
        .add_encoding(VncEncoding::LastRectPseudo)
        .add_encoding(VncEncoding::DesktopSizePseudo)
        .add_encoding(VncEncoding::ExtendedDesktopSizePseudo)
        .allow_shared(true)
        .set_pixel_format(PixelFormat::rgba())
}

/// A Tight JPEG rectangle as RGBA; None if it isn't a picture of that size.
fn jpeg(r: Rect, data: &[u8]) -> Option<Vec<u8>> {
    use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    // The JPEG names its own size: one past the rectangle's is refused before it takes memory.
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(r.width.into())
        .set_max_height(r.height.into());
    let px = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), options).decode().ok()?;
    (px.len() == r.width as usize * r.height as usize * 4).then_some(px)
}

/// VeNCrypt's ways to sign in once TLS is up with the server's certificate: none, the VNC
/// password, a user and password. (Its other TLS ways are anonymous: no certificate, and not
/// spoken by our TLS.)
const X509_NONE: u32 = 260;
const X509_VNC: u32 = 261;
const X509_PLAIN: u32 = 262;

type Tls = tokio_rustls::client::TlsStream<Heard>;

/// The RFB handshake done by us, for TLS (security type 19, VeNCrypt, its X509 ways): the
/// versions, TLS with a certificate the person trusts (asked the first time, like a BMC's),
/// then the sign-in inside it. Ok(Err) is the server refusing the sign-in, with its reason.
async fn secure(
    mut tcp: Heard,
    host: &str,
    port: u16,
    user: &str,
    password: impl Future<Output = Result<String, vnc::VncError>>,
    prompt: &Prompter,
) -> anyhow::Result<Result<Tls, String>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // What the server or the person refuses stays refused: trying again wouldn't change it.
    macro_rules! bail {
        ($($t:tt)*) => { return Err(Final(format!($($t)*)).into()) };
    }
    macro_rules! ensure {
        ($ok:expr, $($t:tt)*) => { if !$ok { bail!($($t)*) } };
    }
    // A reason the server gives: a length, then text.
    async fn reason<S: tokio::io::AsyncRead + Unpin>(s: &mut S) -> String {
        let mut text = vec![0; (s.read_u32().await.unwrap_or(0) as usize).min(4096)];
        let _ = s.read_exact(&mut text).await;
        String::from_utf8_lossy(&text).into_owned()
    }
    let mut version = [0u8; 12];
    tcp.read_exact(&mut version).await?;
    // "RFB 003.008\n": 3.7 brought the list of security types TLS is chosen from.
    let minor: u32 = std::str::from_utf8(&version[8..11]).ok().and_then(|m| m.parse().ok()).unwrap_or(0);
    ensure!(version.starts_with(b"RFB 003.") && minor >= 7, "the server is too old for TLS");
    let reasons = minor >= 8;
    tcp.write_all(if reasons { b"RFB 003.008\n" } else { b"RFB 003.007\n" }).await?;
    let mut types = vec![0; tcp.read_u8().await? as usize];
    if types.is_empty() {
        bail!("{}", reason(&mut tcp).await);
    }
    tcp.read_exact(&mut types).await?;
    ensure!(types.contains(&19), "the server doesn't offer TLS (VeNCrypt); turn TLS off in the session to connect without it");
    tcp.write_u8(19).await?;
    // VeNCrypt 0.2: versions, then the ways it offers.
    let mut theirs = [0u8; 2];
    tcp.read_exact(&mut theirs).await?;
    ensure!(theirs >= [0, 2], "the server's VeNCrypt is too old");
    tcp.write_all(&[0, 2]).await?;
    ensure!(tcp.read_u8().await? == 0, "the server refused VeNCrypt 0.2");
    let mut offered = vec![];
    for _ in 0..tcp.read_u8().await? {
        offered.push(tcp.read_u32().await?);
    }
    // A user and password where the session has a user, else the VNC password, else nothing.
    let wanted: &[u32] = if user.is_empty() { &[X509_VNC, X509_NONE] } else { &[X509_PLAIN, X509_VNC, X509_NONE] };
    let Some(way) = wanted.iter().copied().find(|w| offered.contains(w)) else {
        if offered.contains(&X509_PLAIN) {
            bail!("the server wants a user name: set User in the session");
        }
        bail!("the server offers TLS only without a certificate (anonymous), which xtermium doesn't speak");
    };
    tcp.write_u32(way).await?;
    ensure!(tcp.read_u8().await? == 1, "the server couldn't start TLS");

    // Any certificate gets through the handshake; nothing is sent until the person trusts it.
    let seen: Arc<Mutex<Option<String>>> = Default::default();
    // Deliberately ring, as the BMC relay's TLS (kvm/relay.rs).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Seen { seen: seen.clone(), provider }))
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_string())?;
    let mut tls = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await?;
    let fp = seen.lock().unwrap().take().ok_or_else(|| anyhow::anyhow!("the server showed no certificate"))?;
    if !crate::kvm::trust(prompt, "VNC server", &format!("{host}:{port}"), &fp).await.map_err(anyhow::Error::msg)? {
        bail!("the server's certificate isn't trusted");
    }

    match way {
        X509_VNC => {
            let mut challenge = [0u8; 16];
            tls.read_exact(&mut challenge).await?;
            let password = Zeroizing::new(password.await.map_err(|e| Final(e.to_string()))?);
            tls.write_all(&vnc::vnc_auth_response(&challenge, &password)).await?;
        }
        X509_PLAIN => {
            let password = Zeroizing::new(password.await.map_err(|e| Final(e.to_string()))?);
            tls.write_u32(user.len() as u32).await?;
            tls.write_u32(password.len() as u32).await?;
            tls.write_all(user.as_bytes()).await?;
            tls.write_all(password.as_bytes()).await?;
        }
        _ => {}
    }
    tls.flush().await?;
    if tls.read_u32().await? != 0 {
        return Ok(Err(if reasons { reason(&mut tls).await } else { "the server refused the sign-in".into() }));
    }
    Ok(Ok(tls))
}

/// Lets any certificate through the TLS handshake and keeps its fingerprint (hex SHA-256 of
/// its DER, as the pins keep them) for `kvm::trust` to ask about; signatures are still checked.
#[derive(Debug)]
struct Seen {
    seen: Arc<Mutex<Option<String>>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for Seen {
    fn verify_server_cert(
        &self,
        cert: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use sha2::Digest;
        *self.seen.lock().unwrap() = Some(crate::vault::hex(&sha2::Sha256::digest(cert.as_ref())));
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// An end that trying again wouldn't change: a refused sign-in or certificate, a prompt
/// cancelled, a server that can't do what the session asks.
#[derive(Debug)]
struct Final(String);

impl std::fmt::Display for Final {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Final {}

/// How many times in a row a desktop that went away is tried again before the tab gives up.
const RETRIES: u64 = 5;

/// What a session connects with, kept from one connection to the next (a reconnect).
struct With {
    /// The session's or its shared login's user: a Mac signs in as it (Apple's own way), and a
    /// server that takes one over TLS; others don't ask.
    user: String,
    /// The shared login's password, then whichever worked.
    password: Option<Secret>,
    /// The password came from the saved ones: forgotten if it stops working.
    saved: bool,
    /// Nothing typed, clicked or copied goes to the desktop.
    view_only: bool,
    /// Over TLS (`secure`), or not at all.
    tls: bool,
    /// Busy areas may come as JPEG (`encodings`).
    jpeg: bool,
    /// The desktop came up in this connection.
    up: bool,
    /// Terminal Co-op: where the messages go as well, through a reconnect too.
    share: Ring,
    /// The server shares a real monitor, which only has sizes of its own (`fits`): it keeps the one it had.
    monitor: Arc<AtomicBool>,
}

/// Connects and signs in. `says`: what the tab shows meanwhile. The SSH gateway's forwarded port
/// comes along, to be kept for as long as the session.
async fn begin(
    host: &str,
    port: u16,
    gateway: Option<&config::Endpoint>,
    with: &mut With,
    prompt: &Prompter,
    says: &(dyn Fn(&str) + Sync),
) -> anyhow::Result<(vnc::VncClient, Option<crate::ssh::Forward>, Arc<std::sync::atomic::AtomicU64>)> {
    use anyhow::Context;
    // Through a gateway: a local port forwarded to the server (kept open while this runs).
    let fwd = match gateway {
        Some(gw) => Some(crate::ssh::forward(gw, Some((host.to_string(), port)), prompt).await?),
        None => None,
    };
    let to = fwd.as_ref().map_or((host, port), |f| ("127.0.0.1", f.port));
    let tcp = tokio::time::timeout(Duration::from_secs(15), tokio::net::TcpStream::connect(to))
        .await
        .map_err(|_| anyhow::anyhow!("{host}:{port} didn't answer within 15 s"))?
        .with_context(|| format!("connecting to {host}:{port}"))?;
    tcp.set_nodelay(true)?;
    let bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let tcp = Heard { tcp, bytes: bytes.clone() };
    // The server answered: what's left is its part, and a shared desktop may first ask someone
    // sitting at it.
    says("waiting for the desktop…");
    // The VNC password: the login's or the one that worked, a saved one, else asked for (only
    // if the server wants one).
    let who = if with.user.is_empty() { format!("{host}:{port}") } else { format!("{}@{host}:{port}", with.user) };
    let login_id = format!("vnc:{who}");
    if with.password.is_none() {
        with.password = crate::config::login(&login_id)?;
        with.saved = with.password.is_some();
    }
    let asked: Arc<Mutex<Option<(Secret, bool)>>> = Default::default();
    let auth = {
        let (prompt, asked, stored, who) = (prompt.clone(), asked.clone(), with.password.clone(), who);
        async move {
            if let Some(p) = stored {
                return p.open().map(|p| p.to_string()).map_err(|e| vnc::VncError::General(e.into()));
            }
            let answer = prompt.ask("Password", format!("VNC password for {who}:"), true).await;
            let (p, remember) = answer.ok_or(vnc::VncError::General("cancelled".into()))?;
            *asked.lock().unwrap() = Some((p.as_str().into(), remember));
            Ok(p)
        }
    };
    let started = if with.tls {
        // Signed in over TLS by us, then the library takes the stream from there.
        match secure(tcp, host, port, &with.user, auth, prompt).await? {
            Ok(tls) => encodings(VncConnector::<_, std::future::Ready<Result<String, vnc::VncError>>>::new(tls).authenticated(), with.jpeg).build()?.try_start().await.and_then(|s| s.finish()),
            Err(refused) => Err(vnc::VncError::General(refused)),
        }
    } else {
        let mut connector = VncConnector::new(tcp).set_auth_method(auth);
        // A Mac takes its own account (Apple Remote Desktop's sign-in) where the session has a
        // user, its password asked for if there is none yet; any other server is signed in to as before.
        if !with.user.is_empty() {
            connector = connector.set_ard_credentials(
                with.user.clone(),
                with.password.as_ref().map(|p| p.open()).transpose()?.map(|p| p.to_string()).unwrap_or_default(),
            );
        }
        encodings(connector, with.jpeg).build()?.try_start().await.and_then(|s| s.finish())
    };
    let vnc = match started {
        Ok(v) => v,
        Err(e) => {
            // The link failing says nothing about the password, and is worth another try.
            if matches!(e, vnc::VncError::IoError(_)) {
                anyhow::bail!("{e}");
            }
            // A remembered password the server refuses is forgotten; what goes wrong after the
            // sign-in (a desktop we can't take) says nothing about it.
            use vnc::VncError::{ArdAuthFailed, General, WrongPassword};
            if with.saved && matches!(e, WrongPassword | ArdAuthFailed(_) | General(_)) {
                crate::config::forget(&login_id);
            }
            with.password = None;
            return Err(Final(e.to_string()).into());
        }
    };
    if let Some((p, remember)) = asked.lock().unwrap().take() {
        if remember {
            let _ = crate::config::remember(&login_id, p.clone());
        }
        (with.password, with.saved) = (Some(p), remember);
    }
    Ok((vnc, fwd, bytes))
}

/// The session: until the tab closes (Ok) or the server hangs up (an error). `says`: what the
/// tab shows while there's no picture yet.
#[allow(clippy::too_many_arguments)]
async fn run(
    host: &str,
    port: u16,
    gateway: Option<&config::Endpoint>,
    with: &mut With,
    prompt: &Prompter,
    out: &Out,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Ctl>,
    says: &(dyn Fn(&str) + Sync),
) -> anyhow::Result<()> {
    // The tab can close while this still connects, or waits on a server that says nothing: then it
    // stops. What else comes meanwhile is kept for when the desktop is up.
    let mut early = std::collections::VecDeque::new();
    let (vnc, _fwd, bytes) = {
        let ring = with.share.clone();
        let connecting = begin(host, port, gateway, with, prompt, says);
        tokio::pin!(connecting);
        loop {
            tokio::select! {
                c = &mut connecting => break c,
                ctl = rx.recv() => match ctl {
                    Some(Ctl::Close) | None => return Ok(()),
                    // There is no picture yet: dropping the question says so.
                    Some(Ctl::Shot(_)) => {}
                    Some(Ctl::Share(sink)) => ring.join(sink),
                    Some(c) => early.push_back(c),
                },
            }
        }
    }?;

    let mut screen: Option<Screen> = None;
    // The size the desktop had before it was asked for another.
    let mut own: Option<(u16, u16)> = None;
    let mut held = Held::default();
    // The clipboard text the desktop and this computer last had in common.
    let mut clip = String::new();
    // Text copied here that the desktop's clipboard can't take: said once.
    let mut unsent = String::new();
    // The pointer's shape as it last came, for a window or viewer that starts showing the desktop.
    let mut pointer: Option<Vec<u8>> = None;
    // Frames the window has yet to draw, and when the last one went.
    let (mut undrawn, mut sent) = (0u8, Instant::now());
    // Whether the server has been asked for what changes next (the library asks for the first
    // picture), and when: each ask is answered by one update at most.
    let (mut asked, mut asked_at) = (true, Instant::now());
    let mut pulse = Pulse { heard: Instant::now(), asked: None };
    // What had come when it was last looked at, and whether a picture has: before the first the server may be
    // asking someone there.
    let (mut had, mut pictured) = (0, false);
    // The pane's size, for the desktop to follow (`follow`).
    let (pane, wanted) = tokio::sync::watch::channel(((0, 0), None));
    tokio::spawn(follow(vnc.clone(), wanted, with.monitor.clone()));
    let mut tick = tokio::time::interval(PACE);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            // Waiting for an event holds the client's lock, which input needs too: any other
            // branch winning drops the wait, and the lock with it.
            ev = vnc.recv_event() => {
                let mut next = Some(ev?);
                while let Some(ev) = next {
                    asked = false;
                    pictured |= matches!(ev, VncEvent::RawImage(..) | VncEvent::JpegImage(..));
                    let size = match &ev {
                        VncEvent::SetResolution(s) => Some((s.width, s.height)),
                        VncEvent::DesktopUpdate(u) => u.layout.as_ref().map(|l| (l.width, l.height)),
                        _ => None,
                    };
                    // A new desktop size (the first, or the server followed a resize): a new screen,
                    // painted whole.
                    if let Some((w, h)) = size
                        && screen.as_ref().is_none_or(|s| (s.w, s.h) != (w as usize, h as usize))
                    {
                        // The server names the size: a picture this big would take gigabytes,
                        // and failing to get them ends all of xtermium, not just this tab.
                        if usize::from(w) * usize::from(h) > MAX_PIXELS {
                            return Err(Final(format!("the remote desktop is too large ({w} × {h})")).into());
                        }
                        let first = screen.is_none();
                        own = own.or(Some((w, h)));
                        with.up = true;
                        screen = Some(Screen::new(w, h));
                        let mut m = vec![MSG_SIZE];
                        m.extend_from_slice(&w.to_le_bytes());
                        m.extend_from_slice(&h.to_le_bytes());
                        with.share.send(&m);
                        with.share.send(&[MSG_STATUS, 0]);
                        tell(out, m);
                        tell(out, vec![MSG_STATUS, 0]);
                        if !first {
                            vnc.input(X11Event::FullRefresh).await?;
                        }
                    }
                    match ev {
                        VncEvent::RawImage(r, data) => {
                            if let Some(s) = &mut screen {
                                s.put(r, &data);
                            }
                        }
                        VncEvent::JpegImage(r, data) => {
                            if let (Some(s), Some(px)) = (&mut screen, jpeg(r, &data)) {
                                s.put(r, &px);
                            }
                        }
                        VncEvent::Copy(dst, src) => {
                            if let Some(s) = &mut screen {
                                s.copy(dst, src);
                            }
                        }
                        VncEvent::SetCursor(r, rgba) => {
                            let m = pointer_msg(r, &rgba);
                            with.share.send(&m);
                            tell(out, m.clone());
                            pointer = Some(m);
                        }
                        // What was copied on the desktop is on this computer's clipboard too, if
                        // Settings › Defaults › Remote desktop lets it.
                        VncEvent::Text(t) if !with.view_only && takes_text(&t, &clip) && crate::rdp::clipboard_allows(crate::rdp::FROM_DESKTOP) => {
                            clip = t.clone();
                            crate::term::clipboard(|c| c.set_text(t));
                        }
                        VncEvent::Error(e) => anyhow::bail!("{e}"),
                        _ => {}
                    }
                    next = vnc.poll_event().await?;
                }
            }
            // Paces what follows, and asks again now and then: an update with nothing in it
            // for us would otherwise be the last.
            _ = tick.tick() => {
                asked &= asked_at.elapsed() < ASK_AGAIN;
                let got = bytes.load(Relaxed);
                if std::mem::replace(&mut had, got) != got {
                    pulse.heard();
                }
                match pictured.then(|| pulse.beat(Instant::now())) {
                    Some(Beat::Ask) => vnc.input(X11Event::Probe).await?,
                    Some(Beat::Gone) => {
                        let _ = vnc.close().await;
                        anyhow::bail!("the desktop stopped answering");
                    }
                    _ => {}
                }
            }
            ctl = async { if early.is_empty() { rx.recv().await } else { early.pop_front() } } => match ctl {
                // Looking only: nothing reaches the desktop, which keeps its size too.
                Some(Ctl::Input(_)) if with.view_only => {}
                Some(Ctl::Input(Input::Resize { .. })) if with.monitor.load(Relaxed) => {}
                Some(Ctl::Input(Input::Resize { width, height, .. })) => _ = pane.send(((width, height), own)),
                // The view took the keyboard: what this computer copied since can be pasted on
                // the desktop.
                // ponytail: plain RFB cut text, sure only for ASCII; other text is still pasted
                // by typing it (`Input::Paste`). The extended clipboard would carry Unicode.
                Some(Ctl::Input(Input::Clip)) if !crate::rdp::clipboard_allows(crate::rdp::TO_DESKTOP) => {}
                Some(Ctl::Input(Input::Clip)) => {
                    let text = crate::term::clipboard(|c| c.get_text()).filter(|t| *t != clip && !t.is_empty());
                    if let Some(t) = text {
                        if crosses(&t) {
                            vnc.input(X11Event::CopyText(t.clone())).await?;
                            clip = t;
                            unsent.clear();
                        } else if t != unsent {
                            tell(out, [&[MSG_NOTE][..], NOT_SENT.as_bytes()].concat());
                            unsent = t;
                        }
                    }
                }
                Some(Ctl::Input(ev)) => {
                    for e in events(ev, &mut held) {
                        vnc.input(e).await?;
                    }
                }
                Some(Ctl::Shot(reply)) => {
                    let _ = reply.send(screen.as_ref().map(|s| crate::rdp::Picture { w: s.w, h: s.h, px: s.px.clone() }));
                }
                Some(Ctl::Share(sink)) => {
                    if let (Some(s), Some(scr)) = (&sink, &screen) {
                        catch_up(scr).into_iter().chain(pointer.clone()).for_each(|m| _ = s.send(m));
                        *with.share.sink.lock().unwrap() = sink;
                    } else {
                        with.share.join(sink);
                    }
                }
                Some(Ctl::Whole) => {
                    // Another window: it owes nothing for what the last one was sent.
                    undrawn = 0;
                    if let Some(scr) = &screen {
                        catch_up(scr).into_iter().chain(pointer.clone()).for_each(|m| tell(out, m));
                    }
                }
                Some(Ctl::Drawn) => undrawn = undrawn.saturating_sub(1),
                Some(Ctl::Close) | None => break,
            },
        }
        // The picture is moving: the server may send the next change as soon as it has one,
        // without waiting for this one to be shown.
        if !asked && asked_at.elapsed() >= PACE / 2 {
            vnc.input(X11Event::Refresh).await?;
            (asked, asked_at) = (true, Instant::now());
        }
        // What changed goes to the window, unless it's still busy with earlier frames: then
        // the changes add up and go as one.
        let waited = sent.elapsed();
        if waited >= PACE
            && (undrawn < UNDRAWN || waited >= STALL)
            && let Some(m) = screen.as_mut().and_then(Screen::frame)
        {
            // Packing a large frame takes milliseconds: other tasks needn't wait for it.
            let m = tokio::task::block_in_place(|| crate::rdp::frame_msg(&m[1..]));
            with.share.send(&m);
            tell(out, m);
            (undrawn, sent) = (if waited >= STALL { 1 } else { undrawn + 1 }, Instant::now());
        }
    }
    let _ = vnc.close().await;
    Ok(())
}

/// The pane's size, and the desktop's own from before it was first changed.
type Wanted = ((u16, u16), Option<(u16, u16)>);

/// Has the desktop follow the pane, if the server can (ExtendedDesktopSize): one ask at a time
/// and always for the latest size, as the answer can take seconds. Runs beside the session, whose
/// events must keep flowing meanwhile.
async fn follow(vnc: vnc::VncClient, mut wanted: tokio::sync::watch::Receiver<Wanted>, monitor: Arc<AtomicBool>) {
    // The size there was at the last answer.
    let mut seen = None;
    while wanted.changed().await.is_ok() {
        let ((width, height), own) = *wanted.borrow_and_update();
        // TigerVNC's x0vncserver says no, and yet switches the real monitor to its nearest mode,
        // 640 × 480 for a small pane: whoever sits there gets their own size back, and it's left
        // alone from then on. So what counts is the size there is, not the answer. The switch can
        // come after the answer: the next one finds it.
        match vnc.resize_desktop(width, height).await {
            Ok(_) | Err(ResizeError::Denied(_) | ResizeError::Uncertain) => {}
            // The library asks nothing more on this connection, and a size that comes late is
            // the one asked for.
            Err(ResizeError::Timeout) => return,
            // Not sent: it says nothing about the server.
            Err(_) => continue,
        }
        let got = vnc.desktop_layout().map(|l| (l.width, l.height));
        let Some(got) = got.filter(|got| seen.or(own) != Some(*got)) else { continue };
        seen = Some(got);
        if let Some((w, h)) = own.filter(|o| *o != got && !fits(got, (width, height))) {
            monitor.store(true, Relaxed);
            // The switch may still be settling: this one is tried until it's taken.
            for _ in 0..10 {
                if vnc.resize_desktop(w, h).await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            return;
        }
    }
}

/// Whether text copied here can go on the desktop's clipboard: plain RFB cut text.
fn crosses(text: &str) -> bool {
    text.is_ascii() && text.len() <= CLIP_MAX
}

/// Whether text copied on the desktop goes on this computer's clipboard: new, and undamaged.
/// Plain RFB says Latin-1, which comes with U+FFFD for its accents and would replace what's
/// there; servers that send UTF-8 come whole.
fn takes_text(text: &str, last: &str) -> bool {
    !text.is_empty() && text != last && !text.contains('\u{fffd}')
}

/// The desktop took the size it was asked for, give or take the rounding some servers do. A real monitor
/// jumps to one of its modes instead.
fn fits(got: (u16, u16), asked: (u16, u16)) -> bool {
    got.0.abs_diff(asked.0) < 16 && got.1.abs_diff(asked.1) < 16
}

/// What a place that just started showing the desktop needs: its size, and all of it.
fn catch_up(scr: &Screen) -> [Vec<u8>; 3] {
    let mut size = vec![MSG_SIZE];
    size.extend_from_slice(&(scr.w as u16).to_le_bytes());
    size.extend_from_slice(&(scr.h as u16).to_le_bytes());
    [size, vec![MSG_STATUS, 0], crate::rdp::frame_msg(&scr.whole()[1..])]
}

/// The desktop's pointer for the window (as rdp.rs `pointer_msg`): `[MSG_POINTER][2][w][h][hot x]
/// [hot y: u16 LE][RGBA]`, or `[MSG_POINTER][1]` for none. `r` holds its size and hot spot.
fn pointer_msg(r: Rect, rgba: &[u8]) -> Vec<u8> {
    if rgba.is_empty() {
        return vec![MSG_POINTER, 1];
    }
    let mut m = vec![MSG_POINTER, 2];
    for n in [r.width, r.height, r.x, r.y] {
        m.extend_from_slice(&n.to_le_bytes());
    }
    m.extend_from_slice(rgba);
    m
}

/// What the desktop holds from us: the pointer (position and buttons, which every pointer event
/// repeats), the keys down, and the part of a wheel turn too small for a step yet (trackpads
/// scroll in slivers).
#[derive(Default)]
struct Held {
    pointer: (u16, u16, u8),
    keys: std::collections::BTreeSet<u32>,
    wheel: [f32; 2],
}

/// The X11 events for one UI input.
fn events(ev: Input, h: &mut Held) -> Vec<X11Event> {
    let key = |sym: u32, down| X11Event::KeyEvent((sym, down).into());
    let point = |p: &(u16, u16, u8)| X11Event::PointerEvent((p.0, p.1, p.2).into());
    let typed = |text: &str| text.chars().flat_map(|c| [key(char_sym(c), true), key(char_sym(c), false)]).collect::<Vec<_>>();
    let pointer = &mut h.pointer;
    match ev {
        Input::Key { code, down } => {
            let Some(k) = keysym(&code) else { return vec![] };
            if down { h.keys.insert(k) } else { h.keys.remove(&k) };
            vec![key(k, down)]
        }
        Input::Text { text, .. } => typed(&text),
        Input::Move { x, y } => {
            (pointer.0, pointer.1) = (x, y);
            vec![point(pointer)]
        }
        Input::Button { button, down, x, y } => {
            // DOM 0 left, 1 middle, 2 right, 3 back; RFB buttons 1, 2, 3 and 8 are mask bits 0, 1,
            // 2 and 7. Forward (button 9) doesn't fit the mask.
            let bit = match button {
                0..=2 => 1 << button,
                3 => 1 << 7,
                _ => return vec![],
            };
            (pointer.0, pointer.1) = (x, y);
            pointer.2 = if down { pointer.2 | bit } else { pointer.2 & !bit };
            vec![point(pointer)]
        }
        Input::Wheel { dx, dy } => {
            // Wheel steps are buttons 4 (up), 5 (down), 6 (left), 7 (right), pressed and let go.
            let mut v = vec![];
            for (i, (amount, plus, minus)) in [(dy, 3, 4), (dx, 6, 5)].into_iter().enumerate() {
                // A turn the other way starts afresh.
                if h.wheel[i] * amount < 0.0 {
                    h.wheel[i] = 0.0;
                }
                h.wheel[i] += amount;
                let steps = h.wheel[i].trunc();
                h.wheel[i] -= steps;
                let bit = 1u8 << if steps > 0.0 { plus } else { minus };
                for _ in 0..(steps.abs() as usize).min(10) {
                    v.push(point(&(pointer.0, pointer.1, pointer.2 | bit)));
                    v.push(point(pointer));
                }
            }
            v
        }
        Input::Paste => {
            // Let go of the paste chord's Shift and Ctrl first, or the text arrives shifted.
            let mods = [0xffe1, 0xffe2, 0xffe3, 0xffe4];
            mods.iter().for_each(|k| _ = h.keys.remove(k));
            let mut v: Vec<X11Event> = mods.into_iter().map(|k| key(k, false)).collect();
            if let Some(s) = crate::term::clipboard(|c| c.get_text()) {
                v.extend(typed(&s.replace("\r\n", "\n")));
            }
            v
        }
        Input::Release => {
            let mut v: Vec<X11Event> = std::mem::take(&mut h.keys).into_iter().map(|k| key(k, false)).collect();
            if pointer.2 != 0 {
                pointer.2 = 0;
                v.push(point(pointer));
            }
            v
        }
        // RFB has no way to set the lock keys; the clipboard is the session's (`run`).
        Input::Sync { .. } | Input::Clip => vec![],
        Input::Resize { .. } => vec![], // handled by the session (`run`)
    }
}

/// The keysym for a typed character: Latin-1 as it is, line breaks as Return, then X's own keysym
/// where it has one (`old_sym`), the rest Unicode.
fn char_sym(c: char) -> u32 {
    match c as u32 {
        0x0a | 0x0d => 0xff0d,
        0x09 => 0xff09,
        n @ (0x20..=0x7e | 0xa0..=0xff) => n,
        n => old_sym(c).unwrap_or(0x0100_0000 | n),
    }
}

/// X's keysyms from before Unicode, for the letters that have a capital: Latin 2 to 4, Cyrillic
/// and Greek (keysymdef.h). TigerVNC's own viewer sends these, and its server gave Greek and
/// Cyrillic sent as Unicode keysyms back in capitals once something shifted had been typed.
fn old_sym(c: char) -> Option<u32> {
    // The keysym of each run's first character; a space where a run has none. (The last four: Greek.)
    const RUNS: [(u32, &str); 11] = [
        (0x1a0, " Ą˘Ł ĽŚ  ŠŞŤŹ ŽŻ ą˛ł ľśˇ šşťź˝žżŔ  Ă ĹĆ Č Ę Ě  ĎĐŃŇ  Ő  ŘŮ Ű  Ţ ŕ  ă ĺć č ę ě  ďđńň  ő  řů ű  ţ˙"),
        (0x2a0, " Ħ˘   Ĥ  İŞĞĴ  Ż ħ    ĥ  ışğĵ  ż     ĊĈ              Ġ  Ĝ    ŬŜ      ċĉ              ġ  ĝ    ŭŝ˙"),
        (0x3a0, " ĄĸŖ ĨĻ  ŠĒĢŦ Ž  ą˛ŗ ĩļˇ šēģŧŊžŋĀ      ĮČ Ę Ė  ĪĐŅŌĶ     Ų   ŨŪ ā      įč ę ė  īđņōķ     ų   ũū˙"),
        (0x6a1, "ђѓёєѕіїјљњћќґўџ"),
        (0x6b0, "№ЂЃЁЄЅІЇЈЉЊЋЌҐЎЏ"),
        (0x6c0, "юабцдефгхийклмнопярстужвьызшэщчъ"),
        (0x6e0, "ЮАБЦДЕФГХИЙКЛМНОПЯРСТУЖВЬЫЗШЭЩЧЪ"),
        (0x7a1, "\u{386}\u{388}\u{389}\u{38a}\u{3aa} \u{38c}\u{38e}\u{3ab} \u{38f}"),
        (0x7b1, "\u{3ac}\u{3ad}\u{3ae}\u{3af}\u{3ca}\u{390}\u{3cc}\u{3cd}\u{3cb}\u{3b0}\u{3ce}"),
        (
            0x7c1,
            "\u{391}\u{392}\u{393}\u{394}\u{395}\u{396}\u{397}\u{398}\u{399}\u{39a}\u{39b}\u{39c}\u{39d}\u{39e}\u{39f}\u{3a0}\u{3a1}\u{3a3} \u{3a4}\u{3a5}\u{3a6}\u{3a7}\u{3a8}\u{3a9}",
        ),
        (
            0x7e1,
            "\u{3b1}\u{3b2}\u{3b3}\u{3b4}\u{3b5}\u{3b6}\u{3b7}\u{3b8}\u{3b9}\u{3ba}\u{3bb}\u{3bc}\u{3bd}\u{3be}\u{3bf}\u{3c0}\u{3c1}\u{3c3}\u{3c2}\u{3c4}\u{3c5}\u{3c6}\u{3c7}\u{3c8}\u{3c9}",
        ),
    ];
    RUNS.iter().find_map(|(first, run)| run.chars().position(|r| r == c).map(|i| first + i as u32))
}

/// The X11 keysym for a DOM `KeyboardEvent.code` (keys sent as keys: specials and chords).
fn keysym(code: &str) -> Option<u32> {
    if let Some(k) = code.strip_prefix("Key").filter(|k| k.len() == 1) {
        return Some(k.to_ascii_lowercase().as_bytes()[0] as u32);
    }
    if let Some(d) = code.strip_prefix("Digit").filter(|d| d.len() == 1) {
        return Some(d.as_bytes()[0] as u32);
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0xffbd + n);
    }
    if let Some(d) = code.strip_prefix("Numpad").and_then(|d| d.parse::<u32>().ok()).filter(|d| *d <= 9) {
        return Some(0xffb0 + d);
    }
    Some(match code {
        "Enter" => 0xff0d,
        "NumpadEnter" => 0xff8d,
        "Backspace" => 0xff08,
        "Tab" => 0xff09,
        "Escape" => 0xff1b,
        "Delete" => 0xffff,
        "Insert" => 0xff63,
        "Home" => 0xff50,
        "End" => 0xff57,
        "PageUp" => 0xff55,
        "PageDown" => 0xff56,
        "ArrowLeft" => 0xff51,
        "ArrowUp" => 0xff52,
        "ArrowRight" => 0xff53,
        "ArrowDown" => 0xff54,
        "ShiftLeft" => 0xffe1,
        "ShiftRight" => 0xffe2,
        "ControlLeft" => 0xffe3,
        "ControlRight" => 0xffe4,
        "CapsLock" => 0xffe5,
        "AltLeft" => 0xffe9,
        "AltRight" => 0xffea,
        "MetaLeft" => 0xffeb,
        "MetaRight" => 0xffec,
        "ContextMenu" => 0xff67,
        "Space" => 0x20,
        "Minus" => b'-' as u32,
        "Equal" => b'=' as u32,
        "BracketLeft" => b'[' as u32,
        "BracketRight" => b']' as u32,
        "Backslash" | "IntlBackslash" => b'\\' as u32,
        "Semicolon" => b';' as u32,
        "Quote" => b'\'' as u32,
        "Backquote" => b'`' as u32,
        "Comma" => b',' as u32,
        "Period" => b'.' as u32,
        "Slash" => b'/' as u32,
        "NumpadAdd" => 0xffab,
        "NumpadSubtract" => 0xffad,
        "NumpadMultiply" => 0xffaa,
        "NumpadDivide" => 0xffaf,
        "NumpadDecimal" => 0xffae,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop that ended stays shared until its tab closes.
    #[tokio::test]
    async fn an_ended_desktop_keeps_its_place_in_the_ring() {
        use tokio::sync::mpsc::error::TryRecvError;
        let port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let session = serde_json::from_value(serde_json::json!({ "name": "gone", "kind": { "type": "vnc", "host": "127.0.0.1", "port": port, "user": "" } })).unwrap();
        let (ended, mut end) = unbounded_channel();
        let out = Channel::new(move |m| {
            if matches!(&m, InvokeResponseBody::Raw(m) if m.starts_with(&[MSG_STATUS, 1])) {
                let _ = ended.send(());
            }
            Ok(())
        });
        let tab = VncTab::open(session, Prompter::new().0, out, None, None);
        let (sink, mut ring) = unbounded_channel();
        tab.share(Some(sink));
        tokio::time::timeout(Duration::from_secs(10), end.recv()).await.expect("never ended");
        tokio::time::sleep(Duration::from_millis(100)).await;
        while ring.try_recv().is_ok() {} // what it says of how it ended
        assert_eq!(ring.try_recv(), Err(TryRecvError::Empty));
        drop(tab);
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), ring.recv()).await, Ok(None));
    }

    /// A tab closed while the server says nothing lets go of the connection; a screenshot asked for
    /// meanwhile is told there is none.
    #[tokio::test]
    async fn closing_stops_a_silent_connection() {
        use tokio::io::AsyncReadExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let (tx, mut rx) = unbounded_channel();
        let session = tokio::spawn(async move {
            let mut with = With {
                user: String::new(),
                password: Some("p".into()),
                saved: false,
                view_only: false,
                tls: false,
                jpeg: false,
                up: false,
                share: Default::default(),
                monitor: Default::default(),
            };
            let out: Out = Arc::new(Mutex::new(Channel::new(|_| Ok(()))));
            run("127.0.0.1", port, None, &mut with, &Prompter::new().0, &out, &mut rx, &|_| {}).await.map_err(|e| e.to_string())
        });
        let (mut conn, _) = server.accept().await.unwrap();
        let (shot, answer) = tokio::sync::oneshot::channel();
        tx.send(Ctl::Shot(shot)).unwrap();
        let soon = Duration::from_secs(3);
        assert!(tokio::time::timeout(soon, answer).await.expect("no answer").is_err());
        tx.send(Ctl::Close).unwrap();
        tokio::time::timeout(soon, session).await.expect("still connecting").unwrap().unwrap();
        assert!(matches!(tokio::time::timeout(soon, conn.read(&mut [0; 16])).await, Ok(Ok(0) | Err(_))));
    }

    /// A session with a user but no password yet asks for one, naming the user, when a Mac wants its
    /// account (security type 30), and signs in with the answer.
    #[tokio::test]
    async fn a_mac_asks_for_the_users_password() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let (prompter, asked) = Prompter::new();
        let session = tokio::spawn(async move {
            let mut with = With {
                user: "ann".into(),
                password: None,
                saved: false,
                view_only: false,
                tls: false,
                jpeg: false,
                up: false,
                share: Default::default(),
                monitor: Default::default(),
            };
            begin("127.0.0.1", port, None, &mut with, &prompter, &|_| {}).await.map(|_| ()).map_err(|e| e.to_string())
        });
        let (mut conn, _) = server.accept().await.unwrap();
        conn.write_all(b"RFB 003.889\n").await.unwrap();
        conn.read_exact(&mut [0; 12]).await.unwrap();
        conn.write_all(&[1, 30]).await.unwrap();
        assert_eq!(conn.read_u8().await.unwrap(), 30, "Apple's own sign-in");
        let ask = tokio::task::spawn_blocking(move || asked.recv_timeout(Duration::from_secs(5))).await.unwrap().expect("nobody was asked");
        assert!(ask.text.contains(&format!("ann@127.0.0.1:{port}")), "{}", ask.text);
        ask.reply.send(Some(("secret".into(), false))).ok().unwrap();
        // Generator 2, a 16-byte prime and the server's key; then the sealed user and password come.
        conn.write_all(&[&[0, 2, 0, 16, 0x7f][..], &[0xff; 15], &[0; 15], &[2]].concat()).await.unwrap();
        conn.read_exact(&mut [0; 144]).await.unwrap();
        conn.write_u32(1).await.unwrap();
        drop(conn);
        assert!(session.await.unwrap().is_err(), "the server refused it");
    }

    /// A Co-op viewer who joins gets the whole screen as a single frame from the corner.
    #[test]
    fn a_whole_screen_is_one_frame() {
        let mut s = Screen::new(2, 1);
        s.px[..4].copy_from_slice(&[9, 8, 7, 255]);
        let m = s.whole();
        assert_eq!(m[..9], [MSG_FRAME, 0, 0, 0, 0, 2, 0, 1, 0]);
        assert_eq!(m[9..], s.px[..]);
    }

    /// However often the server says the same places changed, a frame is no more than the screen.
    #[test]
    fn overlapping_areas_go_as_one_screen() {
        let mut s = Screen::new(100, 100);
        for _ in 0..64 {
            s.copy(Rect { x: 0, y: 0, width: 100, height: 100 }, Rect { x: 0, y: 0, width: 100, height: 100 });
        }
        assert_eq!(s.frame().unwrap().len(), 1 + 8 + 100 * 100 * 4);
    }

    /// A JPEG wider or higher than its rectangle is refused, whatever its pixel count.
    #[test]
    fn a_jpeg_larger_than_its_rectangle_is_refused() {
        // A grey 4 × 4 baseline JPEG: one table of ones, one code in each Huffman table.
        let mut data = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
        data.extend([1; 64]);
        data.extend([0xff, 0xc0, 0, 11, 8, 0, 4, 0, 4, 1, 1, 0x11, 0]);
        for class in [0x00, 0x10] {
            data.extend([0xff, 0xc4, 0, 20, class, 1]);
            data.extend([0; 16]);
        }
        data.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0x3f, 0xff, 0xd9]);
        let decoded = |width, height| jpeg(Rect { x: 0, y: 0, width, height }, &data);
        assert_eq!(decoded(4, 4).map(|px| px.len()), Some(64));
        assert_eq!(decoded(2, 8), None);
    }

    #[test]
    fn keysyms() {
        assert_eq!(
            [keysym("KeyA"), keysym("Digit7"), keysym("F1"), keysym("F12"), keysym("Enter"), keysym("Fn")],
            [Some(0x61), Some(0x37), Some(0xffbe), Some(0xffc9), Some(0xff0d), None]
        );
        assert_eq!([char_sym('a'), char_sym('é'), char_sym('€'), char_sym('\n')], [0x61, 0xe9, 0x0100_20ac, 0xff0d]);
        // Greek, Cyrillic and Latin 2 to 4 go as X's own keysyms (keysymdef.h).
        assert_eq!(
            "\u{3b1}\u{391}\u{3c3}\u{3c2}\u{3a3}\u{3ce}".chars().map(char_sym).collect::<Vec<_>>(),
            [0x7e1, 0x7c1, 0x7f2, 0x7f3, 0x7d2, 0x7bb]
        );
        assert_eq!("пПёą".chars().map(char_sym).collect::<Vec<_>>(), [0x6d0, 0x6f0, 0x6a3, 0x1b1]);
        assert_eq!("şğā".chars().map(char_sym).collect::<Vec<_>>(), [0x1ba, 0x2bb, 0x3e0]);
    }

    /// A desktop that is only quiet answers for one pixel and stays; one that answers nothing
    /// (a dropped link) ends, to be connected to again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dead_link_is_noticed_and_a_quiet_desktop_stays() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let (_tx, mut rx) = unbounded_channel();
        let mut session = tokio::spawn(async move {
            let mut with = With {
                user: String::new(),
                password: Some("p".into()),
                saved: false,
                view_only: false,
                tls: false,
                jpeg: false,
                up: false,
                share: Default::default(),
                monitor: Default::default(),
            };
            let out: Out = Arc::new(Mutex::new(Channel::new(|_| Ok(()))));
            run("127.0.0.1", port, None, &mut with, &Prompter::new().0, &out, &mut rx, &|_| {})
                .await
                .map_err(|e| e.to_string())
        });
        let mut conn = server_init(server, 4, 4).await;
        // The whole picture, then this many answers to the one-pixel question, then silence.
        let pixels = |side: u8| {
            [&[0, 0, 0, 1, 0, 0, 0, 0, 0, side, 0, side, 0, 0, 0, 0][..], &vec![0; side as usize * side as usize * 4]]
                .concat()
        };
        conn.write_all(&pixels(4)).await.unwrap();
        let mut answered = 0;
        let serving = async {
            loop {
                let rest = match conn.read_u8().await.unwrap() {
                    0 => 19,
                    2 => {
                        conn.read_u8().await.unwrap();
                        conn.read_u16().await.unwrap() as usize * 4
                    }
                    3 => {
                        let mut ask = [0; 9];
                        conn.read_exact(&mut ask).await.unwrap();
                        if ask[0] == 0 && ask[5..] == [0, 1, 0, 1] && answered < 4 {
                            conn.write_all(&pixels(1)).await.unwrap();
                            answered += 1;
                        }
                        continue;
                    }
                    t => panic!("message {t}"),
                };
                conn.read_exact(&mut vec![0; rest]).await.unwrap();
            }
        };
        let ended = tokio::select! {
            r = tokio::time::timeout(Duration::from_secs(10), &mut session) => r.expect("never gave up").unwrap(),
            () = serving => unreachable!(),
        };
        assert_eq!(answered, 4, "gave up on a desktop that answers");
        assert_eq!(ended.unwrap_err(), "the desktop stopped answering");
    }

    #[test]
    fn pointer_buttons_and_wheel() {
        let mut p = Held::default();
        let mask = |evs: Vec<X11Event>| -> Vec<u8> {
            evs.into_iter()
                .filter_map(|e| match e {
                    X11Event::PointerEvent(m) => Some(m.bottons),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(mask(events(Input::Button { button: 0, down: true, x: 5, y: 6 }, &mut p)), [1]);
        assert_eq!(mask(events(Input::Button { button: 2, down: true, x: 5, y: 6 }, &mut p)), [5]);
        assert_eq!(mask(events(Input::Button { button: 0, down: false, x: 5, y: 6 }, &mut p)), [4]);
        // Two notches up while the right button is held: button 4 pressed and let go twice.
        assert_eq!(mask(events(Input::Wheel { dx: 0.0, dy: 2.0 }, &mut p)), [12, 4, 12, 4]);
        assert_eq!(p.pointer, (5, 6, 4));
        // Slivers add up to a step; turning back starts afresh.
        assert!(mask(events(Input::Wheel { dx: 0.0, dy: 0.6 }, &mut p)).is_empty());
        assert_eq!(mask(events(Input::Wheel { dx: 0.0, dy: 0.6 }, &mut p)), [12, 4]);
        assert!(mask(events(Input::Wheel { dx: 0.0, dy: -0.6 }, &mut p)).is_empty());
        // Back is button 8; letting go of everything lifts it and the right button, and the keys.
        assert_eq!(mask(events(Input::Button { button: 3, down: true, x: 5, y: 6 }, &mut p)), [132]);
        events(Input::Key { code: "ControlLeft".into(), down: true }, &mut p);
        let up = events(Input::Release, &mut p);
        assert!(matches!(up[..], [X11Event::KeyEvent(_), X11Event::PointerEvent(_)]), "{up:?}");
        assert_eq!(mask(up), [0]);
        assert!(events(Input::Release, &mut p).is_empty());
    }

    #[test]
    fn only_new_undamaged_text_reaches_the_clipboard() {
        assert!(takes_text("hello", "") && takes_text("\u{3a9}\u{3c1}\u{3b1}\u{3af}\u{3b1} “café”", ""));
        assert!(
            crosses("plain") && !crosses("\u{3a9}\u{3c1}\u{3b1}\u{3af}\u{3b1}") && !crosses(&"a".repeat(CLIP_MAX + 1))
        );
        // Latin-1 "café" as the library decodes it, a copy too large to take, and the same again.
        assert!(!takes_text("caf\u{fffd}", "") && !takes_text("", "old") && !takes_text("old", "old"));
    }

    /// A server with no password whose desktop is `w` × `h`, up to the first thing the client asks.
    async fn server_init(server: tokio::net::TcpListener, w: u16, h: u16) -> tokio::net::TcpStream {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut conn, _) = server.accept().await.unwrap();
        conn.write_all(b"RFB 003.008\n").await.unwrap();
        conn.read_exact(&mut [0; 12]).await.unwrap();
        conn.write_all(&[1, 1]).await.unwrap();
        assert_eq!(conn.read_u8().await.unwrap(), 1);
        conn.write_u32(0).await.unwrap();
        conn.read_u8().await.unwrap();
        conn.write_u16(w).await.unwrap();
        conn.write_u16(h).await.unwrap();
        conn.write_all(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0]).await.unwrap();
        conn.write_u32(0).await.unwrap();
        conn
    }

    /// Two 4K screens side by side connect; and a desktop we can't take leaves a remembered
    /// password alone.
    #[tokio::test]
    async fn a_large_desktop_connects_and_keeps_the_password() {
        crate::config::set_key([7; 32]);
        for (w, h, ok) in [(7680, 2160, true), (9000, 100, false)] {
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = server.local_addr().unwrap().port();
            let id = format!("vnc:127.0.0.1:{port}");
            crate::config::remember(&id, "secret").unwrap();
            let serving = tokio::spawn(server_init(server, w, h));
            let mut with = With {
                user: String::new(),
                password: None,
                saved: false,
                view_only: false,
                tls: false,
                jpeg: false,
                up: false,
                share: Default::default(),
                monitor: Default::default(),
            };
            let got = begin("127.0.0.1", port, None, &mut with, &Prompter::new().0, &|_| {}).await;
            assert_eq!(got.is_ok(), ok, "{w} × {h}: {:?}", got.err());
            assert_eq!(crate::config::login(&id), Ok(Some("secret".into())), "{w} × {h}");
            crate::config::forget(&id);
            drop(serving.await.unwrap());
        }
    }

    /// A copy too large to take is read past: the session stays up and takes the next one.
    #[tokio::test]
    async fn a_huge_copy_does_not_end_the_session() {
        use tokio::io::AsyncWriteExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let serving = tokio::spawn(async move {
            let mut conn = server_init(server, 80, 60).await;
            for text in [vec![b'a'; (1 << 20) + 1], b"next".to_vec()] {
                conn.write_all(&[3, 0, 0, 0]).await.unwrap();
                conn.write_u32(text.len() as u32).await.unwrap();
                conn.write_all(&text).await.unwrap();
            }
            conn
        });
        let mut with = With {
            user: String::new(),
            password: Some("p".into()),
            saved: false,
            view_only: false,
            tls: false,
            jpeg: false,
            up: false,
            share: Default::default(),
            monitor: Default::default(),
        };
        let (vnc, _fwd, _) = begin("127.0.0.1", port, None, &mut with, &Prompter::new().0, &|_| {}).await.unwrap();
        let mut texts = vec![];
        while texts.len() < 2 {
            match tokio::time::timeout(Duration::from_secs(5), vnc.recv_event()).await.expect("no copy").unwrap() {
                VncEvent::Text(t) => texts.push(t),
                VncEvent::Error(e) => panic!("{e}"),
                _ => {}
            }
        }
        assert_eq!(texts, ["", "next"]);
        drop(serving.await.unwrap());
    }

    /// An ExtendedDesktopSize update: one screen of this size. `reason` 1: our own ask's answer,
    /// refused if `status` isn't 0.
    fn layout(reason: u16, status: u16, w: u16, h: u16) -> Vec<u8> {
        let mut m = vec![0, 0, 0, 1];
        for n in [reason, status, w, h] {
            m.extend(n.to_be_bytes());
        }
        m.extend((-308i32).to_be_bytes());
        m.extend([1, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0]);
        m.extend(w.to_be_bytes());
        m.extend(h.to_be_bytes());
        m.extend([0; 4]);
        m
    }
    /// The size in the client's next SetDesktopSize, past whatever else it sends.
    async fn asked(conn: &mut tokio::net::TcpStream) -> (u16, u16) {
        use tokio::io::AsyncReadExt;
        loop {
            let rest = match conn.read_u8().await.unwrap() {
                0 => 19,
                2 => {
                    conn.read_u8().await.unwrap();
                    conn.read_u16().await.unwrap() as usize * 4
                }
                3 => 9,
                251 => {
                    conn.read_u8().await.unwrap();
                    let size = (conn.read_u16().await.unwrap(), conn.read_u16().await.unwrap());
                    conn.read_exact(&mut [0; 18]).await.unwrap();
                    return size;
                }
                t => panic!("message {t}"),
            };
            conn.read_exact(&mut vec![0; rest]).await.unwrap();
        }
    }

    /// A second pane size asked while the first is still unanswered is asked for afterwards,
    /// and the server isn't taken for a real monitor.
    #[tokio::test]
    async fn a_resize_waits_for_the_one_before() {
        use tokio::io::AsyncWriteExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let (tx, mut rx) = unbounded_channel();
        let (frames, mut sized) = unbounded_channel();
        let session = tokio::spawn(async move {
            let mut with = With {
                user: String::new(),
                password: Some("p".into()),
                saved: false,
                view_only: false,
                tls: false,
                jpeg: false,
                up: false,
                share: Default::default(),
                monitor: Default::default(),
            };
            let out: Out = Arc::new(Mutex::new(Channel::new(move |body| {
                if let InvokeResponseBody::Raw(m) = body
                    && m[0] == MSG_SIZE
                {
                    let _ = frames.send(());
                }
                Ok(())
            })));
            run("127.0.0.1", port, None, &mut with, &Prompter::new().0, &out, &mut rx, &|_| {})
                .await
                .map_err(|e| e.to_string())
        });
        let resize = |width, height| tx.send(Ctl::Input(Input::Resize { width, height, scale: 0 })).unwrap();
        let soon = Duration::from_secs(3);
        tokio::time::timeout(soon * 3, async {
            let mut conn = server_init(server, 800, 600).await;
            conn.write_all(&layout(0, 0, 800, 600)).await.unwrap();
            sized.recv().await.unwrap();
            // The layout is read right after the size the window hears of.
            tokio::time::sleep(Duration::from_millis(200)).await;
            resize(1000, 700);
            assert_eq!(asked(&mut conn).await, (1000, 700));
            conn.write_all(&layout(1, 0, 1000, 700)).await.unwrap();
            sized.recv().await.unwrap();
            resize(1100, 750);
            assert_eq!(asked(&mut conn).await, (1100, 750));
            resize(1200, 800);
            tokio::time::sleep(Duration::from_millis(200)).await;
            conn.write_all(&layout(1, 0, 1100, 750)).await.unwrap();
            assert_eq!(asked(&mut conn).await, (1200, 800));
            tx.send(Ctl::Close).unwrap();
        })
        .await
        .expect("the desktop stopped following");
        session.await.unwrap().unwrap();
    }

    /// x0vncserver says no and switches the monitor only after that answer: the next answer finds
    /// it, and the monitor gets its own size back.
    #[tokio::test]
    async fn a_monitor_switched_late_gets_its_size_back() {
        use tokio::io::AsyncWriteExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let (tx, mut rx) = unbounded_channel();
        let session = tokio::spawn(async move {
            let mut with = With {
                user: String::new(),
                password: Some("p".into()),
                saved: false,
                view_only: false,
                tls: false,
                jpeg: false,
                up: false,
                share: Default::default(),
                monitor: Default::default(),
            };
            let out: Out = Arc::new(Mutex::new(Channel::new(|_| Ok(()))));
            run("127.0.0.1", port, None, &mut with, &Prompter::new().0, &out, &mut rx, &|_| {})
                .await
                .map_err(|e| e.to_string())
        });
        let resize = |width, height| tx.send(Ctl::Input(Input::Resize { width, height, scale: 0 })).unwrap();
        let settle = || tokio::time::sleep(Duration::from_millis(200));
        tokio::time::timeout(Duration::from_secs(9), async {
            let mut conn = server_init(server, 800, 600).await;
            conn.write_all(&layout(0, 0, 800, 600)).await.unwrap();
            settle().await;
            resize(500, 400);
            assert_eq!(asked(&mut conn).await, (500, 400));
            conn.write_all(&layout(1, 1, 800, 600)).await.unwrap();
            settle().await;
            conn.write_all(&layout(0, 0, 640, 480)).await.unwrap();
            settle().await;
            resize(520, 420);
            assert_eq!(asked(&mut conn).await, (520, 420));
            conn.write_all(&layout(1, 1, 640, 480)).await.unwrap();
            assert_eq!(asked(&mut conn).await, (800, 600));
            tx.send(Ctl::Close).unwrap();
        })
        .await
        .expect("the monitor kept the switched size");
        session.await.unwrap().unwrap();
    }

    /// A Co-op guest of a tab whose connection fails hears how it ended, and the tab stays shared.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_ended_tab_stays_shared_and_says_so() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let session: Session = serde_json::from_value(
            serde_json::json!({ "name": "v", "kind": { "type": "vnc", "host": "127.0.0.1", "port": port } }),
        )
        .unwrap();
        let tab = VncTab::open(session, Prompter::new().0, Channel::new(|_| Ok(())), Some("p".into()), None);
        let (conn, _) = server.accept().await.unwrap();
        let (sink, mut guest) = unbounded_channel();
        tab.share(Some(sink));
        drop(conn);
        let soon = Duration::from_secs(5);
        let ended = async |guest: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>| loop {
            let m = tokio::time::timeout(soon, guest.recv()).await.expect("the guest hears nothing").expect("unshared");
            if m[..2] == [MSG_STATUS, 1] {
                break;
            }
        };
        ended(&mut guest).await;
        assert!(tokio::time::timeout(Duration::from_millis(100), guest.recv()).await.is_err(), "still shared");
        // Shared again, or for the first time, after the end.
        let (sink, mut late) = unbounded_channel();
        tab.share(Some(sink));
        ended(&mut late).await;
    }

    #[test]
    fn a_monitor_does_not_fit_the_pane() {
        assert!(super::fits((1280, 720), (1280, 720)) && super::fits((1280, 720), (1283, 725)), "a virtual desktop");
        assert!(!super::fits((640, 480), (592, 682)) && !super::fits((1920, 1080), (2218, 1276)), "a monitor's modes");
    }

    #[test]
    fn screen_updates() {
        let mut s = Screen::new(4, 3);
        let red = [255, 0, 0, 0].repeat(2 * 2);
        s.put(Rect { x: 1, y: 1, width: 2, height: 2 }, &red);
        s.copy(Rect { x: 0, y: 0, width: 1, height: 1 }, Rect { x: 1, y: 1, width: 1, height: 1 });
        let m = s.frame().unwrap();
        assert_eq!(m[0], MSG_FRAME);
        // First area: 2x2 at (1, 1), opaque red.
        assert_eq!(&m[1..9], [1, 0, 1, 0, 2, 0, 2, 0]);
        assert_eq!(&m[9..13], [255, 0, 0, 255]);
        // Then the copied pixel at (0, 0).
        assert_eq!(&m[25..37], [0, 0, 0, 0, 1, 0, 1, 0, 255, 0, 0, 255]);
        assert!(s.frame().is_none(), "nothing new");
    }

    /// How a live server feels: the first whole picture, how soon a typed letter shows, and a
    /// busy stretch. Against a throwaway server whose screen is one terminal that echoes letters
    /// and prints 2.7 MB of dense text at Enter (it types into whatever has the keyboard there):
    /// `XT_VNC=host:port XT_VNC_PASSWORD=… cargo test --release vnc_live -- --ignored --nocapture`.
    /// `XT_VNC_TLS=1` connects over TLS (VeNCrypt X509), `XT_VNC_JPEG=1` takes JPEG, and
    /// `XT_VNC_WATCH=1` types nothing: it counts the frames of what moves on that screen by itself.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn vnc_live() {
        use std::time::Instant;
        let at = std::env::var("XT_VNC").expect("XT_VNC=host:port");
        let (host, port) = at.rsplit_once(':').expect("host:port");
        let password = std::env::var("XT_VNC_PASSWORD").ok().map(Secret::from);
        // Every message the window would get: when, what, its bytes on the way, the pixels it paints.
        type Seen = Vec<(Instant, u8, usize, usize)>;
        let seen: Arc<Mutex<Seen>> = Default::default();
        let size: Arc<Mutex<(usize, usize)>> = Default::default();
        let (tx, mut rx) = unbounded_channel();
        let channel = {
            let (seen, size, tx) = (seen.clone(), size.clone(), tx.clone());
            Channel::new(move |body| {
                let InvokeResponseBody::Raw(m) = body else { return Ok(()) };
                let mut painted = 0;
                if m[0] == MSG_SIZE {
                    *size.lock().unwrap() = (u16::from_le_bytes([m[1], m[2]]) as usize, u16::from_le_bytes([m[3], m[4]]) as usize);
                } else if m[0] == MSG_FRAME || m[0] == 8 {
                    let areas = if m[0] == 8 {
                        let mut v = vec![];
                        std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&m[1..]), &mut v).unwrap();
                        v
                    } else {
                        m[1..].to_vec()
                    };
                    let mut i = 0;
                    while i + 8 <= areas.len() {
                        let n = u16::from_le_bytes([areas[i + 4], areas[i + 5]]) as usize * u16::from_le_bytes([areas[i + 6], areas[i + 7]]) as usize;
                        painted += n;
                        i += 8 + n * 4;
                    }
                    // The window says when it drew a frame.
                    let _ = tx.send(Ctl::Drawn);
                }
                seen.lock().unwrap().push((Instant::now(), m[0], m.len(), painted));
                Ok(())
            })
        };
        let out: Out = Arc::new(Mutex::new(channel));
        // A trusted certificate is kept under the data key: a throwaway one, in the tests' own folder.
        crate::config::set_key([7; 32]);
        // Whatever is asked (a certificate to trust, with `XT_VNC_TLS`) gets a yes, and is shown.
        let (prompt, asked) = Prompter::new();
        std::thread::spawn(move || {
            for r in asked {
                println!("asked: {}: {}", r.title, r.text.replace('\n', " | "));
                let _ = r.reply.send(Some((String::new(), false)));
            }
        });
        let (host, started) = (host.to_string(), Instant::now());
        let port = port.parse().unwrap();
        let session = tokio::spawn(async move {
            let mut with = With {
                user: String::new(),
                password,
                saved: false,
                view_only: false,
                tls: std::env::var("XT_VNC_TLS").is_ok(),
                jpeg: std::env::var("XT_VNC_JPEG").is_ok(),
                up: false,
                share: Default::default(),
                monitor: Default::default(),
            };
            run(&host, port, None, &mut with, &prompt, &out, &mut rx, &|_| {}).await.map_err(|e| e.to_string())
        });
        let frames = |from: Instant| seen.lock().unwrap().iter().filter(|m| m.0 >= from && (m.1 == MSG_FRAME || m.1 == 8)).cloned().collect::<Vec<_>>();
        let pause = |ms| tokio::time::sleep(Duration::from_millis(ms));

        // The first whole picture: every pixel painted once over.
        let whole = loop {
            pause(5).await;
            let (w, h) = *size.lock().unwrap();
            let f = frames(started);
            if w > 0 && f.iter().map(|m| m.3).sum::<usize>() >= w * h {
                break f;
            }
            assert!(!session.is_finished(), "ended early: {:?}", session.await);
            assert!(started.elapsed() < Duration::from_secs(60), "no whole picture within a minute");
        };
        let (w, h) = *size.lock().unwrap();
        println!("desktop {w} x {h}");
        println!("first whole picture: {:?} in {} frames, {:.1} MB to the window", whole.last().unwrap().0 - started, whole.len(), whole.iter().map(|m| m.2).sum::<usize>() as f64 / 1e6);
        pause(1500).await;

        if std::env::var("XT_VNC_WATCH").is_ok() {
            let t = Instant::now();
            pause(6000).await;
            let f = frames(t);
            let mut gaps: Vec<_> = f.windows(2).map(|w| w[1].0 - w[0].0).collect();
            gaps.sort();
            println!("motion: {:.1} frames a second, {:?} apart at the median, {:?} at most", f.len() as f64 / 6.0, gaps.get(gaps.len() / 2), gaps.last());
            tx.send(Ctl::Close).unwrap();
            return session.await.unwrap().unwrap();
        }

        // The desktop follows the pane, if the server can: the picture must keep coming after.
        tx.send(Ctl::Input(Input::Resize { width: 2218, height: 1276, scale: 0 })).unwrap();
        pause(1500).await;
        let (w, h) = *size.lock().unwrap();
        println!("after asking for 2218 x 1276: {w} x {h}");

        let tap = |code: &str| [true, false].map(|down| tx.send(Ctl::Input(Input::Key { code: code.into(), down })).unwrap());
        // Until the picture has been still for 300 ms: its frames since `t`.
        let still = async |t: Instant| loop {
            pause(20).await;
            let f = frames(t);
            if f.last().map_or(t, |m| m.0).elapsed() > Duration::from_millis(300) {
                break f;
            }
        };

        // The keyboard goes where the pointer is.
        tx.send(Ctl::Input(Input::Move { x: 200, y: 200 })).unwrap();
        pause(300).await;

        // A busy stretch: 2.7 MB of dense text scrolls by.
        for _ in 0..3 {
            let t = Instant::now();
            tap("Enter");
            let f = still(t).await;
            let took = f.last().map_or(Duration::ZERO, |m| m.0 - t);
            println!(
                "dense text: {took:?} until still, {} frames ({:.0} a second), {:.1} screens painted, {:.1} MB to the window",
                f.len(),
                f.len() as f64 / took.as_secs_f64().max(0.001),
                f.iter().map(|m| m.3).sum::<usize>() as f64 / (w * h) as f64,
                f.iter().map(|m| m.2).sum::<usize>() as f64 / 1e6
            );
        }

        // A typed letter: how soon the frame showing it comes.
        let mut waits = vec![];
        for _ in 0..40 {
            let t = Instant::now();
            tap("KeyA");
            let got = loop {
                if let Some(m) = frames(t).first() {
                    break Some(m.0 - t);
                }
                if t.elapsed() > Duration::from_millis(500) {
                    break None;
                }
                tokio::time::sleep(Duration::from_micros(200)).await;
            };
            waits.extend(got);
            pause(120).await;
        }
        waits.sort();
        match waits.len() {
            0 => println!("key to picture: nothing changed on screen"),
            n => println!("key to picture: median {:?}, worst {:?} ({n} of 40 keys changed the picture)", waits[n / 2], waits[n - 1]),
        }
        tx.send(Ctl::Close).unwrap();
        session.await.unwrap().unwrap();
    }

    /// What a confused or hostile server sends can't panic the session.
    #[test]
    fn odd_areas_are_harmless() {
        let mut s = Screen::new(4, 3);
        s.copy(Rect { x: 0, y: 0, width: 2, height: 2 }, Rect { x: 9, y: 2, width: 2, height: 2 });
        for _ in 0..70 {
            s.put(Rect { x: 65000, y: 65000, width: 1000, height: 1000 }, &[]);
        }
        assert!(s.frame().is_some(), "the copy's area still goes out");
    }
}
