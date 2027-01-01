//! FTP for a Files session (`files::Fs::Ftp`): passive mode only, over `suppaftp` on rustls with ring.
//!
//! One connection behind a lock: a transfer holds it, and a list waits. A connection that a stopped
//! or failed transfer left out of step is dropped, not read on (`Ftp::once`), and the next command
//! connects again with what the first connect settled (the certificate that was trusted, the
//! agreement to send a password unencrypted): it never asks again. A login that was refused is not tried again.
//!
//! What the person must be told or asked is asked here, once: `tls: none` asks before anything is
//! sent (`agree`), and a certificate the system's roots don't vouch for is asked about with its
//! SHA-256 and kept in `Known.ftp`. `tls: explicit` never falls back to plain: a server that
//! refuses `AUTH TLS` gets no `USER`. Data connections are encrypted too and verified the same way as
//! the control one.
//!
//! A certificate pinned in `Known.ftp` is accepted by its fingerprint alone: no name or date is
//! checked (as for an RDP server or a BMC), so a renewed one asks again. TLS is 1.2 (a server that
//! wants each data connection to reuse the control session can't be given a TLS 1.3 ticket twice),
//! and a server that takes only 1.3 is told so. A name holding a `\` isn't shown (a Windows server
//! takes it for a folder), and a folder holding one can't be copied or deleted: a walk stops.
//! What isn't a job waits a few seconds for the connection and is told the server is busy.
//!
//! The password is never in an error or a prompt. (suppaftp traces its commands, `PASS` too, through
//! the `log` crate; the app installs no logger. If one is ever installed, keep it below trace.)

use crate::config::{FtpTls, Known};
use crate::prompt::Prompter;
use crate::shield::Secret;
use regex::Regex;
use rustls::DigitallySignedStruct;
use rustls::SignatureScheme;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use suppaftp::{FtpError, Mode, Status};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

/// One thing in a folder, as the server listed it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub name: String,
    pub dir: bool,
    /// A link: shown, never followed.
    pub link: bool,
    /// A socket, a pipe or a device.
    pub special: bool,
    pub size: u64,
    /// When it changed, in Unix seconds, where the server said it in UTC (`MLSD`); 0 when not.
    pub secs: u64,
    /// What a `LIST` line says of the time, as written: the server's own clock, with no zone and
    /// sometimes no year. Used only where `secs` is 0.
    pub date: String,
}

/// What a listing line is.
#[derive(Debug, PartialEq)]
enum Line {
    /// A header, `.`, `..`, a folder's own entry: nothing to show.
    Skip,
    Item(Item),
    /// A line that can't be read, or a name that can't be one: counted, never dropped quietly.
    Bad,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

static UNIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)^(?P<t>[-dlbcpsDLBCPS?])[-rwxsStTlL?.+@]{8,}\S*\s+\d+\s+.*?
          (?P<size>\d+)\s+
          (?:(?P<mon>[A-Za-z]{3})\s+(?P<day>\d{1,2})\s+(?:(?P<year>\d{4})|(?P<time>\d{1,2}:\d{2}))
            |(?P<iso>\d{4}-\d{2}-\d{2})\s+(?P<isotime>\d{1,2}:\d{2})(?::\d{2}(?:\.\d+)?)?(?:\s[+-]\d{4})?)
          \s(?P<name>.+)$",
    )
    .unwrap()
});

static DOS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)^(?P<mm>\d{1,2})-(?P<dd>\d{1,2})-(?P<yy>\d{2}|\d{4})\s+(?P<h>\d{1,2}):(?P<mi>\d{2})\s*(?P<ap>[AaPp][Mm])?\s+(?P<size><DIR>|<JUNCTION>|<SYMLINKD?>|\d+)\s+(?P<name>.+)$",
    )
    .unwrap()
});

/// Whether a name from a listing is one thing in the folder asked for: not empty, not `.` or `..`,
/// no `/` or `\` (a Windows server takes it for a folder), no control character.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && !matches!(name, "." | "..") && !name.contains(['/', '\\']) && !name.chars().any(char::is_control)
}

/// One line of a Unix or a DOS `LIST`.
#[cfg(test)]
pub fn listing(line: &str) -> Option<Item> {
    match list_line(line) {
        Line::Item(i) => Some(i),
        _ => None,
    }
}

fn list_line(line: &str) -> Line {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.trim().is_empty() || line.starts_with("total ") || line.starts_with("total:") {
        return Line::Skip;
    }
    let mut item = Item::default();
    if let Some(c) = UNIX.captures(line) {
        let name = &c["name"];
        item.size = c["size"].parse().unwrap_or(0);
        match c["t"].to_ascii_lowercase().as_str() {
            "-" => {}
            "d" => item.dir = true,
            "l" => item.link = true,
            _ => item.special = true,
        }
        item.name = if item.link {
            // `name -> target`: a name with an arrow in it can't be told from the arrow, so such a line isn't read.
            if name.matches(" -> ").count() != 1 {
                return Line::Bad;
            }
            name.split_once(" -> ").map(|(n, _)| n.to_string()).unwrap_or_default()
        } else {
            name.to_string()
        };
        item.date = if let Some(iso) = c.name("iso") {
            format!("{} {:0>5}", iso.as_str(), &c["isotime"])
        } else {
            let Some(m) = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(&c["mon"])) else { return Line::Bad };
            let day: u32 = c["day"].parse().unwrap_or(0);
            match (c.name("year"), c.name("time")) {
                (Some(y), _) => format!("{}-{:02}-{day:02}", y.as_str(), m + 1),
                // No year: not guessed.
                (_, Some(t)) => format!("{:02}-{day:02} {:0>5}", m + 1, t.as_str()),
                _ => String::new(),
            }
        };
    } else if let Some(c) = DOS.captures(line) {
        item.name = c["name"].to_string();
        match &c["size"] {
            "<DIR>" => item.dir = true,
            s if s.starts_with('<') => item.link = true,
            s => item.size = s.parse().unwrap_or(0),
        }
        let (mm, dd): (u32, u32) = (c["mm"].parse().unwrap_or(0), c["dd"].parse().unwrap_or(0));
        let yy: u32 = c["yy"].parse().unwrap_or(0);
        let year = if c["yy"].len() == 4 { yy } else if yy < 70 { 2000 + yy } else { 1900 + yy };
        let mut h: u32 = c["h"].parse().unwrap_or(0);
        if let Some(ap) = c.name("ap") {
            h = h % 12 + if ap.as_str().eq_ignore_ascii_case("pm") { 12 } else { 0 };
        }
        item.date = format!("{year:04}-{mm:02}-{dd:02} {h:02}:{}", &c["mi"]);
    } else {
        return Line::Bad;
    }
    if matches!(item.name.as_str(), "." | "..") {
        return Line::Skip;
    }
    if !plain_name(&item.name) { Line::Bad } else { Line::Item(item) }
}

/// One line of an `MLSD`: `fact=value;fact=value; name`.
fn facts_line(line: &str) -> Line {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.is_empty() {
        return Line::Skip;
    }
    let Some((facts, name)) = line.split_once(' ') else { return Line::Bad };
    let mut item = Item { name: name.to_string(), ..Default::default() };
    let mut kind = String::new();
    for f in facts.split(';').filter(|f| !f.is_empty()) {
        let Some((k, v)) = f.split_once('=') else { return Line::Bad };
        match k.to_ascii_lowercase().as_str() {
            "type" => kind = v.to_ascii_lowercase(),
            "size" | "sizd" => item.size = v.parse().unwrap_or(0),
            "modify" => item.secs = mlsd_time(v).unwrap_or(0),
            _ => {}
        }
    }
    match kind.as_str() {
        "cdir" | "pdir" => return Line::Skip,
        "file" => {}
        "dir" => item.dir = true,
        // Servers that say a link is one: ProFTPD, Pure-FTPd.
        k if k.starts_with("os.unix=slink") || k == "os.unix=symlink" => item.link = true,
        _ => return Line::Bad,
    }
    if matches!(item.name.as_str(), "." | "..") {
        return Line::Skip;
    }
    if !plain_name(&item.name) { Line::Bad } else { Line::Item(item) }
}

/// `YYYYMMDDHHMMSS[.sss]`, UTC, as Unix seconds.
fn mlsd_time(v: &str) -> Option<u64> {
    let digits = v.split('.').next()?;
    if digits.len() != 14 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |a: usize, b: usize| digits[a..b].parse::<i64>().ok();
    let (y, mo, d, h, mi, s) = (n(0, 4)?, n(4, 6)?, n(6, 8)?, n(8, 10)?, n(10, 12)?, n(12, 14)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    // Days from civil (Howard Hinnant).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + h * 3600 + mi * 60 + s).ok()
}

/// What a listing says: what could be read, and how many lines or names could not (a name that is
/// not text, with a `/` or a control character in it, or a line that is neither style).
fn read_list(bytes: &[u8], facts: bool) -> (Vec<Item>, usize) {
    let (mut items, mut hidden) = (vec![], 0);
    for raw in bytes.split(|b| *b == b'\n') {
        let line = match std::str::from_utf8(raw) {
            Ok(l) => l,
            // Names of another character set: never guessed at, so never acted on.
            Err(_) => {
                hidden += 1;
                continue;
            }
        };
        match if facts { facts_line(line) } else { list_line(line) } {
            Line::Item(i) => items.push(i),
            Line::Bad => hidden += 1,
            Line::Skip => {}
        }
    }
    (items, hidden)
}

/// A command is a line: a name with a line break or a NUL in it would end it, or hide the rest.
pub fn line_ok(arg: &str) -> Result<(), String> {
    if arg.contains(['\r', '\n', '\0']) {
        return Err("a name with a line break or a NUL in it can't go to an FTP server".into());
    }
    Ok(())
}

// ---- how a command failed ----

#[derive(Debug)]
enum Fail {
    /// The server said no (4xx or 5xx): the connection is in step.
    No(u32, String),
    /// The server hung up or said 421: the connection is gone.
    Gone(String),
    /// Something broke in the middle: the connection can't be trusted.
    Broken(String),
    /// Our own words (a stop, a refusal): the connection is dropped.
    Msg(String),
    /// A certificate the system doesn't vouch for, by its SHA-256.
    Cert(String),
}

impl Fail {
    fn say(self) -> String {
        match self {
            Fail::No(code, t) if t.is_empty() => format!("the server answered {code}"),
            Fail::No(_, t) | Fail::Gone(t) | Fail::Broken(t) | Fail::Msg(t) => t,
            Fail::Cert(_) => "the server's certificate isn't trusted".into(),
        }
    }
}

/// What a server's answer says, on one line, cut short.
fn words(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let one: Vec<&str> = text.lines().map(|l| l.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-').trim()).filter(|l| !l.is_empty()).collect();
    one.join(" ").chars().filter(|c| !c.is_control()).take(200).collect()
}

fn answer(r: &suppaftp::types::Response) -> (u32, String) {
    let code = match r.status.code() {
        0 => std::str::from_utf8(r.body.get(..3).unwrap_or_default()).ok().and_then(|c| c.parse().ok()).unwrap_or(0),
        c => c,
    };
    (code, words(&r.body))
}

fn fail(e: FtpError) -> Fail {
    match e {
        FtpError::UnexpectedResponse(r) => match answer(&r) {
            (421, t) => Fail::Gone(if t.is_empty() { "the server closed the connection".into() } else { t }),
            (code, t) => Fail::No(code, t),
        },
        FtpError::ConnectionError(e) => Fail::Gone(io_words(&e)),
        FtpError::SecureError(s) => Fail::Broken(format!("the encrypted connection failed: {}", s.chars().filter(|c| !c.is_control()).take(200).collect::<String>())),
        // A closed connection reads as an empty answer.
        FtpError::BadResponse => Fail::Gone("the server closed the connection, or its answer made no sense".into()),
        e => Fail::Broken(e.to_string().chars().filter(|c| !c.is_control()).take(200).collect()),
    }
}

fn io_words(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::UnexpectedEof => "the connection ended without its closing message: what came may be cut short".into(),
        _ => e.to_string(),
    }
}

/// Waits `secs` for one step of a command, the server's answer or a listing's next part.
async fn within<T>(secs: u64, f: impl Future<Output = Result<T, FtpError>>) -> Result<T, Fail> {
    match tokio::time::timeout(Duration::from_secs(secs), f).await {
        Ok(r) => r.map_err(fail),
        Err(_) => Err(Fail::Broken("the server didn't answer in time".into())),
    }
}

/// Told the bytes of each part that went, with 0 while it waits; says Err to end the transfer (a
/// stop). files.rs makes it from its `Meter`, as `s3::put` does.
pub type Step<'a> = &'a (dyn Fn(u64) -> Result<(), String> + Send + Sync);

/// Reads some of the data stream, looking at Stop every quarter of a second, and giving up when
/// the server sends nothing for a minute.
async fn pull(data: &mut (impl AsyncRead + Unpin), buf: &mut [u8], step: Step<'_>) -> Result<usize, Fail> {
    for _ in 0..240 {
        match tokio::time::timeout(Duration::from_millis(250), data.read(buf)).await {
            Ok(Ok(n)) => return Ok(n),
            Ok(Err(e)) => return Err(Fail::Broken(io_words(&e))),
            Err(_) => step(0).map_err(Fail::Msg)?,
        }
    }
    Err(Fail::Broken("the server stopped sending".into()))
}

/// Writes all of `bytes` to the data stream, the same way.
async fn push(data: &mut (impl AsyncWrite + Unpin), mut bytes: &[u8], step: Step<'_>) -> Result<(), Fail> {
    let mut waited = 0;
    while !bytes.is_empty() {
        match tokio::time::timeout(Duration::from_millis(250), data.write(bytes)).await {
            Ok(Ok(0)) => return Err(Fail::Broken("the server closed the data connection".into())),
            Ok(Ok(n)) => {
                bytes = &bytes[n..];
                waited = 0;
            }
            Ok(Err(e)) => return Err(Fail::Broken(io_words(&e))),
            Err(_) => {
                step(0).map_err(Fail::Msg)?;
                waited += 1;
                if waited >= 240 {
                    return Err(Fail::Broken("the server stopped taking data".into()));
                }
            }
        }
    }
    Ok(())
}

// ---- certificates ----

/// The system's roots decide; one they don't vouch for passes only if it is the one pinned for
/// this server (`Known.ftp`), and otherwise its SHA-256 is kept for `connect` to ask about. The
/// data connections use the same, so they meet the same certificate.
struct Check {
    system: Option<rustls_platform_verifier::Verifier>,
    pin: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl std::fmt::Debug for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Check")
    }
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, intermediates: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let fp = crate::vault::hex(&Sha256::digest(cert.as_ref()));
        if self.pin.as_deref() == Some(fp.as_str()) {
            return Ok(ServerCertVerified::assertion());
        }
        if let Some(system) = &self.system
            && let Ok(ok) = system.verify_server_cert(cert, intermediates, name, ocsp, now)
        {
            return Ok(ok);
        }
        *self.seen.lock().unwrap() = Some(fp);
        Err(rustls::Error::General("not a certificate the system or you trust".into()))
    }

    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn tls_config(pin: Option<String>, seen: Arc<Mutex<Option<String>>>) -> Result<Arc<rustls::ClientConfig>, Fail> {
    // Deliberately ring, as every other TLS of the app (owner, 2026-12-04).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let system = rustls_platform_verifier::Verifier::new(provider.clone()).ok();
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        // TLS 1.2: an FTP server wants each data connection to reuse the control connection's session (vsftpd
        // does unless told otherwise), and a TLS 1.3 ticket is good once, so a run of uploads, which never read
        // the tickets a data connection brings, runs out of them. A 1.2 session can be resumed any number of times.
        .with_protocol_versions(&[&rustls::version::TLS12])
        .map_err(|e| Fail::Broken(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Check { system, pin, seen, provider }))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

// ---- the connection ----

struct Conn {
    s: AsyncRustlsFtpStream,
    /// What `FEAT` said.
    mlsd: bool,
    size: bool,
    mdtm: bool,
}

/// One FTP server, as one login.
pub struct Ftp {
    host: String,
    port: u16,
    tls: FtpTls,
    user: String,
    secret: Secret,
    /// The certificate trusted for this server (its SHA-256), once there is one.
    pin: Mutex<Option<String>>,
    /// The person agreed to plain FTP here (`agree`): an open tab connects again while xtermium is sealed.
    agreed: AtomicBool,
    /// The server said the user or password isn't right.
    refused: AtomicBool,
    /// The folder the login began in (`PWD` after it): the working folder moves with every listing.
    home: Mutex<String>,
    conn: tokio::sync::Mutex<Option<Conn>>,
}

/// Runs `body` on the connection (named `c` in it), on one made now if there is none: a command. A
/// server that closed an idle connection (421, or hung up) is connected to again once, without a
/// word. (That retry can answer a false failure: a command that took effect before its answer was
/// lost, a delete say, is sent again and the server says there is nothing to delete.) (A macro and not a closure: an async closure here makes every future that holds one
/// "not general enough" to be sent between threads.)
macro_rules! run {
    ($self:ident, $c:ident => $body:expr) => {{
        let mut g = $self.grab().await?;
        let mut again = true;
        loop {
            let (mut $c, new) = match g.take() {
                Some(c) => (c, false),
                None => ($self.connect(None).await.map_err(|e| $self.clean(e.say()))?, true),
            };
            let r: Result<_, Fail> = async { $body }.await;
            match r {
                Ok(v) => {
                    *g = Some($c);
                    break Ok(v);
                }
                Err(e @ Fail::No(..)) => {
                    *g = Some($c);
                    break Err($self.clean(e.say()));
                }
                Err(Fail::Gone(_)) if again && !new => again = false,
                Err(e) => break Err($self.clean(e.say())),
            }
        }
    }};
}

/// The same for a transfer, which isn't tried again: what went before it can't be taken back. The
/// connection is kept only if it ended whole; one stopped or failed is dropped, since the server
/// may be in the middle of something. (A future dropped before its end drops it too: the
/// connection is out of the lock while it runs.)
macro_rules! once {
    ($self:ident, $c:ident => $body:expr) => {{
        let mut g = $self.grab().await?;
        let mut $c = match g.take() {
            Some(c) => c,
            None => $self.connect(None).await.map_err(|e| $self.clean(e.say()))?,
        };
        let r: Result<_, Fail> = async { $body }.await;
        match r {
            Ok(v) => {
                *g = Some($c);
                Ok(v)
            }
            Err(e) => Err($self.clean(e.say())),
        }
    }};
}

const GAP: u64 = 30;

/// How long what isn't a job waits for the connection while a transfer holds it.
#[cfg(not(test))]
const BUSY: Duration = Duration::from_secs(5);
#[cfg(test)]
const BUSY: Duration = Duration::from_millis(400);

tokio::task_local! {
    /// Set while a job of the Transfers list runs: it waits its turn for the connection as long as it takes.
    pub static JOB: bool;
}

pub const BUSY_SAYS: &str = "this server is busy with a transfer; try again when it has finished";

impl Ftp {
    pub fn new(host: &str, port: u16, tls: FtpTls, user: &str, secret: Secret) -> Result<Ftp, String> {
        let host = host.trim();
        if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace() || c == '/') {
            return Err("an FTP session needs the server's name or address".into());
        }
        if port == 0 {
            return Err("an FTP session needs a port (21, or 990 for TLS from the first byte)".into());
        }
        // Each connection signs in with it, and an open tab goes on while xtermium is sealed.
        let secret = secret.lasting();
        let plain = secret.open()?;
        line_ok(user)
            .and_then(|()| line_ok(&plain))
            .map_err(|_| "a user name or a password with a line break in it can't go to an FTP server".to_string())?;
        let pin = Known::with(|k| k.ftp.get(&format!("{}:{port}", host.to_lowercase())).cloned()).ok().flatten();
        Ok(Ftp {
            host: host.into(),
            port,
            tls,
            user: user.into(),
            secret,
            pin: Mutex::new(pin),
            agreed: Default::default(),
            refused: AtomicBool::new(false),
            home: Default::default(),
            conn: Default::default(),
        })
    }

    /// The connection. A job queues for it as long as it takes; a listing, a look or an assistant's
    /// tool waits a few seconds and then says the server is busy (the column lists again by itself
    /// when the job is over, or at Refresh).
    async fn grab(&self) -> Result<tokio::sync::MutexGuard<'_, Option<Conn>>, String> {
        if JOB.try_with(|j| *j).unwrap_or(false) {
            return Ok(self.conn.lock().await);
        }
        tokio::time::timeout(BUSY, self.conn.lock()).await.map_err(|_| BUSY_SAYS.to_string())
    }

    /// `host:port` of the server, whoever logs in.
    pub fn server(&self) -> String {
        self.id()
    }

    /// `host:port`, as `Known` keeps a server.
    fn id(&self) -> String {
        format!("{}:{}", self.host.to_lowercase(), self.port)
    }

    /// Whether the server said the user or the password isn't right.
    pub fn refused(&self) -> bool {
        self.refused.load(Relaxed)
    }

    /// What goes out has the password taken out.
    fn clean(&self, s: String) -> String {
        self.secret.hide_in(s)
    }

    /// Plain FTP asks once per server, before anything is sent: the answer is kept in
    /// `Known.ftp_plain`. A no sends nothing, and is asked again next time.
    pub async fn agree(&self, prompt: &Prompter) -> Result<(), String> {
        if self.tls != FtpTls::None {
            return Ok(());
        }
        let id = self.id();
        if crate::config::plain_known(&id) {
            self.agreed.store(true, Relaxed);
            return Ok(());
        }
        let text = format!("This server takes your password unencrypted, and your files too: anyone on the way can read them.\n\n{id}");
        // Its own buttons, with Cancel the one Enter takes: yes here costs something.
        if !prompt.confirm_with("Unencrypted FTP", text, "Connect unencrypted", "Cancel").await {
            return Err("cancelled".into());
        }
        crate::config::plain_allow(&id).map_err(|e| e.to_string())?;
        self.agreed.store(true, Relaxed);
        Ok(())
    }

    /// Connects and logs in, asking what has to be asked (`agree`, a certificate), and keeps the
    /// connection. Nothing is asked again after this.
    pub async fn start(&self, prompt: &Prompter) -> Result<(), String> {
        self.agree(prompt).await?;
        let mut c = self.connect(Some(prompt)).await.map_err(|e| self.clean(e.say()))?;
        *self.home.lock().unwrap() = within(GAP, c.s.pwd()).await.map_err(|e| self.clean(e.say()))?;
        *self.conn.lock().await = Some(c);
        Ok(())
    }

    async fn connect(&self, ask: Option<&Prompter>) -> Result<Conn, Fail> {
        // What is settled before a byte goes out: plain only where the person agreed.
        if self.tls == FtpTls::None && !self.agreed.load(Relaxed) && !crate::config::plain_known(&self.id()) {
            return Err(Fail::Msg("this server takes your password unencrypted, and that isn't agreed to".into()));
        }
        let seen: Arc<Mutex<Option<String>>> = Default::default();
        let mut asked = false;
        loop {
            match self.dial(&seen).await {
                Err(Fail::Cert(fp)) => {
                    let Some(prompt) = ask.filter(|_| !asked) else { return Err(Fail::Cert(fp)) };
                    asked = true;
                    self.trust(prompt, &fp).await?;
                }
                other => return other,
            }
        }
    }

    /// Asks about a certificate the system doesn't vouch for, new or changed, and keeps the answer.
    async fn trust(&self, prompt: &Prompter, fp: &str) -> Result<(), Fail> {
        let id = self.id();
        let old = Known::with(|k| k.ftp.get(&id).cloned()).ok().flatten();
        let (title, text) = match old {
            Some(old) => (
                "FTP server certificate CHANGED",
                format!(
                    "The certificate of {id} differs from the one you trusted before.\nThis may be an attack (a man-in-the-middle), or the server's certificate was renewed.\n\n\
                     Trusted before, certificate SHA256:\n{old}\nPresented now, certificate SHA256:\n{fp}\n\nTrust the new certificate and forget the old one?"
                ),
            ),
            None => ("Unknown FTP server certificate", format!("{id}\ncertificate SHA256:\n{fp}\n\nThe system doesn't vouch for this certificate. Trust it and remember it?")),
        };
        if !prompt.confirm(title, text).await {
            return Err(Fail::Msg("the server's certificate isn't trusted".into()));
        }
        Known::with(|k| k.ftp.insert(id, fp.into())).map_err(|e| Fail::Msg(e.to_string()))?;
        *self.pin.lock().unwrap() = Some(fp.into());
        Ok(())
    }

    /// One connection, start to finish: TCP, TLS as the session says, login, and what the server can do.
    async fn dial(&self, seen: &Arc<Mutex<Option<String>>>) -> Result<Conn, Fail> {
        let host = self.host.as_str();
        let secure = |e: FtpError, seen: &Arc<Mutex<Option<String>>>| match (seen.lock().unwrap().take(), e) {
            (Some(fp), _) => Fail::Cert(fp),
            // The server said no to AUTH TLS, PBSZ or PROT P: no USER has gone, and nothing falls back.
            (None, FtpError::UnexpectedResponse(r)) if answer(&r).0 != 421 => Fail::Msg("this server refused encryption".into()),
            // A server that takes only TLS 1.3 sends a protocol_version alert to our 1.2 hello.
            (None, FtpError::SecureError(s)) if s.to_lowercase().contains("protocolversion") || s.to_lowercase().contains("protocol version") => {
                Fail::Msg("this server only takes TLS 1.3, which FTP in xtermium doesn't use yet".into())
            }
            (None, e) => fail(e),
        };
        let connector = || {
            let pin = self.pin.lock().unwrap().clone();
            tls_config(pin, seen.clone()).map(|c| AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(c)))
        };
        let mut s = match self.tls {
            FtpTls::Implicit => {
                let connector = connector()?;
                match tokio::time::timeout(Duration::from_secs(GAP), AsyncRustlsFtpStream::connect_secure_implicit((host, self.port), connector, host)).await {
                    Ok(Ok(mut s)) => {
                        // Explicit TLS says this as part of AUTH; here nothing did, and the data would be sent clear. A no is an error.
                        for cmd in ["PBSZ 0", "PROT P"] {
                            if let Err(e) = within(GAP, s.custom_command(cmd, &[Status::CommandOk])).await {
                                return Err(match e {
                                    Fail::No(..) => Fail::Msg("this server refused encryption".into()),
                                    e => e,
                                });
                            }
                        }
                        s
                    }
                    Ok(Err(e)) => return Err(secure(e, seen)),
                    Err(_) => return Err(Fail::Gone(format!("{}:{} didn't answer", self.host, self.port))),
                }
            }
            tls => {
                let tcp = match tokio::time::timeout(Duration::from_secs(GAP), TcpStream::connect((host, self.port))).await {
                    Ok(Ok(t)) => t,
                    Ok(Err(e)) => return Err(Fail::Gone(format!("can't reach {}:{}: {}", self.host, self.port, io_words(&e)))),
                    Err(_) => return Err(Fail::Gone(format!("{}:{} didn't answer", self.host, self.port))),
                };
                let s = within(GAP, AsyncRustlsFtpStream::connect_with_stream(tcp)).await?;
                if tls == FtpTls::Explicit {
                    let connector = connector()?;
                    match tokio::time::timeout(Duration::from_secs(GAP * 2), s.into_secure(connector, host)).await {
                        Ok(Ok(s)) => s,
                        Ok(Err(e)) => return Err(secure(e, seen)),
                        Err(_) => return Err(Fail::Gone("the server didn't answer to encryption".into())),
                    }
                } else {
                    s
                }
            }
        };
        let peer: SocketAddr = s.get_ref().await.peer_addr().map_err(|e| Fail::Gone(io_words(&e)))?;
        // The address a PASV answer names isn't trusted: a data connection goes to the host of the
        // control connection (`set_passive_nat_workaround`, and EPSV never names one), and this says so again.
        s = s.passive_stream_builder(move |addr: SocketAddr| {
            Box::pin(async move {
                if addr.ip() != peer.ip() {
                    return Err(FtpError::ConnectionError(std::io::Error::other("the server named another computer for the data connection")));
                }
                match tokio::time::timeout(Duration::from_secs(GAP), TcpStream::connect(addr)).await {
                    Ok(r) => r.map_err(FtpError::ConnectionError),
                    Err(_) => Err(FtpError::ConnectionError(std::io::Error::new(std::io::ErrorKind::TimedOut, "the data connection didn't open"))),
                }
            })
        });
        s.set_passive_nat_workaround(true);
        let secret = self.secret.open().map_err(|e| Fail::Msg(e.into()))?;
        match within(GAP, s.login(self.user.as_str(), secret.as_str())).await {
            Ok(()) => {}
            Err(Fail::No(530, _)) => {
                self.refused.store(true, Relaxed);
                return Err(Fail::Msg("the server refused this user name or password".into()));
            }
            Err(e) => return Err(e),
        }
        let features = match within(GAP, s.feat()).await {
            Ok(f) => f,
            // A server without FEAT is a server without these.
            Err(Fail::No(..)) => Default::default(),
            Err(e) => return Err(e),
        };
        let has = |k: &str| features.keys().any(|f| f.eq_ignore_ascii_case(k));
        if has("EPSV") {
            s.set_mode(Mode::ExtendedPassive);
        } else {
            s.set_mode(Mode::Passive);
        }
        within(GAP, s.transfer_type(FileType::Binary)).await?;
        if has("UTF8") {
            let _ = within(GAP, s.custom_command("OPTS UTF8 ON", &[Status::CommandOk])).await;
        }
        Ok(Conn { s, mlsd: has("MLST") || has("MLSD"), size: has("SIZE"), mdtm: has("MDTM") })
    }

    // ---- what the server has ----

    /// The folder a session starts in.
    pub fn home(&self) -> String {
        self.home.lock().unwrap().clone()
    }

    /// Where the server's working folder is now (a test of a connection that is still there).
    #[cfg(test)]
    pub async fn pwd(&self) -> Result<String, String> {
        run!(self, c => within(GAP, c.s.pwd()).await)
    }

    /// The names in a folder, and how many it can't show.
    pub async fn list(&self, path: &str) -> Result<(Vec<Item>, usize), String> {
        line_ok(path)?;
        run!(self, c => Self::listed(&mut c, path, false).await)
    }

    /// The same for a walk (a copy, a delete): where the server's `MLSD` doesn't say what is a
    /// link, `LIST` is asked too, so nothing is gone into through a link. A folder with names that
    /// can't be read is an error: a walk that skipped them would do half of what it said.
    pub async fn walk(&self, path: &str) -> Result<Vec<Item>, String> {
        line_ok(path)?;
        let (items, hidden) = run!(self, c => Self::listed(&mut c, path, true).await)?;
        if hidden > 0 {
            return Err(format!("{hidden} name{} in it can't be read, so it was left as it is", if hidden == 1 { "" } else { "s" }));
        }
        Ok(items)
    }

    async fn listed(c: &mut Conn, path: &str, links: bool) -> Result<(Vec<Item>, usize), Fail> {
        within(GAP, c.s.cwd(if path.is_empty() { "/" } else { path })).await?;
        Self::contents(c, links).await
    }

    /// What is in the folder the connection is in.
    async fn contents(c: &mut Conn, links: bool) -> Result<(Vec<Item>, usize), Fail> {
        let mut done = None;
        if c.mlsd {
            match Self::data(c, "MLSD").await {
                Ok(bytes) => done = Some((read_list(&bytes, true), true)),
                // A server that lists MLST and then won't: one that can't, from here on.
                Err(Fail::No(..)) => c.mlsd = false,
                Err(e) => return Err(e),
            }
        }
        let ((mut items, hidden), by_facts) = match done {
            Some(d) => d,
            None => (read_list(&Self::long(c).await?, false), false),
        };
        if links && by_facts && !items.iter().any(|i| i.link) {
            // ProFTPD and others show a link as what it leads to, unless set to say otherwise. A walk
            // that can't find out what is a link doesn't go on: it would go through one.
            let (seen, odd) = read_list(&Self::long(c).await?, false);
            if odd > 0 {
                return Err(Fail::Msg(format!("{odd} line{} of the server's LIST can't be read, so what is a link can't be told", if odd == 1 { "" } else { "s" })));
            }
            for l in seen.iter().filter(|l| l.link) {
                if let Some(i) = items.iter_mut().find(|i| i.name == l.name) {
                    i.link = true;
                    i.dir = false;
                }
            }
        }
        Ok((items, hidden))
    }

    /// `LIST` of the folder the connection is in. `-a` shows what starts with a dot, which some
    /// servers leave out; one that takes it for a name says no.
    async fn long(c: &mut Conn) -> Result<Vec<u8>, Fail> {
        match Self::data(c, "LIST -a").await {
            Err(Fail::No(..)) => Self::data(c, "LIST").await,
            other => other,
        }
    }

    /// What a command that answers on the data connection sends, whole, or an error: a listing cut
    /// short is not a listing.
    async fn data(c: &mut Conn, command: &str) -> Result<Vec<u8>, Fail> {
        let (_, mut data) = within(GAP, c.s.custom_data_command(command, &[Status::AboutToSend, Status::AlreadyOpen])).await?;
        let (mut all, mut buf) = (vec![], vec![0u8; 64 << 10]);
        let nothing: Step = &|_| Ok(());
        loop {
            let n = match pull(&mut data, &mut buf, nothing).await {
                Ok(n) => n,
                Err(e) => return Err(e),
            };
            if n == 0 {
                break;
            }
            all.extend_from_slice(&buf[..n]);
            if all.len() > 256 << 20 {
                return Err(Fail::Broken("the listing is more than 256 MB".into()));
            }
        }
        within(GAP, data.finish()).await?;
        Ok(all)
    }

    /// What is at `path`: found in its folder's listing; None for nothing, and for a folder that isn't there.
    /// `links`: as `walk`.
    pub async fn stat(&self, path: &str, links: bool) -> Result<Option<Item>, String> {
        line_ok(path)?;
        let p = path.trim_end_matches('/');
        let Some((dir, name)) = p.rsplit_once('/') else { return Ok(None) };
        if name.is_empty() {
            return Ok(Some(Item { dir: true, ..Default::default() }));
        }
        let dir = if dir.is_empty() { "/" } else { dir };
        let listed = run!(self, c => match within(GAP, c.s.cwd(dir)).await {
            Ok(()) => Self::contents(&mut c, links).await.map(Some),
            Err(Fail::No(..)) => Ok(None),
            Err(e) => Err(e),
        })?;
        let Some((items, _)) = listed else {
            // The server said no to going into the folder: that is "nothing there" only if its own folder
            // doesn't list it (a name that differs by case counts as listed). A folder you may not enter,
            // or a server that won't say, is an error, never an empty place to write into.
            if self.listed_in_its_folder(dir).await? {
                return Err(format!("{dir} can't be opened on the server"));
            }
            return Ok(None);
        };
        // A name that differs only by case counts as taken (IIS ignores case): never "nothing there".
        let found = items.iter().position(|i| i.name == name).or_else(|| items.iter().position(|i| i.name.to_lowercase() == name.to_lowercase()));
        let found = found.map(|i| items[i].clone());
        let Some(mut item) = found else { return Ok(None) };
        // LIST has no zone: a file's time, where the server can say it in UTC.
        if item.secs == 0 && !item.dir && !item.link {
            let at = path.to_string();
            if let Ok(Some(when)) = run!(self, c => if c.mdtm { within(GAP, c.s.mdtm(&at)).await.map(|t| mlsd_time(&t.strftime("%Y%m%d%H%M%S").to_string())) } else { Ok(None) }) {
                item.secs = when;
            }
        }
        Ok(Some(item))
    }

    /// Whether the folder `dir` is in its parent's list (any case).
    async fn listed_in_its_folder(&self, dir: &str) -> Result<bool, String> {
        let p = dir.trim_end_matches('/');
        let Some((up, name)) = p.rsplit_once('/') else { return Ok(true) };
        if name.is_empty() {
            return Ok(true);
        }
        let up = if up.is_empty() { "/" } else { up };
        let (items, _) = self.list(up).await?;
        Ok(items.iter().any(|i| i.name.to_lowercase() == name.to_lowercase()))
    }

    // ---- changes ----

    pub async fn mkdir(&self, path: &str) -> Result<(), String> {
        line_ok(path)?;
        run!(self, c => within(GAP, c.s.custom_command(format!("MKD {path}"), &[Status::PathCreated, Status::RequestedFileActionOk, Status::CommandOk])).await.map(drop))
    }

    /// Renames, or moves to another folder. Never over a name: the caller looked first.
    pub async fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        line_ok(from)?;
        line_ok(to)?;
        run!(self, c => within(GAP, c.s.rename(from, to)).await)
    }

    /// A file, or a link (which goes itself, never what it leads to).
    pub async fn remove(&self, path: &str) -> Result<(), String> {
        line_ok(path)?;
        run!(self, c => within(GAP, c.s.rm(path)).await)
    }

    /// A folder with nothing in it: one that holds something stays, and says so.
    pub async fn rmdir(&self, path: &str) -> Result<(), String> {
        line_ok(path)?;
        run!(self, c => within(GAP, c.s.rmdir(path)).await)
    }

    // ---- transfers ----

    /// Sends the file `path` to `dst`. The server's closing answer is read: a 4xx or 5xx is a
    /// failure whatever came, and the size is checked where the server tells it.
    pub async fn get(&self, path: &str, mut dst: impl AsyncWrite + Unpin, step: Step<'_>) -> Result<u64, String> {
        line_ok(path)?;
        once!(self, c => {
            let want = if c.size { within(GAP, c.s.size(path)).await.ok() } else { None };
            let mut data = within(GAP, c.s.retr_as_stream(path)).await?;
            let (mut got, mut buf) = (0u64, vec![0u8; 256 << 10]);
            loop {
                let n = pull(&mut data, &mut buf, step).await?;
                if n == 0 {
                    break;
                }
                dst.write_all(&buf[..n]).await.map_err(|e| Fail::Msg(e.to_string()))?;
                got += n as u64;
                step(n as u64).map_err(Fail::Msg)?;
            }
            within(GAP * 2, data.finish()).await?;
            if let Some(w) = want
                && w as u64 != got
            {
                return Err(Fail::Msg(format!("only {got} of {w} bytes arrived")));
            }
            dst.shutdown().await.map_err(|e| Fail::Msg(e.to_string()))?;
            Ok(got)
        })
    }

    /// Writes all of `src` to the file `path`, straight into it: what was there is gone as soon as
    /// it starts. A stopped or failed one leaves half a file, which the caller deletes where it
    /// made the file (and where the person agreed to replace one, leaves).
    pub async fn put(&self, path: &str, mut src: impl AsyncRead + Unpin, step: Step<'_>) -> Result<u64, String> {
        line_ok(path)?;
        once!(self, c => {
            let mut data = within(GAP, c.s.put_with_stream(path)).await?;
            let (mut sent, mut buf) = (0u64, vec![0u8; 256 << 10]);
            loop {
                let n = src.read(&mut buf).await.map_err(|e| Fail::Msg(e.to_string()))?;
                if n == 0 {
                    break;
                }
                push(&mut data, &buf[..n], step).await?;
                sent += n as u64;
                step(n as u64).map_err(Fail::Msg)?;
            }
            within(GAP * 2, data.finish()).await?;
            if c.size
                && let Ok(there) = within(GAP, c.s.size(path)).await
                && there as u64 != sent
            {
                return Err(Fail::Msg(format!("only {there} of {sent} bytes arrived")));
            }
            Ok(sent)
        })
    }
}


#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn both_list_styles_are_read() {
        let f = |l: &str| listing(l).unwrap();
        let a = f("-rw-r--r-- 1 u g 1234 Jan  5 12:01 a b.txt");
        assert_eq!((a.name.as_str(), a.size, a.dir, a.link, a.secs, a.date.as_str()), ("a b.txt", 1234, false, false, 0, "01-05 12:01"));
        let d = f("drwxr-xr-x 2 u g 4096 Dec 25  2024 dir");
        assert_eq!((d.name.as_str(), d.dir, d.date.as_str()), ("dir", true, "2024-12-25"));
        let l = f("lrwxrwxrwx 1 u g 2 Jan  5 12:01 l -> /x");
        assert_eq!((l.name.as_str(), l.link, l.dir), ("l", true, false));
        // A folder's link stays a link.
        assert!(f("lrwxrwxrwx 1 u g 2 Jan  5 12:01 up -> /etc/").link);
        // No group column, a plus after the permissions, an ISO date.
        assert_eq!(f("-rw-r--r--+ 1 owner 77 Mar 3 2020 x").size, 77);
        assert_eq!(f("-rw-r--r-- 1 u g 5 2026-01-05 09:30 iso.txt").date, "2026-01-05 09:30");
        let dos = f("12-26-26  07:40PM       <DIR>          logs");
        assert_eq!((dos.name.as_str(), dos.dir, dos.date.as_str()), ("logs", true, "2026-12-26 19:40"));
        let file = f("12-26-26  07:41AM                 1234 a.txt");
        assert_eq!((file.name.as_str(), file.size, file.dir, file.date.as_str()), ("a.txt", 1234, false, "2026-12-26 07:41"));
        assert_eq!(f("12-26-2026  12:05PM 9 noon").date, "2026-12-26 12:05");
        // What isn't a thing: headers, dots, names that can't be one.
        for no in ["total 12", "", "drwxr-xr-x 2 u g 4096 Jan 1 00:00 .", "drwxr-xr-x 2 u g 4096 Jan 1 00:00 ..", "junk", "-rw-r--r-- 1 u g 1 Jan 1 00:00 a/b", "-rw-r--r-- 1 u g 1 Jan 1 00:00 a\\b", "lrwxrwxrwx 1 u g 2 Jan 1 00:00 a -> b -> c"] {
            assert!(listing(no).is_none(), "{no}");
        }
        // A name with spaces at its ends is its own.
        assert_eq!(f("-rw-r--r-- 1 u g 1 Jan  5 12:01 x  y ").name, "x  y ");
    }

    #[test]
    fn facts_are_read_in_utc() {
        let (items, hidden) = read_list(
            b"type=cdir;modify=20260105120102; .\r\ntype=pdir; ..\r\ntype=file;size=12;modify=20260105120102.123; a;b c\r\ntype=dir;modify=20260105120102; sub\r\ntype=OS.unix=slink:/x;size=1; ln\r\ntype=file;size=1; bad/name\r\nnonsense\r\n",
            true,
        );
        assert_eq!(hidden, 2);
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["a;b c", "sub", "ln"]);
        assert_eq!(items[0].secs, 1_767_614_462);
        assert!(items[1].dir && items[2].link && !items[2].dir);
        assert_eq!(mlsd_time("19700101000000"), Some(0));
        assert_eq!(mlsd_time("2026"), None);
    }

    #[test]
    fn what_cannot_be_read_is_counted() {
        let mut bytes = b"-rw-r--r-- 1 u g 1 Jan  5 12:01 ok\n".to_vec();
        bytes.extend_from_slice(b"-rw-r--r-- 1 u g 1 Jan  5 12:01 caf\xe9\n");
        bytes.extend_from_slice(b"-rw-r--r-- 1 u g 1 Jan  5 12:01 tab\there\nwhat is this\n");
        let (items, hidden) = read_list(&bytes, false);
        assert_eq!((items.len(), hidden), (1, 3));
    }

    #[test]
    fn a_command_is_one_line() {
        for bad in ["a\r\nDELE b", "a\nb", "a\0b", "a\rb"] {
            assert!(line_ok(bad).is_err());
        }
        assert!(line_ok("/a b/c").is_ok());
    }

    // ---- a stub server ----

    #[derive(Clone, Default)]
    pub(crate) struct Opts {
        pub(crate) refuse_auth: bool,
        pub(crate) tls: bool,
        pub(crate) wrong_password: bool,
        /// The first session hangs up when it gets PWD.
        pub(crate) drop_first_pwd: bool,
        /// TLS from the first byte.
        pub(crate) implicit: bool,
        /// PROT P gets a no.
        pub(crate) refuse_prot: bool,
        /// The TLS server takes only 1.3.
        pub(crate) tls13_only: bool,
        /// What `LIST` says (default: one file).
        pub(crate) list_lines: Vec<String>,
        /// `LIST` gets a 550.
        pub(crate) list_fails: bool,
        /// FEAT lists MLST, and `MLSD` answers with a file `m.txt` (what it says of links: nothing).
        pub(crate) mlst: bool,
        /// `CWD` of these paths gets a 550.
        pub(crate) cwd_refuses: Vec<String>,
        /// How many `RNTO /b` get a 550 (the rest are fine).
        pub(crate) rnto_b_fails: Arc<AtomicUsize>,
        /// `DELE` gets a 550.
        pub(crate) dele_fails: bool,
        /// `RETR` sends a little and then waits for this before it ends.
        pub(crate) hold: Arc<tokio::sync::Notify>,
        /// `RETR` sends this many bytes, in parts with a pause between, and ends by itself (0: the little above).
        pub(crate) retr_len: usize,
        pub(crate) retr_pause: Duration,
        /// How many bytes `STOR` has taken.
        pub(crate) stored: Arc<AtomicUsize>,
    }

    pub(crate) struct Stub {
        pub(crate) port: u16,
        log: Arc<Mutex<Vec<String>>>,
        sessions: Arc<AtomicUsize>,
        cert: Vec<u8>,
    }

    impl Stub {
        pub(crate) fn said(&self, verb: &str) -> usize {
            self.log.lock().unwrap().iter().filter(|l| l.as_str() == verb).count()
        }
    }

    enum Next<S> {
        Done,
        Tls(S),
    }

    async fn talk<S: AsyncRead + AsyncWrite + Unpin>(s: S, o: &Opts, log: &Arc<Mutex<Vec<String>>>, n: usize, can_tls: bool) -> Next<S> {
        let mut r = BufReader::new(s);
        let mut data: Option<TcpListener> = None;
        let mut pwds = 0;
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                return Next::Done;
            }
            let line = line.trim_end().to_string();
            let verb = line.split(' ').next().unwrap_or("").to_uppercase();
            log.lock().unwrap().push(verb.clone());
            // And what a file was written as, path and all.
            if verb == "STOR" {
                log.lock().unwrap().push(line.clone());
            }
            let w = r.get_mut();
            let reply: String = match verb.as_str() {
                "AUTH" if o.refuse_auth => "502 No encryption here.\r\n".into(),
                "AUTH" if can_tls => {
                    w.write_all(b"234 Go on.\r\n").await.unwrap();
                    return Next::Tls(r.into_inner());
                }
                "USER" => "331 Password please.\r\n".into(),
                "PASS" if o.wrong_password => "530 Login incorrect.\r\n".into(),
                "PASS" => "230 Welcome.\r\n".into(),
                "FEAT" if o.mlst => "211-Features:\r\n UTF8\r\n MLST type*;size*;modify*;\r\n211 End\r\n".into(),
                "FEAT" => "211-Features:\r\n UTF8\r\n MDTM\r\n211 End\r\n".into(),
                "MDTM" => "213 20260105120102\r\n".into(),
                "CWD" if o.cwd_refuses.iter().any(|p| line == format!("CWD {p}")) => "550 Failed to change directory.\r\n".into(),
                "RNFR" => "350 Ready.\r\n".into(),
                "RNTO" if line == "RNTO /b" && o.rnto_b_fails.load(SeqCst) > 0 => {
                    o.rnto_b_fails.fetch_sub(1, SeqCst);
                    "550 Rename failed.\r\n".into()
                }
                "RNTO" => "250 Renamed.\r\n".into(),
                "DELE" if o.dele_fails => "550 Can't delete.\r\n".into(),
                "DELE" => "250 Deleted.\r\n".into(),
                "PROT" if o.refuse_prot => "534 No private data.\r\n".into(),
                "TYPE" | "PBSZ" | "PROT" | "OPTS" | "CWD" => "200 Ok.\r\n".replace("200", if verb == "CWD" { "250" } else { "200" }),
                // (The first PWD is the session's own, to know its home.)
                "PWD" if o.drop_first_pwd && n == 0 && pwds > 0 => return Next::Done,
                "PWD" => {
                    pwds += 1;
                    "257 \"/\" is the folder.\r\n".into()
                }
                "MKD" => "257 Made.\r\n".into(),
                "PASV" => {
                    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let p = l.local_addr().unwrap().port();
                    data = Some(l);
                    // An address that is another computer's: not to be gone to.
                    format!("227 Entering Passive Mode (10,255,255,1,{},{}).\r\n", p / 256, p % 256)
                }
                "LIST" if o.list_fails => "550 No listing.\r\n".into(),
                "LIST" | "MLSD" => {
                    w.write_all(b"150 Here it comes.\r\n").await.unwrap();
                    let (mut d, _) = data.take().unwrap().accept().await.unwrap();
                    if verb == "MLSD" {
                        d.write_all(b"type=file;size=1; m.txt\r\n").await.unwrap();
                    } else if o.list_lines.is_empty() {
                        d.write_all(b"-rw-r--r-- 1 u g 7 Jan  5 12:01 one.txt\r\n").await.unwrap();
                    } else {
                        for l in &o.list_lines {
                            d.write_all(format!("{l}\r\n").as_bytes()).await.unwrap();
                        }
                    }
                    drop(d);
                    "226 Done.\r\n".into()
                }
                "RETR" => {
                    w.write_all(b"150 Sending.\r\n").await.unwrap();
                    let (mut d, _) = data.take().unwrap().accept().await.unwrap();
                    if o.retr_len == 0 {
                        d.write_all(&[b'x'; 1000]).await.unwrap();
                        o.hold.notified().await;
                    } else {
                        let mut left = o.retr_len;
                        while left > 0 {
                            let n = left.min(64 << 10);
                            if d.write_all(&vec![b'x'; n]).await.is_err() {
                                break;
                            }
                            left -= n;
                            tokio::time::sleep(o.retr_pause).await;
                        }
                    }
                    drop(d);
                    "226 Done.\r\n".into()
                }
                "STOR" => {
                    w.write_all(b"150 Receiving.\r\n").await.unwrap();
                    let (mut d, _) = data.take().unwrap().accept().await.unwrap();
                    let mut buf = vec![0u8; 64 << 10];
                    while let Ok(n) = d.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        o.stored.fetch_add(n, SeqCst);
                    }
                    "226 Done.\r\n".into()
                }
                "QUIT" => return Next::Done,
                _ => "502 Not here.\r\n".into(),
            };
            w.write_all(reply.as_bytes()).await.unwrap();
        }
    }

    pub(crate) async fn stub(o: Opts) -> Stub {
        crate::config::set_key([7; 32]);
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let log: Arc<Mutex<Vec<String>>> = Default::default();
        let sessions = Arc::new(AtomicUsize::new(0));
        let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let cert = made.cert.der().to_vec();
        let key = made.signing_key.serialize_der();
        let acceptor = o.tls.then(|| {
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let versions: &[&rustls::SupportedProtocolVersion] = if o.tls13_only { &[&rustls::version::TLS13] } else { &[&rustls::version::TLS12, &rustls::version::TLS13] };
            let config = rustls::ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(versions)
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.clone().into()], rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(key)))
                .unwrap();
            tokio_rustls::TlsAcceptor::from(Arc::new(config))
        });
        let (log2, sessions2) = (log.clone(), sessions.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut tcp, _)) = l.accept().await else { return };
                let (o, log, acceptor, n) = (o.clone(), log2.clone(), acceptor.clone(), sessions2.fetch_add(1, SeqCst));
                tokio::spawn(async move {
                    if o.implicit {
                        let Ok(mut tls) = acceptor.unwrap().accept(tcp).await else { return };
                        tls.write_all(b"220 Stub.\r\n").await.unwrap();
                        talk(tls, &o, &log, n, false).await;
                        return;
                    }
                    tcp.write_all(b"220 Stub.\r\n").await.unwrap();
                    if let Next::Tls(tcp) = talk(tcp, &o, &log, n, acceptor.is_some()).await
                        && let Ok(tls) = acceptor.unwrap().accept(tcp).await
                    {
                        talk(tls, &o, &log, n, false).await;
                    }
                });
            }
        });
        Stub { port, log, sessions, cert }
    }

    /// Answers the questions the prompter gets, one answer each (true: yes), and keeps their texts.
    pub(crate) type Asked = Arc<Mutex<Vec<(String, String)>>>;

    pub(crate) fn answers(yes: Vec<bool>) -> (Prompter, Asked) {
        let (p, rx) = Prompter::new();
        let seen: Asked = Default::default();
        let s = seen.clone();
        std::thread::spawn(move || {
            let mut yes = yes.into_iter();
            while let Ok(req) = rx.recv() {
                let labels = req.extra.yes.as_ref().map(|y| format!("\n<{y}|{}>", req.extra.no.clone().unwrap_or_default())).unwrap_or_default();
                s.lock().unwrap().push((req.title.clone(), req.text.clone() + &labels));
                let _ = req.reply.send(yes.next().unwrap_or(false).then(|| (String::new(), false)));
            }
        });
        (p, seen)
    }

    pub(crate) fn ftp(s: &Stub, tls: FtpTls) -> Ftp {
        Ftp::new("127.0.0.1", s.port, tls, "sotiris", "pw".into()).unwrap()
    }

    #[tokio::test]
    async fn tls_never_falls_back() {
        let s = stub(Opts { refuse_auth: true, ..Default::default() }).await;
        let (p, asked) = answers(vec![true, true]);
        let e = ftp(&s, FtpTls::Explicit).start(&p).await.unwrap_err();
        assert_eq!(e, "this server refused encryption");
        assert_eq!((s.said("USER"), s.said("PASS")), (0, 0), "{:?}", s.log.lock().unwrap());
        assert!(asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn plain_is_asked_about_once() {
        let s = stub(Opts::default()).await;
        // A no sends nothing, and is asked again.
        let (p, asked) = answers(vec![false, true, true]);
        assert_eq!(ftp(&s, FtpTls::None).start(&p).await.unwrap_err(), "cancelled");
        assert_eq!(s.sessions.load(SeqCst), 0);
        // A yes asks before USER, and is kept.
        ftp(&s, FtpTls::None).start(&p).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert!(asked.lock().unwrap()[1].1.contains("unencrypted"));
        // Its own buttons, with the no as the one Enter takes (the page does that for a question that sets labels).
        assert!(asked.lock().unwrap()[1].1.ends_with("<Connect unencrypted|Cancel>"), "{:?}", asked.lock().unwrap()[1]);
        // The second time, nothing.
        ftp(&s, FtpTls::None).start(&p).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert_eq!(s.said("USER"), 2);
    }

    #[tokio::test]
    async fn a_certificate_is_asked_about_kept_and_asked_about_again_when_it_changes() {
        let s = stub(Opts { tls: true, ..Default::default() }).await;
        let fp = crate::vault::hex(&Sha256::digest(&s.cert));
        // No: nothing but the handshake went, no USER.
        let (p, asked) = answers(vec![false]);
        assert_eq!(ftp(&s, FtpTls::Explicit).start(&p).await.unwrap_err(), "the server's certificate isn't trusted");
        assert_eq!(s.said("USER"), 0);
        assert!(asked.lock().unwrap()[0].1.contains(&fp), "its SHA-256 is shown");
        // Yes: it works, and is kept.
        let (p, asked) = answers(vec![true]);
        let f = ftp(&s, FtpTls::Explicit);
        f.start(&p).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), 1);
        assert_eq!(Known::with(|k| k.ftp.get(&format!("127.0.0.1:{}", s.port)).cloned()).unwrap(), Some(fp.clone()));
        assert_eq!(f.pwd().await.unwrap(), "/");
        // Next time, no question.
        let (p, asked) = answers(vec![]);
        ftp(&s, FtpTls::Explicit).start(&p).await.unwrap();
        assert!(asked.lock().unwrap().is_empty());
        // Another certificate under the same name: asked about, with a text saying it changed.
        Known::with(|k| k.ftp.insert(format!("127.0.0.1:{}", s.port), "00".repeat(32))).unwrap();
        let before = s.said("USER");
        let (p, asked) = answers(vec![false]);
        ftp(&s, FtpTls::Explicit).start(&p).await.unwrap_err();
        let (title, text) = asked.lock().unwrap()[0].clone();
        assert!(title.contains("CHANGED") && text.contains("differs") && text.contains(&fp), "{title} {text}");
        assert_eq!(s.said("USER"), before);
    }

    /// `LIST` has no zone; the server's `MDTM` is in UTC, whatever this computer's zone.
    #[tokio::test]
    async fn a_files_time_is_asked_for_in_utc() {
        let s = stub(Opts::default()).await;
        let (p, _) = answers(vec![true]);
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        assert_eq!(f.stat("/one.txt", false).await.unwrap().unwrap().secs, 1_767_614_462);
    }

    #[tokio::test]
    async fn a_refused_login_is_said_once_and_the_password_stays_out() {
        let s = stub(Opts { wrong_password: true, ..Default::default() }).await;
        let (p, _) = answers(vec![true]);
        let f = Ftp::new("127.0.0.1", s.port, FtpTls::None, "sotiris", "s3cr3t-pw".into()).unwrap();
        let e = f.start(&p).await.unwrap_err();
        assert!(f.refused() && !e.contains("s3cr3t-pw"), "{e}");
        assert_eq!(s.said("PASS"), 1);
    }

    #[tokio::test]
    async fn the_data_connection_goes_to_the_control_host_and_a_dropped_one_reconnects_quietly() {
        let s = stub(Opts { drop_first_pwd: true, ..Default::default() }).await;
        let (p, asked) = answers(vec![true]);
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        // The first connection hangs up on PWD: connected to again, without a question.
        assert_eq!(f.pwd().await.unwrap(), "/");
        assert_eq!(s.sessions.load(SeqCst), 2);
        assert_eq!(asked.lock().unwrap().len(), 1);
        // PASV named 10.255.255.1: the listing still came, from where the control connection is.
        let (items, hidden) = f.list("/").await.unwrap();
        assert_eq!((items.len(), hidden, items[0].name.as_str()), (1, 0, "one.txt"));
    }

    #[tokio::test]
    async fn a_name_with_a_line_break_never_reaches_the_server() {
        let s = stub(Opts::default()).await;
        let (p, _) = answers(vec![true]);
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        for e in [f.mkdir("/a\r\nDELE b").await, f.rename("/a", "/b\nc").await, f.remove("/a\0").await, f.rmdir("/\r").await] {
            assert!(e.is_err());
        }
        assert!(f.list("/x\ny").await.is_err() && f.stat("/x\ny", false).await.is_err());
        let sent = s.log.lock().unwrap().clone();
        assert!(!sent.iter().any(|v| matches!(v.as_str(), "MKD" | "RNFR" | "DELE" | "RMD")), "{sent:?}");
    }

    #[tokio::test]
    async fn implicit_tls_says_private_data_too_and_a_no_is_an_error() {
        let s = stub(Opts { tls: true, implicit: true, ..Default::default() }).await;
        let (p, _) = answers(vec![true]);
        let f = ftp(&s, FtpTls::Implicit);
        f.start(&p).await.unwrap();
        let sent: Vec<String> = s.log.lock().unwrap().clone();
        let at = |v: &str| sent.iter().position(|x| x == v).unwrap();
        assert!(at("PBSZ") < at("PROT") && at("PROT") < at("USER"), "{sent:?}");
        let s = stub(Opts { tls: true, implicit: true, refuse_prot: true, ..Default::default() }).await;
        let (p, _) = answers(vec![true]);
        assert_eq!(ftp(&s, FtpTls::Implicit).start(&p).await.unwrap_err(), "this server refused encryption");
        assert_eq!(s.said("USER"), 0);
    }

    #[tokio::test]
    async fn explicit_tls_that_refuses_private_data_never_sends_a_user() {
        let s = stub(Opts { tls: true, refuse_prot: true, ..Default::default() }).await;
        let (p, _) = answers(vec![true]);
        assert_eq!(ftp(&s, FtpTls::Explicit).start(&p).await.unwrap_err(), "this server refused encryption");
        assert_eq!(s.said("USER"), 0);
    }

    #[tokio::test]
    async fn what_is_not_a_job_waits_a_moment_for_a_transfer_and_a_job_waits_its_turn() {
        let hold = Arc::new(tokio::sync::Notify::new());
        let s = stub(Opts { hold: hold.clone(), ..Default::default() }).await;
        let (p, _) = answers(vec![true]);
        let f = Arc::new(ftp(&s, FtpTls::None));
        f.start(&p).await.unwrap();
        let sink: Step = &|_| Ok(());
        let (g, jobs) = (f.clone(), f.clone());
        let transfer = tokio::spawn(async move { g.get("/x", tokio::io::sink(), sink).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        // A listing, a look: told, not left waiting.
        assert_eq!(f.list("/").await.unwrap_err(), BUSY_SAYS);
        assert_eq!(f.stat("/a/b", false).await.unwrap_err(), BUSY_SAYS);
        // A job of the Transfers list queues behind it.
        let job = tokio::spawn(JOB.scope(true, async move { jobs.list("/").await }));
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(!job.is_finished(), "a job keeps waiting");
        hold.notify_one();
        transfer.await.unwrap().unwrap();
        assert_eq!(job.await.unwrap().unwrap().0.len(), 1);
        // And the column lists again by itself once it is over.
        assert_eq!(f.list("/").await.unwrap().0.len(), 1);
    }

    #[tokio::test]
    async fn a_server_that_only_takes_tls_13_is_told_so() {
        let s = stub(Opts { tls: true, tls13_only: true, ..Default::default() }).await;
        let (p, _) = answers(vec![true, true]);
        let e = ftp(&s, FtpTls::Explicit).start(&p).await.unwrap_err();
        assert_eq!(e, "this server only takes TLS 1.3, which FTP in xtermium doesn't use yet");
        assert_eq!(s.said("USER"), 0);
    }

    #[tokio::test]
    async fn a_folder_that_says_no_is_not_nothing_and_a_name_in_another_case_is_taken() {
        let lines = vec!["drwxr-xr-x 2 u g 4096 Jan  1 00:00 Secret".to_string(), "-rw-r--r-- 1 u g 7 Jan  5 12:01 One.TXT".to_string()];
        let s = stub(Opts { list_lines: lines, cwd_refuses: vec!["/secret".into(), "/nothere".into()], ..Default::default() }).await;
        let (p, _) = answers(vec![true]);
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        // A folder you may not enter is an error (an upload there would have been taken for a new file).
        assert!(f.stat("/secret/x", false).await.unwrap_err().contains("can't be opened"));
        // One that isn't in its folder's list isn't there.
        assert_eq!(f.stat("/nothere/x", false).await.unwrap(), None);
        // A name that differs only by case is the file there: asked about, never fresh.
        let found = f.stat("/one.txt", false).await.unwrap().unwrap();
        assert_eq!(found.name, "One.TXT");
    }

    #[tokio::test]
    async fn finding_links_fails_closed() {
        // MLSD names no links; LIST says no.
        let s = stub(Opts { mlst: true, list_fails: true, ..Default::default() }).await;
        let (p, _) = answers(vec![true; 3]);
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        assert!(f.list("/").await.is_ok(), "browsing needs no links told");
        assert_eq!(f.walk("/").await.unwrap_err(), "No listing.", "a walk that can't find the links stops");
        // LIST answers, but a line of it can't be read.
        let s = stub(Opts { mlst: true, list_lines: vec!["-rw-r--r-- 1 u g 7 Jan  5 12:01 m.txt".into(), "what is this".into()], ..Default::default() }).await;
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        assert!(f.walk("/").await.unwrap_err().contains("what is a link can't be told"));
        // All readable: fine.
        let s = stub(Opts { mlst: true, list_lines: vec!["lrwxrwxrwx 1 u g 2 Jan  5 12:01 m.txt -> /x".into()], ..Default::default() }).await;
        let f = ftp(&s, FtpTls::None);
        f.start(&p).await.unwrap();
        let items = f.walk("/").await.unwrap();
        assert!(items[0].link && !items[0].dir, "MLSD said file; LIST said link");
    }
}
