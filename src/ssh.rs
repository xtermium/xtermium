use crate::config::{self, Endpoint, Tunnel, TunnelKind};
use crate::prompt::Prompter;
use crate::shield::Secret;
use crate::{certs, fido};
use anyhow::{Context, Result, anyhow, bail};
use russh::client::{self, AuthResult, Handle};
use russh::keys::{
    self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
    agent::{AgentIdentity, client::AgentClient},
};
use russh::{ChannelMsg, MethodKind, Preferred, cipher, compression, kex, mac};
use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedReceiver;

pub struct Client {
    host: String,
    port: u16,
    prompt: Prompter,
    /// Where to send connections the server opens for a remote (-R) forward.
    forward_to: Option<(String, u16, Arc<Traffic>)>,
    /// Agent forwarding was asked for: only then are the server's agent channels accepted.
    agent: bool,
    /// Where to note what was negotiated (the status bar), for an interactive session.
    link: Option<Arc<Mutex<Link>>>,
    /// Set when the server says it is Windows' OpenSSH, whose shell is cmd.exe or PowerShell.
    windows: Arc<std::sync::atomic::AtomicBool>,
}

/// An SSH tab's connection, for the status bar.
#[derive(Clone, Default, serde::Serialize)]
pub struct Link {
    pub cipher: String,
    pub kex: String,
    pub host_key: String,
    pub compression: bool,
    /// The last ping's round trip in milliseconds; None until one came back.
    pub rtt_ms: Option<u32>,
    /// When the status bar last asked: only then is the round trip kept fresh (`shell`).
    #[serde(skip)]
    pub asked: Option<std::time::Instant>,
    /// What the server calls itself (`SSH-2.0-…`): says whether it's asked for its numbers.
    #[serde(skip)]
    pub server: Vec<u8>,
    /// What the server said before the login, until the terminal shows it.
    #[serde(skip)]
    pub banner: String,
    /// The server's CPU, memory and disk, while the status bar shows them (stats.rs).
    pub stats: Option<crate::stats::Stats>,
    /// Seconds between samples, and when the status bar last asked for them.
    #[serde(skip)]
    pub watched: Option<(u32, std::time::Instant)>,
    /// Wakes stats.rs when `watched` changes.
    #[serde(skip)]
    pub wake: Arc<tokio::sync::Notify>,
    /// The tab's ports opened here (ports.rs); the same through a restart.
    #[serde(skip)]
    pub ports: Arc<crate::ports::Forwards>,
}

impl Link {
    /// The status bar asks for the server's numbers every `secs` seconds, or (None) no longer.
    pub fn watch(&mut self, secs: Option<u32>) {
        self.watched = secs.map(|s| (s.clamp(1, 60), std::time::Instant::now()));
        // Every time: a bar that's shown again asks for the same seconds as the one that went away.
        self.wake.notify_one();
    }
}

/// Aborts a background task when dropped (the session ended, however it ended).
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl client::Handler for Client {
    type Error = anyhow::Error;

    async fn kex_done(&mut self, _: Option<&[u8]>, names: &russh::Names, session: &mut client::Session) -> Result<()> {
        self.windows.store(
            session.remote_sshid().starts_with(b"SSH-2.0-OpenSSH_for_Windows"),
            std::sync::atomic::Ordering::Relaxed,
        );
        if let Some(link) = &self.link {
            let mut l = link.lock().unwrap();
            l.server = session.remote_sshid().to_vec();
            l.cipher = names.client_cipher.as_ref().to_string();
            l.kex = names.kex.as_ref().to_string();
            l.host_key = names.key.to_string();
            l.compression = !matches!(names.client_compression, compression::Compression::None);
        }
        Ok(())
    }

    /// What the server says before the login (its owner's notice): shown in the terminal, as text alone.
    async fn auth_banner(&mut self, banner: &str, _: &mut client::Session) -> Result<()> {
        if let Some(link) = &self.link {
            let said: String =
                banner.chars().filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).take(8192).collect();
            link.lock().unwrap().banner = said.trim_end().replace('\n', "\r\n");
        }
        Ok(())
    }

    async fn check_server_key(&mut self, shown: &PublicKeyOrCertificate) -> Result<bool> {
        let id = format!("{}:{}", self.host, self.port);
        // A certificate is asked for only where a trusted authority covers the host
        // (`client_config`). One that holds up vouches for the host. One that doesn't leaves the
        // key inside it, which the server has just proved it holds: judged as any bare key, and
        // the question says what's wrong with the certificate.
        let vouched = shown.certificate().map(|c| certs::check_host(c, &self.host));
        let key = &shown.public_key();
        // `algorithm base64`, as in an OpenSSH known_hosts line.
        let line = key.to_openssh()?;
        let presented = line.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        match config::Known::with(|k| k.ssh.get(&id).cloned())? {
            Some(known) if known == presented => Ok(true),
            None if vouched == Some(Ok(())) => Ok(true),
            // A key that changed is asked about, both fingerprints shown: a reinstalled server
            // is the common case, an attack the one to look for. No is the old refusal.
            Some(known) => {
                let old = PublicKey::from_openssh(&known).map_or_else(|_| "unreadable".into(), |k| k.fingerprint(HashAlg::Sha256).to_string());
                let note = match &vouched {
                    Some(Ok(())) => "\n\nThe new key has a certificate from an authority you trust.".into(),
                    Some(Err(why)) => format!("\n\n{why}"),
                    None => String::new(),
                };
                let msg = format!(
                    "The key of {id} differs from the one you trusted before.\nThis may be an attack (a man-in-the-middle), or the server was reinstalled.\n\n\
                     Trusted before, fingerprint:\n{old}\nPresented now, {} key fingerprint:\n{}{note}\n\nTrust the new key and forget the old one?",
                    key.algorithm(),
                    key.fingerprint(HashAlg::Sha256)
                );
                if !self.prompt.confirm("SSH host key CHANGED", msg).await {
                    bail!("HOST KEY CHANGED for {id}. Possible man-in-the-middle. The new key was not trusted.");
                }
                // A vouched host needs no key of its own remembered: its next one is the authority's word too.
                config::Known::with(|k| if vouched == Some(Ok(())) { k.ssh.remove(&id) } else { k.ssh.insert(id, presented) })?;
                Ok(true)
            }
            None => {
                let fp = key.fingerprint(HashAlg::Sha256);
                let note = vouched.and_then(Result::err).map(|why| format!("\n\n{why}")).unwrap_or_default();
                let msg = format!(
                    "Unknown host {id}\n{} key fingerprint:\n{fp}{note}\n\nTrust this host and remember its key?",
                    key.algorithm()
                );
                if self.prompt.confirm("Unknown host key", msg).await {
                    config::Known::with(|k| k.ssh.insert(id, presented))?;
                    Ok(true)
                } else {
                    // Our own words, not russh's `Ok(false)`: `refused` reads them.
                    bail!("The host key of {id} was not trusted.");
                }
            }
        }
    }

    /// The server opened a channel to our agent (agent forwarding): pipe it to the local one.
    /// Refused unless this connection asked for forwarding.
    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<()> {
        if !self.agent {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        reply.accept().await;
        tokio::spawn(async move {
            // No local agent: the channel closes, and the server's request fails.
            if let Some(mut agent) = local_agent().await {
                let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut agent).await;
            }
        });
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _addr: &str,
        _port: u32,
        _orig_addr: &str,
        _orig_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        let Some((host, port, traffic)) = self.forward_to.clone() else { return Ok(()) };
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(tcp) = TcpStream::connect((host.as_str(), port)).await {
                pump(channel.into_stream(), tcp, &traffic).await;
            }
        });
        Ok(())
    }
}

/// An authenticated connection. Keeps the jump-host connection alive with it.
pub struct Conn {
    pub handle: Handle<Client>,
    _jump: Option<Handle<Client>>,
    /// Set once the server had no room for another channel: the status bar's numbers (stats.rs),
    /// which hold a receiver while their channel is open, give it up for good.
    pub crowded: tokio::sync::watch::Sender<bool>,
    windows: Arc<std::sync::atomic::AtomicBool>,
}

impl Conn {
    /// A session channel. A server that refuses one (`MaxSessions`) may be full because of the
    /// status bar's numbers: they close theirs, and it's asked again.
    pub async fn session(&self) -> Result<russh::Channel<client::Msg>, russh::Error> {
        let mut answer = self.handle.channel_open_session().await;
        // More than once: OpenSSH may read the next request before it has let go of the closed one.
        for wait in [0, 100, 500] {
            let numbers = self.crowded.receiver_count() > 0 || *self.crowded.borrow();
            if !numbers || !matches!(answer, Err(russh::Error::ChannelOpenFailure(_))) {
                break;
            }
            self.crowded.send_replace(true);
            self.crowded.closed().await;
            tokio::time::sleep(Duration::from_millis(wait)).await;
            answer = self.handle.channel_open_session().await;
        }
        answer
    }
}

/// The servers this run may use old encryption with, `host:port`: asked about each time xtermium starts.
static OLD: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());
/// Diffie-Hellman with SHA-1, best first: old switches and appliances speak nothing else.
const SHA1_KEX: [kex::Name; 3] = [kex::DH_G14_SHA1, kex::DH_GEX_SHA1, kex::DH_G1_SHA1];

/// Whether a connection failed only because the server has nothing newer than SHA-1 for the key exchange or
/// for checking what arrives, than CBC ciphers, or than a DSA host key.
fn wants_old(e: &anyhow::Error) -> bool {
    use russh::AlgorithmKind as Of;
    e.chain().any(|c| match c.downcast_ref() {
        Some(russh::Error::NoCommonAlgo { kind, theirs, .. }) => theirs.iter().any(|t| match kind {
            Of::Kex => SHA1_KEX.iter().any(|k| k.as_ref() == t),
            Of::Mac => t == mac::HMAC_SHA1.as_ref(),
            Of::Key => t == "ssh-dss",
            Of::Cipher => t.ends_with("-cbc") && CIPHERS.contains(&t.as_str()),
            _ => false,
        }),
        _ => false,
    })
}

/// Connects and logs in. A server that has only old key exchanges is asked about first: whoever records
/// such a connection and has great means may one day read it.
pub async fn connect(
    target: &Endpoint,
    jump: Option<&Endpoint>,
    opts: &Options,
    prompt: &Prompter,
    forward_to: Option<(String, u16, Arc<Traffic>)>,
) -> Result<Conn> {
    // Neither the trusted server keys nor a password can be had then.
    crate::seal::check()?;
    // Once for each of the two servers there may be.
    for _ in 0..2 {
        let e = match connect_once(target, jump, opts, prompt, forward_to.clone()).await {
            Err(e) if wants_old(&e) => e,
            r => return r,
        };
        let at = jump.filter(|_| format!("{e:#}").starts_with("jump host")).unwrap_or(target);
        let id = format!("{}:{}", at.host, at.port);
        let ask = format!(
            "{id} offers only old encryption (SHA-1, ciphers in CBC mode or DSA keys), which is weak today. Old switches and appliances do.\n\nConnect anyway? xtermium asks again after a restart."
        );
        if !prompt.confirm_with("Old encryption", ask, "Connect anyway", "Cancel").await {
            bail!("cancelled: {id} offers only old encryption");
        }
        OLD.lock().unwrap().insert(id);
    }
    connect_once(target, jump, opts, prompt, forward_to).await
}

async fn connect_once(
    target: &Endpoint,
    jump: Option<&Endpoint>,
    opts: &Options,
    prompt: &Prompter,
    forward_to: Option<(String, u16, Arc<Traffic>)>,
) -> Result<Conn> {
    let cfg = Arc::new(client_config(opts, target));
    let client =
        Client { host: target.host.clone(), port: target.port, prompt: prompt.clone(), forward_to, agent: opts.agent, link: opts.link.clone(), windows: Default::default() };
    let windows = client.windows.clone();
    let (mut handle, jump) = match jump {
        None => {
            let tcp = dial(&target.host, target.port).await?;
            let h = client::connect_stream(cfg, tcp, client).await.with_context(|| format!("connecting to {}", target.label()))?;
            (h, None)
        }
        Some(j) => {
            let jh = connect_auth(j, Arc::new(client_config(opts, j)), prompt).await.with_context(|| format!("jump host {}", j.label()))?;
            let ch = jh.channel_open_direct_tcpip(target.host.clone(), target.port as u32, "127.0.0.1", 0).await?;
            let h = client::connect_stream(cfg, ch.into_stream(), client).await?;
            (h, Some(jh))
        }
    };
    authenticate(&mut handle, target, prompt).await?;
    Ok(Conn { handle, _jump: jump, crowded: Default::default(), windows })
}

async fn connect_auth(ep: &Endpoint, cfg: Arc<client::Config>, prompt: &Prompter) -> Result<Handle<Client>> {
    let client = Client {
        host: ep.host.clone(),
        port: ep.port,
        prompt: prompt.clone(),
        forward_to: None,
        agent: false,
        link: None,
        windows: Default::default(),
    };
    let mut h = client::connect_stream(cfg, dial(&ep.host, ep.port).await?, client).await?;
    authenticate(&mut h, ep, prompt).await?;
    Ok(h)
}

/// The TCP connection under an SSH one, given up after 15 s as telnet's and VNC's are (the OS
/// waits 21 s on Windows, two minutes on Linux). Only the TCP part: the handshake after it waits
/// as long as it takes to answer a new host key's prompt.
async fn dial(host: &str, port: u16) -> Result<TcpStream> {
    let tcp = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect((host, port)))
        .await
        .map_err(|_| anyhow!("{host}:{port} didn't answer within 15 s"))?
        .with_context(|| format!("connecting to {host}:{port}"))?;
    tcp.set_nodelay(true)?; // client_config's `nodelay`, which only russh's own connect applies
    Ok(tcp)
}

/// The ciphers xtermium offers, best first: authenticated (AEAD) ones with 256-bit keys, which
/// keep 128-bit security against quantum computers, then AES-128-GCM, then CTR modes (every
/// server since OpenSSH 5.2). CBC is only for old network gear and isn't offered unless chosen.
/// AES-256-GCM leads ChaCha20-Poly1305 for speed on CPUs with AES instructions (488 against
/// 312 MB/s here; AES-128-GCM 896, CTR about 390: `bench_ciphers`); ChaCha20 is the faster one
/// without them, and is OpenSSH's own first choice.
pub const CIPHERS: [&str; 10] = [
    "aes256-gcm@openssh.com",
    "chacha20-poly1305@openssh.com",
    "aes128-gcm@openssh.com",
    "aes256-ctr",
    "aes192-ctr",
    "aes128-ctr",
    "aes256-cbc",
    "aes192-cbc",
    "aes128-cbc",
    "3des-cbc",
];

/// What's offered unless changed: everything but CBC.
pub fn default_ciphers() -> Vec<String> {
    CIPHERS.iter().filter(|c| !c.ends_with("-cbc")).map(|c| c.to_string()).collect()
}

/// How a connection is set up: ciphers to offer (best first), seconds between keepalives (0 for
/// none) and zlib compression.
#[derive(Clone)]
pub struct Options {
    pub ciphers: Vec<String>,
    pub keepalive: u32,
    pub compression: bool,
    /// Agent forwarding: the server may open channels to this computer's SSH agent.
    pub agent: bool,
    /// Where an interactive session notes what was negotiated (shell() sets it).
    pub link: Option<Arc<Mutex<Link>>>,
    /// Carries other programs' traffic (tunnels, gateways): see `carrier`.
    pub carrier: bool,
}

impl Options {
    /// A session's own choices, else Settings > Defaults; tunnels take the defaults.
    pub fn of(ssh: Option<&config::Ssh>) -> Self {
        let d = DEFAULTS.lock().unwrap().clone().unwrap_or_default();
        Options {
            ciphers: ssh.map(|s| s.ciphers.clone()).filter(|c| !c.is_empty()).unwrap_or(d.ciphers),
            keepalive: ssh.and_then(|s| s.keepalive).unwrap_or(d.keepalive),
            compression: ssh.and_then(|s| s.compression).unwrap_or(d.compression),
            agent: ssh.is_some_and(|s| s.agent_forward),
            link: None,
            carrier: false,
        }
    }

    /// For tunnels and gateways: a wide window, so one connection fills a gigabit link even far
    /// away (2 MB, russh's default, tops out near 500 Mbit/s at 30 ms), and keepalives often
    /// enough that a mobile link that went quiet is noticed, and reconnected, within a minute.
    pub fn carrier() -> Self {
        Options { carrier: true, ..Self::of(None) }
    }
}

/// russh's own list, with the big Diffie-Hellman groups it stopped offering in 0.67 (a cost to busy
/// servers, not to us) back ahead of group 14: some network gear speaks nothing else.
fn key_exchanges(id: &str) -> Vec<kex::Name> {
    let mut all = Preferred::DEFAULT.kex.to_vec();
    let at = all.iter().position(|k| *k == kex::DH_G14_SHA256).unwrap_or(all.len());
    all.splice(at..at, [kex::DH_G18_SHA512, kex::DH_G17_SHA512, kex::DH_G16_SHA512, kex::DH_G15_SHA512]);
    // The NIST curves, which ssh offers too, last: for a server that has nothing else of ours.
    all.extend([kex::ECDH_SHA2_NISTP256, kex::ECDH_SHA2_NISTP384, kex::ECDH_SHA2_NISTP521]);
    if OLD.lock().unwrap().contains(id) {
        all.extend(SHA1_KEX);
    }
    all
}

fn client_config(o: &Options, to: &Endpoint) -> client::Config {
    let mut ciphers: Vec<cipher::Name> = o
        .ciphers
        .iter()
        .filter(|c| CIPHERS.contains(&c.as_str()))
        .filter_map(|c| cipher::Name::try_from(c.as_str()).ok())
        .collect();
    if ciphers.is_empty() {
        ciphers = default_ciphers().iter().filter_map(|c| cipher::Name::try_from(c.as_str()).ok()).collect();
    }
    let id = format!("{}:{}", to.host, to.port);
    let mut macs = Preferred::DEFAULT.mac.to_vec();
    if OLD.lock().unwrap().contains(&id) {
        macs.push(mac::HMAC_SHA1);
        for c in CIPHERS.iter().filter(|c| c.ends_with("-cbc")).filter_map(|c| cipher::Name::try_from(*c).ok()) {
            if !ciphers.contains(&c) {
                ciphers.push(c);
            }
        }
    }
    // zlib@openssh.com starts after login, so passwords never pass through the compressor.
    let compression = if o.compression {
        vec![compression::ZLIB_LEGACY, compression::ZLIB, compression::NONE]
    } else {
        vec![compression::NONE]
    };
    // Carriers send keepalives at least every 15 s, even with them off in Settings.
    let keepalive = if o.carrier { if o.keepalive == 0 { 15 } else { o.keepalive.min(15) } } else { o.keepalive };
    let mut c = client::Config::default();
    // The fourth in a row without an answer drops the connection, so a dead link shows in a minute or two,
    // not hours: carriers, every 15 s, within a minute.
    c.keepalive_interval = (keepalive > 0).then(|| Duration::from_secs(keepalive.into()));
    c.keepalive_max = 3;
    c.nodelay = true;
    // 16 MB in flight per channel: about 4 Gbit/s at 30 ms. Memory only fills if the local
    // side reads slower than the link brings data.
    c.window_size = if o.carrier { 16 << 20 } else { 2 << 20 };
    c.channel_buffer_size = if o.carrier { 512 } else { 100 };
    // The kind of host key already trusted is asked for first, as ssh does: a server that has
    // since gained another kind would otherwise show that one, and look like a changed key.
    let mut host_keys = Preferred::DEFAULT.key.to_vec();
    if OLD.lock().unwrap().contains(&id) {
        host_keys.push(keys::Algorithm::Dsa);
    }
    if let Ok(Some(known)) = config::Known::with(|k| k.ssh.get(&id).cloned()) {
        let kind = known.split(' ').next().unwrap_or_default();
        host_keys.sort_by_key(|a| !certs::of_kind(a, kind));
    }
    c.preferred = Preferred {
        key: Cow::Owned(host_keys),
        cipher: Cow::Owned(ciphers),
        mac: Cow::Owned(macs),
        compression: Cow::Owned(compression),
        kex: Cow::Owned(key_exchanges(&id)),
        host_key_certificates: Cow::Owned(certs::host_algorithms(&to.host, &id)),
        ..Preferred::DEFAULT
    };
    c
}

/// Settings > Defaults: used when a session leaves these empty.
#[derive(Clone, Default)]
pub struct Defaults {
    pub user: String,
    pub key: String,
    pub password: Secret,
    pub ciphers: Vec<String>,
    pub keepalive: u32,
    pub compression: bool,
}

static DEFAULTS: Mutex<Option<Defaults>> = Mutex::new(None);

pub fn set_defaults(d: Defaults) {
    *DEFAULTS.lock().unwrap() = Some(d);
}

/// What a login has come to so far.
#[derive(Default)]
struct Login {
    /// Why a certificate or a security key wasn't used, a sentence each: shown with the password
    /// question and in the error, which would otherwise only say the login failed.
    notes: Vec<String>,
    /// A security key was asked for its touch.
    touched: bool,
    /// A key was accepted, and the server wants something more.
    more: bool,
    /// Keys and passwords the server turned down.
    refused: u32,
}

impl Login {
    fn error(&self, what: &str) -> anyhow::Error {
        if self.notes.is_empty() { anyhow!("{what}") } else { anyhow!("{what}. {}", self.notes.join(" ")) }
    }
}

/// What a login says that the server ended.
const HUNG_UP: &str = "the server closed the connection";

/// Logs in. Once a security key was asked for its touch, a connection that breaks counts as a
/// refused login: trying again by itself (`reconnect`, a tab's) would ask for touch after touch.
async fn authenticate(h: &mut Handle<Client>, ep: &Endpoint, prompt: &Prompter) -> Result<()> {
    let mut login = Login::default();
    match log_in(h, ep, prompt, &mut login).await {
        Err(e) if login.touched && !refused(&e) => Err(e.context("authentication failed")),
        // It hung up on us after its own number of tries, as sshd does.
        Err(e) if login.refused > 0 && h.is_closed() && !refused(&e) => {
            let what = format!("authentication failed: {HUNG_UP} after {} tries", login.refused);
            Err(login.error(&what))
        }
        r => r,
    }
}

/// agent -> key file (the session's; else the default plus ~/.ssh keys) -> remembered password ->
/// default password -> prompted password / keyboard-interactive. A key's certificate goes before
/// the key itself.
async fn log_in(h: &mut Handle<Client>, ep: &Endpoint, prompt: &Prompter, login: &mut Login) -> Result<()> {
    let d = DEFAULTS.lock().unwrap().clone().unwrap_or_default();
    let user = match (ep.user.is_empty(), d.user.is_empty()) {
        (false, _) => ep.user.clone(),
        (true, false) => d.user.clone(),
        (true, true) => {
            prompt.ask("Login", format!("Login as ({}):", ep.host), false).await.ok_or_else(|| anyhow!("cancelled"))?.0
        }
    };
    // What the server takes, asked first as ssh does: it costs none of its tries there.
    let keys_only = match h.authenticate_none(&user).await? {
        AuthResult::Success => return Ok(()),
        // Empty is also what a dropped connection gives.
        AuthResult::Failure { remaining_methods: m, .. } => {
            !m.is_empty() && !m.contains(&MethodKind::Password) && !m.contains(&MethodKind::KeyboardInteractive)
        }
    };
    let rsa_hash = h.best_supported_rsa_hash().await?.flatten();

    if try_agent(h, &user, rsa_hash, prompt, login).await {
        return Ok(());
    }

    // The session's own key; one that isn't on this computer is passed over (the terminal said so,
    // `missing_keys`) for the usual ones and the password, rather than ending the session.
    let own = (!ep.key.is_empty()).then(|| crate::paths::local(ep.key.here())).filter(|p| p.exists());
    let keys: Vec<std::path::PathBuf> = match &own {
        Some(p) => vec![p.clone()],
        None => {
            let ssh = crate::sshkeys::dir().unwrap_or_default();
            let default = (!d.key.is_empty()).then(|| crate::paths::local(&d.key));
            // The post-quantum key Settings › SSH keys makes by default comes first; a server that refuses it
            // costs one round trip before the classical ones.
            // Security keys come last, as they want a touch.
            let usual = ["id_mldsa44_ed25519", "id_ed25519", "id_ecdsa", "id_rsa", "id_ed25519_sk", "id_ecdsa_sk"].iter().map(|k| ssh.join(k));
            default.into_iter().chain(usual).filter(|p| p.exists()).collect()
        }
    };
    for path in keys {
        let key = match keys::load_secret_key(&path, None) {
            Ok(k) => k,
            Err(keys::Error::KeyIsEncrypted) => {
                // Three tries, as ssh gives; then the next key and the password, as after Cancel.
                let (mut opened, mut again) = (None, "");
                for n in 1..=3 {
                    let text = format!("{again}Passphrase for {}:", path.display());
                    let Some((pass, _)) = prompt.ask("Key passphrase", text, true).await else { break };
                    let pass = zeroize::Zeroizing::new(pass);
                    match keys::load_secret_key(&path, Some(&pass)) {
                        Ok(k) => {
                            opened = Some(k);
                            break;
                        }
                        Err(e) if n == 3 => {
                            login.notes.push(format!("The passphrase didn't open the key {}: {e}.", path.display()))
                        }
                        Err(_) => again = "That passphrase didn't open the key.\n",
                    }
                }
                let Some(k) = opened else { continue };
                k
            }
            Err(e) => {
                if own.is_some() {
                    return Err(e).with_context(|| format!("loading key {}", path.display()));
                }
                continue;
            }
        };
        if key_auth(h, &user, &path, key, rsa_hash, prompt, login).await? {
            return Ok(());
        }
    }

    // No password can work, so none is asked for, and a saved one isn't forgotten as wrong. A key
    // that was taken changes what the server takes next.
    if keys_only && !login.more {
        return Err(login.error("authentication failed: the server takes keys only"));
    }

    let id = format!("{user}@{}:{}", ep.host, ep.port);
    let mut stored = crate::config::login(&id)?;
    let mut default = Some(d.password).filter(|p| !p.is_empty());
    // A key was taken and more is wanted, as a rule a one-time code: the server's own questions come
    // first, or the person would be asked for a password that nobody wants.
    if login.more {
        let known = ep.password.clone().or_else(|| stored.clone()).or_else(|| default.clone());
        if interactive(h, &user, ep, known, false, prompt).await? == Took::In {
            return Ok(());
        }
    }
    // A shared login's password (Credentials) comes before a saved one and asking.
    if let Some(p) = &ep.password
        && password_auth(h, &user, ep, p, prompt).await? == Took::In
    {
        return Ok(());
    }
    for _ in 0..4 {
        let (pass, remember, from_store) = match (stored.take(), default.take()) {
            (Some(p), d) => {
                default = d;
                (p, false, true)
            }
            (None, Some(p)) => (p, false, false),
            (None, None) => {
                let notes: String = login.notes.iter().map(|n| format!("{n}\n")).collect();
                match prompt.ask("Password", format!("{notes}Password for {user}@{}:", ep.host), true).await {
                    Some((p, r)) => (p.into(), r, false),
                    None => return Err(login.error("cancelled")),
                }
            }
        };
        let took = password_auth(h, &user, ep, &pass, prompt).await?;
        if took == Took::In {
            if remember {
                let _ = crate::config::remember(&id, pass);
            }
            return Ok(());
        }
        login.refused += 1;
        // Where a code was asked for too, that may be what was wrong: the password stays.
        if from_store && took == Took::Refused {
            crate::config::forget(&id);
        }
    }
    Err(login.error("authentication failed"))
}

/// Offers the key in the file `path`: with the certificate beside it, then by itself, as ssh does.
/// A security key's is signed for by touching it (fido.rs).
async fn key_auth(
    h: &mut Handle<Client>,
    user: &str,
    path: &std::path::Path,
    key: PrivateKey,
    rsa_hash: Option<HashAlg>,
    prompt: &Prompter,
    login: &mut Login,
) -> Result<bool> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut offers = vec![None];
    match certs::of_key(path, key.public_key().key_data()) {
        Some(Ok(cert)) => offers.insert(0, Some(cert)),
        Some(Err(why)) => login.notes.push(why),
        None => {}
    }
    let key = Arc::new(key);
    for cert in offers {
        let r = if fido::is_sk(&key.algorithm()) {
            let id = cert.clone().map_or_else(|| key.public_key().clone().into(), AgentIdentity::from);
            let mut signer = fido::FileKey { key: &key, name: &name, prompt, touched: &mut login.touched };
            match fido::offer(h, user, id, None, &mut signer).await {
                Ok(r) => r,
                // Not asked again for the bare key: no touch came for this one.
                Err(e) => {
                    login.notes.push(format!("The security key of {name} wasn't used: {e:#}."));
                    return Ok(false);
                }
            }
        } else {
            let key = PrivateKeyWithHashAlg::new(key.clone(), rsa_hash);
            match cert.clone() {
                Some(c) => h.authenticate_openssh_cert(user, key, c).await?,
                None => h.authenticate_publickey(user, key).await?,
            }
        };
        match (r, cert) {
            (AuthResult::Success, _) => return Ok(true),
            // Accepted, and the server wants something more (a password): the next steps give it.
            (AuthResult::Failure { partial_success: true, .. }, _) => {
                login.more = true;
                return Ok(false);
            }
            (_, Some(c)) => login.notes.push(certs::refused(&name, &c, user)),
            _ => login.refused += 1,
        }
    }
    Ok(false)
}

/// Warnings for the terminal, one line each: the session's key files (its own, its jump host's)
/// that aren't on this computer, as `crate::paths::local` finds them. Connecting goes on with
/// the usual keys and the password.
pub fn missing_keys(ssh: &config::Ssh) -> String {
    let mut out = String::new();
    for ep in std::iter::once(&ssh.target).chain(ssh.jump.as_ref()) {
        let path = crate::paths::local(ep.key.here());
        if !ep.key.is_empty() && !path.exists() {
            out += &format!(
                "\x1b[33mThe key file {} isn't on this computer: trying your usual keys and the password. Edit the session to point at the key.\x1b[0m\r\n",
                path.display()
            );
        }
    }
    out
}

/// What came of a password.
#[derive(PartialEq, Debug)]
enum Took {
    In,
    Refused,
    /// The login failed, but the password was taken, or more than it was asked for (a code): it may
    /// well be right.
    Unsure,
}

/// Tries `pass`: as a password, then for the server's own questions.
async fn password_auth(
    h: &mut Handle<Client>,
    user: &str,
    ep: &Endpoint,
    pass: &Secret,
    prompt: &Prompter,
) -> Result<Took> {
    // (As a String of its own, which russh takes: nothing here holds it while the server thinks.)
    let taken = match h.authenticate_password(user, pass.open()?.to_string()).await? {
        AuthResult::Success => return Ok(Took::In),
        AuthResult::Failure { partial_success, .. } => partial_success,
    };
    interactive(h, user, ep, Some(pass.clone()), taken, prompt).await
}

/// Whether a server's question is for a one-time code, not the password.
/// ponytail: by the English words PAM modules use; the password still goes to one in another language
/// that comes before the password's own question.
fn wants_code(question: &str) -> bool {
    let q = question.to_lowercase();
    ["code", "otp", "token", "verification"].iter().any(|w| q.contains(w))
}

/// Keyboard-interactive: the server's own questions. The first hidden one that isn't for a code gets
/// the password (asked for if there is none), unless the server has `taken` it already; the person
/// answers every other, in the server's words, hidden unless the server says to show it.
async fn interactive(
    h: &mut Handle<Client>,
    user: &str,
    ep: &Endpoint,
    mut pass: Option<Secret>,
    taken: bool,
    prompt: &Prompter,
) -> Result<Took> {
    use client::KeyboardInteractiveAuthResponse as K;
    let (mut given, mut unsure, mut keep) = (taken, taken, None::<Secret>);
    let mut resp = h.authenticate_keyboard_interactive_start(user, None).await?;
    for _ in 0..10 {
        let (name, instructions, prompts) = match resp {
            K::Success => {
                if let Some(p) = keep {
                    let _ = crate::config::remember(&format!("{user}@{}:{}", ep.host, ep.port), p);
                }
                return Ok(Took::In);
            }
            K::Failure { .. } => break,
            K::InfoRequest { name, instructions, prompts } => (name, instructions, prompts),
        };
        let mut answers = vec![];
        for q in prompts {
            if !q.echo && !given && !wants_code(&q.prompt) {
                given = true;
                if pass.is_none() {
                    let (p, remember) = prompt.ask("Password", format!("Password for {user}@{}:", ep.host), true).await.ok_or_else(|| anyhow!("cancelled"))?;
                    let p = Secret::from(p);
                    keep = remember.then(|| p.clone());
                    pass = Some(p);
                }
                answers.extend(pass.as_ref().map(|p| p.open()).transpose()?.map(|p| p.to_string()));
                continue;
            }
            unsure = true;
            let lines = [format!("{user}@{} asks:", ep.host), name.clone(), instructions.clone(), q.prompt];
            let text = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
            answers.push(prompt.ask("The server asks", text, !q.echo).await.ok_or_else(|| anyhow!("cancelled"))?.0);
        }
        resp = h.authenticate_keyboard_interactive_respond(answers).await?;
    }
    Ok(if unsure { Took::Unsure } else { Took::Refused })
}

/// The local SSH agent that holds keys, as a raw stream: SSH_AUTH_SOCK on Unix; on Windows
/// the OpenSSH agent service, else Pageant.
async fn local_agent() -> Option<Box<dyn keys::agent::client::AgentStream + Send + Unpin>> {
    #[cfg(unix)]
    {
        AgentClient::connect_env().await.ok().map(|a| a.into_inner())
    }
    #[cfg(windows)]
    {
        if let Ok(mut a) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await
            && a.request_identities().await.is_ok_and(|ids| !ids.is_empty())
        {
            return Some(a.into_inner());
        }
        AgentClient::connect_pageant().await.ok().map(|a| a.into_inner())
    }
}

async fn try_agent(h: &mut Handle<Client>, user: &str, rsa_hash: Option<HashAlg>, prompt: &Prompter, login: &mut Login) -> bool {
    #[cfg(unix)]
    if let Ok(a) = AgentClient::connect_env().await {
        return agent_auth(h, user, rsa_hash, a, prompt, login).await;
    }
    #[cfg(windows)]
    {
        if let Ok(a) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await
            && agent_auth(h, user, rsa_hash, a, prompt, login).await
        {
            return true;
        }
        if let Ok(a) = AgentClient::connect_pageant().await {
            return agent_auth(h, user, rsa_hash, a, prompt, login).await;
        }
    }
    false
}

/// Offers what the agent holds: certificates first, then bare keys, a security key's among them.
async fn agent_auth<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    h: &mut Handle<Client>,
    user: &str,
    rsa_hash: Option<HashAlg>,
    mut agent: AgentClient<S>,
    prompt: &Prompter,
    login: &mut Login,
) -> bool {
    let Ok(mut ids) = agent.request_identities().await else { return false };
    ids.sort_by_key(|id| matches!(id, AgentIdentity::PublicKey { .. }));
    for id in ids {
        let name = format!("{} in your SSH agent", if id.comment().is_empty() { "a key" } else { id.comment() });
        let algorithm = id.public_key().algorithm();
        let hash = if algorithm.clone().is_rsa() { rsa_hash } else { None };
        let cert = match &id {
            AgentIdentity::Certificate { certificate, .. } => Some(certificate.clone()),
            AgentIdentity::PublicKey { .. } => None,
        };
        if let Some(c) = &cert
            && let Some(p) = certs::problem(c, None)
        {
            login.notes.push(certs::unused(&name, Some(c), p));
            continue;
        }
        let mut signer = fido::AgentKey { agent: &mut agent, name: &name, prompt, touched: &mut login.touched };
        let r = fido::offer(h, user, id, hash, &mut signer).await;
        match (r, cert) {
            (Ok(AuthResult::Success), _) => return true,
            (Ok(AuthResult::Failure { partial_success: true, .. }), _) => login.more = true,
            (Ok(_), Some(c)) => login.notes.push(certs::refused(&name, &c, user)),
            (Ok(_), None) => login.refused += 1,
            // Its answer may still come, so the agent can't be asked anything else.
            (Err(e), _) if fido::is_sk(&algorithm) => {
                login.notes.push(format!("The security key of {name} wasn't used: {e:#}."));
                return false;
            }
            _ => {}
        }
    }
    false
}

/// The connection dropped after it was up (not a failed connect or login): worth reconnecting.
#[derive(Debug)]
pub struct Lost;

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("connection lost")
    }
}

impl std::error::Error for Lost {}

pub enum Ctl {
    Input(Vec<u8>),
    Resize(u16, u16),
    /// Open an SFTP session on the existing SSH connection (SSH tabs only).
    Sftp(tokio::sync::oneshot::Sender<Result<(russh_sftp::client::SftpSession, Shell)>>),
    /// The shell's folder on the host, for a shell that doesn't report it (`shell_dir`).
    Cwd(tokio::sync::oneshot::Sender<Result<String>>),
    Close,
}

/// Commands of our own on the connection an SFTP session runs on (files.rs `Fs::Sftp`).
#[derive(Default)]
pub struct Shell {
    conn: std::sync::Weak<Conn>,
    /// The connection itself, where it's there for the files alone (`sftp_alone`): it lives as long as they do.
    _own: Option<Arc<Conn>>,
}

impl Shell {
    /// Writes the contents of the server's file `from` over those of its file `to`, which stays the same
    /// file: its owner, access lists, labels and links stay. True only when the server said it did all of
    /// it. An account for SFTP alone runs no commands, and may answer with something else entirely: hence
    /// the word that has to come back. `from` is opened first, so when it isn't there `to` isn't touched.
    pub async fn copy_over(&self, from: &str, to: &str) -> bool {
        const DONE: &str = "xtermium-copied";
        let Some(conn) = self.conn.upgrade() else { return false };
        // In `sh`, whatever the login shell is.
        let cmd = format!("exec sh -c 'cat <\"$1\" >\"$2\" && echo {DONE}' sh {} {}", quoted(from), quoted(to));
        said(&conn, &cmd).await.is_ok_and(|out| String::from_utf8_lossy(&out).lines().any(|l| l == DONE))
    }
}

/// `s` as one word for a shell.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// What the server prints when it runs `cmd`, on a channel of its own.
async fn said(conn: &Conn, cmd: &str) -> Result<Vec<u8>> {
    let mut ch = conn.session().await?;
    ch.exec(true, cmd).await?;
    // Nothing to read here: a program that waits for some ends.
    ch.eof().await?;
    let mut out = vec![];
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } => out.extend_from_slice(&data),
            ChannelMsg::Close | ChannelMsg::Failure => break,
            _ => {}
        }
    }
    Ok(out)
}

/// The most of a command's output [`run_on`] keeps, of each stream: its end, where errors are.
const RUN_CAP: usize = (4 << 20) + 1;

/// `data` added to `to`, which keeps at least its last `cap` bytes and at most twice that; `last` cuts to them.
pub(crate) fn keep_end(to: &mut Vec<u8>, data: &[u8], cap: usize) {
    to.extend_from_slice(data);
    if to.len() > 2 * cap {
        last(to, cap);
    }
}

/// Cuts `to` to its last `cap` bytes.
pub(crate) fn last(to: &mut Vec<u8>, cap: usize) {
    to.drain(..to.len().saturating_sub(cap));
}

/// A command given up on at its limit; what it had printed by then.
#[derive(Debug)]
pub struct TimedOut {
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

impl std::fmt::Display for TimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the command took too long")
    }
}

impl std::error::Error for TimedOut {}

/// Runs `words` on the server, every word through `quoted` (so a POSIX shell takes each as one
/// word), with its input closed from the start, on a channel of its own: its output, its error
/// text and its exit code. After `limit` the channel is ended (the program is sent a KILL, which
/// OpenSSH servers from 7.9 pass on; an older one ends it when it next writes) and [`TimedOut`]
/// holds what was printed. The last 4 MiB of each stream are kept. A program ended by a signal
/// answers with code 128 and says so in its error text.
///
/// The server's shell has to be a POSIX one (sh, bash, dash, zsh): `quoted` is its quoting. Another
/// shell (a Windows server's cmd.exe or PowerShell, csh) may read the quotes its own way: what
/// happens then is the program's or the shell's own words, which the caller shows as they come
/// (containers.rs `lacks` adds a note when the shell says it doesn't know the command).
pub async fn run_on(conn: &Conn, words: &[String], limit: Duration) -> Result<(Vec<u8>, Vec<u8>, u32)> {
    // `exec`: the shell is replaced by the program, so the signal at the limit reaches the program.
    run_line(conn, format!("exec {}", words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ")), limit).await
}

/// [`run_on`] for a command line a person or an assistant wrote: in `sh`, or on a Windows server, which has none, in the
/// account's own shell (cmd.exe unless its administrator chose another), as `ssh host command` runs it.
pub async fn run_shell(conn: &Conn, command: &str, limit: Duration) -> Result<(Vec<u8>, Vec<u8>, u32)> {
    if conn.windows.load(std::sync::atomic::Ordering::Relaxed) {
        return run_line(conn, command.into(), limit).await;
    }
    run_on(conn, &["sh".into(), "-c".into(), command.into()], limit).await
}

async fn run_line(conn: &Conn, line: String, limit: Duration) -> Result<(Vec<u8>, Vec<u8>, u32)> {
    let mut ch = conn.session().await?;
    ch.exec(true, line).await?;
    ch.eof().await?;
    let (mut out, mut err, mut code) = (vec![], vec![], None);
    let read = async {
        let keep = |to: &mut Vec<u8>, data: &[u8]| keep_end(to, data, RUN_CAP);
        loop {
            match ch.wait().await {
                Some(ChannelMsg::Data { data }) => keep(&mut out, &data),
                Some(ChannelMsg::ExtendedData { data, .. }) => keep(&mut err, &data),
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                    keep(&mut err, format!("\nthe program was ended by the signal {signal_name:?}").as_bytes());
                    code = Some(128);
                }
                Some(ChannelMsg::Failure) => bail!("the server doesn't run commands for this account"),
                Some(ChannelMsg::Close) => return Ok(()),
                Some(_) => {}
                None => return Err(Lost.into()),
            }
        }
    };
    let done: Result<()> = match tokio::time::timeout(limit, read).await {
        Ok(r) => r,
        Err(_) => {
            let _ = ch.signal(russh::Sig::KILL).await;
            let _ = ch.close().await;
            last(&mut out, RUN_CAP);
            last(&mut err, RUN_CAP);
            return Err(TimedOut { out, err }.into());
        }
    };
    done?;
    last(&mut out, RUN_CAP);
    last(&mut err, RUN_CAP);
    Ok((out, err, code.ok_or_else(|| anyhow!("the server closed the channel without saying how the program ended"))?))
}

async fn open_sftp(conn: &Conn) -> Result<russh_sftp::client::SftpSession> {
    let ch = conn.session().await?;
    ch.request_subsystem(true, "sftp").await?;
    // Its own 10 s for each answer is short of what 16 reads of 256 KB take on a 2 Mbit/s link, and of a
    // network that is gone for a moment. A link that is dead is the connection's to notice (keepalives).
    let patient = russh_sftp::client::Config { request_timeout_secs: 180, ..Default::default() };
    Ok(russh_sftp::client::SftpSession::new_with_config(ch.into_stream(), patient).await?)
}

/// Prints the folder of the shell on this connection's terminal. Every channel's process is a
/// child of the server's process for the connection, so the shell is the sibling with a terminal
/// (field 7 of /proc/<pid>/stat, the fifth after the name). In `sh`, whatever the login shell is.
/// ponytail: Linux only (/proc), and the login shell's folder, not that of one started inside it
/// (`sudo -i`, `bash`); elsewhere the home folder opens.
const SHELL_DIR: &str = r#"exec sh -c 'for d in /proc/[0-9]*; do read -r s < $d/stat || continue; set -- ${s##*) }; [ "$2" = "$PPID" ] && { [ "$5" = 0 ] || readlink $d/cwd; }; done 2>/dev/null'"#;

/// The folder the shell on `conn` is in, asked on a channel of its own ([`SHELL_DIR`]); its home
/// folder, over SFTP, when that finds none.
async fn shell_dir(conn: &Conn) -> Result<String> {
    let ask = async { anyhow::Ok(String::from_utf8_lossy(&said(conn, SHELL_DIR).await?).lines().next().unwrap_or_default().to_string()) };
    match tokio::time::timeout(Duration::from_secs(5), ask).await {
        Ok(Ok(dir)) if dir.starts_with('/') => Ok(dir),
        _ => Ok(open_sftp(conn).await?.canonicalize(".").await?),
    }
}

/// SFTP on a connection of its own to `target`, through `jump`: a VNC tab's file panel, on the
/// desktop's host. The connection has to live as long as the SFTP session (files.rs `Fs::Sftp`).
pub async fn sftp_alone(target: &Endpoint, jump: Option<&Endpoint>, prompt: &Prompter) -> Result<(russh_sftp::client::SftpSession, Shell)> {
    let conn = connect(target, jump, &Options::carrier(), prompt, None).await.with_context(|| format!("SSH to {}", target.label()))?;
    let s = open_sftp(&conn).await?;
    let conn = Arc::new(conn);
    Ok((s, Shell { conn: Arc::downgrade(&conn), _own: Some(conn) }))
}

/// SSH tabs signing in at once (a folder's Open all); the others wait their turn. OpenSSH's default
/// `MaxStartups 10:30:100` starts dropping a server's connections past ten not yet signed in, which
/// sessions through one jump host would reach.
static CONNECTING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

/// Interactive shell: pumps output into `sink` until the channel closes. `link` gets what was
/// negotiated and the round trip, pinged every few seconds.
pub async fn shell(
    ssh: &config::Ssh,
    term: &str,
    size: (u16, u16),
    prompt: &Prompter,
    link: Arc<Mutex<Link>>,
    rx: UnboundedReceiver<Ctl>,
    sink: impl FnMut(&[u8]),
) -> Result<()> {
    session(ssh, None, term, size, prompt, link, rx, sink).await
}

/// A program (`words`, each through `quoted`) run in a PTY on the server instead of a shell, on a
/// connection of its own with `ssh`'s login, jump host and host key rules: a container's shell or
/// logs. It ends when the program does, as `shell` does with its shell, and a program that ended
/// with a code gives [`Ended`] (a shell's exit code isn't told).
#[allow(clippy::too_many_arguments)]
pub async fn exec_pty(
    ssh: &config::Ssh,
    words: &[String],
    term: &str,
    size: (u16, u16),
    prompt: &Prompter,
    link: Arc<Mutex<Link>>,
    rx: UnboundedReceiver<Ctl>,
    sink: impl FnMut(&[u8]),
) -> Result<()> {
    let line = words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ");
    session(ssh, Some(Cmd::Line(line)), term, size, prompt, link, rx, sink).await
}

/// What a program to run is worked out from, once the connection is up: it is given the connection (to ask the server
/// something first, on a channel of its own) and answers with the words to run.
pub type Late = Box<dyn FnOnce(Arc<Conn>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<String>>> + Send>> + Send>;

/// What a session runs in place of the shell.
enum Cmd {
    Line(String),
    Late(Late),
}

/// [`exec_pty`] for a program that is chosen on the connection that runs it (a pod that is ready now): `late` is asked
/// once the connection is up, so a person is asked for a password or a host key once, not twice. Its error is the tab's.
#[allow(clippy::too_many_arguments)]
pub async fn exec_pty_late(
    ssh: &config::Ssh,
    late: Late,
    term: &str,
    size: (u16, u16),
    prompt: &Prompter,
    link: Arc<Mutex<Link>>,
    rx: UnboundedReceiver<Ctl>,
    sink: impl FnMut(&[u8]),
) -> Result<()> {
    session(ssh, Some(Cmd::Late(late)), term, size, prompt, link, rx, sink).await
}

/// What a program run by [`exec_pty`] ended with when that wasn't 0, and the last of what it printed.
#[derive(Debug)]
pub struct Ended {
    pub code: u32,
    pub tail: String,
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the program exited with code {}", self.code)
    }
}

impl std::error::Error for Ended {}

/// The shell, or with `command` that program in its place, on a PTY.
#[allow(clippy::too_many_arguments)]
async fn session(
    ssh: &config::Ssh,
    command: Option<Cmd>,
    term: &str,
    size: (u16, u16),
    prompt: &Prompter,
    link: Arc<Mutex<Link>>,
    mut rx: UnboundedReceiver<Ctl>,
    mut sink: impl FnMut(&[u8]),
) -> Result<()> {
    let opts = Options { link: Some(link.clone()), ..Options::of(Some(ssh)) };
    sink(missing_keys(ssh).as_bytes());
    // The tab can close while this still connects (or waits on a host key or password question):
    // then it stops, and the question goes away with it (main.rs `prompt-gone`). What comes
    // meanwhile (typing, a resize, the file panel) is kept for when the shell is up.
    let mut early = vec![];
    let connecting = async {
        let _turn = CONNECTING.acquire().await;
        connect(&ssh.target, ssh.jump.as_ref(), &opts, prompt, None).await
    };
    tokio::pin!(connecting);
    let conn = loop {
        tokio::select! {
            c = &mut connecting => break Arc::new(c?),
            ctl = rx.recv() => match ctl {
                Some(Ctl::Close) | None => return Ok(()),
                Some(c) => early.push(c),
            },
        }
    };
    // Pings on the side: waiting for the answer here would hold up typing. Every few seconds while
    // the status bar shows this tab's round trip, seldom while nobody looks.
    let _pinger = {
        let (conn, link) = (conn.clone(), link.clone());
        Task(tokio::spawn(async move {
            loop {
                let t = std::time::Instant::now();
                let ok = tokio::time::timeout(Duration::from_secs(10), conn.handle.send_ping()).await;
                link.lock().unwrap().rtt_ms = matches!(ok, Ok(Ok(()))).then(|| t.elapsed().as_millis() as u32);
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let looked = link.lock().unwrap().asked.is_some_and(|a| a.elapsed() < Duration::from_secs(10));
                    if looked || t.elapsed() >= Duration::from_secs(30) {
                        break;
                    }
                }
            }
        }))
    };
    let command = match command {
        Some(Cmd::Late(late)) => Some(late(conn.clone()).await?.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ")),
        Some(Cmd::Line(line)) => Some(line),
        None => None,
    };
    let banner = std::mem::take(&mut link.lock().unwrap().banner);
    if !banner.is_empty() {
        sink(format!("{banner}\r\n").as_bytes());
    }
    let ch = conn.handle.channel_open_session().await?;
    // (Answered as a message, below: only this one asks for an answer.)
    ch.request_pty(true, term, size.0 as u32, size.1 as u32, 0, 0, &[]).await?;
    if ssh.agent_forward {
        ch.agent_forward(false).await?;
    }
    match &command {
        Some(line) => ch.exec(false, line.as_bytes()).await?,
        None => {
            ch.request_shell(false).await?;
            if !ssh.command.is_empty() {
                ch.data_bytes(format!("{}\n", ssh.command)).await?;
            }
        }
    }
    // The server's CPU, memory and disk for the status bar: a shell's tab only, not a program's.
    // Only now that the shell has its channel: the numbers never take its place.
    let _stats = (command.is_none() && !ssh.no_usage).then(|| Task(tokio::spawn(crate::stats::watch(conn.clone(), link.clone()))));
    // The ports ticked for this tab, open for as long as the connection is: a shell's tab only.
    let ports = command.is_none().then(|| {
        let l = link.lock().unwrap();
        l.ports.connected(conn.clone(), &l.server, ssh.no_usage, ssh.target.port)
    });
    // Nothing may hold up the loop below: output it doesn't take fills the channel's queue, and russh
    // then stops reading the whole connection, the answer being waited for with it. So the typing
    // goes out in a task of its own (a long paste waits for the server), and so does anything asked
    // of the server.
    let (mut output, input) = ch.split();
    let (keys, mut queued) = tokio::sync::mpsc::unbounded_channel();
    let mut typing = Task(tokio::spawn(async move {
        while let Some(c) = queued.recv().await {
            let sent = match c {
                Ctl::Input(b) => input.data_bytes(b).await,
                Ctl::Resize(c, r) => input.window_change(c as u32, r as u32, 0, 0).await,
                _ => Ok(()),
            };
            if sent.is_err() {
                return; // the connection is gone: the output ends as well
            }
        }
    }));
    let control = |c: Ctl| match c {
        Ctl::Sftp(reply) => {
            let conn = conn.clone();
            tokio::spawn(async move {
                let shell = Shell { conn: Arc::downgrade(&conn), _own: None };
                reply.send(open_sftp(&conn).await.map(|s| (s, shell)))
            });
        }
        Ctl::Cwd(reply) => {
            let conn = conn.clone();
            tokio::spawn(async move { reply.send(shell_dir(&conn).await) });
        }
        c => drop(keys.send(c)),
    };
    // What came while connecting goes first, in order.
    early.into_iter().for_each(&control);
    // The shell ended (logout, Ctrl+D) rather than the connection dropping.
    let mut exited = false;
    let (mut code, mut tail) = (None, Vec::<u8>::new());
    loop {
        tokio::select! {
            msg = output.wait() => match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    if command.is_some() {
                        tail.extend_from_slice(&data);
                        let over = tail.len().saturating_sub(2048);
                        tail.drain(..over);
                    }
                    sink(&data)
                }
                Some(ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. } | ChannelMsg::Close) => {
                    if let Some(ChannelMsg::ExitStatus { exit_status }) = &msg {
                        code = Some(*exit_status);
                    }
                    exited = true;
                    if matches!(msg, Some(ChannelMsg::Close)) {
                        break;
                    }
                }
                Some(ChannelMsg::Failure) => sink(NO_PTY.as_bytes()),
                None if exited => break,
                None => return Err(Lost.into()),
                _ => {}
            },
            ctl = rx.recv() => match ctl {
                Some(Ctl::Close) | None => break, // tab closed
                Some(c) => control(c),
            },
        }
    }
    // Closed or gone, its ports close first.
    drop(ports);
    // What was typed just before the close still goes out, if the server takes it.
    drop(keys);
    let _ = tokio::time::timeout(Duration::from_millis(500), &mut typing.0).await;
    // An open SFTP panel holds channels on this connection too: end it outright.
    // Politely, but a server that doesn't answer gets dropped anyway.
    let bye = conn.handle.disconnect(russh::Disconnect::ByApplication, "", "en");
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), bye).await;
    match code {
        Some(code) if command.is_some() && code != 0 => Err(Ended { code, tail: String::from_utf8_lossy(&tail).into_owned() }.into()),
        _ => Ok(()),
    }
}

/// Said where a server turns the terminal down (`PermitTTY no`): what follows would only look broken.
const NO_PTY: &str = "\x1b[33mThe server gives this login no terminal. Programs that need one won't work, what you type isn't shown, and lines may step across the screen.\x1b[0m\r\n";

/// Live counters for one tunnel, read by the UI's flow diagram.
#[derive(Default)]
pub struct Traffic {
    /// Bytes from the listening side towards the destination.
    pub fwd: AtomicU64,
    /// Bytes coming back.
    pub back: AtomicU64,
    pub active: AtomicUsize,
    pub total: AtomicU64,
    /// Most recent SOCKS destinations, newest last.
    pub targets: Mutex<Vec<String>>,
    /// Set once the tunnel stopped (`Cut`): its open connections end.
    cut: tokio::sync::watch::Sender<bool>,
}

/// Ends a tunnel's open connections when the tunnel does, however that comes: each runs in a task of
/// its own, which would otherwise go on carrying traffic through a tunnel that reads as stopped.
pub(crate) struct Cut(pub(crate) Arc<Traffic>);

impl Drop for Cut {
    fn drop(&mut self) {
        self.0.cut.send_replace(true);
    }
}

/// Copies both ways like `copy_bidirectional`, counting bytes. `a` is the listening side.
pub(crate) async fn pump(a: impl AsyncRead + AsyncWrite, b: impl AsyncRead + AsyncWrite, t: &Traffic) {
    async fn copy(mut r: impl AsyncRead + Unpin, mut w: impl AsyncWrite + Unpin, n: &AtomicU64) {
        // 64 KB: two SSH packets per read, fewer wakeups on a fast link.
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(len @ 1..) = r.read(&mut buf).await {
            if w.write_all(&buf[..len]).await.is_err() {
                return;
            }
            n.fetch_add(len as u64, Relaxed);
        }
        let _ = w.shutdown().await;
    }
    t.active.fetch_add(1, Relaxed);
    t.total.fetch_add(1, Relaxed);
    let (ar, aw) = tokio::io::split(a);
    let (br, bw) = tokio::io::split(b);
    let mut cut = t.cut.subscribe();
    tokio::select! {
        _ = async { tokio::join!(copy(ar, bw, &t.fwd), copy(br, aw, &t.back)) } => {}
        _ = cut.wait_for(|c| *c) => {}
    }
    t.active.fetch_sub(1, Relaxed);
}

/// Runs a tunnel until the task is aborted. `status` is updated for the UI. If the connection
/// drops after it was up (a mobile link going quiet, the server restarting), it connects again
/// by itself; the local port stays open meanwhile, so programs using it just wait. `jump`: its
/// login's SSH gateway.
pub async fn tunnel(
    t: Tunnel,
    jump: Option<Endpoint>,
    prompt: Prompter,
    traffic: Arc<Traffic>,
    status: impl Fn(String) + Send + Sync + 'static,
) -> Result<()> {
    let _cut = Cut(traffic.clone());
    let fwd = (t.kind == TunnelKind::Remote).then(|| (t.dest_host.clone(), t.dest_port, traffic.clone()));
    status("connecting…".into());
    let jump = jump.as_ref();
    let mut conn = connect(&t.ssh, jump, &Options::carrier(), &prompt, fwd.clone()).await?;
    if t.kind == TunnelKind::Remote {
        // The server gave the port once: refused after a drop, it's still held by the connection that
        // dropped, which the server may take a while to give up on.
        let (mut given, mut wait) = (false, 1);
        loop {
            match conn.handle.tcpip_forward(t.bind.clone(), t.listen_port as u32).await {
                Ok(_) => {
                    (given, wait) = (true, 1);
                    status(format!("server {}:{} forwards to {}:{}", t.bind, t.listen_port, t.dest_host, t.dest_port));
                    // Forwarded connections arrive via Client::server_channel_open_forwarded_tcpip.
                    while !conn.handle.is_closed() {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
                Err(e) if !given => return Err(e.into()),
                Err(_) if !conn.handle.is_closed() => {
                    status(format!("the server hasn't freed port {} yet; asking again in {wait} s…", t.listen_port));
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    wait = (wait * 2).min(30);
                    continue;
                }
                Err(_) => {}
            }
            conn = reconnect(&t.ssh, jump, &prompt, fwd.clone(), &status).await?;
        }
    }
    let listener = TcpListener::bind((t.bind.as_str(), t.listen_port)).await?;
    let dest = (t.kind != TunnelKind::Dynamic).then_some((t.dest_host, t.dest_port));
    let up = format!("listening on {}:{}", t.bind, t.listen_port);
    keep_serving(listener, (&t.ssh, jump), conn, &prompt, (dest, false), traffic, |s| {
        status(s.unwrap_or_else(|| up.clone()))
    })
    .await
}

/// A local port that reaches a session's host through an SSH gateway (a shared login's).
/// Dropping it closes the port and the gateway connection.
pub struct Forward {
    pub port: u16,
    _task: Task,
}

/// Logs in to `gateway`, then forwards a port on 127.0.0.1 to `dest`, or with None, serves
/// SOCKS5 there (websites, whose pages reach many hosts). Reconnects like a tunnel.
pub async fn forward(gateway: &Endpoint, dest: Option<(String, u16)>, prompt: &Prompter) -> Result<Forward> {
    let conn = connect(gateway, None, &Options::carrier(), prompt, None).await.with_context(|| format!("SSH gateway {}", gateway.label()))?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (gateway, prompt) = (gateway.clone(), prompt.clone());
    let task = tokio::spawn(async move {
        let traffic = Arc::new(Traffic::default());
        let _cut = Cut(traffic.clone());
        let _ = keep_serving(listener, (&gateway, None), conn, &prompt, (dest, true), traffic, |_| {}).await;
    });
    Ok(Forward { port, _task: Task(task) })
}

/// Serves `listener` over `conn`, and over a new connection to `ssh` (through `jump`) whenever
/// that one drops.
/// `status`: None while serving, else what's happening.
async fn keep_serving(
    listener: TcpListener,
    (ssh, jump): (&Endpoint, Option<&Endpoint>),
    mut conn: Conn,
    prompt: &Prompter,
    (dest, own_only): (Option<(String, u16)>, bool),
    traffic: Arc<Traffic>,
    status: impl Fn(Option<String>) + Sync,
) -> Result<()> {
    loop {
        status(None);
        serve(&listener, Arc::new(conn), (dest.clone(), own_only), traffic.clone()).await?;
        conn = reconnect(ssh, jump, prompt, None, &|s| status(Some(s))).await?;
    }
}

/// Connects again after a drop, waiting 1, 2, 4… up to 30 s between tries, for as long as it
/// takes, and until xtermium is open if it's sealed. A refused login or host key ends it: trying again won't help, and would ask again.
async fn reconnect(
    ssh: &Endpoint,
    jump: Option<&Endpoint>,
    prompt: &Prompter,
    fwd: Option<(String, u16, Arc<Traffic>)>,
    status: &(dyn Fn(String) + Sync),
) -> Result<Conn> {
    let mut wait = 1;
    loop {
        status(format!("connection lost; connecting again in {wait} s…"));
        tokio::time::sleep(Duration::from_secs(wait)).await;
        if crate::seal::sealed() {
            status("connection lost; connecting again once xtermium is unlocked…".into());
            crate::seal::opened().await;
        }
        status("connecting again…".into());
        match connect(ssh, jump, &Options::carrier(), prompt, fwd.clone()).await {
            Ok(c) => return Ok(c),
            // (It logged in before: a connection that ended during the login may be the network's doing.)
            Err(e) if refused(&e) && !format!("{e:#}").contains(HUNG_UP) => return Err(e),
            Err(_) => wait = (wait * 2).min(30),
        }
    }
}

/// The server turned the login down, or the user cancelled it or didn't trust its host key.
pub fn refused(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}");
    s.contains("authentication failed") || s.contains("cancelled") || s.contains("was not trusted")
}

/// Sends each connection to `listener` over `conn`: to `dest`, or with None, where its SOCKS5
/// request asks. Returns once `conn` has closed. `own_only`: a port nobody asked for by name
/// (`forward`), so only this user's programs may use it; a tunnel the person set up is theirs to share.
async fn serve(
    listener: &TcpListener,
    conn: Arc<Conn>,
    (dest, own_only): (Option<(String, u16)>, bool),
    traffic: Arc<Traffic>,
) -> Result<()> {
    loop {
        // Wakes every second to notice a closed connection without waiting for a client.
        let (mut tcp, peer) = tokio::select! {
            a = listener.accept() => match a {
                Ok(a) => a,
                // Out of descriptors, or a client gone before it was taken: not the end of the port.
                Err(_) => {
                    if conn.handle.is_closed() {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                if conn.handle.is_closed() {
                    return Ok(());
                }
                continue;
            }
        };
        if conn.handle.is_closed() {
            return Ok(());
        }
        if own_only && !listener.local_addr().is_ok_and(|here| crate::peer::ours(peer, here)) {
            continue;
        }
        // Small writes (keystrokes, RDP input) go out at once.
        let _ = tcp.set_nodelay(true);
        let conn = conn.clone();
        let dest = dest.clone();
        let socks = dest.is_none();
        let traffic = traffic.clone();
        tokio::spawn(async move {
            let (host, port) = if let Some(d) = dest {
                d
            } else {
                match socks5_request(&mut tcp).await {
                    Ok((h, p)) => {
                        let mut recent = traffic.targets.lock().unwrap();
                        let target = format!("{h}:{p}");
                        recent.retain(|x| *x != target);
                        recent.push(target);
                        let excess = recent.len().saturating_sub(5);
                        recent.drain(..excess);
                        (h, p)
                    }
                    Err(_) => return,
                }
            };
            let ch = conn
                .handle
                .channel_open_direct_tcpip(host, port as u32, peer.ip().to_string(), peer.port() as u32)
                .await;
            if socks {
                let code = if ch.is_ok() { 0 } else { 5 };
                if tcp.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await.is_err() {
                    return;
                }
            }
            if let Ok(ch) = ch {
                pump(tcp, ch.into_stream(), &traffic).await;
            }
        });
    }
}

/// Minimal SOCKS5 server handshake (no auth, CONNECT only). Returns the requested destination.
async fn socks5_request<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) -> Result<(String, u16)> {
    let mut hdr = [0u8; 2];
    s.read_exact(&mut hdr).await?;
    if hdr[0] != 5 {
        bail!("not socks5");
    }
    let mut methods = vec![0u8; hdr[1] as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        bail!("no acceptable auth method");
    }
    s.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    s.read_exact(&mut req).await?;
    if req[1] != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        bail!("only CONNECT is supported");
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let len = s.read_u8().await? as usize;
            let mut d = vec![0u8; len];
            s.read_exact(&mut d).await?;
            String::from_utf8(d)?
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => bail!("bad address type"),
    };
    let port = s.read_u16().await?;
    Ok((host, port))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What xtermium offered before russh 0.67 is still offered, each once, best first.
    #[test]
    fn the_big_dh_groups_are_offered() {
        let all = key_exchanges("new.test:22");
        let at = |k| all.iter().position(|x| *x == k).unwrap();
        assert!(at(kex::CURVE25519) < at(kex::DH_G18_SHA512) && at(kex::DH_G15_SHA512) < at(kex::DH_G14_SHA256));
        assert_eq!(all.iter().filter(|k| **k == kex::DH_G16_SHA512).count(), 1);
    }

    #[tokio::test]
    async fn socks5_handshake() {
        let (mut client, mut server) = tokio::io::duplex(64);
        let srv = tokio::spawn(async move { socks5_request(&mut server).await.unwrap() });
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut reply = [0u8; 2];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [5, 0]);
        let mut req = vec![5, 1, 0, 3, 11];
        req.extend_from_slice(b"example.com");
        req.extend_from_slice(&443u16.to_be_bytes());
        client.write_all(&req).await.unwrap();
        assert_eq!(srv.await.unwrap(), ("example.com".into(), 443));
    }

    /// The trusted-keys store for SSH tests: one place and one key for all of them, as they run
    /// in parallel in one process.
    pub(crate) fn test_home() -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!("xtermium-test-{}", std::process::id()));
        // SAFETY: every test sets the same value.
        unsafe { std::env::set_var("XTERMIUM_HOME", &home) };
        config::set_key([7; 32]);
        home
    }

    /// An [`Echo`] server on a free port, offering `preferred`.
    pub(crate) async fn echo_server(preferred: russh::Preferred) -> u16 {
        let mut c = russh::server::Config::default();
        (c.keys, c.preferred) = (vec![certs::tests::key()], preferred);
        serve_echo(c).await
    }

    async fn serve_echo(cfg: russh::server::Config) -> u16 {
        let mut cfg = cfg;
        // The first question, `none`, is refused at once, as sshd does.
        cfg.auth_rejection_time_initial = Some(Duration::ZERO);
        let cfg = Arc::new(cfg);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let cfg = cfg.clone();
                tokio::spawn(async move { russh::server::run_stream(cfg, sock, Echo::default()).await.unwrap().await });
            }
        });
        port
    }

    /// Trusts the host and logs in with "pw".
    pub(crate) fn yes_prompter() -> Prompter {
        let (p, rx) = Prompter::new();
        std::thread::spawn(move || {
            for req in rx {
                let a = match req.title.as_str() {
                    "Unknown host key" => Some((String::new(), false)),
                    "Password" => Some(("pw".to_string(), false)),
                    _ => None,
                };
                let _ = req.reply.send(a);
            }
        });
        p
    }

    /// Sends `n` bytes through an echo channel with `opts`; returns how long the round trip took.
    async fn echo_through(port: u16, opts: &Options, n: usize) -> Result<Duration> {
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), key: Default::default(), ..Default::default() };
        let conn = connect(&target, None, opts, &yes_prompter(), None).await?;
        let ch = conn.handle.channel_open_session().await?;
        let (mut r, mut w) = tokio::io::split(ch.into_stream());
        let t = std::time::Instant::now();
        let send = async {
            let chunk = vec![0x5au8; 64 * 1024];
            for _ in 0..n / chunk.len() {
                w.write_all(&chunk).await?;
            }
            anyhow::Ok(())
        };
        let recv = async {
            let mut buf = vec![0u8; 64 * 1024];
            let mut got = 0;
            while got < n / (64 * 1024) * (64 * 1024) {
                got += r.read(&mut buf).await?;
            }
            anyhow::Ok(())
        };
        tokio::try_join!(send, recv)?;
        Ok(t.elapsed())
    }

    /// A session's own cipher and compression are what gets negotiated: a server that only
    /// speaks AES-128-GCM with zlib works with them and refuses the defaults.
    #[tokio::test(flavor = "multi_thread")]
    async fn options_negotiate() {
        test_home();
        let only = russh::Preferred {
            cipher: Cow::Borrowed(&[cipher::AES_128_GCM]),
            compression: Cow::Borrowed(&[compression::ZLIB_LEGACY]),
            ..russh::Preferred::DEFAULT
        };
        let port = echo_server(only).await;
        let opts = |ciphers: &[&str], compression| Options {
            ciphers: ciphers.iter().map(|c| c.to_string()).collect(),
            keepalive: 5,
            compression,
            agent: false,
            link: None,
            carrier: false,
        };
        echo_through(port, &opts(&["aes128-gcm@openssh.com"], true), 1 << 20).await.unwrap();
        assert!(echo_through(port, &opts(&["chacha20-poly1305@openssh.com"], true), 1 << 16).await.is_err());
        assert!(echo_through(port, &opts(&["aes128-gcm@openssh.com"], false), 1 << 16).await.is_err());
    }

    /// A tunnel whose connection drops while xtermium is sealed waits, and is up again once it's open.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tunnel_waits_while_sealed() {
        if !crate::seal::tests::alone("ssh::tests::a_tunnel_waits_while_sealed") {
            return;
        }
        test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            password: Some("pw".into()),
            ..Default::default()
        };
        let said = Mutex::new(vec![]);
        let status = |s: String| said.lock().unwrap().push(s);
        let prompt = yes_prompter();
        crate::seal::close().unwrap();
        let again = reconnect(&target, None, &prompt, None, &status);
        tokio::pin!(again);
        assert!(tokio::time::timeout(Duration::from_secs(3), &mut again).await.is_err());
        assert!(said.lock().unwrap().last().unwrap().contains("once xtermium is unlocked"));
        assert!(crate::shield::unseal(&[7; 32].into()));
        crate::seal::reopened();
        assert!(!again.await.unwrap().handle.is_closed());
    }

    /// Throughput per cipher, to choose the default order:
    /// `cargo test --release bench_ciphers -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn bench_ciphers() {
        test_home();
        let all: Vec<cipher::Name> = CIPHERS.iter().filter_map(|c| cipher::Name::try_from(*c).ok()).collect();
        let port = echo_server(russh::Preferred { cipher: Cow::Owned(all), ..russh::Preferred::DEFAULT }).await;
        for c in CIPHERS {
            for compression in [false, true] {
                let opts = Options { ciphers: vec![c.into()], keepalive: 0, compression, agent: false, link: None, carrier: true };
                let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), key: Default::default(), ..Default::default() };
                let conn = connect(&target, None, &opts, &yes_prompter(), None).await.unwrap();
                let ch = conn.handle.channel_open_session().await.unwrap();
                ch.request_subsystem(true, "sink").await.unwrap();
                let mut w = ch.into_stream();
                const N: u64 = 256 << 20;
                // Compressible like a terminal's output, not random.
                let chunk: Vec<u8> = (0..64 * 1024u32)
                    .map(|i| {
                        b"ls -la /var/log\n"[(i % 16) as usize] ^ (i / 997) as u8
                    })
                    .collect();
                let start = SUNK.load(Relaxed);
                let t = std::time::Instant::now();
                for _ in 0..N / chunk.len() as u64 {
                    w.write_all(&chunk).await.unwrap();
                }
                while SUNK.load(Relaxed) - start < N {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                println!("{c:32} zlib {compression:5}: {:5.0} MB/s", 256.0 / t.elapsed().as_secs_f64());
            }
        }
    }

    async fn exec_conn() -> (Arc<Conn>, config::Ssh) {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), key: Default::default(), ..Default::default() };
        let conn = connect(&target, None, &Options::of(None), &yes_prompter(), None).await.unwrap();
        (Arc::new(conn), config::Ssh { target, ..Default::default() })
    }

    /// A server with no room left (`MaxSessions`): whoever holds a channel for the status bar is
    /// asked to close it, and the refused one is opened once more.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_channel_takes_the_numbers_room() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "crowded".into(), key: Default::default(), ..Default::default() };
        let conn = Arc::new(connect(&target, None, &Options::of(None), &yes_prompter(), None).await.unwrap());
        let held = conn.session().await.unwrap();
        let mut asked = conn.crowded.subscribe();
        let holder = tokio::spawn(async move {
            asked.changed().await.unwrap();
            held.close().await.unwrap();
        });
        conn.session().await.expect("opened once the other was given up");
        holder.await.unwrap();
    }

    /// A command's output, error text and exit code come back; every word is quoted for the server's shell,
    /// one with a space and a quote too; the input is closed; a command that doesn't answer is ended at the limit.
    #[tokio::test(flavor = "multi_thread")]
    async fn run_on_returns_the_output_the_errors_and_the_code() {
        let (conn, _) = exec_conn().await;
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (out, err, code) = run_on(&conn, &words(&["docker", "ps", "a b", "it's", "$(id)", ""]), Duration::from_secs(10)).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&out), r#"ran: exec 'docker' 'ps' 'a b' 'it'\''s' '$(id)' ''"#);
        assert_eq!((String::from_utf8_lossy(&err).as_ref(), code), ("warn", 0));
        let (_, _, code) = run_on(&conn, &words(&["fail"]), Duration::from_secs(10)).await.unwrap();
        assert_eq!(code, 3);
        let t = std::time::Instant::now();
        let e = run_on(&conn, &words(&["sleep"]), Duration::from_millis(400)).await.unwrap_err();
        assert!(e.is::<TimedOut>(), "{e:#}");
        assert!(t.elapsed() < Duration::from_secs(5));
        // the connection is still good for the next one
        assert_eq!(run_on(&conn, &words(&["fail"]), Duration::from_secs(10)).await.unwrap().2, 3);
    }

    /// A command line runs in `sh`, and on a Windows server, which has none, as it was written.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_goes_to_the_shell_the_server_has() {
        let (conn, _) = exec_conn().await;
        let ran = async || {
            String::from_utf8(run_shell(&conn, "echo it's %OS%", Duration::from_secs(10)).await.unwrap().0).unwrap()
        };
        assert_eq!(ran().await, r#"ran: exec 'sh' '-c' 'echo it'\''s %OS%'"#);
        conn.windows.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(ran().await, "ran: echo it's %OS%");
    }

    /// A program run in a PTY feeds its output and returns when it ends; one that ended with a code says which.
    #[tokio::test(flavor = "multi_thread")]
    async fn exec_pty_feeds_the_output_and_ends_with_the_program() {
        let (_conn, ssh) = exec_conn().await;
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let got = Arc::new(Mutex::new(Vec::<u8>::new()));
        let g = got.clone();
        let words = vec!["docker".to_string(), "exec -it".to_string(), "web".to_string()];
        exec_pty(&ssh, &words, "xterm", (80, 24), &yes_prompter(), Default::default(), rx, move |b| g.lock().unwrap().extend_from_slice(b)).await.unwrap();
        let text = String::from_utf8_lossy(&got.lock().unwrap()).into_owned();
        assert!(text.contains("ran: 'docker' 'exec -it' 'web'"), "{text}");
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let e = exec_pty(&ssh, &["fail".to_string()], "xterm", (80, 24), &yes_prompter(), Default::default(), rx, |_| {}).await.unwrap_err();
        let ended = e.downcast_ref::<Ended>().unwrap();
        assert_eq!(ended.code, 3);
        assert!(ended.tail.contains("ran: 'fail'"), "{}", ended.tail);
    }

    /// The status bar learns the negotiated cipher and key exchange, and a measured round trip.
    #[tokio::test(flavor = "multi_thread")]
    async fn reports_the_link() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), key: Default::default(), ..Default::default() };
        let ssh = config::Ssh { target, ..Default::default() };
        let link: Arc<Mutex<Link>> = Default::default();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let l2 = link.clone();
        let sh = tokio::spawn(async move { shell(&ssh, "xterm", (80, 24), &yes_prompter(), l2, rx, |_| {}).await });
        for _ in 0..200 {
            if link.lock().unwrap().rtt_ms.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let l = link.lock().unwrap().clone();
        assert!(l.rtt_ms.is_some_and(|ms| ms < 1000), "a ping came back");
        assert!(CIPHERS.contains(&l.cipher.as_str()), "cipher {:?}", l.cipher);
        assert!(!l.kex.is_empty() && l.host_key.contains("ed25519"), "{} {}", l.kex, l.host_key);
        tx.send(Ctl::Close).unwrap();
        sh.await.unwrap().unwrap();
    }

    /// Open in VS Code finds the folder of a shell that doesn't report it. Needs a Linux sshd
    /// taking "tester" with "pw" at `XTERMIUM_TEST_SSH` (host:port), such as `docker run -d -p
    /// 2222:2222 -e USER_NAME=tester -e USER_PASSWORD=pw -e PASSWORD_ACCESS=true
    /// lscr.io/linuxserver/openssh-server`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a Linux sshd at XTERMIUM_TEST_SSH"]
    async fn finds_the_shells_folder() {
        let _home = test_home();
        let at = std::env::var("XTERMIUM_TEST_SSH").unwrap();
        let (host, port) = at.rsplit_once(':').unwrap();
        let target = Endpoint { host: host.into(), port: port.parse().unwrap(), user: "tester".into(), ..Default::default() };
        let ssh = config::Ssh { target, ..Default::default() };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let sh = tokio::spawn(async move { shell(&ssh, "xterm", (80, 24), &yes_prompter(), Default::default(), rx, |_| {}).await });
        tx.send(Ctl::Input(b"cd /tmp\n".to_vec())).unwrap();
        // The shell takes the cd in its own time.
        let mut dir = String::new();
        for _ in 0..50 {
            let (reply, rx) = tokio::sync::oneshot::channel();
            tx.send(Ctl::Cwd(reply)).unwrap();
            dir = rx.await.unwrap().unwrap();
            if dir == "/tmp" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(dir, "/tmp");
        tx.send(Ctl::Close).unwrap();
        sh.await.unwrap().unwrap();
    }

    /// A shared login's password (Credentials) logs in without asking.
    #[tokio::test(flavor = "multi_thread")]
    async fn logs_in_with_a_shared_password() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let (prompter, rx) = Prompter::new();
        let asked = Arc::new(std::sync::Mutex::new(vec![]));
        let a2 = asked.clone();
        std::thread::spawn(move || {
            for req in rx {
                a2.lock().unwrap().push(req.title.clone());
                let _ = req.reply.send((req.title == "Unknown host key").then(|| (String::new(), false)));
            }
        });
        let mut target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
        target.password = Some("pw".into());
        let opts = Options::of(None);
        connect(&target, None, &opts, &prompter, None).await.expect("logged in");
        assert!(!asked.lock().unwrap().iter().any(|t| t == "Password"), "{:?}", asked.lock().unwrap());
    }

    /// Logs in to the echo server at `port` as `user` with `key` (and `cert` beside it), answering
    /// no question but the host key's. Returns the outcome and what was asked.
    async fn with_key(port: u16, user: &str, key: &PrivateKey, cert: Option<&keys::Certificate>) -> (Result<Conn>, Vec<String>) {
        static N: AtomicU64 = AtomicU64::new(0);
        let path = test_home().join(format!("key-{}", N.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, key.to_openssh(keys::ssh_key::LineEnding::LF).unwrap()).unwrap();
        if let Some(c) = cert {
            std::fs::write(certs::beside(&path), c.to_openssh().unwrap()).unwrap();
        }
        let (prompter, rx) = Prompter::new();
        let asked = std::thread::spawn(move || {
            // A touch isn't answered: the software key signs by itself, and an answer is Cancel.
            let (mut texts, mut held) = (vec![], vec![]);
            for req in rx {
                texts.push(format!("{}: {}", req.title, req.text));
                match req.title.as_str() {
                    fido::TITLE => held.push(req),
                    t => {
                        let a = (t == "Unknown host key").then(Default::default);
                        let _ = req.reply.send(a);
                    }
                }
            }
            texts
        });
        let target = Endpoint { host: "127.0.0.1".into(), port, user: user.into(), key: path.to_string_lossy().as_ref().into(), ..Default::default() };
        let r = connect(&target, None, &Options::of(None), &prompter, None).await;
        // A connection keeps a prompter of its own; the questions are over once logged in.
        let r = match r {
            Ok(c) => {
                let _ = c.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
                Ok(c)
            }
            e => e,
        };
        drop(prompter);
        let texts = match &r {
            Ok(_) => vec![],
            Err(_) => asked.join().unwrap(),
        };
        (r, texts)
    }

    /// The certificate beside a key logs in where the key alone is refused; one that can't be
    /// used is passed over, and the password question and the error say why.
    #[tokio::test(flavor = "multi_thread")]
    async fn logs_in_with_a_certificate() {
        use keys::ssh_key::certificate::CertType::User;
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let (ca, key) = (certs::tests::key(), certs::tests::key());
        let cert = |names: &[&str], valid| certs::tests::cert(&ca, key.public_key(), User, names, valid);
        with_key(port, "sotiris", &key, Some(&cert(&["sotiris"], (-60, 60)))).await.0.expect("logged in");
        let (r, _) = with_key(port, "sotiris", &key, None).await;
        assert_eq!(format!("{:#}", r.err().unwrap()), "cancelled", "the key alone isn't known there");
        for (cert, why) in [
            (cert(&["sotiris"], (-60, -30)), "it expired on"),
            (cert(&["sotiris"], (600, 900)), "it isn't valid before"),
            (cert(&["root"], (-60, 60)), "it's for root, not for sotiris"),
            (certs::tests::cert(&ca, ca.public_key(), User, &["sotiris"], (-60, 60)), "it belongs to another key"),
        ] {
            let (r, asked) = with_key(port, "sotiris", &key, Some(&cert)).await;
            let e = format!("{:#}", r.err().unwrap());
            assert!(e.contains(why), "{e} lacks {why}");
            assert!(asked.iter().any(|q| q.starts_with("Password: ") && q.contains(why)), "{asked:?}");
        }
    }

    /// Both kinds of security key log in from their key file, by themselves and with a
    /// certificate: russh's server checks the signature as sshd does.
    #[tokio::test(flavor = "multi_thread")]
    async fn logs_in_with_a_security_key() {
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let ca = certs::tests::key();
        for key in fido::tests::keys() {
            with_key(port, "touch", &key, None).await.0.expect("logged in by its signature");
            let cert = certs::tests::cert(&ca, key.public_key(), keys::ssh_key::certificate::CertType::User, &["sotiris"], (-60, 60));
            with_key(port, "sotiris", &key, Some(&cert)).await.0.expect("logged in by its certificate");
        }
    }

    /// A connection that breaks while the security key waits for its touch ends as a refused
    /// login, so nothing reconnects by itself and asks again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_touch_is_asked_for_once() {
        let mut c = russh::server::Config::default();
        (c.keys, c.inactivity_timeout) = (vec![certs::tests::key()], Some(Duration::from_secs(1)));
        let port = serve_echo(c)
        .await;
        let path = test_home().join("key-untouched");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, fido::tests::untouched().to_openssh(keys::ssh_key::LineEnding::LF).unwrap()).unwrap();
        let (prompter, questions) = Prompter::new();
        let touches = Arc::new(AtomicU64::new(0));
        let n = touches.clone();
        std::thread::spawn(move || {
            for req in questions {
                if req.title == fido::TITLE {
                    n.fetch_add(1, Relaxed);
                    // Cancelled only after the server has hung up.
                    std::thread::sleep(Duration::from_secs(3));
                }
                let a = match req.title.as_str() {
                    fido::TITLE => None,
                    _ => Some(("pw".to_string(), false)),
                };
                let _ = req.reply.send(a);
            }
        });
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "touch".into(), key: path.to_string_lossy().as_ref().into(), ..Default::default() };
        let e = connect(&target, None, &Options::of(None), &prompter, None).await.map(drop).unwrap_err();
        assert!(refused(&e) && format!("{e:#}").starts_with("authentication failed"), "{e:#}");
        assert_eq!(touches.load(Relaxed), 1);
    }

    /// Certificates and security keys against a real sshd, and an agent of the same host over
    /// TCP (socat). Every key file in the folder XTERMIUM_TEST_KEYS whose name starts with `ok`
    /// has to log in as sotiris, and every one with `no` mustn't; `host_ca.pub` there signed the
    /// server's key. Software security keys are made here and put in `soft_keys`, which has to be
    /// among the server's AuthorizedKeysFile.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a sshd at XTERMIUM_TEST_SSH set up from the keys in XTERMIUM_TEST_KEYS"]
    async fn against_a_real_sshd() {
        test_home();
        let var = |n: &str| std::env::var(n).unwrap();
        let (at, dir) = (var("XTERMIUM_TEST_SSH"), std::path::PathBuf::from(var("XTERMIUM_TEST_KEYS")));
        let (host, port) = at.rsplit_once(':').unwrap();
        let soft = fido::tests::keys();
        let lines: String = soft.iter().map(|k| k.public_key().to_openssh().unwrap() + "\n").collect();
        std::fs::write(dir.join("soft_keys"), lines).unwrap();
        for (k, name) in soft.iter().zip(["ok_soft_ed25519_sk", "ok_soft_ecdsa_sk"]) {
            std::fs::write(dir.join(name), k.to_openssh(keys::ssh_key::LineEnding::LF).unwrap()).unwrap();
        }
        let questions = || {
            let (prompter, rx) = Prompter::new();
            let asked = Arc::new(Mutex::new(vec![]));
            let a = asked.clone();
            std::thread::spawn(move || {
                let mut held = vec![];
                for req in rx {
                    a.lock().unwrap().push(req.title.clone());
                    if req.title == fido::TITLE {
                        held.push(req);
                    } else {
                        let _ = req.reply.send((req.title == "Unknown host key").then(Default::default));
                    }
                }
            });
            (prompter, asked)
        };
        let mut target = Endpoint { host: host.into(), port: port.parse().unwrap(), user: "sotiris".into(), ..Default::default() };
        // The server proves itself by its certificate: no question about its key.
        certs::add_ca(&std::fs::read_to_string(dir.join("host_ca.pub")).unwrap(), host).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.retain(|n| !n.ends_with(".pub") && (n.starts_with("ok") || n.starts_with("no")));
        names.sort();
        for n in names {
            target.key = dir.join(&n).to_string_lossy().as_ref().into();
            let (prompter, asked) = questions();
            let r = connect(&target, None, &Options::of(None), &prompter, None).await.map(drop);
            let asked = asked.lock().unwrap().join(", ");
            println!("{n}: {} [{asked}]", r.as_ref().map_or_else(|e| format!("{e:#}"), |_| "logged in".into()));
            assert_eq!(r.is_ok(), n.starts_with("ok"), "{n}");
            assert!(!asked.contains("host key"), "{n}: {asked}");
        }
        // Each agent named holds one identity.
        for at in var("XTERMIUM_TEST_AGENTS").split(',') {
            let agent = AgentClient::connect(TcpStream::connect(at).await.unwrap());
            let (prompter, asked) = questions();
            let client = Client {
                host: host.into(),
                port: target.port,
                prompt: prompter.clone(),
                forward_to: None,
                agent: false,
                link: None,
                windows: Default::default(),
            };
            let cfg = Arc::new(client_config(&Options::of(None), &target));
            let mut h = client::connect_stream(cfg, dial(host, target.port).await.unwrap(), client).await.unwrap();
            let mut login = Login::default();
            let ok = agent_auth(&mut h, "sotiris", None, agent, &prompter, &mut login).await;
            println!("agent {at}: {ok} {:?} [{}]", login.notes, asked.lock().unwrap().join(", "));
            assert!(ok, "{at}");
        }
    }

    /// A trusted authority's certificate lets a host in without a question; a bad one, or a key
    /// that differs from the remembered one, is asked about as ever.
    #[tokio::test(flavor = "multi_thread")]
    async fn host_certificates_need_a_trusted_authority() {
        use keys::ssh_key::certificate::CertType::Host;
        test_home();
        let (ca, host) = (certs::tests::key(), certs::tests::key());
        // "localhost", as the other tests' 127.0.0.1 mustn't be covered.
        let server = |names: &'static [&'static str], valid| {
            let cert = certs::tests::cert(&ca, host.public_key(), Host, names, valid);
            {
                let mut c = russh::server::Config::default();
                (c.keys, c.certificates) = (vec![host.clone()], vec![cert]);
                serve_echo(c)
            }
        };
        let questions = async |port: u16| {
            let (prompter, rx) = Prompter::new();
            let asked = Arc::new(Mutex::new(vec![]));
            let a = asked.clone();
            std::thread::spawn(move || {
                for req in rx {
                    a.lock().unwrap().push(format!("{}: {}", req.title, req.text));
                    let _ = req.reply.send(None);
                }
            });
            let mut target = Endpoint { host: "localhost".into(), port, user: "tester".into(), ..Default::default() };
            target.password = Some("pw".into());
            let ok = connect(&target, None, &Options::of(None), &prompter, None).await.is_ok();
            (ok, asked.lock().unwrap().join("|"))
        };
        let good = server(&["localhost"], (-60, 600)).await;
        let (ok, asked) = questions(good).await;
        assert!(!ok && asked.starts_with("Unknown host key") && !asked.contains("certificate"), "no authority is trusted yet: {asked}");
        certs::add_ca(&ca.public_key().to_openssh().unwrap(), "localhost").unwrap();
        assert_eq!(questions(good).await, (true, String::new()));
        let (ok, asked) = questions(server(&["localhost"], (-60, -30)).await).await;
        assert!(!ok && asked.starts_with("Unknown host key") && asked.contains("it expired on"), "{asked}");
        let (ok, asked) = questions(server(&["db"], (-60, 600)).await).await;
        assert!(!ok && asked.contains("it's for db, not for localhost"), "{asked}");
        // The host was known by another key before.
        let old = certs::tests::key().public_key().to_openssh().unwrap();
        let old = old.split(' ').take(2).collect::<Vec<_>>().join(" ");
        config::Known::with(|k| k.ssh.insert(format!("localhost:{good}"), old)).unwrap();
        let (ok, asked) = questions(good).await;
        assert!(!ok && asked.starts_with("SSH host key CHANGED") && asked.contains("from an authority you trust"), "{asked}");
    }

    /// A host key the person turns down, unknown or changed, ends the reconnecting as a refused
    /// login does: it would otherwise be asked about again and again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rejected_host_key_is_not_asked_again() {
        test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
        let reject = async || {
            let (prompter, rx) = Prompter::new();
            std::thread::spawn(move || rx.into_iter().for_each(|req| drop(req.reply.send(None))));
            connect(&target, None, &Options::of(None), &prompter, None).await.map(drop).unwrap_err()
        };
        let e = reject().await;
        assert!(refused(&e), "unknown: {e:#}");
        let old = certs::tests::key().public_key().to_openssh().unwrap();
        config::Known::with(|k| {
            k.ssh.insert(format!("127.0.0.1:{port}"), old.split(' ').take(2).collect::<Vec<_>>().join(" "))
        })
        .unwrap();
        let e = reject().await;
        assert!(refused(&e), "changed: {e:#}");
    }

    /// A wrong or empty passphrase is asked for again, three times, then the password is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_wrong_passphrase_is_asked_again() {
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let path = test_home().join("key-locked");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let key = certs::tests::key().encrypt(&mut rand::rng(), "secret").unwrap();
        std::fs::write(&path, key.to_openssh(keys::ssh_key::LineEnding::LF).unwrap()).unwrap();
        let (prompter, rx) = Prompter::new();
        let asked = Arc::new(Mutex::new(vec![]));
        let a = asked.clone();
        std::thread::spawn(move || {
            for req in rx {
                let answer = match req.title.as_str() {
                    "Unknown host key" => Some(String::new()),
                    "Key passphrase" => Some(if a.lock().unwrap().is_empty() { "" } else { "wrong" }.to_string()),
                    _ => Some("pw".to_string()),
                };
                if req.title != "Unknown host key" {
                    a.lock().unwrap().push(format!("{}: {}", req.title, req.text));
                }
                let _ = req.reply.send(answer.map(|a| (a, false)));
            }
        });
        let target = Endpoint {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            key: path.to_string_lossy().as_ref().into(),
            ..Default::default()
        };
        connect(&target, None, &Options::of(None), &prompter, None).await.expect("the password logs in");
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 4, "{asked:?}");
        assert!(asked[..3].iter().all(|q| q.starts_with("Key passphrase")), "{asked:?}");
        assert!(asked[1].contains("didn't open the key") && asked[3].contains("didn't open the key"), "{asked:?}");
    }

    /// The trusted kind of host key is asked for first, so a server that gained another kind
    /// still shows the one that's known.
    #[test]
    fn the_trusted_kind_of_host_key_comes_first() {
        test_home();
        let to = Endpoint { host: "rsa-only.test".into(), port: 22, ..Default::default() };
        let first = || client_config(&Options::of(None), &to).preferred.key[0].clone();
        assert_eq!(first().as_str(), "ssh-ed25519");
        config::Known::with(|k| k.ssh.insert("rsa-only.test:22".into(), "ssh-rsa AAAA".into())).unwrap();
        assert_eq!(first().as_str(), "rsa-sha2-512");
        assert_eq!(client_config(&Options::of(None), &to).preferred.key.len(), Preferred::DEFAULT.key.len());
    }

    /// A server with old key exchanges alone is asked about once a run; a no connects nowhere. One that
    /// hangs up after its own number of wrong passwords has refused the login, not gone away.
    #[tokio::test(flavor = "multi_thread")]
    async fn old_servers_are_asked_about_and_hanging_up_is_a_refusal() {
        test_home();
        // (Old in its key exchange alone, in all it says, and as old as it gets.)
        for age in 0..3 {
            let mut c = russh::server::Config::default();
            c.keys = vec![certs::tests::key()];
            c.max_auth_attempts = 3;
            c.auth_rejection_time = Duration::ZERO;
            c.preferred.kex = Cow::Owned(vec![kex::DH_G14_SHA1]);
            if age > 0 {
                c.preferred.mac = Cow::Owned(vec![mac::HMAC_SHA1]);
                c.preferred.cipher = Cow::Owned(vec![[cipher::AES_128_CBC, cipher::TRIPLE_DES_CBC][age - 1]]);
            }
            if age > 1 {
                c.preferred.key = Cow::Owned(vec![keys::Algorithm::Dsa]);
                c.keys = vec![PrivateKey::random(&mut keys::key::safe_rng(), keys::Algorithm::Dsa).unwrap()];
            }
            let port = serve_echo(c).await;
            let target = Endpoint { host: "127.0.0.1".into(), port, user: "nobody".into(), ..Default::default() };
            let go = async |yes: bool| {
                let (prompter, rx) = Prompter::new();
                let asked = Arc::new(Mutex::new(vec![]));
                let a = asked.clone();
                std::thread::spawn(move || {
                    for req in rx {
                        a.lock().unwrap().push(req.title.clone());
                        let _ = req.reply.send(match req.title.as_str() {
                            "Old encryption" => yes.then(Default::default),
                            "Password" => Some(("wrong".into(), false)),
                            _ => Some(Default::default()),
                        });
                    }
                });
                let e = connect(&target, None, &Options::of(None), &prompter, None).await.map(drop).unwrap_err();
                (format!("{e:#}"), refused(&e), asked.lock().unwrap().iter().filter(|t| *t == "Old encryption").count())
            };
            let (said, no, asked) = go(false).await;
            assert!(no && asked == 1, "{said}");
            let (said, no, asked) = go(true).await;
            assert!(no && asked == 1 && said.contains("authentication failed"), "{said}");
            assert_eq!(go(false).await.2, 0, "asked once a run");
        }
    }

    /// A server that takes keys only is not asked with passwords, and a saved one is kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_keys_only_server_is_not_given_passwords() {
        test_home();
        let mut c = russh::server::Config::default();
        (c.keys, c.methods) = (vec![certs::tests::key()], russh::MethodSet::from(&[MethodKind::PublicKey][..]));
        let port = serve_echo(c).await;
        let id = format!("tester@127.0.0.1:{port}");
        config::remember(&id, "saved").unwrap();
        let (prompter, rx) = Prompter::new();
        let asked = Arc::new(Mutex::new(vec![]));
        let a = asked.clone();
        std::thread::spawn(move || {
            for req in rx {
                a.lock().unwrap().push(req.title.clone());
                let _ = req.reply.send((req.title == "Unknown host key").then(Default::default));
            }
        });
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
        let e = connect(&target, None, &Options::of(None), &prompter, None).await.map(drop).unwrap_err();
        assert!(refused(&e) && format!("{e:#}").contains("takes keys only"), "{e:#}");
        assert!(!asked.lock().unwrap().iter().any(|t| t == "Password"), "{:?}", asked.lock().unwrap());
        assert_eq!(config::login(&id), Ok(Some("saved".into())));
    }

    /// A client asked the echo server for agent forwarding.
    /// The command lines the test server was asked to run.
    static EXECED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub(crate) fn execed() -> Vec<String> {
        EXECED.lock().unwrap().clone()
    }
    static AGENT_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The server may reach this computer's SSH agent only on a connection that asked for it.
    #[tokio::test(flavor = "multi_thread")]
    async fn agent_forwarding_only_when_asked() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), key: Default::default(), ..Default::default() };
        let open = |agent_forward: bool| {
            let ssh = config::Ssh { target: target.clone(), agent_forward, ..Default::default() };
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let out = Arc::new(std::sync::Mutex::new(Vec::new()));
            let out2 = out.clone();
            tokio::spawn(async move {
                shell(&ssh, "xterm", (80, 24), &yes_prompter(), Default::default(), rx, move |b| out2.lock().unwrap().extend_from_slice(b)).await
            });
            (tx, out)
        };
        let (tx, out) = open(false);
        tx.send(Ctl::Input(b"\x01".to_vec())).unwrap();
        for _ in 0..200 {
            if !out.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(&out.lock().unwrap()[..], b"agent:refused");
        assert!(!AGENT_ASKED.load(Relaxed));
        let _ = tx.send(Ctl::Close);

        let (tx, _) = open(true);
        for _ in 0..200 {
            if AGENT_ASKED.load(Relaxed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(AGENT_ASKED.load(Relaxed), "asked the server to forward the agent");
        let _ = tx.send(Ctl::Close);
    }

    #[test]
    fn a_name_is_one_word_for_the_shell() {
        assert_eq!(quoted("/srv/it's $(here) \"x\""), r#"'/srv/it'\''s $(here) "x"'"#);
    }

    /// Opening the file panel while the shell prints without a pause: the panel opens, and the
    /// output, the typing and the close still work.
    #[tokio::test(flavor = "multi_thread")]
    async fn files_open_while_output_floods() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
        let ssh = config::Ssh { target, ..Default::default() };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let seen = Arc::new(AtomicU64::new(0));
        let s2 = seen.clone();
        let sh = tokio::spawn(async move { shell(&ssh, "xterm", (80, 24), &yes_prompter(), Default::default(), rx, move |b| _ = s2.fetch_add(b.len() as u64, Relaxed)).await });
        tx.send(Ctl::Input(b"\x06".to_vec())).unwrap();
        while seen.load(Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        for _ in 0..5 {
            let (reply, answer) = tokio::sync::oneshot::channel();
            tx.send(Ctl::Sftp(reply)).unwrap();
            tokio::time::timeout(Duration::from_secs(8), answer).await.expect("the panel opens").unwrap().unwrap();
        }
        tx.send(Ctl::Close).unwrap();
        tokio::time::timeout(Duration::from_secs(8), sh).await.expect("the tab closes").unwrap().unwrap();
    }

    /// A paste the server takes slower than it comes doesn't stop the output from being read, which
    /// would stop the whole connection, the paste with it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_large_paste_goes_out_while_output_comes() {
        const N: u64 = 12 << 20;
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
        let ssh = config::Ssh { target, ..Default::default() };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let sh = tokio::spawn(async move { shell(&ssh, "xterm", (80, 24), &yes_prompter(), Default::default(), rx, |_| {}).await });
        tx.send(Ctl::Input(b"\x0e".to_vec())).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (from, start) = (PASTED.load(Relaxed), std::time::Instant::now());
        tx.send(Ctl::Input(vec![b'\x0f'; N as usize])).unwrap();
        while PASTED.load(Relaxed) - from < N {
            assert!(start.elapsed().as_secs() < 30, "stuck after {} bytes", PASTED.load(Relaxed) - from);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tx.send(Ctl::Close).unwrap();
        sh.await.unwrap().unwrap();
    }

    /// A remote tunnel whose connection dropped comes back even while the server still holds the port
    /// for the dead one; a port refused from the start ends it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_remote_tunnel_waits_for_its_port() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let run = |listen_port: u16| {
            let ssh = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), password: Some("pw".into()), ..Default::default() };
            let t = Tunnel { name: "back".into(), kind: TunnelKind::Remote, ssh, bind: "127.0.0.1".into(), listen_port, dest_host: "127.0.0.1".into(), dest_port: 9, autostart: false };
            tokio::spawn(tunnel(t, None, yes_prompter(), Default::default(), |_| {}))
        };
        let refused = tokio::time::timeout(Duration::from_secs(10), run(REFUSED)).await.expect("it ends").unwrap();
        assert!(refused.is_err());
        let up = run(HELD);
        for _ in 0..200 {
            if HELD_ASKED.load(Relaxed) >= 3 {
                break;
            }
            assert!(!up.is_finished(), "the tunnel gave up: {:?}", up.await);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(HELD_ASKED.load(Relaxed) >= 3 && !up.is_finished());
        up.abort();
    }

    /// Hosts that want a one-time code beside the password: the password goes where it is asked for,
    /// the code is asked for in the server's words, and a wrong code doesn't cost the saved password.
    #[tokio::test(flavor = "multi_thread")]
    async fn asks_for_a_one_time_code() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let go = async |user: &str, code: &'static str| {
            let (prompter, rx) = Prompter::new();
            let asked = Arc::new(Mutex::new(vec![]));
            let a = asked.clone();
            std::thread::spawn(move || {
                for req in rx {
                    if req.title != "Unknown host key" {
                        a.lock().unwrap().push((req.text.clone(), req.input));
                    }
                    let _ = req.reply.send(match req.title.as_str() {
                        "Unknown host key" => Some(Default::default()),
                        _ if req.text.contains("Verification code") => Some((code.into(), false)),
                        _ => None,
                    });
                }
            });
            let target = Endpoint { host: "127.0.0.1".into(), port, user: user.into(), ..Default::default() };
            let ok = connect(&target, None, &Options::of(None), &prompter, None).await.is_ok();
            let asked = asked.lock().unwrap().clone();
            (ok, asked)
        };
        // The password method, then a code (shown as it's typed); and both asked for in turn.
        for (user, hidden) in [("password-code", false), ("pam-code", true)] {
            let id = format!("{user}@127.0.0.1:{port}");
            config::remember(&id, "pw").unwrap();
            let (ok, asked) = go(user, "123456").await;
            assert!(ok, "{user}: {asked:?}");
            assert_eq!(asked.len(), 1, "{user}: only the code is asked for: {asked:?}");
            assert!(asked[0].0.contains("Verification code:") && asked[0].1 == Some(hidden), "{user}: {asked:?}");
            let (ok, _) = go(user, "000000").await;
            assert!(!ok);
            assert_eq!(config::login(&id), Ok(Some("pw".into())), "{user}: a wrong code keeps the saved password");
        }
        // A plainly wrong password is still forgotten.
        let id = format!("tester@127.0.0.1:{port}");
        config::remember(&id, "old").unwrap();
        assert!(!go("tester", "").await.0);
        assert_eq!(config::login(&id), Ok(None));
    }

    /// Remote ports the echo server treats in its own way: always refused, and one that a dropped
    /// connection still holds (given, the connection cut, refused once, given again).
    const REFUSED: u16 = 7001;
    const HELD: u16 = 7002;
    static HELD_ASKED: AtomicU64 = AtomicU64::new(0);
    /// Bytes of a paste (0x0f) the echo server has taken, and not echoed.
    static PASTED: AtomicU64 = AtomicU64::new(0);

    /// Bytes the echo server has received, for the benchmark.
    static SUNK: AtomicU64 = AtomicU64::new(0);

    /// Echo server: accepts password "pw", echoes shell and direct-tcpip data, serves an
    /// in-memory SFTP subsystem.
    #[derive(Default)]
    struct Echo {
        /// The user "crowded": the second session channel asked for is refused.
        crowded: bool,
        /// The user "noforward": as `AllowTcpForwarding no`.
        noforward: bool,
        opened: u32,
        channels: std::collections::HashMap<russh::ChannelId, russh::Channel<russh::server::Msg>>,
        sftp: std::collections::HashSet<russh::ChannelId>,
    }

    impl russh::server::Handler for Echo {
        type Error = anyhow::Error;
        async fn subsystem_request(
            &mut self,
            id: russh::ChannelId,
            name: &str,
            s: &mut russh::server::Session,
        ) -> Result<()> {
            match (name, self.channels.remove(&id)) {
                // Takes data without echoing it (throughput benchmarks). The channel's handle is
                // dropped: russh also queues data there, and an unread queue stalls the server.
                ("sink", Some(_)) => {
                    self.sftp.insert(id);
                    s.channel_success(id)?;
                }
                ("sftp", Some(ch)) => {
                    self.sftp.insert(id);
                    s.channel_success(id)?;
                    russh_sftp::server::run(ch.into_stream(), MemFs::default()).await;
                }
                _ => s.channel_failure(id)?,
            }
            Ok(())
        }
        /// A command: answers with the command line it was given as its output, "warn" on standard
        /// error and the exit code 0; one naming `'fail'` ends with code 3 and `'sleep'` never
        /// answers. The line is kept in `EXECED`, for what a client's quoting came to.
        async fn exec_request(&mut self, id: russh::ChannelId, cmd: &[u8], s: &mut russh::server::Session) -> Result<()> {
            self.channels.remove(&id);
            let line = String::from_utf8_lossy(cmd).into_owned();
            EXECED.lock().unwrap().push(line.clone());
            s.channel_success(id)?;
            if line.contains("'sleep'") {
                return Ok(());
            }
            // A program the server's shell doesn't have: its words and code 127.
            if line.contains("'gone'") {
                s.extended_data(id, 1, b"sh: 1: gone: not found\n".to_vec())?;
                s.exit_status_request(id, 127)?;
                s.eof(id)?;
                s.close(id)?;
                return Ok(());
            }
            s.data(id, format!("ran: {line}").into_bytes())?;
            s.extended_data(id, 1, b"warn".to_vec())?;
            s.exit_status_request(id, if line.contains("'fail'") { 3 } else { 0 })?;
            s.eof(id)?;
            s.close(id)?;
            Ok(())
        }
        /// A shell's data comes to `data`: its handle is dropped, as an unread one stalls the server.
        async fn shell_request(&mut self, id: russh::ChannelId, _: &mut russh::server::Session) -> Result<()> {
            self.channels.remove(&id);
            Ok(())
        }
        async fn agent_request(&mut self, _: russh::ChannelId, _: &mut russh::server::Session) -> Result<bool> {
            AGENT_ASKED.store(true, Relaxed);
            Ok(true)
        }
        async fn tcpip_forward(&mut self, _: &str, port: &mut u32, s: &mut russh::server::Session) -> Result<bool> {
            if *port != HELD as u32 {
                return Ok(false);
            }
            let n = HELD_ASKED.fetch_add(1, Relaxed);
            if n == 0 {
                let h = s.handle();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let _ = h.disconnect(russh::Disconnect::ByApplication, "gone".into(), "en".into()).await;
                });
            }
            Ok(n != 1)
        }
        /// "password-code" wants a code after the password method; "pam-code" asks for both here.
        async fn auth_keyboard_interactive<'a>(&'a mut self, user: &str, _: &str, response: Option<russh::server::Response<'a>>) -> Result<russh::server::Auth> {
            use russh::server::Auth;
            let ask = |what: &'static str, echo| Auth::Partial { name: "".into(), instructions: "".into(), prompts: vec![(what.into(), echo)].into() };
            let said = response.and_then(|mut r| r.next());
            Ok(match (user, said.as_deref()) {
                ("password-code", None) => ask("Verification code: ", true),
                ("pam-code", None) => ask("Password: ", false),
                ("pam-code", Some(b"pw")) => ask("Verification code: ", false),
                ("password-code" | "pam-code", Some(b"123456")) => Auth::Accept,
                _ => Auth::reject(),
            })
        }
        async fn auth_password(&mut self, user: &str, pw: &str) -> Result<russh::server::Auth> {
            self.crowded = user == "crowded";
            self.noforward = user == "noforward";
            if user.ends_with("-code") {
                let partial_success = user == "password-code" && pw == "pw";
                return Ok(russh::server::Auth::Reject { proceed_with_methods: None, partial_success });
            }
            Ok(if pw == "pw" { russh::server::Auth::Accept } else { russh::server::Auth::reject() })
        }
        /// The user "touch" logs in with a security key's signature alone (russh has checked it).
        async fn auth_publickey(&mut self, user: &str, key: russh::server::VerifiedPublicKey<'_>) -> Result<russh::server::Auth> {
            let ok = user == "touch" && fido::is_sk(&key.public_key.algorithm());
            Ok(if ok { russh::server::Auth::Accept } else { russh::server::Auth::reject() })
        }
        /// A certificate logs in whom it names (russh has checked its dates and signatures; any
        /// authority is fine here).
        async fn auth_openssh_certificate(&mut self, user: &str, cert: &keys::Certificate) -> Result<russh::server::Auth> {
            let ok = cert.valid_principals().iter().any(|p| p == user);
            Ok(if ok { russh::server::Auth::Accept } else { russh::server::Auth::reject() })
        }
        async fn channel_open_session(
            &mut self,
            ch: russh::Channel<russh::server::Msg>,
            reply: russh::server::ChannelOpenHandle,
            _: &mut russh::server::Session,
        ) -> Result<()> {
            self.opened += 1;
            if self.crowded && self.opened == 2 {
                reply.reject(russh::ChannelOpenFailure::ResourceShortage).await;
                return Ok(());
            }
            self.channels.insert(ch.id(), ch);
            reply.accept().await;
            Ok(())
        }
        async fn channel_open_direct_tcpip(
            &mut self,
            _: russh::Channel<russh::server::Msg>,
            _: &str,
            port: u32,
            _: &str,
            _: u32,
            reply: russh::server::ChannelOpenHandle,
            _: &mut russh::server::Session,
        ) -> Result<()> {
            if self.noforward {
                reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            } else if port == 9 {
                reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            } else {
                reply.accept().await;
            }
            Ok(())
        }
        async fn data(&mut self, ch: russh::ChannelId, data: &[u8], s: &mut russh::server::Session) -> Result<()> {
            SUNK.fetch_add(data.len() as u64, Relaxed);
            if self.sftp.contains(&ch) {
                return Ok(());
            }
            if data == b"\x04" {
                // Ctrl+D at an empty prompt: the shell logs out, like a real one.
                s.exit_status_request(ch, 0)?;
                s.eof(ch)?;
                s.close(ch)?;
                return Ok(());
            }
            if data == b"\x01" {
                // Ctrl+A: try to reach the client's agent, and say whether that was allowed.
                let h = s.handle();
                tokio::spawn(async move {
                    let said: &[u8] = if h.channel_open_agent().await.is_ok() { b"agent:open" } else { b"agent:refused" };
                    let _ = h.data(ch, said.to_vec()).await;
                });
                return Ok(());
            }
            if data[0] == b'\x0f' {
                PASTED.fetch_add(data.len() as u64, Relaxed);
                tokio::time::sleep(Duration::from_millis(5)).await;
                return Ok(());
            }
            if data == b"\x0e" {
                // Ctrl+N: output that keeps coming, a few lines at a time.
                let h = s.handle();
                tokio::spawn(async move {
                    while h.data(ch, b"a line\r\n".to_vec()).await.is_ok() {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                });
                return Ok(());
            }
            if data == b"\x06" {
                // Ctrl+F: small pieces of output without a pause, until the client is gone.
                let h = s.handle();
                tokio::spawn(async move { while h.data(ch, b"a line of output\r\n".to_vec()).await.is_ok() {} });
                return Ok(());
            }
            if data == b"\x05" {
                // Ctrl+E: the server goes away mid-session, like a dropped network.
                s.disconnect(russh::Disconnect::ByApplication, "gone", "en")?;
                return Ok(());
            }
            s.data(ch, data.to_vec())?;
            Ok(())
        }
    }

    /// In-memory filesystem: enough SFTP for the file panel. `/mnt` counts as another file system:
    /// nothing is renamed in or out of it.
    #[derive(Default)]
    pub(crate) struct MemFs {
        pub files: std::collections::BTreeMap<String, Vec<u8>>,
        pub dirs: std::collections::BTreeSet<String>,
        /// Symlinks, and the full path each leads to.
        pub links: std::collections::BTreeMap<String, String>,
        /// Names a hostile server adds to a folder's listing: the folder, the name.
        pub lies: Vec<(String, String)>,
        listed: bool,
        /// The user the server runs as, who owns what's made; None: it tells no owners.
        pub user: Option<u32>,
        /// Files owned by somebody else, and permissions other than 0644.
        pub owners: std::collections::BTreeMap<String, u32>,
        pub modes: std::collections::BTreeMap<String, u32>,
        /// The connection is lost after this many more changes; the files as they were then are in `left`.
        pub cut: Option<usize>,
        pub left: Arc<std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>>,
    }

    impl MemFs {
        /// The path with the links on the way followed, and the one at its end if `last`.
        fn real(&self, path: &str, last: bool) -> String {
            let mut at = path.to_string();
            for _ in 0..16 {
                let under = |l: &String| at.strip_prefix(l.as_str()).is_some_and(|r| r.starts_with('/') || (last && r.is_empty()));
                let Some((l, to)) = self.links.iter().find(|(l, _)| under(l)) else { break };
                at = format!("{to}{}", &at[l.len()..]);
            }
            at
        }

        fn attrs(&self, path: &str) -> Result<russh_sftp::protocol::FileAttributes, russh_sftp::protocol::StatusCode> {
            self.up()?;
            let (size, mode) = match self.files.get(path) {
                Some(f) => (f.len(), 0o100000 | self.modes.get(path).unwrap_or(&0o644)),
                None if path == "/" || self.dirs.contains(path) => (0, 0o040755),
                None if self.links.contains_key(path) => (0, 0o120777),
                None => return Err(russh_sftp::protocol::StatusCode::NoSuchFile),
            };
            let uid = self.user.map(|u| *self.owners.get(path).unwrap_or(&u));
            Ok(russh_sftp::protocol::FileAttributes { size: Some(size as u64), permissions: Some(mode), uid, gid: self.user, ..Default::default() })
        }

        /// Refuses everything once the connection is gone (`cut`), and notes what was left.
        fn up(&self) -> Result<(), russh_sftp::protocol::StatusCode> {
            if self.cut != Some(0) {
                return Ok(());
            }
            *self.left.lock().unwrap() = self.files.clone();
            Err(russh_sftp::protocol::StatusCode::ConnectionLost)
        }

        /// Counts a change to the files.
        fn change(&mut self) -> Result<(), russh_sftp::protocol::StatusCode> {
            self.up()?;
            self.cut = self.cut.map(|n| n - 1);
            Ok(())
        }
    }

    /// An SFTP session on `fs`, without SSH under it.
    pub(crate) async fn mem_sftp(fs: MemFs) -> russh_sftp::client::SftpSession {
        let (client, server) = tokio::io::duplex(1 << 20);
        tokio::spawn(async move { russh_sftp::server::run(server, fs).await });
        russh_sftp::client::SftpSession::new(client).await.unwrap()
    }

    impl russh_sftp::server::Handler for MemFs {
        type Error = russh_sftp::protocol::StatusCode;
        fn unimplemented(&self) -> Self::Error {
            russh_sftp::protocol::StatusCode::OpUnsupported
        }
        async fn realpath(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Name, Self::Error> {
            let path = if path == "." { "/".into() } else { self.real(&path, true) };
            Ok(russh_sftp::protocol::Name { id, files: vec![russh_sftp::protocol::File::dummy(path)] })
        }
        async fn stat(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Attrs, Self::Error> {
            Ok(russh_sftp::protocol::Attrs { id, attrs: self.attrs(&self.real(&path, true))? })
        }
        async fn lstat(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Attrs, Self::Error> {
            Ok(russh_sftp::protocol::Attrs { id, attrs: self.attrs(&self.real(&path, false))? })
        }
        async fn setstat(
            &mut self,
            id: u32,
            path: String,
            attrs: russh_sftp::protocol::FileAttributes,
        ) -> Result<russh_sftp::protocol::Status, Self::Error> {
            self.change()?;
            if let Some(m) = attrs.permissions {
                self.modes.insert(self.real(&path, true), m & 0o7777);
            }
            Ok(ok(id))
        }
        async fn mkdir(
            &mut self,
            id: u32,
            path: String,
            _: russh_sftp::protocol::FileAttributes,
        ) -> Result<russh_sftp::protocol::Status, Self::Error> {
            let path = self.real(&path, false);
            if self.attrs(&path).is_ok() {
                return Err(russh_sftp::protocol::StatusCode::Failure);
            }
            self.dirs.insert(path);
            Ok(ok(id))
        }
        async fn rmdir(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Status, Self::Error> {
            let path = self.real(&path, false);
            let under = format!("{path}/");
            let full = self.files.keys().chain(&self.dirs).chain(self.links.keys()).any(|p| p.starts_with(&under));
            if full || !self.dirs.remove(&path) {
                return Err(russh_sftp::protocol::StatusCode::Failure);
            }
            Ok(ok(id))
        }
        async fn rename(&mut self, id: u32, from: String, to: String) -> Result<russh_sftp::protocol::Status, Self::Error> {
            self.change()?;
            let (from, to) = (self.real(&from, false), self.real(&to, false));
            if self.attrs(&to).is_ok() || from.starts_with("/mnt") != to.starts_with("/mnt") {
                return Err(russh_sftp::protocol::StatusCode::Failure);
            }
            self.attrs(&from)?;
            let moved = |p: &String| p.strip_prefix(&from).filter(|r| r.is_empty() || r.starts_with('/')).map(|r| format!("{to}{r}"));
            self.files = std::mem::take(&mut self.files).into_iter().map(|(p, f)| (moved(&p).unwrap_or(p), f)).collect();
            self.modes = std::mem::take(&mut self.modes).into_iter().map(|(p, m)| (moved(&p).unwrap_or(p), m)).collect();
            self.owners = std::mem::take(&mut self.owners).into_iter().map(|(p, o)| (moved(&p).unwrap_or(p), o)).collect();
            self.links = std::mem::take(&mut self.links).into_iter().map(|(p, t)| (moved(&p).unwrap_or(p), t)).collect();
            self.dirs = std::mem::take(&mut self.dirs).into_iter().map(|p| moved(&p).unwrap_or(p)).collect();
            Ok(ok(id))
        }
        async fn open(
            &mut self,
            id: u32,
            path: String,
            flags: russh_sftp::protocol::OpenFlags,
            attrs: russh_sftp::protocol::FileAttributes,
        ) -> Result<russh_sftp::protocol::Handle, Self::Error> {
            let path = self.real(&path, true);
            if flags.contains(russh_sftp::protocol::OpenFlags::CREATE) {
                self.change()?;
                if !self.files.contains_key(&path) {
                    self.modes.extend(attrs.permissions.map(|m| (path.clone(), m & 0o7777)));
                } else if flags.contains(russh_sftp::protocol::OpenFlags::EXCLUDE) {
                    return Err(russh_sftp::protocol::StatusCode::Failure);
                }
                self.files.insert(path.clone(), vec![]);
            } else if !self.files.contains_key(&path) {
                return Err(russh_sftp::protocol::StatusCode::NoSuchFile);
            }
            Ok(russh_sftp::protocol::Handle { id, handle: path.into() })
        }
        async fn write(
            &mut self,
            id: u32,
            h: russh_sftp::protocol::SftpHandle,
            offset: u64,
            data: Vec<u8>,
        ) -> Result<russh_sftp::protocol::Status, Self::Error> {
            self.change()?;
            let f = self.files.get_mut(&name(&h)).ok_or(russh_sftp::protocol::StatusCode::NoSuchFile)?;
            let end = offset as usize + data.len();
            if f.len() < end {
                f.resize(end, 0);
            }
            f[offset as usize..end].copy_from_slice(&data);
            Ok(ok(id))
        }
        async fn read(
            &mut self,
            id: u32,
            h: russh_sftp::protocol::SftpHandle,
            offset: u64,
            len: u32,
        ) -> Result<russh_sftp::protocol::Data, Self::Error> {
            let f = self.files.get(&name(&h)).ok_or(russh_sftp::protocol::StatusCode::NoSuchFile)?;
            let start = (offset as usize).min(f.len());
            if start == f.len() {
                return Err(russh_sftp::protocol::StatusCode::Eof);
            }
            let end = (start + len as usize).min(f.len());
            Ok(russh_sftp::protocol::Data { id, data: f[start..end].to_vec() })
        }
        async fn fstat(&mut self, id: u32, h: russh_sftp::protocol::SftpHandle) -> Result<russh_sftp::protocol::Attrs, Self::Error> {
            let attrs = russh_sftp::protocol::FileAttributes {
                size: self.files.get(&name(&h)).map(|f| f.len() as u64),
                ..Default::default()
            };
            Ok(russh_sftp::protocol::Attrs { id, attrs })
        }
        async fn close(&mut self, id: u32, _: russh_sftp::protocol::SftpHandle) -> Result<russh_sftp::protocol::Status, Self::Error> {
            Ok(ok(id))
        }
        async fn opendir(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Handle, Self::Error> {
            self.listed = false;
            Ok(russh_sftp::protocol::Handle { id, handle: path.into() })
        }
        async fn readdir(&mut self, id: u32, h: russh_sftp::protocol::SftpHandle) -> Result<russh_sftp::protocol::Name, Self::Error> {
            if std::mem::replace(&mut self.listed, true) {
                return Err(russh_sftp::protocol::StatusCode::Eof);
            }
            let dir = self.real(&name(&h), true);
            let under = format!("{}/", dir.trim_end_matches('/'));
            let all = self.files.keys().chain(&self.dirs).chain(self.links.keys());
            let mut files: Vec<_> = all
                .filter_map(|p| p.strip_prefix(&under).filter(|n| !n.contains('/')).map(|n| (n, self.attrs(p))))
                .map(|(n, a)| russh_sftp::protocol::File::new(n, a.unwrap()))
                .collect();
            for (_, n) in self.lies.iter().filter(|(d, _)| *d == dir) {
                files.push(russh_sftp::protocol::File::new(n.as_str(), self.attrs("/lie").unwrap()));
            }
            Ok(russh_sftp::protocol::Name { id, files })
        }
        async fn remove(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Status, Self::Error> {
            self.change()?;
            let path = self.real(&path, false);
            self.modes.remove(&path);
            let gone = self.links.remove(&path).is_some() || self.files.remove(&path).is_some();
            if gone { Ok(ok(id)) } else { Err(russh_sftp::protocol::StatusCode::NoSuchFile) }
        }
    }

    /// The file a handle names: the test server hands out each file's path as its handle.
    fn name(h: &russh_sftp::protocol::SftpHandle) -> String {
        String::from_utf8_lossy(h.as_bytes()).into_owned()
    }

    fn ok(id: u32) -> russh_sftp::protocol::Status {
        russh_sftp::protocol::Status {
            id,
            status_code: russh_sftp::protocol::StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        }
    }

    /// Ctrl+D logs out: the shell ends cleanly (its tab closes), not with "connection lost".
    #[tokio::test(flavor = "multi_thread")]
    async fn ctrl_d_ends_the_shell() {
        let _home = test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;
        let (prompter, rx) = Prompter::new();
        std::thread::spawn(move || {
            for req in rx {
                let a = match req.title.as_str() {
                    "Unknown host key" => Some((String::new(), false)),
                    "Password" => Some(("pw".into(), false)),
                    _ => None,
                };
                let _ = req.reply.send(a);
            }
        });
        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), key: Default::default(), ..Default::default() };
        let ssh = config::Ssh { target, ..Default::default() };
        let run = |key: &'static [u8]| {
            let (ssh, prompter) = (ssh.clone(), prompter.clone());
            async move {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                let sh = tokio::spawn(async move { shell(&ssh, "xterm", (80, 24), &prompter, Default::default(), rx, |_| {}).await });
                tx.send(Ctl::Input(key.to_vec())).unwrap();
                tokio::time::timeout(Duration::from_secs(10), sh).await.expect("shell still running").unwrap()
            }
        };
        let r = run(b"\x04").await;
        assert!(r.is_ok(), "{r:?}");
        // The server dropping the connection is "lost": the tab may reconnect by itself.
        let r = run(b"\x05").await;
        assert!(r.as_ref().is_err_and(|e| e.is::<Lost>()), "{r:?}");
    }

    /// End to end against an in-process server: host-key prompt, password auth
    /// (wrong first, then right), shell echo, and a local tunnel.
    #[tokio::test(flavor = "multi_thread")]
    async fn shell_and_tunnel_against_local_server() {
        test_home();
        let port = echo_server(russh::Preferred::DEFAULT).await;

        let (prompter, rx) = Prompter::new();
        let seen = Arc::new(std::sync::Mutex::new(vec![]));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            let mut wrong_once = true;
            for req in rx {
                seen2.lock().unwrap().push(req.title.clone());
                let answer = match (req.title.as_str(), req.input) {
                    ("Unknown host key", None) => Some((String::new(), false)),
                    ("Password", _) if std::mem::take(&mut wrong_once) => Some(("nope".into(), false)),
                    ("Password", _) => Some(("pw".into(), false)),
                    _ => None, // e.g. passphrase for the developer's own ~/.ssh keys
                };
                let _ = req.reply.send(answer);
            }
        });

        let target = Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), key: Default::default(), ..Default::default() };
        let ssh = config::Ssh { target: target.clone(), command: "hello".into(), ..Default::default() };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let out = Arc::new(std::sync::Mutex::new(Vec::new()));
        let out2 = out.clone();
        let sh = tokio::spawn(async move {
            shell(&ssh, "xterm", (80, 24), &prompter.clone(), Default::default(), rx, move |b| out2.lock().unwrap().extend_from_slice(b))
                .await
        });
        tx.send(Ctl::Input(b"ping".to_vec())).unwrap();
        for _ in 0..100 {
            if out.lock().unwrap().ends_with(b"hello\nping") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(&out.lock().unwrap()[..], b"hello\nping");

        // SFTP on the same connection: upload, list, download, delete.
        let (reply, sftp) = tokio::sync::oneshot::channel();
        tx.send(Ctl::Sftp(reply)).unwrap();
        let sftp = sftp.await.unwrap().unwrap().0;
        assert_eq!(sftp.canonicalize(".").await.unwrap(), "/");
        let payload: Vec<u8> = (0..100_000u32).map(|i| i as u8).collect();
        let mut f = sftp.create("/big.bin").await.unwrap();
        f.write_all(&payload).await.unwrap();
        f.shutdown().await.unwrap();
        let names: Vec<_> = sftp.read_dir("/").await.unwrap().map(|e| (e.file_name(), e.metadata().len())).collect();
        assert_eq!(names, vec![("big.bin".to_string(), 100_000)]);
        let mut back = vec![];
        sftp.open("/big.bin").await.unwrap().read_to_end(&mut back).await.unwrap();
        assert!(back == payload, "downloaded {} bytes", back.len());
        sftp.remove_file("/big.bin").await.unwrap();
        assert_eq!(sftp.read_dir("/").await.unwrap().count(), 0);

        tx.send(Ctl::Close).unwrap();
        sh.await.unwrap().unwrap();
        // Closing the tab ends the connection, even with the SFTP panel still holding a channel.
        let gone = tokio::time::timeout(Duration::from_secs(5), sftp.read_dir("/")).await;
        assert!(matches!(gone, Ok(Err(_))), "the connection outlived the tab");
        let titles = seen.lock().unwrap().clone();
        assert_eq!(titles.iter().filter(|t| *t == "Unknown host key").count(), 1, "{titles:?}");
        assert_eq!(titles.iter().filter(|t| *t == "Password").count(), 2, "{titles:?}");
        let known = config::Known::with(|k| k.ssh.get(&format!("127.0.0.1:{port}")).cloned()).unwrap();
        assert!(known.as_deref().is_some_and(|k| k.starts_with("ssh-ed25519 ")), "{known:?}");

        // Local tunnel: listener -> direct-tcpip -> echo. Host key is now known: no new prompt.
        let (p2, rx2) = Prompter::new();
        std::thread::spawn(move || {
            for req in rx2 {
                let a = (req.title == "Password").then(|| ("pw".to_string(), false));
                let _ = req.reply.send(a);
            }
        });
        let lp = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let t = Tunnel {
            name: "t".into(),
            kind: TunnelKind::Local,
            ssh: target.clone(),
            bind: "127.0.0.1".into(),
            listen_port: lp,
            dest_host: "x".into(),
            dest_port: 1,
            autostart: false,
        };
        let traffic = Arc::new(Traffic::default());
        let task = tokio::spawn(tunnel(t, None, p2.clone(), traffic.clone(), |_| {}));
        let mut c = loop {
            if let Ok(c) = TcpStream::connect(("127.0.0.1", lp)).await {
                break c;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        c.write_all(b"through the tunnel").await.unwrap();
        let mut buf = [0u8; 18];
        tokio::time::timeout(Duration::from_secs(5), c.read_exact(&mut buf)).await.unwrap().unwrap();
        assert_eq!(&buf, b"through the tunnel");
        // The counter is bumped right after the write the client just read, so give it a moment.
        for _ in 0..50 {
            if traffic.back.load(Relaxed) == 18 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!((traffic.fwd.load(Relaxed), traffic.back.load(Relaxed), traffic.active.load(Relaxed)), (18, 18, 1));
        task.abort();

        // A shared login's gateway: a port forwarded to one host (RDP, VNC), and SOCKS5 (websites).
        let read = async |c: &mut TcpStream, n: usize| {
            let mut buf = vec![0u8; n];
            tokio::time::timeout(Duration::from_secs(5), c.read_exact(&mut buf)).await.unwrap().unwrap();
            buf
        };
        let f = forward(&target, Some(("x".into(), 1)), &p2).await.unwrap();
        let mut c = TcpStream::connect(("127.0.0.1", f.port)).await.unwrap();
        c.write_all(b"via gateway").await.unwrap();
        assert_eq!(read(&mut c, 11).await, b"via gateway");
        // Another user's program gets nothing through it, nor through a website's SOCKS5 port.
        for dest in [Some(("x".into(), 1)), None] {
            let f = forward(&target, dest, &p2).await.unwrap();
            crate::peer::STRANGERS.lock().unwrap().push(f.port);
            let mut c = TcpStream::connect(("127.0.0.1", f.port)).await.unwrap();
            let _ = c.write_all(&[5, 1, 0]).await;
            let got =
                tokio::time::timeout(Duration::from_secs(5), c.read(&mut [0u8; 3])).await.expect("closed at once");
            assert!(matches!(got, Ok(0) | Err(_)), "another user's program was served: {got:?}");
            crate::peer::STRANGERS.lock().unwrap().retain(|p| *p != f.port);
        }
        let s = forward(&target, None, &p2).await.unwrap();
        let mut c = TcpStream::connect(("127.0.0.1", s.port)).await.unwrap();
        c.write_all(&[5, 1, 0]).await.unwrap();
        assert_eq!(read(&mut c, 2).await, [5, 0]);
        c.write_all(&[5, 1, 0, 3, 1, b'x', 0, 1]).await.unwrap();
        assert_eq!(read(&mut c, 10).await[1], 0, "SOCKS5 CONNECT succeeds");
        c.write_all(b"socks").await.unwrap();
        assert_eq!(read(&mut c, 5).await, b"socks");
        // Dropping the forward closes its port.
        let port = s.port;
        drop(s);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err(), "the gateway port outlived its tab");

        // The link drops (a relay in between is cut): the forward connects again by itself and
        // its port, which stayed open, works again.
        let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rport = relay.local_addr().unwrap().port();
        let links: Arc<Mutex<Vec<tokio::task::AbortHandle>>> = Default::default();
        let links2 = links.clone();
        tokio::spawn(async move {
            while let Ok((mut a, _)) = relay.accept().await {
                let mut b = TcpStream::connect(("127.0.0.1", target.port)).await.unwrap();
                let copy = tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
                });
                links2.lock().unwrap().push(copy.abort_handle());
            }
        });
        let (p3, rx3) = Prompter::new();
        std::thread::spawn(move || {
            for req in rx3 {
                let a = match req.title.as_str() {
                    "Unknown host key" => Some((String::new(), false)),
                    "Password" => Some(("pw".to_string(), false)),
                    _ => None,
                };
                let _ = req.reply.send(a);
            }
        });
        let via = Endpoint { host: "127.0.0.1".into(), port: rport, user: "tester".into(), ..Default::default() };
        let f = forward(&via, Some(("x".into(), 1)), &p3).await.unwrap();
        let mut c = TcpStream::connect(("127.0.0.1", f.port)).await.unwrap();
        c.write_all(b"before").await.unwrap();
        assert_eq!(read(&mut c, 6).await, b"before");
        links.lock().unwrap().drain(..).for_each(|l| l.abort());
        let mut back = false;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let Ok(mut c) = TcpStream::connect(("127.0.0.1", f.port)).await else { continue };
            if c.write_all(b"after").await.is_err() {
                continue;
            }
            let mut buf = [0u8; 5];
            if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(1), c.read_exact(&mut buf)).await {
                back = &buf == b"after";
                break;
            }
        }
        assert!(back, "the gateway didn't come back after its link dropped");
        assert_eq!(links.lock().unwrap().len(), 1, "one new connection");
    }
}
