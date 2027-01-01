//! Cloud sync (docs/sync.md): the encrypted sessions and trusted keys, and the recovery key, go
//! to a sync server and other devices' changes come back; so do the settings, the backgrounds and
//! the saved logins and the SSH key pairs, each only when ticked. The server only ever holds ciphertext and the
//! passphrase-sealed recovery key.
//!
//! When only one side changed, its copy replaces the other's whole (deletions included). When
//! both did, nothing is merged: the person picks this device's copy or the cloud's, seeing when
//! and where each was last changed. A new device joins with the recovery passphrase, which
//! unseals the account's data key.

use crate::config::{Known, Store};
use crate::settings::Settings;
use crate::shield::Secret;
use crate::vault::{self, Key};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// What a device has, decrypted.
#[derive(Clone)]
pub struct Device {
    pub key: Key,
    pub store: Store,
    pub known: Known,
    /// `recovery.key`'s text; None until a recovery passphrase is set.
    pub recovery: Option<String>,
    pub state: State,
    /// When this device's data last changed (Unix seconds), if known.
    pub changed: Option<u64>,
    /// Which optional files this device syncs, and its copy of each (`Extras::local`). A pull
    /// puts the cloud's copy of the ticked ones here, for the caller to write.
    pub pick: Pick,
    pub extras: Extras,
}

/// Which optional files a person ticked in Settings > Account and sync.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Pick {
    pub settings: bool,
    pub backgrounds: bool,
    pub logins: bool,
    pub ssh_keys: bool,
}

impl Pick {
    pub fn of(s: &Settings) -> Self {
        Self { settings: s.sync_settings, backgrounds: s.sync_backgrounds, logins: s.sync_logins, ssh_keys: s.sync_ssh_keys }
    }

    /// Whether the file in slot `i` of `NAMES` is ticked.
    fn has(self, i: usize) -> bool {
        [self.settings, self.logins, self.backgrounds, self.ssh_keys][i]
    }
}

/// The optional vault files, in `Extras::slots` order, and the biggest sealed file the server
/// takes of each (docs/sync.md "Caps").
const NAMES: [(&str, usize); 4] = [("settings", 256 << 10), ("logins", 1 << 20), ("background", BACKGROUND_CAP), ("ssh-keys", 1 << 20)];

/// 3.5 MiB: a 2.5 MB picture, the biggest the app takes, stored as a base64 `data:` URL and sealed.
const BACKGROUND_CAP: usize = 7 << 19;

/// What sealing adds to a file: the magic, the nonce and the tag.
const SEALED: usize = 4 + 24 + 16;

/// The optional files as plain text. None: this device doesn't sync it, or doesn't have it.
#[derive(Clone, Default, PartialEq)]
pub struct Extras {
    /// `Settings::for_cloud` as TOML.
    pub settings: Option<String>,
    /// `logins.xtm`'s text.
    pub logins: Option<String>,
    /// `background.xtm`'s text: the window's background every workspace shows. A workspace's
    /// own stays on its device.
    /// ponytail: one file in the contract; a file per workspace needs the server to take a
    /// map of them, when someone wants theirs on every device.
    pub background: Option<String>,
    /// The key pairs of `~/.ssh` (`sshkeys::bundle`). A pull only adds the keys this computer
    /// lacks (`sshkeys::add_missing`).
    pub ssh_keys: Option<String>,
}

/// Sizes only: the saved logins and private keys are in here, and a debug print must not show passwords.
impl std::fmt::Debug for Extras {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Extras({:?})", self.slots().map(|s| s.as_ref().map(String::len)))
    }
}

impl Extras {
    /// Whether writing these (what a sync brought) would write over something changed on this device meanwhile:
    /// the settings, logins or background are no longer what was `sent`. SSH keys are only ever added.
    pub fn overwrites(&self, sent: &Extras, here: &Extras) -> bool {
        let slots = self.slots().into_iter().zip(sent.slots()).zip(here.slots());
        slots.take(3).any(|((coming, sent), here)| coming != sent && here != sent && here != coming)
    }

    /// This device's copy of each ticked file; the others aren't even read.
    pub fn local(s: &Settings, pick: Pick) -> Self {
        let file = |i: usize| pick.has(i).then(|| crate::config::read_if(NAMES[i].0)).flatten();
        Self {
            settings: pick.settings.then(|| toml::to_string_pretty(&s.for_cloud()).ok()).flatten(),
            logins: file(1),
            background: file(2),
            ssh_keys: pick.ssh_keys.then(crate::sshkeys::bundle).flatten(),
        }
    }

    fn slots(&self) -> [&Option<String>; 4] {
        [&self.settings, &self.logins, &self.background, &self.ssh_keys]
    }

    fn slots_mut(&mut self) -> [&mut Option<String>; 4] {
        [&mut self.settings, &mut self.logins, &mut self.background, &mut self.ssh_keys]
    }

    /// Only the ticked files.
    fn picked(&self, pick: Pick) -> Self {
        let mut e = self.clone();
        for (i, slot) in e.slots_mut().into_iter().enumerate() {
            if !pick.has(i) {
                *slot = None;
            }
        }
        e
    }
}

/// Where this device stands with the server (`sync.xtm`).
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
pub struct State {
    /// The server's revision this device last matched.
    pub revision: u64,
    /// Digest of what was in sync then; anything else means this device changed since.
    pub synced: String,
    /// Which optional files (`NAMES`) were ticked then. One ticked since is no change made here: the
    /// account's copy of it wins. None: written by an older version, or never in sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<[bool; 4]>,
    /// The digest of the account's recovery key then, which tells which side changed it since. None: written by an
    /// older version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
}

/// Which copy wins a conflict.
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Local,
    Remote,
}

/// One side of a conflict, for the person choosing.
#[derive(Serialize, Default, Clone, Debug)]
pub struct Side {
    /// Last changed (Unix seconds).
    pub at: Option<u64>,
    pub device: String,
    /// "Windows", "Linux" or "macOS".
    pub os: String,
    /// Where the change was uploaded from, as the server saw it; empty for this device.
    pub ip: String,
    pub location: String,
    pub sessions: usize,
    pub tunnels: usize,
    pub keys: usize,
}

#[derive(Serialize, Clone, Debug)]
pub struct Conflict {
    pub local: Side,
    pub remote: Side,
    /// Why the account's copy isn't taken without asking ([`doubt`]): "recovery" or "stale"; None when both
    /// sides changed.
    pub warning: Option<&'static str>,
}

#[derive(Serialize, Default, Debug)]
pub struct Outcome {
    /// Changes came from the server.
    pub pulled: bool,
    /// This device's changes went up.
    pub pushed: bool,
    /// Among them the account's copy of an optional file ticked here since the last sync, over this device's own.
    pub took: bool,
    /// Both sides changed: nothing happened yet; ask, then sync again with a [`Choice`].
    pub conflict: Option<Conflict>,
    /// The account's storage, as the server last said.
    pub quota: Option<Quota>,
    /// The SSH keys the pulled copy held, `None` when it had none (for [`push_keys`]).
    #[serde(skip)]
    pub cloud_keys: Option<String>,
    /// A pull left this device's newer recovery key in place: it still has to go up (for [`push_keys`]).
    #[serde(skip)]
    pub kept_recovery: bool,
}

/// The server holds a vault this device's key can't open: join it with the recovery passphrase.
#[derive(Debug)]
pub struct NeedsPassphrase;

impl std::fmt::Display for NeedsPassphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("This account's data was set up on another device: enter its recovery passphrase to join.")
    }
}

impl std::error::Error for NeedsPassphrase {}

#[derive(Serialize, Deserialize)]
struct Files {
    sessions: String,
    known: String,
    /// Sealed [`Meta`]: which device uploaded this and when. Absent from older uploads.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    meta: String,
    /// The optional files (`NAMES`), each sealed under its own name. Absent: not synced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    logins: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background: Option<String>,
    #[serde(rename = "ssh-keys", default, skip_serializing_if = "Option::is_none")]
    ssh_keys: Option<String>,
}

/// Who uploaded a revision and what it held, sealed with the data: the server never sees it.
#[derive(Serialize, Deserialize, Default)]
struct Meta {
    device: String,
    os: String,
    at: u64,
    /// The revision the upload was to become, and digests of its recovery key and of its other files
    /// ([`files_digest`]): what [`doubt`] holds the server's answer to. Older uploads have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<String>,
}

fn sha(text: &str) -> String {
    vault::hex(&Sha256::digest(text.as_bytes()))
}

/// One digest of every sealed file of an upload but `meta`.
fn files_digest(f: &Files) -> String {
    let optional = [&f.settings, &f.logins, &f.background, &f.ssh_keys].map(|s| s.as_deref().unwrap_or(""));
    sha(&[f.sessions.as_str(), f.known.as_str()].into_iter().chain(optional).collect::<Vec<_>>().join("\0"))
}

/// What the server recorded about the upload that made the current revision.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Updated {
    at: Option<u64>,
    ip: String,
    location: String,
}

/// The account's storage: bytes held and bytes allowed. Servers that don't say give none.
#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq)]
pub struct Quota {
    pub used: u64,
    pub total: u64,
}

#[derive(Deserialize)]
struct Remote {
    revision: u64,
    files: Files,
    recovery: String,
    #[serde(default)]
    updated: Updated,
    #[serde(default)]
    quota: Option<Quota>,
}

pub struct Api {
    url: String,
    token: Secret,
    http: reqwest::Client,
}

/// Biggest answer accepted (the API caps files at a few MB).
const MAX: usize = 32 << 20;

/// xtermium's sync server, the one the app talks to: Settings has no address to change.
/// `XTERMIUM_SYNC_URL` points a development build at another (as `XTERMIUM_HOME` moves the data).
pub const DEFAULT_URL: &str = "https://account.xtermium.com";

/// The server's address without a trailing slash ("": xtermium's): HTTPS unless it's this computer.
fn base(url: &str) -> Result<String> {
    let fixed = std::env::var("XTERMIUM_SYNC_URL").unwrap_or_else(|_| DEFAULT_URL.into());
    let base = url.trim().trim_end_matches('/');
    let base = if base.is_empty() { fixed.trim().trim_end_matches('/') } else { base };
    // By the parsed host: `http://localhost:@evil.example` is evil.example (`localhost:` is a
    // user name there), which a look at the text alone would take for this computer.
    let url = reqwest::Url::parse(base).map_err(|_| anyhow!("That isn't a web address."))?;
    let local = url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if url.scheme() != "https" && !local {
        bail!("The sync server address must start with https://");
    }
    Ok(base.into())
}

fn client() -> Result<reqwest::Client> {
    // A server that's down fails in 10 s (and the retry schedule starts), not at the 30 s cap.
    Ok(reqwest::Client::builder().connect_timeout(std::time::Duration::from_secs(10)).timeout(std::time::Duration::from_secs(30)).build()?)
}

/// The server's own words for a refusal (`{"error": "…"}`), if it gave any.
fn said(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    v["error"].as_str().map(str::to_string).filter(|s| !s.is_empty())
}

/// A refusal the app acts on by itself rather than only showing (docs/sync.md "Status codes").
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Trouble {
    /// 401 or 403 from the server itself (a JSON `error`): the token no longer works. Sign in
    /// again. The same statuses from Cloudflare, an HTML page from a bot block or challenge, are
    /// `Later`: the token is fine.
    SignedOut,
    /// 402: uploading needs Pro; the server's sentence, shown with a link to get it.
    NeedsPro { message: String },
    /// 429, 503, Cloudflare's "origin down" or bot block, or no connection at all: try again in
    /// `after` seconds, with backoff.
    Later { after: u64 },
    /// A 429 from the server itself, on a `call`: its sentence ("Too many tries at a passcode…")
    /// for the person, and like `Later`, worth trying again in `after` seconds.
    Busy { message: String, after: u64 },
    /// A 409 on a `call`: what was sent clashes with what the server has, in its own words.
    Taken { message: String },
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::SignedOut => write!(f, "Signed out: sign in again to sync."),
            Self::NeedsPro { message } | Self::Busy { message, .. } | Self::Taken { message } => write!(f, "{message}"),
            Self::Later { .. } => write!(f, "The sync server can't be reached right now."),
        }
    }
}

impl std::error::Error for Trouble {}

/// Sends, and reads the answer up to `MAX`: the status, the body and `Retry-After` in seconds
/// (30 when the server didn't say). Not reaching the server at all is `Trouble::Later`.
async fn fetch(req: reqwest::RequestBuilder) -> Result<(u16, Vec<u8>, u64)> {
    let mut resp = req.send().await.map_err(|_| Trouble::Later { after: 30 })?;
    let status = resp.status().as_u16();
    let after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse().ok()).unwrap_or(30);
    let mut body = vec![];
    while let Some(chunk) = resp.chunk().await.context("sync server")? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX {
            bail!("the sync server's answer is too big");
        }
    }
    Ok((status, body, after))
}

/// The statuses every signed-in call answers the same way, as the `Trouble` they are.
fn trouble(status: u16, after: u64, body: &[u8]) -> Option<Trouble> {
    Some(match status {
        // Cloudflare's bot blocks and challenges are 403 (or 401) too, as an HTML page: the server
        // always refuses in JSON, so only its own word signs the app out.
        401 | 403 if said(body).is_some() => Trouble::SignedOut,
        401 | 403 => Trouble::Later { after },
        402 => Trouble::NeedsPro { message: said(body).unwrap_or_else(|| "Syncing needs Pro.".into()) },
        // 502, 504 and 520–530 are Cloudflare's own answers while the server or its tunnel is down.
        429 | 502..=504 | 520..=530 => Trouble::Later { after },
        _ => return None,
    })
}

/// A JSON POST; `token` makes it a signed-in one.
async fn post(url: String, token: Option<&Secret>, body: serde_json::Value) -> Result<(u16, Vec<u8>, u64)> {
    let mut req = client()?.post(url).header("Content-Type", "application/json").body(body.to_string());
    if let Some(t) = token {
        req = req.bearer_auth(t.open()?.as_str());
    }
    fetch(req).await
}

/// A signed-in call to another of the server's routes, with its JSON answer (`Null` for none):
/// Terminal Co-op's rendezvous goes through here (coop.rs; docs/api.md "Co-op rings"). A refusal
/// comes back as the server's own sentence, and the server being away as `Trouble::Later`.
pub async fn call(
    url: &str,
    token: &Secret,
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    let mut req = client()?.request(method, format!("{}{path}", base(url)?)).bearer_auth(token.open()?.as_str());
    if let Some(b) = body {
        req = req.header("Content-Type", "application/json").body(b.to_string());
    }
    let (status, body, after) = fetch(req).await?;
    match status {
        200..=299 => Ok(serde_json::from_slice(&body).unwrap_or_default()),
        s => Err(refused(s, after, &body)),
    }
}

/// A `call`'s refusal. The server always refuses in JSON, so its sentence is shown; Cloudflare's
/// own pages (a bot block or challenge as 401/403, a limit as 429, the origin down) are `Later`,
/// and so is a 429 at all: a poller waits and tries again instead of giving up.
fn refused(status: u16, after: u64, body: &[u8]) -> anyhow::Error {
    match (status, said(body)) {
        (401 | 403 | 429, None) | (502..=504 | 520..=530, _) => Trouble::Later { after }.into(),
        (429, Some(message)) => Trouble::Busy { message, after }.into(),
        (409, Some(message)) => Trouble::Taken { message }.into(),
        (s, message) => anyhow!(message.unwrap_or_else(|| format!("sync server: HTTP {s}"))),
    }
}

/// The id the server knows the desktop app by.
const CLIENT_ID: &str = "xtermium-desktop";

/// A sign-in in progress (`POST /auth/device/code`): the person approves `user_code` in the
/// browser at `verification_uri_complete` while the app polls with `device_code`.
#[derive(Serialize, Deserialize, Debug)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri_complete: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// Starts a sign-in. There is no password: the person signs in at Google, GitHub or Discord in
/// the browser and approves the code there.
pub async fn device_start(url: &str) -> Result<DeviceCode> {
    let (status, body, _) = post(format!("{}/auth/device/code", base(url)?), None, json!({ "client_id": CLIENT_ID })).await?;
    match status {
        200 => serde_json::from_slice(&body).context("the sync server's answer"),
        s => bail!("{}", said(&body).unwrap_or_else(|| format!("sync server: HTTP {s}"))),
    }
}

/// One poll of a sign-in (`POST /auth/device/token`).
#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Poll {
    /// Not approved yet: ask again after the interval.
    Pending,
    /// Polling too fast: add 5 s to the interval.
    SlowDown,
    /// Approved: the bearer token for every other call. The code is spent.
    Token { token: String },
}

pub async fn device_poll(url: &str, device_code: &str) -> Result<Poll> {
    let body = json!({ "grant_type": "urn:ietf:params:oauth:grant-type:device_code", "device_code": device_code, "client_id": CLIENT_ID });
    let (status, body, _) = post(format!("{}/auth/device/token", base(url)?), None, body).await?;
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    match (status, v["error"].as_str().unwrap_or("")) {
        (200, _) => Ok(Poll::Token { token: v["access_token"].as_str().filter(|t| !t.is_empty()).context("the sync server's answer has no token")?.into() }),
        (400, "authorization_pending") => Ok(Poll::Pending),
        (400, "slow_down") => Ok(Poll::SlowDown),
        (400, "expired_token") => bail!("The code expired: start again."),
        (400, "access_denied") => bail!("The sign-in was refused in the browser."),
        (400, "invalid_grant") => bail!("That code was already used or isn't known: start again."),
        (s, e) => bail!("sync server: HTTP {s} {e}"),
    }
}

/// The signed-in account (`GET /v1/account`) and whether it has Pro, which uploading needs.
#[derive(Serialize, Deserialize, Debug, Default, PartialEq)]
pub struct Pro {
    pub active: bool,
    pub plan: Option<String>,
    pub until: Option<u64>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Account {
    pub email: String,
    pub name: Option<String>,
    pub image: Option<String>,
    #[serde(default)]
    pub pro: Pro,
}

pub async fn account(url: &str, token: &Secret) -> Result<Account> {
    let req = client()?.get(format!("{}/v1/account", base(url)?)).bearer_auth(token.open()?.as_str());
    let (status, body, after) = fetch(req).await?;
    if let Some(t) = trouble(status, after, &body) {
        return Err(t.into());
    }
    match status {
        200 => serde_json::from_slice(&body).context("the sync server's answer"),
        s => bail!("sync server: HTTP {s}"),
    }
}

/// The address of Creem's customer portal (cancel, change the card, invoices).
pub async fn portal(url: &str, token: &Secret) -> Result<String> {
    let (status, body, after) = post(format!("{}/v1/account/portal", base(url)?), Some(token), json!({})).await?;
    if let Some(t) = trouble(status, after, &body) {
        return Err(t.into());
    }
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    match (status, v["url"].as_str()) {
        (200, Some(u)) if !u.is_empty() => Ok(u.into()),
        (s, _) => bail!("{}", said(&body).unwrap_or_else(|| format!("sync server: HTTP {s}"))),
    }
}

/// Ends the token's session on the server, or with `everywhere` every session of the account.
/// This device forgets the token either way.
pub async fn sign_out(url: &str, token: &Secret, everywhere: bool) -> Result<()> {
    let path = if everywhere { "/auth/revoke-sessions" } else { "/v1/account/logout" };
    post(format!("{}{path}", base(url)?), Some(token), json!({})).await?;
    Ok(())
}

impl Api {
    /// `url`: the server's address (empty: xtermium's); `token`: the signed-in account's.
    pub fn new(url: &str, token: &Secret) -> Result<Self> {
        let base = base(url)?;
        if token.is_empty() {
            bail!("Sign in to sync.");
        }
        Ok(Self { url: format!("{base}/v1/vault"), token: token.clone(), http: client()? })
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<(u16, Vec<u8>)> {
        let req = req.bearer_auth(self.token.open()?.as_str());
        let (status, body, after) = fetch(req).await?;
        if let Some(t) = trouble(status, after, &body) {
            return Err(t.into());
        }
        match status {
            // a refused request says why (docs/sync.md): show the server's sentence, not a bare status
            400 if said(&body).is_some() => bail!("{}", said(&body).unwrap_or_default()),
            413 => bail!("{}", said(&body).unwrap_or_else(|| "The sync account's storage is full: nothing more syncs until you free some space.".into())),
            _ => Ok((status, body)),
        }
    }

    /// None when the account has no vault yet.
    async fn get(&self) -> Result<Option<Remote>> {
        let (status, body) = self.send(self.http.get(&self.url)).await?;
        match status {
            200 => Ok(Some(serde_json::from_slice(&body).context("the sync server's answer")?)),
            404 => Ok(None),
            s => bail!("sync server: HTTP {s}"),
        }
    }

    /// Ok(new revision and the storage left), or Err(current revision) when `base` is out of date.
    async fn put(&self, base: u64, dev: &Device) -> Result<Result<(u64, Option<Quota>), u64>> {
        let body =
            json!({ "base": base, "files": seal(dev, base + 1)?, "recovery": dev.recovery.as_deref().unwrap_or("") });
        let (status, body) = self
            .send(self.http.put(&self.url).header("Content-Type", "application/json").body(body.to_string()))
            .await?;
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let revision = v["revision"].as_u64().ok_or_else(|| anyhow!("the sync server's answer has no revision"));
        match status {
            200 => Ok(Ok((revision?, serde_json::from_value(v["quota"].clone()).ok()))),
            409 => Ok(Err(revision?)),
            s => bail!("sync server: HTTP {s}"),
        }
    }

    /// Removes everything the server stores for the account.
    pub async fn delete(&self) -> Result<()> {
        match self.send(self.http.delete(&self.url)).await?.0 {
            200 | 204 | 404 => Ok(()),
            s => bail!("sync server: HTTP {s}"),
        }
    }
}

impl State {
    pub fn load() -> Self {
        crate::config::read("sync")
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        crate::config::write("sync", &toml::to_string(self)?)
    }
}

/// This computer's name and OS, as shown to whoever resolves a conflict, or reaches it, elsewhere: with
/// the profile's name in any but Default, as two of them may be in one account.
pub fn this_device() -> (String, String) {
    let name = ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|n| !n.is_empty()))
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|n| n.trim().to_string()))
        .unwrap_or_default();
    let name = match crate::profiles::other_name() {
        Some(p) if !name.is_empty() => format!("{name} ({p})"),
        _ => name,
    };
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    (name, os.to_string())
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn digest(store: &Store, known: &Known, recovery: Option<&str>, extras: &Extras) -> String {
    let mut h = Sha256::new();
    for part in [toml::to_string(store).unwrap_or_default(), toml::to_string(known).unwrap_or_default()] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.update(recovery.unwrap_or("").as_bytes());
    // Only files that are there count, so a device that syncs none keeps the digest it always had.
    for ((name, _), text) in NAMES.iter().zip(extras.slots()) {
        if let Some(text) = text {
            h.update([0]);
            h.update(name.as_bytes());
            h.update([0]);
            h.update(text.as_bytes());
        }
    }
    vault::hex(&h.finalize())
}

impl Device {
    fn digest(&self) -> String {
        digest(&self.store, &self.known, self.recovery.as_deref(), &self.wanted())
    }

    /// The optional files this device sends: the ticked ones that fit the server's caps. One that
    /// doesn't fit stays home, out of the digest too, or it would look like a change forever.
    fn wanted(&self) -> Extras {
        let mut e = self.extras.picked(self.pick);
        for ((_, cap), slot) in NAMES.iter().zip(e.slots_mut()) {
            if slot.as_ref().is_some_and(|t| t.len() + SEALED > *cap) {
                *slot = None;
            }
        }
        e
    }

    /// Takes the cloud's copy of each ticked file it has; a file it lacks leaves this device's alone.
    fn take(&mut self, theirs: Extras) {
        let theirs = theirs.picked(self.pick);
        for (mine, theirs) in self.extras.slots_mut().into_iter().zip(theirs.slots()) {
            if theirs.is_some() {
                mine.clone_from(theirs);
            }
        }
    }

    fn synced_at(&mut self, revision: u64) {
        let recovery = Some(sha(self.recovery.as_deref().unwrap_or("")));
        self.state = State {
            revision,
            synced: self.digest(),
            picked: Some(std::array::from_fn(|i| self.pick.has(i))),
            recovery,
        };
    }

    /// Whether the account's recovery key `theirs` is the one that stands: the side that changed it since the
    /// last sync keeps it, whichever side's data wins. When both did, or that isn't known, it goes with the data.
    /// A device without one (its file was lost) has none to keep.
    fn takes_recovery(&self, theirs: &str, with_the_data: bool) -> bool {
        if self.recovery.as_deref().unwrap_or("").is_empty() {
            return true;
        }
        match &self.state.recovery {
            Some(then) if *then == sha(self.recovery.as_deref().unwrap_or("")) => true,
            Some(then) if *then == sha(theirs) => false,
            _ => with_the_data,
        }
    }

    /// Whether optional file `i` was ticked since the last sync.
    fn fresh(&self, i: usize) -> bool {
        self.pick.has(i) && self.state.picked.is_some_and(|was| !was[i])
    }

    /// `e` without the files ticked since the last sync.
    fn settled(&self, mut e: Extras) -> Extras {
        for (i, slot) in e.slots_mut().into_iter().enumerate() {
            if self.fresh(i) {
                *slot = None;
            }
        }
        e
    }

    /// Whether something was edited here since the last sync. (A device with nothing on it that was never in
    /// sync has no edit to keep.)
    fn changed(&self) -> bool {
        (self.has_data() || !self.state.synced.is_empty())
            && digest(&self.store, &self.known, self.recovery.as_deref(), &self.settled(self.wanted()))
                != self.state.synced
    }

    fn side(&self) -> Side {
        let (device, os) = this_device();
        Side {
            at: self.changed,
            device,
            os,
            sessions: self.store.sessions.len(),
            tunnels: self.store.tunnels.len(),
            keys: self.known.ssh.len() + self.known.rdp.len(),
            ..Default::default()
        }
    }

    /// Something worth keeping: replacing it with another copy would lose it.
    pub fn has_data(&self) -> bool {
        let (s, k) = (&self.store, &self.known);
        !(s.sessions.is_empty()
            && s.tunnels.is_empty()
            && s.credentials.is_empty()
            && s.snippets.is_empty()
            && s.layouts.is_empty()
            && s.workspaces.iter().all(|w| w.data.sessions.is_empty())
            && k.ssh.is_empty()
            && k.ca.is_empty()
            && k.rdp.is_empty()
            && k.https.is_empty()
            && k.ftp.is_empty())
    }
}

/// The device's data as it goes up. An error when the sessions can't be written (a password damaged in memory):
/// nothing at all would be sent in their place, and the other computers would take that.
fn seal(dev: &Device, revision: u64) -> Result<Files> {
    let file = |name, text: String| B64.encode(vault::seal(&dev.key, name, Zeroizing::new(text).as_bytes()));
    let (device, os) = this_device();
    let x = dev.wanted();
    let mut files = Files {
        sessions: file("sessions", toml::to_string_pretty(&dev.store)?),
        known: file("known", toml::to_string(&dev.known)?),
        meta: String::new(),
        settings: x.settings.map(|t| file("settings", t)),
        logins: x.logins.map(|t| file("logins", t)),
        background: x.background.map(|t| file("background", t)),
        ssh_keys: x.ssh_keys.map(|t| file("ssh-keys", t)),
    };
    let meta = Meta {
        device,
        os,
        at: now(),
        revision: Some(revision),
        recovery: Some(sha(dev.recovery.as_deref().unwrap_or(""))),
        files: Some(files_digest(&files)),
    };
    files.meta = file("meta", toml::to_string(&meta)?);
    Ok(files)
}

/// The account's copy, decrypted.
struct Opened {
    store: Store,
    known: Known,
    side: Side,
    /// Whichever optional files the account's copy holds (one that won't open counts as absent).
    extras: Extras,
    /// None when there is none that opens.
    meta: Option<Meta>,
}

fn open(key: &Key, r: &Remote) -> Result<Opened> {
    let file =
        |name, b64: &str| -> Result<String> { Ok(String::from_utf8(vault::open(key, name, &B64.decode(b64)?)?)?) };
    let store: Store = toml::from_str(&Zeroizing::new(file("sessions", &r.files.sessions)?))?;
    let known: Known = toml::from_str(&file("known", &r.files.known)?)?;
    let meta: Option<Meta> = file("meta", &r.files.meta).ok().and_then(|t| toml::from_str(&t).ok());
    let extra = |name, b64: &Option<String>| b64.as_deref().and_then(|b| file(name, b).ok());
    let extras = Extras {
        settings: extra("settings", &r.files.settings),
        logins: extra("logins", &r.files.logins),
        background: extra("background", &r.files.background),
        ssh_keys: extra("ssh-keys", &r.files.ssh_keys),
    };
    let said = meta.as_ref();
    let side = Side {
        at: r.updated.at.or(said.map(|m| m.at).filter(|at| *at > 0)),
        device: said.map(|m| m.device.clone()).unwrap_or_default(),
        os: said.map(|m| m.os.clone()).unwrap_or_default(),
        ip: r.updated.ip.clone(),
        location: r.updated.location.clone(),
        sessions: store.sessions.len(),
        tunnels: store.tunnels.len(),
        keys: known.ssh.len() + known.rdp.len(),
    };
    Ok(Opened { store, known, side, extras, meta })
}

/// Why the account's copy can't be taken without asking; None when, as far as can be told, it is what was last
/// saved to it. Only the data key writes `meta`, and every version has uploaded one, so a recovery key other than
/// this device's has to come with one that opens. What an older xtermium's `meta` doesn't say isn't checked.
fn doubt(meta: Option<&Meta>, r: &Remote, dev: &Device) -> Option<&'static str> {
    let swapped = dev.recovery.as_deref() != Some(r.recovery.as_str())
        && meta.is_none_or(|m| m.recovery.as_ref().is_some_and(|d| *d != sha(&r.recovery)));
    if swapped {
        return Some("recovery");
    }
    let stale = r.revision < dev.state.revision
        || meta.is_some_and(|m| {
            m.revision.is_some_and(|n| n != r.revision)
                || m.files.as_ref().is_some_and(|d| *d != files_digest(&r.files))
        });
    stale.then_some("stale")
}

/// Brings this device and the server level. When both changed, returns the conflict and changes
/// nothing, unless `choice` says which copy wins.
pub async fn sync(dev: &mut Device, api: &Api, choice: Option<Choice>) -> Result<Outcome> {
    let mut out = Outcome::default();
    // Another device can put between our get and put: then look again.
    for _ in 0..5 {
        let changed = dev.changed();
        let base = match api.get().await? {
            None => {
                // The first device: its recovery key is how the others will join.
                if dev.recovery.is_none() {
                    bail!("Set a recovery passphrase first (Settings › Security): your other devices need it to join.");
                }
                0
            }
            Some(remote) => {
                out.quota = remote.quota;
                let theirs = open(&dev.key, &remote).map_err(|_| NeedsPassphrase)?;
                let doubt = doubt(theirs.meta.as_ref(), &remote, dev);
                if choice != Some(Choice::Local) && (doubt.is_none() || choice == Some(Choice::Remote)) {
                    for (i, copy) in theirs.extras.slots().into_iter().enumerate() {
                        if dev.fresh(i) && copy.is_some() && dev.extras.slots()[i] != copy {
                            dev.extras.slots_mut()[i].clone_from(copy);
                            (out.pulled, out.took, out.cloud_keys) = (true, true, theirs.extras.ssh_keys.clone());
                        }
                    }
                }
                if digest(&theirs.store, &theirs.known, Some(&remote.recovery), &theirs.extras.picked(dev.pick)) == dev.digest() {
                    dev.synced_at(remote.revision);
                    return Ok(out);
                }
                // A newer copy that differs from the last sync only in the SSH keys is not a second
                // edit: keys are never taken off a computer, so the one that added them sends them
                // again after its next pull (`push_keys`).
                let only_keys = || {
                    let mut e = theirs.extras.picked(dev.pick);
                    e.ssh_keys = dev.wanted().ssh_keys;
                    digest(&theirs.store, &theirs.known, Some(&remote.recovery), &dev.settled(e)) == dev.state.synced
                };
                let moved = remote.revision != dev.state.revision && !(changed && only_keys());
                if moved && (choice == Some(Choice::Remote) || (!changed && doubt.is_none())) {
                    let takes = doubt.is_some() || dev.takes_recovery(&remote.recovery, true);
                    dev.store = theirs.store;
                    dev.known = theirs.known;
                    out.cloud_keys = theirs.extras.ssh_keys.clone();
                    dev.take(theirs.extras);
                    if takes {
                        dev.recovery = Some(remote.recovery);
                        dev.synced_at(remote.revision);
                    } else {
                        // This device's newer key stays. In sync is the cloud's, so ours counts as a change made
                        // here until it is up.
                        let mine = dev.recovery.replace(remote.recovery);
                        dev.synced_at(remote.revision);
                        out.kept_recovery = mine != dev.recovery;
                        dev.recovery = mine;
                    }
                    out.pulled = true;
                    return Ok(out);
                }
                if moved && choice.is_none() {
                    out.conflict = Some(Conflict { local: dev.side(), remote: theirs.side, warning: doubt });
                    return Ok(out);
                }
                // This device's data wins: a recovery key changed on the other side alone still stands.
                if moved && doubt.is_none() && dev.takes_recovery(&remote.recovery, false) {
                    dev.recovery = Some(remote.recovery);
                }
                remote.revision
            }
        };
        if let Ok((revision, quota)) = api.put(base, dev).await? {
            dev.synced_at(revision);
            out.pushed = true;
            out.quota = quota.or(out.quota);
            return Ok(out);
        }
    }
    bail!("The sync server kept changing during the sync; try again.")
}

/// After a pull. With `recovery` ([`Outcome::kept_recovery`]) this device's recovery key goes up. Synced SSH keys are only ever added on disk, so the folder can hold more than the
/// account's copy, which would count as a change made here and turn the next edit elsewhere into a
/// false conflict, or the account's copy can have none (a device that doesn't sync them uploaded
/// since). `dev` is this device as it is now, `pulled` the keys the pulled copy held
/// ([`Outcome::cloud_keys`]): when they differ, its own go up at once. Nothing of a newer server copy
/// is kept here (the caller saves only after an upload). True when it went up; a failure is left for
/// the next sync.
pub async fn push_keys(dev: &mut Device, api: &Api, pulled: &Option<String>, recovery: bool) -> bool {
    let keys = dev.pick.ssh_keys && dev.extras.ssh_keys != *pulled;
    (keys || recovery) && sync(dev, api, None).await.is_ok_and(|o| o.pushed)
}

/// Joins the account's vault from a device with its own key: the recovery passphrase unseals the
/// account's data key. If this device already has data of its own, the person chooses which copy
/// to keep (the conflict comes back first, with nothing changed). `dev.key` changes: every
/// local file has to be encrypted again under it.
pub async fn join(dev: &mut Device, api: &Api, passphrase: &str, choice: Option<Choice>) -> Result<Outcome> {
    let remote = api.get().await?.ok_or_else(|| anyhow!("There's nothing to join yet: this account has no data."))?;
    let r: vault::Recovery = toml::from_str(&remote.recovery).context("the account's recovery key")?;
    let pass = passphrase.to_string();
    let key = tokio::task::spawn_blocking(move || vault::unwrap(&pass, &r)).await??;
    let theirs = open(&key, &remote)?;
    let none = Extras::default();
    let differs = digest(&theirs.store, &theirs.known, None, &none) != digest(&dev.store, &dev.known, None, &none);
    if dev.has_data() && differs && choice.is_none() {
        let conflict = Conflict { local: dev.side(), remote: theirs.side, warning: None };
        return Ok(Outcome { conflict: Some(conflict), ..Default::default() });
    }
    dev.key = key;
    dev.recovery = Some(remote.recovery);
    if dev.has_data() && differs && choice == Some(Choice::Local) {
        // This device's data, now under the account's key, replaces the account's.
        dev.state = State { revision: remote.revision, ..Default::default() };
        return sync(dev, api, Some(Choice::Local)).await;
    }
    dev.store = theirs.store;
    dev.known = theirs.known;
    let cloud_keys = theirs.extras.ssh_keys.clone();
    dev.take(theirs.extras);
    dev.synced_at(remote.revision);
    Ok(Outcome { pulled: true, quota: remote.quota, cloud_keys, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Kind, Session};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncWriteExt, BufReader};

    #[test]
    fn cloudflare_origin_down_is_later() {
        for s in [502, 503, 504, 520, 522, 524, 530] {
            assert!(matches!(trouble(s, 30, b""), Some(Trouble::Later { after: 30 })), "{s}");
        }
        assert!(trouble(500, 30, b"").is_none());
    }

    #[test]
    fn only_the_server_signs_out() {
        let api = br#"{"error": "Sign in to sync."}"#;
        assert_eq!(trouble(401, 30, api), Some(Trouble::SignedOut));
        assert_eq!(trouble(403, 30, api), Some(Trouble::SignedOut));
        // Cloudflare's bot block or challenge: an HTML page, not the server's word. Try later.
        let cf = b"<!DOCTYPE html><html><title>Just a moment...</title></html>";
        assert_eq!(trouble(403, 30, cf), Some(Trouble::Later { after: 30 }));
        assert_eq!(trouble(401, 30, b""), Some(Trouble::Later { after: 30 }));
    }

    /// Co-op's calls: Cloudflare's pages and any 429 wait and retry; the server's own words show.
    #[test]
    fn a_calls_refusals() {
        let later = |e: anyhow::Error| e.downcast::<Trouble>().ok();
        let cf = b"<!DOCTYPE html><html><title>Just a moment...</title></html>";
        for s in [401, 403, 429, 502, 522] {
            assert_eq!(later(refused(s, 9, cf)), Some(Trouble::Later { after: 9 }), "{s}");
        }
        let busy = br#"{"error": "Too many tries at a passcode. Wait a minute."}"#;
        let e = refused(429, 60, busy);
        assert_eq!(e.to_string(), "Too many tries at a passcode. Wait a minute.");
        assert!(matches!(later(e), Some(Trouble::Busy { after: 60, .. })));
        let owner = br#"{"error": "Only the person who started the ring can do that."}"#;
        let e = refused(403, 30, owner);
        assert!(e.downcast_ref::<Trouble>().is_none(), "not a sign-out, not a retry");
        assert_eq!(e.to_string(), "Only the person who started the ring can do that.");
        assert_eq!(refused(500, 30, b"").to_string(), "sync server: HTTP 500");
        let e = refused(409, 30, br#"{"error": "That endpoint id belongs to another account."}"#);
        assert_eq!(e.to_string(), "That endpoint id belongs to another account.");
        assert!(matches!(later(e), Some(Trouble::Taken { .. })));
    }

    /// The API of docs/sync.md, in memory: (revision, files, recovery) or nothing.
    type Vault = Option<(u64, serde_json::Value, String)>;

    async fn server() -> (String, Arc<Mutex<Vault>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let vault: Arc<Mutex<Vault>> = Arc::default();
        let v = vault.clone();
        tokio::spawn(async move {
            loop {
                let (sock, _) = listener.accept().await.unwrap();
                let v = v.clone();
                tokio::spawn(async move {
                    let (r, mut w) = sock.into_split();
                    let mut r = BufReader::new(r);
                    while let Some(req) = crate::automation::read_request(&mut r).await {
                        // The sign-in: pending, then "slow down", then the token; the code is spent after that.
                        static POLLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                        let bearer = req.headers.get("authorization").cloned().unwrap_or_default();
                        let signed_in = matches!(bearer.as_str(), "Bearer t" | "Bearer lapsed" | "Bearer down");
                        let mut extra = "";
                        let (status, body) = if req.path == "/auth/device/code" {
                            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
                            assert_eq!(b["client_id"], "xtermium-desktop");
                            let code = json!({ "device_code": "dc", "user_code": "ABCD2345", "verification_uri": "http://x/device",
                                "verification_uri_complete": "http://x/device?user_code=ABCD2345", "expires_in": 600, "interval": 5 });
                            ("200 OK", code.to_string())
                        } else if req.path == "/auth/device/token" {
                            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
                            assert_eq!(b["device_code"], "dc");
                            match POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
                                0 => ("400 Bad Request", json!({ "error": "authorization_pending" }).to_string()),
                                1 => ("400 Bad Request", json!({ "error": "slow_down" }).to_string()),
                                2 => ("200 OK", json!({ "access_token": "t", "token_type": "Bearer" }).to_string()),
                                _ => ("400 Bad Request", json!({ "error": "invalid_grant" }).to_string()),
                            }
                        } else if !signed_in {
                            ("401 Unauthorized", json!({ "error": "Sign in to sync." }).to_string())
                        } else if bearer == "Bearer down" {
                            extra = "Retry-After: 7\r\n";
                            ("503 Service Unavailable", String::new())
                        } else if req.path == "/v1/account" {
                            let acc = json!({ "email": "a@example.com", "name": "A", "image": null,
                                "pro": { "active": bearer == "Bearer t", "plan": "monthly", "until": 1_770_000_000, "status": "active" } });
                            ("200 OK", acc.to_string())
                        } else if req.path == "/v1/account/portal" {
                            ("404 Not Found", json!({ "error": "No subscription yet." }).to_string())
                        } else if req.path == "/auth/revoke-sessions" {
                            ("200 OK", json!({ "status": true }).to_string())
                        } else if req.path == "/v1/account/logout" {
                            ("204 No Content", String::new())
                        } else if req.method == "PUT" && bearer == "Bearer lapsed" {
                            ("402 Payment Required", json!({ "error": "Pro ended: get it again to keep syncing." }).to_string())
                        } else {
                            let mut v = v.lock().unwrap();
                            match (req.method.as_str(), &*v) {
                                ("GET", None) => ("404 Not Found", String::new()),
                                ("GET", Some((rev, files, rec))) => {
                                    let updated =
                                        json!({ "at": 1_760_000_000, "ip": "203.0.113.7", "location": "Athens, GR" });
                                    let body =
                                        json!({ "revision": rev, "files": files, "recovery": rec, "updated": updated });
                                    ("200 OK", body.to_string())
                                }
                                ("PUT", cur) => {
                                    let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                                    let rev = cur.as_ref().map_or(0, |c| c.0);
                                    if b["base"].as_u64() != Some(rev) {
                                        ("409 Conflict", json!({ "revision": rev }).to_string())
                                    } else {
                                        *v =
                                            Some((rev + 1, b["files"].clone(), b["recovery"].as_str().unwrap().into()));
                                        ("200 OK", json!({ "revision": rev + 1 }).to_string())
                                    }
                                }
                                ("DELETE", _) => {
                                    *v = None;
                                    ("204 No Content", String::new())
                                }
                                _ => ("405 Method Not Allowed", String::new()),
                            }
                        };
                        let head = format!("HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\n\r\n", body.len());
                        if w.write_all(head.as_bytes()).await.is_err() || w.write_all(body.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (url, vault)
    }

    fn device(sessions: &[&str]) -> Device {
        let key = Key::new(vault::random());
        let mut store = Store::default();
        for s in sessions {
            store.sessions.push(Session::new(*s, "", Kind::Shell { program: Default::default(), dir: Default::default() }));
        }
        Device { key, store, known: Known::default(), recovery: None, state: State::default(), changed: Some(42), pick: Pick::default(), extras: Extras::default() }
    }

    fn names(d: &Device) -> Vec<&str> {
        let mut v: Vec<&str> = d.store.sessions.iter().map(|s| s.name.as_str()).collect();
        v.sort();
        v
    }

    fn add(d: &mut Device, name: &str) {
        d.store.sessions.push(Session::new(name, "", Kind::Shell { program: Default::default(), dir: Default::default() }));
    }

    const ALL: Pick = Pick { settings: true, backgrounds: true, logins: true, ssh_keys: true };

    /// One of each file.
    fn texts() -> Extras {
        Extras {
            settings: Some("theme = \"Dark\"\n".into()),
            logins: Some("[[login]]\nid = \"u@h:22\"\npassword = \"p\"\n".into()),
            background: Some("data:image/png;base64,AA==".into()),
            ssh_keys: Some("[[key]]
name = \"id_ed25519\"
private = \"-----BEGIN OPENSSH PRIVATE KEY-----\"
".into()),
        }
    }

    fn sealed(d: &Device) -> serde_json::Value {
        serde_json::to_value(seal(d, 1).unwrap()).unwrap()
    }

    /// Sessions that can't be written are not sent as none: the other computer would lose its own.
    #[tokio::test]
    async fn a_damaged_password_sends_nothing() {
        let (api, vault, mut a, _) = pair().await;
        let before = held(&vault);
        a.store.credentials.push(crate::config::Credential {
            id: "c".into(),
            password: crate::shield::Secret::damaged(),
            ..Default::default()
        });
        add(&mut a, "a2");
        assert!(sync(&mut a, &api, None).await.is_err());
        assert_eq!(held(&vault), before);
    }

    /// Two devices of one account, in sync on `server`.
    async fn pair() -> (Api, Arc<Mutex<Vault>>, Device, Device) {
        #[allow(deprecated)] // ring on purpose (no post-quantum kex there); see main.rs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (url, vault) = server().await;
        let api = Api::new(&url, &"t".into()).unwrap();
        let mut a = device(&["a1"]);
        a.recovery = Some("first passphrase's key".into());
        sync(&mut a, &api, None).await.unwrap();
        let mut b = Device { key: a.key.clone(), ..device(&[]) };
        assert!(sync(&mut b, &api, None).await.unwrap().pulled);
        (api, vault, a, b)
    }

    fn held(vault: &Mutex<Vault>) -> (u64, serde_json::Value, String) {
        vault.lock().unwrap().clone().unwrap()
    }

    fn warned(o: &Outcome) -> Option<&str> {
        o.conflict.as_ref().and_then(|c| c.warning)
    }

    /// A recovery key that didn't come from a device with the data key is never taken without asking.
    #[tokio::test]
    async fn a_changed_recovery_key_needs_its_meta() {
        let (api, vault, _a, mut b) = pair().await;
        let (rev, files, mine) = held(&vault);
        let mut stripped = files.clone();
        stripped.as_object_mut().unwrap().remove("meta");
        for files in [files, stripped] {
            for theirs in ["", "someone else's key"] {
                *vault.lock().unwrap() = Some((rev + 1, files.clone(), theirs.into()));
                let o = sync(&mut b, &api, None).await.unwrap();
                assert_eq!((warned(&o), o.pulled, o.pushed), (Some("recovery"), false, false), "{theirs}");
                assert_eq!(b.recovery.as_deref(), Some(mine.as_str()));
            }
        }
        // Keeping this device's copy puts its own key back.
        assert!(sync(&mut b, &api, Some(Choice::Local)).await.unwrap().pushed);
        assert_eq!(held(&vault).2, mine);
    }

    /// An older copy served again, under its own number or a newer one, and files of two copies, are asked about.
    #[tokio::test]
    async fn an_older_copy_is_asked_about() {
        let (api, vault, mut a, mut b) = pair().await;
        let old = held(&vault);
        add(&mut a, "a2");
        a.known.ssh.insert("h:22".into(), "ssh-ed25519 AAAA".into());
        sync(&mut a, &api, None).await.unwrap();
        sync(&mut b, &api, None).await.unwrap();
        let new = held(&vault);
        let mut mixed = new.1.clone();
        mixed["known"] = old.1["known"].clone();
        for served in [old.clone(), (new.0 + 1, old.1.clone(), old.2.clone()), (new.0 + 1, mixed, new.2.clone())] {
            *vault.lock().unwrap() = Some(served);
            let o = sync(&mut b, &api, None).await.unwrap();
            assert_eq!((warned(&o), o.pulled, o.pushed), (Some("stale"), false, false));
            assert_eq!(names(&b), ["a1", "a2"]);
        }
        // The person's word takes it.
        *vault.lock().unwrap() = Some((new.0 + 1, old.1, old.2));
        assert!(sync(&mut b, &api, Some(Choice::Remote)).await.unwrap().pulled);
        assert_eq!(names(&b), ["a1"]);
    }

    /// An older xtermium's `meta` says who and when only: its new passphrase comes in as before.
    #[tokio::test]
    async fn an_older_versions_upload_is_taken_as_before() {
        let (api, vault, a, mut b) = pair().await;
        let (rev, mut files, _) = held(&vault);
        let meta = "device = \"old\"\nos = \"Linux\"\nat = 1\n";
        files["meta"] = json!(B64.encode(vault::seal(&a.key, "meta", meta.as_bytes())));
        *vault.lock().unwrap() = Some((rev + 1, files, "changed on the older one".into()));
        assert!(sync(&mut b, &api, None).await.unwrap().pulled);
        assert_eq!(b.recovery.as_deref(), Some("changed on the older one"));
    }

    /// Settling a conflict over the data doesn't bring back a recovery passphrase the other side replaced.
    #[tokio::test]
    async fn a_new_passphrase_outlasts_a_conflict() {
        // Changed elsewhere, and this device's data wins.
        let (api, vault, mut a, mut b) = pair().await;
        a.recovery = Some("second".into());
        sync(&mut a, &api, None).await.unwrap();
        add(&mut b, "b1");
        assert!(sync(&mut b, &api, None).await.unwrap().conflict.is_some());
        assert!(sync(&mut b, &api, Some(Choice::Local)).await.unwrap().pushed);
        assert_eq!((held(&vault).2.as_str(), b.recovery.as_deref()), ("second", Some("second")));
        // Changed here, and the cloud's data wins.
        assert!(sync(&mut a, &api, None).await.unwrap().pulled);
        add(&mut b, "b2");
        sync(&mut b, &api, None).await.unwrap();
        a.recovery = Some("third".into());
        let o = sync(&mut a, &api, Some(Choice::Remote)).await.unwrap();
        assert!(o.pulled && o.kept_recovery);
        assert_eq!((names(&a), a.recovery.as_deref()), (vec!["a1", "b1", "b2"], Some("third")));
        assert!(push_keys(&mut a, &api, &o.cloud_keys, o.kept_recovery).await);
        assert_eq!(held(&vault).2, "third");
        // Lost here: that is no change, whichever side is picked.
        for choice in [Choice::Remote, Choice::Local] {
            let (api, vault, mut a, mut b) = pair().await;
            let key = held(&vault).2;
            add(&mut a, "a2");
            sync(&mut a, &api, None).await.unwrap();
            b.recovery = None;
            add(&mut b, "b1");
            let o = sync(&mut b, &api, Some(choice)).await.unwrap();
            assert!(!o.kept_recovery, "{choice:?}");
            assert_eq!(
                (b.recovery.as_deref(), held(&vault).2.as_str()),
                (Some(key.as_str()), key.as_str()),
                "{choice:?}"
            );
        }
    }

    #[test]
    fn extra_files_travel_only_when_ticked() {
        let none = sealed(&Device { extras: texts(), ..device(&["a"]) });
        for (name, _) in NAMES {
            assert!(none.get(name).is_none(), "{name} left home");
        }
        let f = sealed(&Device { pick: Pick { settings: true, ..Pick::default() }, extras: texts(), ..device(&["a"]) });
        assert!(f.get("settings").is_some() && f.get("logins").is_none() && f.get("background").is_none() && f.get("ssh-keys").is_none());

        // Everything ticked: what exists goes, under the contract's names; what doesn't, doesn't.
        let d = Device { pick: ALL, extras: texts(), ..device(&["a"]) };
        let f = sealed(&d);
        for name in ["settings", "logins", "background", "ssh-keys"] {
            assert!(f[name].is_string(), "{name}");
        }
        let remote = |files: serde_json::Value| -> Remote {
            serde_json::from_value(json!({ "revision": 1, "files": files, "recovery": "" })).unwrap()
        };
        assert_eq!(open(&d.key, &remote(f.clone())).unwrap().extras, texts());

        // Each is sealed under its own name: one passed off as another doesn't open.
        let mut swapped = f.clone();
        swapped["logins"] = f["settings"].clone();
        assert_eq!(open(&d.key, &remote(swapped)).unwrap().extras.logins, None);
    }

    #[test]
    fn a_tick_is_a_change() {
        let base = device(&["a"]);
        let unticked = Device { extras: texts(), ..base.clone() };
        assert_eq!(unticked.digest(), base.digest(), "files that aren't ticked don't count");
        let ticked = Device { pick: Pick { settings: true, ..Pick::default() }, ..unticked.clone() };
        assert_ne!(ticked.digest(), base.digest());
        let mut edited = ticked.clone();
        edited.extras.settings = Some("theme = \"Light\"\n".into());
        assert_ne!(edited.digest(), ticked.digest());
        // A background edited while only the settings are ticked is not a change either.
        let mut other = ticked.clone();
        other.extras.background = Some("void main() {}".into());
        assert_eq!(other.digest(), ticked.digest());

        // A file over the server's cap stays home, and out of the digest, or it would look like
        // a change that never syncs.
        let mut big = Device { pick: ALL, extras: texts(), ..base.clone() };
        let with = big.digest();
        big.extras.logins = Some("x".repeat(1 << 20));
        assert!(sealed(&big).get("logins").is_none());
        let mut without = big.clone();
        without.extras.logins = None;
        assert_eq!(big.digest(), without.digest());
        assert_ne!(big.digest(), with);

        // A background goes up to 3.5 MiB sealed: the biggest picture the app takes (2.5 MB) as a
        // data: URL fits, one byte more doesn't.
        let background = |len: usize| Device { pick: ALL, extras: Extras { background: Some("x".repeat(len)), ..Extras::default() }, ..base.clone() };
        let picture = "data:image/png;base64,".len() + (5usize << 19).div_ceil(3) * 4;
        assert!(picture + SEALED <= 3_670_016, "a 2.5 MB picture fits");
        assert!(sealed(&background(3_670_016 - SEALED)).get("background").is_some());
        assert!(sealed(&background(3_670_016 - SEALED + 1)).get("background").is_none());
    }

    #[test]
    fn the_cloud_copy_of_the_settings_has_nothing_of_this_device() {
        let mut mine = Settings {
            font_size: 17.0,
            rdp_threads: 77,
            sync_token: "tok-secret".into(),
            sync_email: "me@example.com".into(),
            automation: true,
            automation_token: "ab12cd".into(),
            agent_rule: crate::config::AgentRule::Ask,
            workspace: "Lab".into(),
            ssh_password: "hunter2".into(),
            sync_logins: true,
            agent_grants: vec![crate::agent_guard::Grant { what: "grant-secret".into(), ..Default::default() }],
            ..Default::default()
        };
        (mine.background.kind, mine.background.name, mine.background.stamp) = ("image".into(), "x.png".into(), 7);
        (mine.background_sound.on, mine.background_sound.zoom) = (true, 2.0);
        let text = toml::to_string_pretty(&mine.for_cloud()).unwrap();
        for private in ["tok-secret", "me@example.com", "ab12cd", "Lab", "hunter2", "x.png", "grant-secret"] {
            assert!(!text.contains(private), "{private} went into the cloud copy");
        }
        let theirs: Settings = toml::from_str(&text).unwrap();
        // What assistants may do here is this device's to say.
        let strict = Settings { agent_rule: crate::config::AgentRule::Read, agent_log: false, ..Default::default() };
        let pulled = theirs.clone().applied_over(&strict);
        assert!(pulled.agent_rule == strict.agent_rule && !pulled.agent_log && pulled.agent_grants.is_empty());
        assert!(theirs.font_size == 17.0 && theirs.rdp_threads == 0 && !theirs.automation && !theirs.sync_logins && theirs.background.stamp == 0);
        // How strong the sound's effects are travels; listening is each computer's own to turn on.
        assert!(!theirs.background_sound.on && theirs.background_sound.zoom == 2.0);

        // Applied on another device: its own fields stay, and the copy it makes is the one it got.
        let mut other = Settings::default();
        (other.sync_token, other.workspace, other.automation_port, other.background.stamp) = ("other-tok".into(), "Home".into(), 9000, 3);
        let merged = theirs.clone().applied_over(&other);
        assert!(merged.font_size == 17.0 && merged.sync_token == "other-tok".into() && merged.workspace == "Home");
        assert!(merged.automation_port == 9000 && merged.background.stamp == 3);
        assert!(merged.for_cloud() == theirs, "pulling must not look like a change, or devices would trade it back and forth");
    }

    /// Joining asks before it replaces anything a person made, not only the default workspace's sessions.
    #[test]
    fn everything_counts_as_data() {
        let empty = || device(&[]);
        assert!(!empty().has_data() && device(&["a"]).has_data());
        let mut lab = empty();
        lab.store.workspaces.push(crate::config::Workspace { name: "Lab".into(), data: device(&["a"]).store });
        assert!(lab.has_data(), "a session in another workspace");
        let mut snippet = empty();
        snippet.store.snippets.push(crate::config::Snippet { name: "df".into(), ..Default::default() });
        assert!(snippet.has_data(), "a snippet");
    }

    #[tokio::test]
    async fn ticked_files_across_devices() {
        #[allow(deprecated)] // ring on purpose (no post-quantum kex there); see main.rs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (url, vault) = server().await;
        let api = Api::new(&url, &"t".into()).unwrap();
        let mut a = device(&["a1"]);
        a.recovery = Some(toml::to_string(&vault::wrap("correct horse battery", &a.key).unwrap()).unwrap());
        a.pick = ALL;
        a.extras = texts();
        assert!(sync(&mut a, &api, None).await.unwrap().pushed);
        assert!(!sync(&mut a, &api, None).await.unwrap().pushed, "nothing new");
        let held = vault.lock().unwrap().as_ref().unwrap().1.clone();
        assert!(held["settings"].is_string() && held["logins"].is_string() && held["background"].is_string());

        // B syncs only the backgrounds: it takes those and leaves the rest of its own alone.
        let mut b = device(&["b1"]);
        b.pick = Pick { backgrounds: true, ..Pick::default() };
        let o = join(&mut b, &api, "correct horse battery", Some(Choice::Remote)).await.unwrap();
        assert!(o.pulled);
        assert_eq!(b.extras.background, texts().background);
        assert!(b.extras.settings.is_none() && b.extras.logins.is_none());

        // Ticking the settings on B, with its own at hand, takes the account's: nobody changed any. The same
        // after another device's upload, and with an edit made on B, which goes up.
        for case in 0..3 {
            let (mut a, mut b) = (a.clone(), b.clone());
            let held = vault.lock().unwrap().clone();
            if case == 1 {
                add(&mut a, "a2");
                assert!(sync(&mut a, &api, None).await.unwrap().pushed);
            } else if case == 2 {
                add(&mut b, "b2");
            }
            b.pick.settings = true;
            b.extras.settings = Some("theme = \"Light\"\n".into());
            let o = sync(&mut b, &api, None).await.unwrap();
            assert!(o.pulled && o.took && o.conflict.is_none() && o.pushed == (case == 2), "{case}: {o:?}");
            assert_eq!(b.extras.settings, texts().settings, "{case}");
            assert_eq!(
                open(&a.key, &api.get().await.unwrap().unwrap()).unwrap().extras.settings,
                texts().settings,
                "{case}"
            );
            assert!(!sync(&mut b, &api, None).await.unwrap().pushed, "{case}: level");
            *vault.lock().unwrap() = held;
        }

        // Changed on B once it syncs them, they go up. B doesn't sync the saved logins, so the new revision has none.
        b.pick.settings = true;
        assert!(!sync(&mut b, &api, None).await.unwrap().pushed);
        b.extras.settings = Some("theme = \"Light\"\n".into());
        assert!(sync(&mut b, &api, None).await.unwrap().pushed);
        assert!(vault.lock().unwrap().as_ref().unwrap().1.get("logins").is_none());

        // A takes B's settings. The saved logins the cloud no longer has stay on A, and go up again.
        let o = sync(&mut a, &api, None).await.unwrap();
        assert!(o.pulled && o.conflict.is_none());
        assert_eq!(a.extras.settings.as_deref(), Some("theme = \"Light\"\n"));
        assert_eq!(a.extras.logins, texts().logins);
        assert!(sync(&mut a, &api, None).await.unwrap().pushed);
        assert!(vault.lock().unwrap().as_ref().unwrap().1["logins"].is_string());
    }

    /// B has a key A lacks: after B pulls, its folder holds both.
    #[tokio::test]
    async fn keys_of_its_own_after_a_pull_are_no_conflict_later() {
        #[allow(deprecated)] // ring on purpose (no post-quantum kex there); see main.rs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (url, vault) = server().await;
        let api = Api::new(&url, &"t".into()).unwrap();
        let mut a = device(&["a1"]);
        a.recovery = Some(toml::to_string(&vault::wrap("correct horse battery", &a.key).unwrap()).unwrap());
        (a.pick, a.extras) = (ALL, texts());
        sync(&mut a, &api, None).await.unwrap();
        let mut b = Device { pick: ALL, ..device(&[]) };
        let pulled = join(&mut b, &api, "correct horse battery", None).await.unwrap().cloud_keys;
        assert!(!push_keys(&mut b.clone(), &api, &pulled, false).await, "nothing of its own: nothing to send");
        let own = pulled.as_ref().map(|k| format!("{k}\n# B's own key\n"));
        b.extras.ssh_keys = own.clone();
        assert!(push_keys(&mut b, &api, &pulled, false).await);

        // A edits without having seen that: no question either.
        add(&mut a, "a2");
        let o = sync(&mut a, &api, None).await.unwrap();
        assert!(o.pushed && o.conflict.is_none(), "only B's keys moved");
        // B changed nothing: it takes A's edit, then sends its keys again.
        let o = sync(&mut b, &api, None).await.unwrap();
        assert!(o.pulled && o.conflict.is_none());
        b.extras.ssh_keys = own.clone();
        assert!(push_keys(&mut b, &api, &o.cloud_keys, false).await);
        let o = sync(&mut a, &api, None).await.unwrap();
        assert!(o.pulled && o.conflict.is_none());
        assert_eq!(a.extras.ssh_keys, own);

        // A stops syncing keys and edits before pulling: the account's copy loses them, and B's go
        // up again right after its pull.
        a.pick.ssh_keys = false;
        add(&mut a, "a3");
        assert!(sync(&mut a, &api, None).await.unwrap().pushed);
        assert!(vault.lock().unwrap().as_ref().unwrap().1.get("ssh-keys").is_none());
        let o = sync(&mut b, &api, None).await.unwrap();
        assert!(o.pulled && o.cloud_keys.is_none());
        assert!(push_keys(&mut b, &api, &o.cloud_keys, false).await);
        assert!(vault.lock().unwrap().as_ref().unwrap().1["ssh-keys"].is_string());
    }

    /// The server deletes an account's cloud copy once its Pro has ended (the sync server's
    /// docs/plan.md §7). This device keeps every session and changes nothing; with Pro again it
    /// uploads afresh from revision 1.
    #[tokio::test]
    async fn pro_ended_and_the_cloud_copy_gone_keeps_this_devices_data() {
        #[allow(deprecated)] // ring on purpose (no post-quantum kex there); see main.rs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (url, vault) = server().await;
        let mut a = device(&["a1", "a2"]);
        a.recovery = Some(toml::to_string(&vault::wrap("correct horse battery", &a.key).unwrap()).unwrap());
        for _ in 0..3 {
            add(&mut a, "more");
            assert!(sync(&mut a, &Api::new(&url, &"t".into()).unwrap(), None).await.unwrap().pushed);
        }
        let (key, state) = (a.key.clone(), a.state.clone());
        *vault.lock().unwrap() = None; // Pro ended: the watchdog deleted every revision
        let lapsed = Api::new(&url, &"lapsed".into()).unwrap();
        let e = sync(&mut a, &lapsed, None).await.unwrap_err().downcast::<Trouble>().unwrap();
        assert!(matches!(e, Trouble::NeedsPro { .. }));
        assert_eq!(names(&a), ["a1", "a2", "more", "more", "more"]);
        assert!(a.key == key && a.state == state && a.recovery.is_some(), "nothing here changed");
        // Pro again: the next sync finds no cloud copy and uploads this device's as the first revision.
        let o = sync(&mut a, &Api::new(&url, &"t".into()).unwrap(), None).await.unwrap();
        assert!(o.pushed && !o.pulled);
        assert_eq!(vault.lock().unwrap().as_ref().unwrap().0, 1);
        assert_eq!(a.state.revision, 1);
    }

    #[tokio::test]
    async fn two_devices() {
        #[allow(deprecated)] // ring on purpose (no post-quantum kex there); see main.rs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (url, vault) = server().await;
        let api = Api::new(&url, &"t".into()).unwrap();
        // Signing in: a code to approve in the browser, polled until the token comes; the code
        // is then spent. The account says who, and whether uploading is allowed.
        let code = device_start(&url).await.unwrap();
        assert_eq!((code.user_code.as_str(), code.interval, code.expires_in), ("ABCD2345", 5, 600));
        assert!(code.verification_uri_complete.ends_with("?user_code=ABCD2345"));
        assert_eq!(device_poll(&url, &code.device_code).await.unwrap(), Poll::Pending);
        assert_eq!(device_poll(&url, &code.device_code).await.unwrap(), Poll::SlowDown);
        assert_eq!(device_poll(&url, &code.device_code).await.unwrap(), Poll::Token { token: "t".into() });
        assert!(device_poll(&url, &code.device_code).await.unwrap_err().to_string().contains("start again"));
        let acc = account(&url, &"t".into()).await.unwrap();
        assert_eq!((acc.email.as_str(), acc.name.as_deref(), acc.pro.active, acc.pro.plan.as_deref()), ("a@example.com", Some("A"), true, Some("monthly")));
        assert!(!account(&url, &"lapsed".into()).await.unwrap().pro.active);
        assert_eq!(account(&url, &"nope".into()).await.unwrap_err().downcast::<Trouble>().unwrap(), Trouble::SignedOut);
        assert!(portal(&url, &"t".into()).await.unwrap_err().to_string().contains("No subscription"));
        sign_out(&url, &"t".into(), false).await.unwrap();
        sign_out(&url, &"t".into(), true).await.unwrap();
        assert!(base("").unwrap() == DEFAULT_URL && Api::new(&url, &"".into()).is_err());
        assert!(Api::new("http://sync.example.com", &"t".into()).is_err(), "plain HTTP to another host");
        assert!(base("http://localhost:@evil.example").is_err(), "a user name that looks local");
        assert!(base("http://127.0.0.1.evil.example:80").is_err() && base("http://localhost:8080/").is_ok());
        let wrong = Api::new(&url, &"wrong".into()).unwrap();
        let e = sync(&mut device(&[]), &wrong, None).await.unwrap_err().downcast::<Trouble>().unwrap();
        assert_eq!(e, Trouble::SignedOut);
        // A server that's away says when to try again; an unreachable one, 30 s.
        let down = Api::new(&url, &"down".into()).unwrap();
        let e = sync(&mut device(&[]), &down, None).await.unwrap_err().downcast::<Trouble>().unwrap();
        assert_eq!(e, Trouble::Later { after: 7 });
        let gone = Api::new("http://127.0.0.1:1", &"t".into()).unwrap();
        let e = sync(&mut device(&[]), &gone, None).await.unwrap_err().downcast::<Trouble>().unwrap();
        assert_eq!(e, Trouble::Later { after: 30 });

        // The first device needs a recovery passphrase, then uploads.
        let mut a = device(&["a1"]);
        assert!(sync(&mut a, &api, None).await.unwrap_err().to_string().contains("recovery passphrase"));
        a.recovery = Some(toml::to_string(&vault::wrap("correct horse battery", &a.key).unwrap()).unwrap());
        let o = sync(&mut a, &api, None).await.unwrap();
        assert!(o.pushed && !o.pulled);
        assert_eq!(vault.lock().unwrap().as_ref().unwrap().0, 1);
        assert!(!sync(&mut a, &api, None).await.unwrap().pushed, "nothing new");

        // Without Pro, downloading still works but uploading is refused with the server's words.
        let lapsed = Api::new(&url, &"lapsed".into()).unwrap();
        let mut l = a.clone();
        assert!(!sync(&mut l, &lapsed, None).await.unwrap().pushed, "reading is still allowed");
        add(&mut l, "l1");
        let e = sync(&mut l, &lapsed, None).await.unwrap_err().downcast::<Trouble>().unwrap();
        assert_eq!(e, Trouble::NeedsPro { message: "Pro ended: get it again to keep syncing.".into() });

        // A second device with data of its own can't read the account's until it joins; joining
        // asks which copy to keep, showing who uploaded the account's and from where.
        let mut b = device(&["b1"]);
        let e = sync(&mut b, &api, None).await.unwrap_err();
        assert!(e.downcast_ref::<NeedsPassphrase>().is_some());
        assert!(join(&mut b, &api, "wrong passphrase", None).await.is_err());
        let c = join(&mut b, &api, "correct horse battery", None).await.unwrap().conflict.unwrap();
        assert_eq!((c.local.sessions, c.local.at), (1, Some(42)));
        assert_eq!(
            (c.remote.sessions, c.remote.ip.as_str(), c.remote.location.as_str()),
            (1, "203.0.113.7", "Athens, GR")
        );
        assert_eq!(c.remote.os, this_device().1, "the uploader's OS, sealed in the vault");
        assert_ne!(b.key, a.key, "nothing changes until the choice");
        let o = join(&mut b, &api, "correct horse battery", Some(Choice::Remote)).await.unwrap();
        assert!(o.pulled && !o.pushed);
        assert_eq!((&b.key, names(&b)), (&a.key, vec!["a1"]));

        // Only one side changed: no question, its copy wins, deletions included.
        add(&mut b, "b2");
        assert!(sync(&mut b, &api, None).await.unwrap().pushed);
        let o = sync(&mut a, &api, None).await.unwrap();
        assert!(o.pulled && o.conflict.is_none());
        assert_eq!(names(&a), ["a1", "b2"]);
        a.store.sessions.retain(|s| s.name != "b2");
        sync(&mut a, &api, None).await.unwrap();
        sync(&mut b, &api, None).await.unwrap();
        assert_eq!(names(&b), ["a1"]);

        // Both changed: asked, nothing changes, then the chosen copy wins whole.
        add(&mut a, "a3");
        add(&mut b, "b3");
        sync(&mut a, &api, None).await.unwrap();
        let before = vault.lock().unwrap().as_ref().unwrap().0;
        let o = sync(&mut b, &api, None).await.unwrap();
        assert!(o.conflict.is_some() && !o.pushed && !o.pulled);
        assert_eq!((names(&b), vault.lock().unwrap().as_ref().unwrap().0), (vec!["a1", "b3"], before));
        assert!(sync(&mut b, &api, Some(Choice::Local)).await.unwrap().pushed);
        assert!(sync(&mut a, &api, None).await.unwrap().pulled, "a hadn't changed since: no question");
        assert_eq!(names(&a), ["a1", "b3"]);

        add(&mut a, "a4");
        add(&mut b, "b4");
        sync(&mut a, &api, None).await.unwrap();
        assert!(sync(&mut b, &api, Some(Choice::Remote)).await.unwrap().pulled);
        assert_eq!(names(&b), ["a1", "a4", "b3"]);

        // A third device joins keeping its own data: it replaces the account's, under the
        // account's key, and the others take it without being asked.
        let mut c = device(&["c1"]);
        let o = join(&mut c, &api, "correct horse battery", Some(Choice::Local)).await.unwrap();
        assert!(o.pushed && c.key == a.key);
        assert!(sync(&mut b, &api, None).await.unwrap().pulled);
        assert_eq!(names(&b), ["c1"]);

        // A put on an out-of-date base is refused with the current revision.
        let rev = vault.lock().unwrap().as_ref().unwrap().0;
        assert_eq!(api.put(rev - 1, &b).await.unwrap(), Err(rev));
        assert_eq!(vault.lock().unwrap().as_ref().unwrap().0, rev);

        // Delete the cloud copy: the next sync starts it again.
        api.delete().await.unwrap();
        assert!(vault.lock().unwrap().is_none());
        assert!(sync(&mut b, &api, None).await.unwrap().pushed);
    }
}
