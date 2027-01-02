// <skeleton>
//! S3, and what speaks its API (R2, MinIO, Garage): requests signed with SigV4 over the app's own
//! `reqwest`, answers read with `roxmltree`. A protocol and nothing else: `files.rs` makes it a
//! `Fs`. Folders are prefixes ending in `/`; an empty folder is a zero-byte object of that name.
//!
//! The secret key lives in `S3` alone: it has no `Debug`, and every message that leaves here has
//! it (and the signature that carries it) taken out. A redirect is never followed, since the
//! request is signed for the host it was made to.

use crate::shield::Secret;
use jiff::Timestamp;
use reqwest::{Method, Response, header::HeaderMap};
use ring::{digest, hmac};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt};

/// What one part of a big upload holds, and so what one request is at most.
pub const PART: usize = 16 << 20;
/// S3 takes no more parts than this to an object.
const MAX_PARTS: usize = 10_000;
/// The most that one `CopyObject` copies; more is sent through here.
const COPY_MAX: u64 = 5 << 30;
/// What a listing's page holds.
const PAGE: usize = 1000;
/// The longest key S3 takes, in bytes.
const KEY_MAX: usize = 1024;
/// The SHA-256 of nothing.
const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
/// The slowest upload waited for, in bytes a second.
const SLOWEST: u64 = 8 << 10;
/// What a refusal of this key (not of its secret) says.
const DENIED: &str = "access denied: this key may not do that";

/// Where the server is: the address as the requests need it.
#[derive(Clone)]
pub struct Base {
    https: bool,
    /// The host as a URL has it: an IPv6 address in brackets.
    host: String,
    /// None for the scheme's own port.
    port: Option<u16>,
}

impl Base {
    /// `host` or `host:port`, as the `Host` header and the URL have it.
    fn authority(&self, host: &str) -> String {
        match self.port {
            Some(p) => format!("{host}:{p}"),
            None => host.into(),
        }
    }

    /// Whether a bucket can be put in front of the host: an address of numbers, or "localhost", has no name to prefix.
    fn named(&self) -> bool {
        let bare = self.host.trim_matches(['[', ']']);
        bare.parse::<std::net::IpAddr>().is_err() && !bare.eq_ignore_ascii_case("localhost")
    }
}

/// A server's address: `https://host[:port]`, or `host` alone (https). Nothing else: no other
/// scheme, no path, query, fragment or login in it. What it says of a bad one never repeats it.
pub fn parse_endpoint(endpoint: &str) -> Result<Base, String> {
    let t = endpoint.trim();
    let bad = || "the server's address isn't one: write it as https://s3.example.com (or http://, with a port if it has one)".to_string();
    let url = reqwest::Url::parse(&if t.contains("://") { t.to_string() } else { format!("https://{t}") }).map_err(|_| bad())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("the server's address must start with http:// or https://".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the server's address has a user name in it: the access key ID goes in its own field".into());
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return Err("the server's address is only its name and port: the bucket goes in its own field".into());
    }
    let host = url.host_str().filter(|h| !h.is_empty()).ok_or_else(bad)?;
    Ok(Base { https: url.scheme() == "https", host: host.to_lowercase(), port: url.port() })
}

/// The place a rule for assistants holds for (`Kind::files_place`): one bucket is one place whatever
/// the style of its address, the server's own name, or the region written (a bucket of Amazon S3
/// has one name in all of them). None for an address that doesn't parse.
pub fn place(endpoint: &str, _region: &str, bucket: &str) -> Option<(String, u16)> {
    let (host, port) = match endpoint.trim() {
        "" => ("s3.amazonaws.com".to_string(), 443),
        e => {
            let b = parse_endpoint(e).ok()?;
            let port = b.port.unwrap_or(if b.https { 443 } else { 80 });
            // s3.amazonaws.com, s3.eu-west-1.amazonaws.com, s3-eu-west-1.amazonaws.com, dualstack…
            if b.host.starts_with("s3") && b.host.ends_with(".amazonaws.com") {
                ("s3.amazonaws.com".into(), port)
            } else if let Some(named) = bucket_host(&b.host).filter(|n| bucket.is_empty() || n == bucket) {
                // A bucket's own address typed as the server: the bucket it names is the place.
                return Some((format!("{named}@s3.amazonaws.com"), port));
            } else {
                (b.host, port)
            }
        }
    };
    Some(if bucket.is_empty() { (host, port) } else { (format!("{bucket}@{host}"), port) })
}

/// The bucket in a virtual-hosted address of Amazon S3 (`logs.s3.amazonaws.com`, `logs.s3.eu-west-1.amazonaws.com`,
/// `logs.s3-eu-west-1.amazonaws.com`): the labels before the service's own, which a name with dots has several of.
// ponytail: only the usual regions (`xx-xxxx-1`); `us-gov-west-1` and the dualstack names stay as the host, and
// the rule for the bucket doesn't hold for them. Written out when it is felt.
fn bucket_host(host: &str) -> Option<String> {
    let labels: Vec<&str> = host.strip_suffix(".amazonaws.com")?.split('.').collect();
    let service = |l: &str| l == "s3" || l.strip_prefix("s3-").is_some_and(|r| r.split('-').count() == 3 && r.ends_with(|c: char| c.is_ascii_digit()));
    let at = labels.iter().position(|l| service(l))?;
    (at > 0).then(|| labels[..at].join("."))
}

/// What a listing holds: a file or a folder (a prefix).
#[derive(Debug, Clone)]
pub struct Item {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// Unix seconds, 0 when the server didn't say.
    pub secs: u64,
}

/// One page of a listing.
#[derive(Debug)]
pub struct Page {
    pub items: Vec<Item>,
    /// Where the next page begins, if there is one.
    pub more: Option<String>,
    /// Names the page leaves out because this can't carry them: an empty part (`a//b`), `.` or `..`,
    /// bytes that aren't text.
    pub hidden: usize,
}

#[derive(Debug, Clone)]
pub struct Head {
    pub size: u64,
    pub secs: u64,
}

/// A download on its way: its bytes come as the server sends them, and one that ends short is an error.
pub struct Body {
    resp: Response,
    size: Option<u64>,
    got: u64,
    secret: Secret,
}

impl Body {
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self.resp.chunk().await {
            Ok(Some(b)) => {
                self.got += b.len() as u64;
                Ok(Some(b.to_vec()))
            }
            Ok(None) => match self.size {
                Some(s) if s != self.got => Err(format!("only {} of {s} bytes arrived", self.got)),
                _ => Ok(None),
            },
            Err(e) => Err(net(&e, &self.secret)),
        }
    }
}

/// One connection's worth of S3: an endpoint, a region, a bucket (none: all the key sees), and the key.
#[derive(Clone)]
pub struct S3 {
    http: reqwest::Client,
    /// For what carries a file's bytes: `read_timeout` counts from the request's start, the
    /// sending included, so these are given time by their size instead.
    sender: reqwest::Client,
    base: Base,
    region: String,
    bucket: String,
    path_style: bool,
    key_id: String,
    secret: Secret,
    /// Whether an answer said the key or its secret isn't right (a secret remembered is then forgotten).
    refused: Arc<Mutex<bool>>,
}

/// Hex, as SigV4 writes digests.
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_hex(b: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, b).as_ref())
}

fn mac(key: &[u8], data: &[u8]) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
}

/// Percent-encodes every byte but the unreserved ones (and `/`, in a path). Once: S3's canonical
/// path is the one that is sent.
fn enc(s: &str, slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b'/' if slash => out.push('/'),
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}

/// The bytes of a name `encoding-type=url` made, as they are (for a message).
fn unenc_bytes(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(b'%'));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// What `encoding-type=url` made of a key: percent-escapes, and a plus for a space. None when the
/// bytes aren't text: such a name would show as another name, so it is never shown or acted on.
fn unenc(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(b'%'));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// A query as the signature wants it: each name and value encoded, sorted by name.
pub fn canonical_query(q: &[(&str, &str)]) -> String {
    let mut all: Vec<(String, String)> = q.iter().map(|(n, v)| (enc(n, false), enc(v, false))).collect();
    all.sort();
    all.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("&")
}

/// The `Authorization` header of a request (SigV4, for the service `s3`). `headers`: names in lower
/// case, all of them signed; `path` and `query` as they are sent.
#[allow(clippy::too_many_arguments)]
pub fn sign(method: &str, path: &str, query: &str, headers: &[(String, String)], payload: &str, key_id: &str, secret: &str, region: &str, when: Timestamp) -> String {
    let mut sorted: Vec<(&str, String)> = headers.iter().map(|(n, v)| (n.as_str(), v.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    sorted.sort();
    let names = sorted.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(";");
    let shown: String = sorted.iter().map(|(n, v)| format!("{n}:{v}\n")).collect();
    let request = format!("{method}\n{path}\n{query}\n{shown}\n{names}\n{payload}");
    let (day, stamp) = (when.strftime("%Y%m%d").to_string(), when.strftime(STAMP).to_string());
    let scope = format!("{day}/{region}/s3/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", sha256_hex(request.as_bytes()));
    let mut key = mac(zeroize::Zeroizing::new(format!("AWS4{secret}")).as_bytes(), day.as_bytes());
    for part in [region, "s3", "aws4_request"] {
        key = mac(key.as_ref(), part.as_bytes());
    }
    let signature = hex(mac(key.as_ref(), to_sign.as_bytes()).as_ref());
    format!("AWS4-HMAC-SHA256 Credential={key_id}/{scope},SignedHeaders={names},Signature={signature}")
}

/// How AWS writes the time of a request, in UTC.
const STAMP: &str = "%Y%m%dT%H%M%SZ";

/// A time as AWS writes one: `20130524T000000Z`, ISO 8601, or an HTTP date.
fn when(s: &str) -> Option<Timestamp> {
    let s = s.trim();
    jiff::civil::DateTime::strptime(STAMP, s)
        .and_then(|d| jiff::tz::TimeZone::UTC.to_timestamp(d))
        .or_else(|_| s.parse())
        .or_else(|_| jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(s))
        .ok()
}

fn secs(s: &str) -> u64 {
    when(s).map_or(0, |t| t.as_second().max(0) as u64)
}

/// The first element called `tag` anywhere in the document, its text.
fn text(doc: &roxmltree::Document, tag: &str) -> Option<String> {
    doc.descendants().find(|n| n.has_tag_name(tag)).and_then(|n| n.text()).map(|t| t.trim().to_string())
}

fn child(n: roxmltree::Node, tag: &str) -> Option<String> {
    n.children().find(|c| c.has_tag_name(tag)).and_then(|c| c.text()).map(str::to_string)
}

/// A request that failed on the way, without the address (and anything else a message could carry).
fn net(e: &reqwest::Error, secret: &Secret) -> String {
    // (Only its causes are read: the error's own text has the address in it.)
    let mut why = if e.is_connect() {
        "couldn't connect to the server".to_string()
    } else if e.is_timeout() {
        "the server took too long to answer".to_string()
    } else {
        "the connection to the server failed".to_string()
    };
    let mut cause: Option<&dyn std::error::Error> = std::error::Error::source(e);
    let mut last = None;
    while let Some(c) = cause {
        last = Some(c.to_string());
        cause = c.source();
    }
    if let Some(l) = last {
        why += &format!(": {l}");
    }
    secret.hide_in(why)
}

/// A key as S3 takes it from here: no way up or down in it, nothing the XML of a list can't carry.
fn object_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("name a file".into());
    }
    if key.len() > KEY_MAX {
        return Err(format!("a name of more than {KEY_MAX} bytes can't be kept in S3"));
    }
    if key.split('/').any(|p| p == "." || p == "..") {
        return Err("S3 here takes no \".\" or \"..\" in a name: the address would go elsewhere".into());
    }
    if key.chars().any(char::is_control) {
        return Err("S3 here takes no control characters in a name".into());
    }
    Ok(())
}

/// A bucket's name as a request can carry it.
pub(crate) fn bucket_name(b: &str) -> Result<(), String> {
    if b.chars().any(|c| c.is_control() || c.is_whitespace() || "/?#@\\".contains(c)) {
        return Err("a bucket's name has no spaces, slashes or other such characters".into());
    }
    Ok(())
}

/// A bucket that goes in the host's name: letters, digits, hyphens and (on http) dots.
fn dns_bucket(b: &str) -> bool {
    !b.is_empty() && b.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.')
}

/// What an upload begun needs to be ended: its own copy of the connection.
struct Open {
    s3: S3,
    bucket: String,
    key: String,
    id: String,
    done: bool,
}

impl Open {
    /// Ends the upload; no part of it is left to be paid for.
    async fn abort(&mut self) {
        self.done = true;
        let _ = self.s3.abort(&self.bucket, &self.key, &self.id).await;
    }
}

impl Drop for Open {
    /// An upload that is dropped (the job was cancelled in the middle of a part) ends too.
    fn drop(&mut self) {
        if !self.done
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let (s3, bucket, key, id) = (self.s3.clone(), self.bucket.clone(), self.key.clone(), self.id.clone());
            rt.spawn(async move {
                let _ = s3.abort(&bucket, &key, &id).await;
            });
        }
    }
}

/// Reads until `max` bytes or the end, asking `step` at each piece: it may stop the job.
async fn fill(src: &mut (impl AsyncRead + Unpin), max: usize, step: &(dyn Fn(u64) -> Result<(), String> + Sync)) -> Result<Vec<u8>, String> {
    let mut buf: Vec<u8> = Vec::new();
    while buf.len() < max {
        let at = buf.len();
        buf.resize((at + (256 << 10)).min(max), 0);
        let n = src.read(&mut buf[at..]).await.map_err(|e| format!("reading the file: {e}"))?;
        buf.truncate(at + n);
        if n == 0 {
            break;
        }
        step(0)?;
    }
    Ok(buf)
}

impl S3 {
    /// `endpoint` empty: Amazon S3 in `region` (`us-east-1` when empty). `bucket` empty: every
    /// bucket the key sees, and the first part of a path names one. `path_style`: the bucket goes
    /// in the path, not in front of the host (MinIO, Garage).
    pub fn new(
        endpoint: &str,
        region: &str,
        bucket: &str,
        path_style: bool,
        key_id: String,
        secret: Secret,
    ) -> Result<S3, String> {
        let region = if region.trim().is_empty() { "us-east-1" } else { region.trim() };
        if !region.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return Err("the region is a name like us-east-1 or eu-west-1".into());
        }
        let base = match endpoint.trim() {
            "" => Base { https: true, host: format!("s3.{}.amazonaws.com", region.to_lowercase()), port: None },
            e => parse_endpoint(e)?,
        };
        if key_id.is_empty() || secret.is_empty() {
            return Err("an S3 session needs the access key ID and the secret key".into());
        }
        // Every request is signed with it, and an open tab goes on while xtermium is sealed.
        let secret = secret.lasting();
        if key_id.bytes().chain(secret.open()?.bytes()).any(|c| !(0x21..0x7f).contains(&c)) {
            return Err("the access key ID or the secret key has a character that can't be in one".into());
        }
        let bucket = bucket.trim();
        bucket_name(bucket)?;
        // The signature is for the host asked, so nothing may send it on: redirects are named, never followed.
        // (The app installs its provider at start; a test, or an early caller, may be first.)
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(std::time::Duration::from_secs(15))
        };
        let http = client().read_timeout(std::time::Duration::from_secs(60)).build().map_err(|e| net(&e, &secret))?;
        let sender = client().build().map_err(|e| net(&e, &secret))?;
        Ok(S3 {
            http,
            sender,
            base,
            region: region.into(),
            bucket: bucket.into(),
            path_style,
            key_id,
            secret,
            refused: Default::default(),
        })
    }

    /// The bucket and the key a path of a column names: with a bucket in the session the path is
    /// the key; without, its first part is the bucket.
    pub fn split(&self, path: &str) -> (String, String) {
        let p = path.trim_matches('/');
        if !self.bucket.is_empty() {
            return (self.bucket.clone(), p.into());
        }
        let (b, k) = p.split_once('/').unwrap_or((p, ""));
        (b.into(), k.into())
    }

    /// Whether the server said the key or its secret isn't right.
    pub fn refused(&self) -> bool {
        *self.refused.lock().unwrap()
    }

    /// Whether the bucket goes in the host's name. Not for one with a dot on https (the
    /// certificate is for `*.host`, which a dotted name isn't one level of), nor for an address of numbers.
    fn virtual_host(&self, bucket: &str) -> bool {
        !self.path_style && !bucket.is_empty() && self.base.named() && dns_bucket(bucket) && !(self.base.https && bucket.contains('.'))
    }

    /// The host (with the port) and the path a request goes to, as sent and as signed.
    fn target(&self, bucket: &str, key: &str) -> (String, String) {
        let v = self.virtual_host(bucket);
        let host = if v { format!("{bucket}.{}", self.base.host) } else { self.base.host.clone() };
        let mut path = String::new();
        if !v && !bucket.is_empty() {
            path += &format!("/{}", enc(bucket, false));
        }
        if !key.is_empty() {
            path += &format!("/{}", enc(key, true));
        } else if path.is_empty() || !v {
            path += "/";
        }
        (self.base.authority(&host), path)
    }

    /// The address of a request (`query` as `canonical_query` made it).
    pub fn url(&self, bucket: &str, key: &str, query: &str) -> String {
        let (host, path) = self.target(bucket, key);
        let q = if query.is_empty() { String::new() } else { format!("?{query}") };
        format!("{}://{host}{path}{q}", if self.base.https { "https" } else { "http" })
    }

    /// What goes out has the secret taken out.
    fn clean(&self, s: &str) -> String {
        let s = self.secret.hide_in(s.into()).replace(&self.key_id, "…");
        s.chars().filter(|c| !c.is_control()).take(300).collect()
    }

    /// Sends one signed request. A refusal comes back as a message.
    async fn send(&self, method: &str, bucket: &str, key: &str, query: &[(&str, &str)], extra: &[(&str, String)], body: Vec<u8>) -> Result<Response, String> {
        let query = canonical_query(query);
        let (host, path) = self.target(bucket, key);
        let url = self.url(bucket, key, &query);
        let payload = if body.is_empty() { EMPTY.to_string() } else { sha256_hex(&body) };
        let now = Timestamp::now();
        let mut headers: Vec<(String, String)> = vec![("host".into(), host), ("x-amz-content-sha256".into(), payload.clone()), ("x-amz-date".into(), now.strftime(STAMP).to_string())];
        headers.extend(extra.iter().map(|(n, v)| (n.to_lowercase(), v.clone())));
        let auth =
            sign(method, &path, &query, &headers, &payload, &self.key_id, &self.secret.open()?, &self.region, now);
        let upload = method == "PUT" && !body.is_empty();
        let client = if upload { &self.sender } else { &self.http };
        let mut req = client.request(Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?, url);
        if upload {
            req = req.timeout(std::time::Duration::from_secs(60 + body.len() as u64 / SLOWEST));
        }
        for (n, v) in headers.iter().filter(|(n, _)| n != "host") {
            req = req.header(n.as_str(), v.as_str());
        }
        let resp = req.header("authorization", auth).body(body).send().await.map_err(|e| net(&e, &self.secret))?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
        let mut raw = Vec::new();
        let mut resp = resp;
        while raw.len() < 64 << 10 {
            match resp.chunk().await {
                Ok(Some(c)) => raw.extend_from_slice(&c),
                _ => break,
            }
        }
        Err(self.explain(status, &headers, &String::from_utf8_lossy(&raw)))
    }

    /// What a refusal says, in plain words: the clock, a region, a key that isn't right.
    fn explain(&self, status: u16, headers: &HeaderMap, body: &str) -> String {
        let doc = roxmltree::Document::parse(body).ok();
        let get = |t: &str| doc.as_ref().and_then(|d| text(d, t));
        let code = get("Code").unwrap_or_default();
        let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        let clock = |secs: i64| {
            let m = (secs.abs() + 30) / 60;
            if m == 0 {
                format!("this computer's clock is off by {} seconds: set it right and try again", secs.abs())
            } else {
                format!("this computer's clock is off by {m} minute{}: set it right and try again", if m == 1 { "" } else { "s" })
            }
        };
        if code == "RequestTimeTooSkewed"
            && let (Some(a), Some(b)) = (get("RequestTime").and_then(|t| when(&t)), get("ServerTime").and_then(|t| when(&t)))
        {
            return clock((b - a).as_secs());
        }
        // Another place the bucket is in, or another address: said, never gone to.
        let region = header("x-amz-bucket-region").or_else(|| get("Region"));
        if matches!(code.as_str(), "PermanentRedirect" | "TemporaryRedirect" | "AuthorizationHeaderMalformed" | "IllegalLocationConstraintException") || matches!(status, 301 | 307 | 308) {
            return match region {
                Some(r) => format!("the bucket is in the region {}: set that as the region of the session", self.clean(&r)),
                None => {
                    let to = header("location").and_then(|l| reqwest::Url::parse(&l).ok()).and_then(|u| u.host_str().map(str::to_string));
                    match to {
                        Some(h) => format!("the server sends us to another address ({}): set the session's server to that", self.clean(&h)),
                        None => "the server sends us to another address: ask its owner which one, and set it as the session's server".into(),
                    }
                }
            };
        }
        // A clock that is off may only show as a refusal: the server's own time is in its answer.
        let skew = header("date").and_then(|d| when(&d)).map(|t| t.duration_since(Timestamp::now()).as_secs()).filter(|s| s.abs() > 300);
        // Garage says it in the message of a plain refusal.
        let said = get("Message").unwrap_or_default().to_lowercase();
        let code = match (code.as_str(), said.as_str()) {
            ("AccessDenied", m) if m.contains("invalid signature") => "SignatureDoesNotMatch".to_string(),
            ("AccessDenied", m) if m.contains("no such key") => "InvalidAccessKeyId".to_string(),
            _ => code,
        };
        match (code.as_str(), status) {
            ("InvalidAccessKeyId", _) => {
                *self.refused.lock().unwrap() = true;
                "the server doesn't know this access key ID".into()
            }
            ("SignatureDoesNotMatch", _) => {
                *self.refused.lock().unwrap() = true;
                skew.map_or_else(|| "the secret key isn't the one of this access key ID, or the region is wrong".into(), clock)
            }
            ("AccessDenied" | "AllAccessDisabled", _) | (_, 403) => match skew {
                Some(s) => clock(s),
                None => DENIED.into(),
            },
            ("NoSuchBucket", _) => "there is no bucket of that name (or this key may not see it)".into(),
            ("NoSuchKey", _) | (_, 404) => "no such file".into(),
            (_, _) => match (code.as_str(), get("Message")) {
                ("", None) => format!("the server answered {status}"),
                (c, m) => self.clean(&format!("{}{}", if c.is_empty() { String::new() } else { format!("{c}: ") }, m.unwrap_or_default())),
            },
        }
    }

    /// The text of an answer that says whether it worked in its body (`CopyObject`, and the end of
    /// an upload, may be 200 and an error).
    async fn read_answer(&self, resp: Response, want: &str) -> Result<(), String> {
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp.text().await.map_err(|e| net(&e, &self.secret))?;
        let doc = roxmltree::Document::parse(&body).map_err(|_| format!("the server's answer wasn't one ({status})"))?;
        match doc.root_element().tag_name().name() {
            "Error" => Err(self.explain(500, &headers, &body)),
            n if n == want => Ok(()),
            _ => Err("the server's answer wasn't the one to wait for".into()),
        }
    }

    /// The buckets the key sees.
    pub async fn buckets(&self) -> Result<Vec<Item>, String> {
        let body = self.send("GET", "", "", &[], &[], vec![]).await?.text().await.map_err(|e| net(&e, &self.secret))?;
        let doc = roxmltree::Document::parse(&body).map_err(|_| "the server's list of buckets wasn't one".to_string())?;
        Ok(doc
            .descendants()
            .filter(|n| n.has_tag_name("Bucket"))
            .filter_map(|n| Some(Item { name: child(n, "Name")?, dir: true, size: 0, secs: child(n, "CreationDate").map_or(0, |d| secs(&d)) }))
            .collect())
    }

    /// One page (1,000) of what is under `prefix` (empty, or ending in `/`), folded at the next `/`;
    /// `after` is what the page before gave. The second is the token of the page after, if any.
    pub async fn list(&self, bucket: &str, prefix: &str, after: Option<String>) -> Result<Page, String> {
        self.page(bucket, prefix, after, PAGE).await
    }

    async fn page(&self, bucket: &str, prefix: &str, after: Option<String>, most: usize) -> Result<Page, String> {
        let max = most.to_string();
        let mut q = vec![("list-type", "2"), ("delimiter", "/"), ("encoding-type", "url"), ("max-keys", max.as_str())];
        if !prefix.is_empty() {
            q.push(("prefix", prefix));
        }
        if let Some(t) = &after {
            q.push(("continuation-token", t));
        }
        let body = self.send("GET", bucket, "", &q, &[], vec![]).await?.text().await.map_err(|e| net(&e, &self.secret))?;
        let doc = roxmltree::Document::parse(&body).map_err(|_| "the server's list wasn't one".to_string())?;
        // Said when the names are percent-encoded; a server that ignores the request sends them plain.
        let coded = text(&doc, "EncodingType").is_some_and(|t| t == "url");
        let plain = |s: String| if coded { unenc(&s) } else { Some(s) };
        let (mut items, mut hidden) = (vec![], 0);
        for n in doc.descendants().filter(|n| n.has_tag_name("Contents")) {
            let Some(key) = child(n, "Key") else { continue };
            let Some(key) = plain(key) else {
                hidden += 1;
                continue;
            };
            // The folder's own marker has no name here; a name with a `/` in it, or a way up, can't be shown.
            let Some(name) = key.strip_prefix(prefix) else { continue };
            if name.is_empty() {
                continue;
            }
            if name.contains('/') || name == "." || name == ".." {
                hidden += 1;
                continue;
            }
            items.push(Item { name: name.into(), dir: false, size: child(n, "Size").and_then(|s| s.parse().ok()).unwrap_or(0), secs: child(n, "LastModified").map_or(0, |d| secs(&d)) });
        }
        for n in doc.descendants().filter(|n| n.has_tag_name("CommonPrefixes")) {
            let Some(p) = child(n, "Prefix") else { continue };
            let Some(p) = plain(p) else {
                hidden += 1;
                continue;
            };
            let name = p.strip_prefix(prefix).unwrap_or_default().trim_end_matches('/');
            if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                hidden += 1;
            } else {
                items.push(Item { name: name.into(), dir: true, size: 0, secs: 0 });
            }
        }
        let more = (text(&doc, "IsTruncated").as_deref() == Some("true")).then(|| text(&doc, "NextContinuationToken")).flatten();
        Ok(Page { items, more, hidden })
    }

    /// Everything under `prefix`, page after page, and how many names couldn't be shown.
    pub async fn list_all(&self, bucket: &str, prefix: &str, limit: usize) -> Result<(Vec<Item>, usize), String> {
        let (mut all, mut after, mut hidden) = (vec![], None, 0);
        loop {
            let page = self.list(bucket, prefix, after).await?;
            all.extend(page.items);
            hidden += page.hidden;
            if all.len() > limit {
                return Err(format!("more than {limit} names in one folder"));
            }
            match page.more {
                Some(t) => after = Some(t),
                None => return Ok((all, hidden)),
            }
        }
    }

    /// Every key that starts with `prefix`, in one flat run (no folders folded, so a name with an
    /// empty part is in it). A key that isn't text is an error, not a different name. `step` is asked
    /// before each page and may stop it.
    pub async fn keys_under(&self, bucket: &str, prefix: &str, limit: usize, step: &(dyn Fn() -> Result<(), String> + Sync)) -> Result<Vec<String>, String> {
        let (mut keys, mut after) = (vec![], None::<String>);
        loop {
            step()?;
            let mut q = vec![("list-type", "2"), ("encoding-type", "url"), ("max-keys", "1000")];
            if !prefix.is_empty() {
                q.push(("prefix", prefix));
            }
            if let Some(t) = &after {
                q.push(("continuation-token", t));
            }
            let body = self.send("GET", bucket, "", &q, &[], vec![]).await?.text().await.map_err(|e| net(&e, &self.secret))?;
            let doc = roxmltree::Document::parse(&body).map_err(|_| "the server's list wasn't one".to_string())?;
            let coded = text(&doc, "EncodingType").is_some_and(|t| t == "url");
            for n in doc.descendants().filter(|n| n.has_tag_name("Contents")) {
                let Some(key) = child(n, "Key") else { continue };
                keys.push(if coded { unenc(&key).ok_or_else(|| format!("a name that isn't text ({:?}) is under {prefix}: this can't handle it, so nothing was done", String::from_utf8_lossy(&unenc_bytes(&key))))? } else { key });
            }
            if keys.len() > limit {
                return Err(format!("more than {limit} names under one folder"));
            }
            match (text(&doc, "IsTruncated").as_deref() == Some("true")).then(|| text(&doc, "NextContinuationToken")).flatten() {
                Some(t) => after = Some(t),
                None => return Ok(keys),
            }
        }
    }

    /// Whether anything is under the folder `prefix`: names, or only the object that stands for the folder.
    pub async fn any_under(&self, bucket: &str, prefix: &str) -> Result<bool, String> {
        let q = [("list-type", "2"), ("max-keys", "1"), ("prefix", prefix)];
        let body = self.send("GET", bucket, "", &q, &[], vec![]).await?.text().await.map_err(|e| net(&e, &self.secret))?;
        let doc = roxmltree::Document::parse(&body).map_err(|_| "the server's list wasn't one".to_string())?;
        Ok(doc.descendants().any(|n| n.has_tag_name("Contents")))
    }

    /// What the object is; None for no such object.
    pub async fn head(&self, bucket: &str, key: &str) -> Result<Option<Head>, String> {
        object_key(key)?;
        match self.send("HEAD", bucket, key, &[], &[], vec![]).await {
            Ok(r) => {
                let h = |n: &str| r.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
                Ok(Some(Head { size: h("content-length").and_then(|s| s.parse().ok()).unwrap_or(0), secs: h("last-modified").map_or(0, |d| secs(&d)) }))
            }
            Err(e) if e == "no such file" => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The object's bytes, as they come: one request, so one version of it.
    pub async fn get(&self, bucket: &str, key: &str) -> Result<Body, String> {
        object_key(key)?;
        let resp = self.send("GET", bucket, key, &[], &[], vec![]).await?;
        let size = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|s| s.parse().ok());
        Ok(Body { resp, size, got: 0, secret: self.secret.clone() })
    }

    /// Sends a file's bytes (an object, or one part of it). `step` is asked all the while, and a
    /// stop drops the request.
    async fn carry(
        &self,
        bucket: &str,
        key: &str,
        query: &[(&str, &str)],
        body: Vec<u8>,
        step: &(dyn Fn(u64) -> Result<(), String> + Sync),
    ) -> Result<Response, String> {
        let send = self.send("PUT", bucket, key, query, &[], body);
        tokio::pin!(send);
        loop {
            match tokio::time::timeout(std::time::Duration::from_millis(200), &mut send).await {
                Ok(r) => return r,
                Err(_) => step(0)?,
            }
        }
    }

    /// Writes `src` as the object: one request up to a part (16 MB), else in parts, one at a time.
    /// `step` is told of every part once it is sent, and may stop it at any time; a stopped or failed
    /// upload is aborted, so no parts are left, and the object that was there stays until one is whole.
    pub async fn put(&self, bucket: &str, key: &str, mut src: impl AsyncRead + Unpin, step: &(dyn Fn(u64) -> Result<(), String> + Sync)) -> Result<u64, String> {
        object_key(key)?;
        let first = fill(&mut src, PART, step).await?;
        let second = if first.len() == PART { fill(&mut src, PART, step).await? } else { vec![] };
        if second.is_empty() {
            let n = first.len() as u64;
            self.carry(bucket, key, &[], first, step).await?;
            // The object is there: a stop that comes now has nothing left to stop.
            let _ = step(n);
            return Ok(n);
        }
        let started = self.send("POST", bucket, key, &[("uploads", "")], &[], vec![]).await?.text().await.map_err(|e| net(&e, &self.secret))?;
        let id = roxmltree::Document::parse(&started).ok().and_then(|d| text(&d, "UploadId")).ok_or("the server didn't start the upload")?;
        let mut open = Open { s3: self.clone(), bucket: bucket.into(), key: key.into(), id, done: false };
        let r = self.parts(&open, first, second, &mut src, step).await;
        if r.is_err() {
            open.abort().await;
        }
        open.done = true;
        r
    }

    async fn parts(&self, open: &Open, first: Vec<u8>, second: Vec<u8>, src: &mut (impl AsyncRead + Unpin), step: &(dyn Fn(u64) -> Result<(), String> + Sync)) -> Result<u64, String> {
        let (mut cur, mut ahead) = (first, second);
        let (mut tags, mut total) = (vec![], 0u64);
        loop {
            let number = (tags.len() + 1).to_string();
            // (The size is looked at before the upload; this is for a source that grew.)
            total += cur.len() as u64;
            fits(total)?;
            let q = [("partNumber", number.as_str()), ("uploadId", open.id.as_str())];
            let sent = cur.len() as u64;
            let r = self.carry(&open.bucket, &open.key, &q, std::mem::take(&mut cur), step).await?;
            tags.push(r.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string).ok_or("the server didn't number a part")?);
            // A stop between two parts is heard here, before the next one is read.
            step(sent)?;
            if ahead.is_empty() {
                break;
            }
            cur = std::mem::take(&mut ahead);
            if cur.len() == PART {
                ahead = fill(src, PART, step).await?;
            }
        }
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (i, t) in tags.iter().enumerate() {
            xml += &format!("<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>", i + 1, t.replace('&', "&amp;").replace('<', "&lt;"));
        }
        xml += "</CompleteMultipartUpload>";
        let resp = self.send("POST", &open.bucket, &open.key, &[("uploadId", open.id.as_str())], &[], xml.into_bytes()).await?;
        // 200, and the error in the body.
        self.read_answer(resp, "CompleteMultipartUploadResult").await?;
        Ok(total)
    }

    /// Ends an upload begun and not finished.
    pub async fn abort(&self, bucket: &str, key: &str, upload_id: &str) -> Result<(), String> {
        self.send("DELETE", bucket, key, &[("uploadId", upload_id)], &[], vec![]).await.map(drop)
    }

    /// Copies an object on the server. None: it is over 5 GB, which this does not do in place.
    pub async fn copy(&self, from: (&str, &str), to: (&str, &str)) -> Result<Option<u64>, String> {
        object_key(to.1)?;
        let Some(src) = self.head(from.0, from.1).await? else { return Err("no such file".into()) };
        if src.size > COPY_MAX {
            return Ok(None);
        }
        let source = format!("/{}/{}", enc(from.0, false), enc(from.1, true));
        let resp = self.send("PUT", to.0, to.1, &[], &[("x-amz-copy-source", source)], vec![]).await?;
        self.read_answer(resp, "CopyObjectResult").await?;
        Ok(Some(src.size))
    }

    /// Deletes one object; one that isn't there is as good.
    pub async fn delete(&self, bucket: &str, key: &str) -> Result<(), String> {
        object_key(key)?;
        match self.send("DELETE", bucket, key, &[], &[], vec![]).await {
            Ok(_) => Ok(()),
            Err(e) if e == "no such file" => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// What the server says to the key: the first page of what it sees, or the buckets.
    pub async fn check(&self) -> Result<(), String> {
        if self.bucket.is_empty() {
            return self.buckets().await.map(drop);
        }
        match self.page(&self.bucket, "", None, 1).await {
            // A key that may list only under a folder is still a key that works: the server knew it
            // and its secret. Listing the folder says what it may not do.
            Err(e) if e == DENIED && !self.refused() => Ok(()),
            r => r.map(drop),
        }
    }
}

/// Whether a file of `size` bytes fits in the parts an object may have.
pub fn fits(size: u64) -> Result<(), String> {
    if size > (MAX_PARTS * PART) as u64 {
        return Err(format!("a file of more than {} GB can't be sent in parts of 16 MB", (MAX_PARTS * PART) >> 30));
    }
    Ok(())
}

/// Whether this can send the key: no `.` or `..` part, no control characters, not too long.
pub fn sendable(key: &str) -> Result<(), String> {
    object_key(key)
}

/// What is wrong with the names under the folder `prefix` for a copy or a move, if anything: the
/// first name with an empty part (`a//b`), or a `.` or `..` part, which the listing can't show; or a
/// file and a folder of one name (`x` and `x/y`), which a copy would fold into one. `keys` are all
/// the keys under it (`S3::keys_under`).
pub fn first_odd(keys: &[String], prefix: &str) -> Option<String> {
    let mut dirs = std::collections::HashSet::new();
    let mut files = vec![];
    for key in keys {
        let Some(rest) = key.strip_prefix(prefix).filter(|r| !r.is_empty()) else { continue };
        let body = rest.strip_suffix('/').unwrap_or(rest);
        if body.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
            return Some(format!("{key:?} has an empty part (or a . or ..) in its name, which this can't carry"));
        }
        let parts: Vec<&str> = rest.split('/').collect();
        for i in 1..parts.len() {
            dirs.insert(parts[..i].join("/"));
        }
        if !rest.ends_with('/') {
            files.push((key, rest));
        }
    }
    files.iter().find(|(_, rest)| dirs.contains(*rest)).map(|(key, _)| format!("{key:?} is a file and a folder at once: another name starts with it and a /"))
}
// </skeleton>

// <tests>
/// A small HTTP server for the tests: each request goes to the handler, whose answer is sent with
/// `Connection: close`. Every request is kept for the test to look at.
#[cfg(test)]
pub(crate) mod stub {
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Clone, Debug)]
    pub struct Req {
        pub method: String,
        pub target: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Req {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
        }
        pub fn path(&self) -> &str {
            self.target.split('?').next().unwrap_or_default()
        }
        pub fn query(&self) -> &str {
            self.target.split_once('?').map_or("", |(_, q)| q)
        }
        /// Whether the query has the parameter, written as it was sent.
        pub fn has(&self, param: &str) -> bool {
            self.query().split('&').any(|p| p == param || p.split('=').next() == Some(param))
        }
        /// Whether the request is signed right by this key (what was sent is what was signed).
        pub fn signed_by(&self, id: &str, secret: &str, region: &str) -> bool {
            let auth = self.header("authorization").unwrap_or_default();
            let names = auth.split("SignedHeaders=").nth(1).and_then(|s| s.split(',').next()).unwrap_or_default();
            let headers: Vec<(String, String)> = names.split(';').map(|n| (n.to_string(), self.header(n).unwrap_or_default().to_string())).collect();
            let when = super::when(self.header("x-amz-date").unwrap_or_default()).unwrap();
            super::sign(&self.method, self.path(), self.query(), &headers, self.header("x-amz-content-sha256").unwrap_or_default(), id, secret, region, when) == auth
        }
    }


    /// What `mem` keeps: `bucket/key` and its bytes.
    pub type Store = Arc<Mutex<std::collections::BTreeMap<String, Vec<u8>>>>;

    fn xml(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;")
    }

    fn pct(s: &str) -> String {
        super::unenc(&s.replace('+', "%2B")).unwrap_or_default()
    }

    /// An S3 in memory (path style, one bucket `b`): list, head, get, put, copy and delete. A put
    /// of a key with `bad` in it answers 500, and a get of one with `short` ends short, to see what a
    /// failure leaves behind.
    pub fn mem() -> (Store, impl Fn(&Req) -> Reply + Send + Sync + 'static) {
        let store: Store = Default::default();
        let kept = store.clone();
        let handler = move |r: &Req| {
            let mut all = kept.lock().unwrap();
            let (bucket, key) = pct(r.path().trim_start_matches('/')).split_once('/').map(|(b, k)| (b.to_string(), k.to_string())).unwrap_or_default();
            let path = r.path().trim_start_matches('/').to_string();
            let (bucket, key) = if bucket.is_empty() && !path.is_empty() { (pct(&path), String::new()) } else { (bucket, key) };
            let full = format!("{bucket}/{key}");
            let param = |n: &str| r.query().split('&').find_map(|p| p.strip_prefix(&format!("{n}=")).map(pct));
            match (r.method.as_str(), bucket.is_empty(), key.is_empty()) {
                ("GET", true, _) => Reply::ok("<ListAllMyBucketsResult><Buckets><Bucket><Name>b</Name><CreationDate>2024-01-01T00:00:00.000Z</CreationDate></Bucket></Buckets></ListAllMyBucketsResult>"),
                ("GET", false, true) => {
                    let (prefix, after) = (param("prefix").unwrap_or_default(), param("continuation-token").unwrap_or_default());
                    let max: usize = param("max-keys").and_then(|m| m.parse().ok()).unwrap_or(1000);
                    let (mut out, mut n, mut token, mut last_cp, mut truncated) = (String::new(), 0, String::new(), String::new(), false);
                    for (k, v) in all.iter() {
                        let Some(k) = k.strip_prefix(&format!("{bucket}/")) else { continue };
                        if !k.starts_with(&prefix) || (!after.is_empty() && k <= after.as_str()) {
                            continue;
                        }
                        let rest = &k[prefix.len()..];
                        let cp = rest.find('/').filter(|_| param("delimiter").is_some()).map(|i| format!("{prefix}{}", &rest[..=i]));
                        if cp.as_ref().is_some_and(|c| *c == last_cp) {
                            continue;
                        }
                        if n == max {
                            truncated = true;
                            break;
                        }
                        n += 1;
                        match cp {
                            Some(c) => {
                                out += &format!("<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>", xml(&c));
                                // After every key under it.
                                token = format!("{c}\u{FFFD}");
                                last_cp = c;
                            }
                            None => {
                                out += &format!("<Contents><Key>{}</Key><Size>{}</Size><LastModified>2024-01-02T03:04:05.000Z</LastModified></Contents>", xml(k), v.len());
                                token = k.to_string();
                            }
                        }
                    }
                    let next = if truncated { format!("<NextContinuationToken>{token}</NextContinuationToken>") } else { String::new() };
                    Reply::ok(&format!("<ListBucketResult><IsTruncated>{truncated}</IsTruncated>{next}{out}</ListBucketResult>"))
                }
                ("HEAD", ..) => match all.get(&full) {
                    Some(v) => Reply::ok("").with("content-length", &v.len().to_string()).with("last-modified", "Fri, 24 May 2013 00:00:00 GMT"),
                    None => Reply::status(404, ""),
                },
                ("GET", ..) => match all.get(&full) {
                    Some(v) if key.contains("short") => Reply(200, vec![("content-length".into(), (v.len() + 100).to_string())], v.clone()),
                    Some(v) => Reply(200, vec![], v.clone()),
                    None => Reply::status(404, "<Error><Code>NoSuchKey</Code></Error>"),
                },
                ("PUT", ..) if key.contains("bad") => Reply::status(500, "<Error><Code>InternalError</Code><Message>it broke</Message></Error>"),
                ("PUT", ..) => {
                    let body = match r.header("x-amz-copy-source") {
                        Some(src) => match all.get(pct(src.trim_start_matches('/')).as_str()) {
                            Some(v) => v.clone(),
                            None => return Reply::status(404, "<Error><Code>NoSuchKey</Code></Error>"),
                        },
                        None => r.body.clone(),
                    };
                    all.insert(full, body);
                    if r.header("x-amz-copy-source").is_some() { Reply::ok("<CopyObjectResult><ETag>\"x\"</ETag></CopyObjectResult>") } else { Reply::ok("") }
                }
                ("DELETE", ..) => {
                    all.remove(&full);
                    Reply::status(204, "")
                }
                _ => Reply::status(400, ""),
            }
        };
        (store, handler)
    }

    pub struct Reply(pub u16, pub Vec<(String, String)>, pub Vec<u8>);

    impl Reply {
        pub fn ok(body: &str) -> Self {
            Self(200, vec![], body.into())
        }
        pub fn status(status: u16, body: &str) -> Self {
            Self(status, vec![], body.into())
        }
        pub fn with(mut self, name: &str, value: &str) -> Self {
            self.1.push((name.into(), value.into()));
            self
        }
    }

    /// Serves on 127.0.0.1: the address to give as an endpoint, and what came in.
    pub async fn serve(handler: impl Fn(&Req) -> Reply + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<Req>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (seen, handler) = (Arc::new(Mutex::new(vec![])), Arc::new(handler));
        let log = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let (log, handler) = (log.clone(), handler.clone());
                tokio::spawn(async move {
                    let mut raw = vec![];
                    let mut buf = vec![0u8; 64 * 1024];
                    let head = loop {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break at;
                        }
                    };
                    let text = String::from_utf8_lossy(&raw[..head]).into_owned();
                    let mut lines = text.split("\r\n");
                    let mut first = lines.next().unwrap().split(' ');
                    let (method, target) = (first.next().unwrap().to_string(), first.next().unwrap().to_string());
                    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(": ")).map(|(n, v)| (n.to_lowercase(), v.to_string())).collect();
                    let want: usize = headers.iter().find(|(n, _)| n == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
                    let mut body = raw[head + 4..].to_vec();
                    while body.len() < want {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        body.extend_from_slice(&buf[..n]);
                    }
                    let req = Req { method, target, headers, body };
                    let Reply(status, extra, out) = handler(&req);
                    let head_only = req.method == "HEAD";
                    log.lock().unwrap().push(req);
                    let mut reply = format!("HTTP/1.1 {status} X\r\nconnection: close\r\n");
                    for (n, v) in &extra {
                        reply += &format!("{n}: {v}\r\n");
                    }
                    if !extra.iter().any(|(n, _)| n.eq_ignore_ascii_case("content-length")) {
                        reply += &format!("content-length: {}\r\n", out.len());
                    }
                    reply += "\r\n";
                    let _ = sock.write_all(reply.as_bytes()).await;
                    if !head_only {
                        let _ = sock.write_all(&out).await;
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        (url, seen)
    }
}

#[cfg(test)]
mod tests {
    use super::stub::{Reply, serve};
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    const ID: &str = "AKIAFAKEFAKEFAKE";
    const SECRET: &str = "fake/secret+key/for+tests";

    fn s3(url: &str, bucket: &str) -> S3 {
        S3::new(url, "us-east-1", bucket, true, ID.into(), SECRET.into()).unwrap()
    }

    /// AWS's documented example key id, written in two pieces so no scan for keys takes it for one.
    const EXAMPLE_ID: &str = concat!("AKIA", "IOSFODNN7EXAMPLE");

    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    /// Every way a server writes a time, and what isn't one.
    #[test]
    fn times_are_read() {
        for s in ["20130524T000000Z", " 2013-05-24T00:00:00.000Z ", "2013-05-24T02:00:00+02:00", "Fri, 24 May 2013 00:00:00 GMT"] {
            assert_eq!(secs(s), 1_369_353_600, "{s}");
        }
        for s in ["", "20130524", "20130230T000000Z", "2013-05-24T00:00:00", "yesterday", "1969-12-31T23:00:00Z"] {
            assert_eq!(secs(s), 0, "{s}");
        }
        assert_eq!(when("20130524T000000Z").unwrap().strftime(STAMP).to_string(), "20130524T000000Z");
    }

    /// AWS's documented examples of the signature of S3 requests ("Signature Calculations for the
    /// Authorization Header: Transferring Payload in a Single Chunk"): GET Object with a Range, PUT
    /// Object with a storage class, and GET Bucket (List Objects). The key is AWS's example one.
    #[test]
    fn sigv4_matches_the_published_vectors() {
        let when = when("20130524T000000Z").unwrap();
        let key = (EXAMPLE_ID, "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY");
        let h = |all: &[(&str, &str)]| all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect::<Vec<_>>();
        let get = sign("GET", "/test.txt", "", &h(&[("host", "examplebucket.s3.amazonaws.com"), ("range", "bytes=0-9"), ("x-amz-content-sha256", EMPTY), ("x-amz-date", "20130524T000000Z")]), EMPTY, key.0, key.1, "us-east-1", when);
        assert_eq!(
            get,
            format!("AWS4-HMAC-SHA256 Credential={EXAMPLE_ID}/20130524/us-east-1/s3/aws4_request,SignedHeaders=host;range;x-amz-content-sha256;x-amz-date,Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41")
        );
        let body = sha256_hex(b"Welcome to Amazon S3.");
        let put = sign(
            "PUT",
            "/test%24file.text",
            "",
            &h(&[("date", "Fri, 24 May 2013 00:00:00 GMT"), ("host", "examplebucket.s3.amazonaws.com"), ("x-amz-content-sha256", &body), ("x-amz-date", "20130524T000000Z"), ("x-amz-storage-class", "REDUCED_REDUNDANCY")]),
            &body,
            key.0,
            key.1,
            "us-east-1",
            when,
        );
        assert!(put.ends_with("Signature=98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd"), "{put}");
        let query = canonical_query(&[("prefix", "J"), ("max-keys", "2")]);
        assert_eq!(query, "max-keys=2&prefix=J");
        let list = sign("GET", "/", &query, &h(&[("host", "examplebucket.s3.amazonaws.com"), ("x-amz-content-sha256", EMPTY), ("x-amz-date", "20130524T000000Z")]), EMPTY, key.0, key.1, "us-east-1", when);
        assert!(list.ends_with("Signature=34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"), "{list}");
    }

    /// A key is percent-encoded once: in the path, in `prefix=`, and in what is signed.
    #[tokio::test]
    async fn keys_are_encoded_once() {
        let (url, seen) = serve(|r| match r.method.as_str() {
            "HEAD" => Reply::ok("").with("content-length", "3").with("last-modified", "Fri, 24 May 2013 00:00:00 GMT"),
            _ => Reply::ok("<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>"),
        })
        .await;
        let s = s3(&url, "b");
        for (key, path) in [("a b", "/b/a%20b"), ("a+b", "/b/a%2Bb"), ("a%b", "/b/a%25b"), ("é", "/b/%C3%A9"), ("a//b", "/b/a//b"), ("a/b c/d", "/b/a/b%20c/d")] {
            assert_eq!(s.head("b", key).await.unwrap().unwrap().size, 3, "{key}");
            assert_eq!(seen.lock().unwrap().last().unwrap().path(), path);
        }
        for (prefix, query) in [("a b/", "prefix=a%20b%2F"), ("a+b/", "prefix=a%2Bb%2F"), ("a%b/", "prefix=a%25b%2F"), ("é/", "prefix=%C3%A9%2F"), ("a//", "prefix=a%2F%2F")] {
            s.list("b", prefix, None).await.unwrap();
            let last = seen.lock().unwrap().last().unwrap().clone();
            assert!(last.query().contains(query), "{prefix}: {}", last.query());
        }
        assert!(seen.lock().unwrap().iter().all(|r| r.signed_by(ID, SECRET, "us-east-1")), "what was sent is what was signed");
        // A name that would be taken for a way up is never sent.
        for key in ["..", "a/../b", "a/./b", "x/.", ""] {
            assert!(s.head("b", key).await.is_err(), "{key}");
        }
        assert_eq!(seen.lock().unwrap().len(), 11);
    }

    /// A clock that is off is told as that, whatever the server's wording of it is.
    #[tokio::test]
    async fn a_wrong_clock_is_named() {
        let (url, _) = serve(|_| {
            Reply::status(403, "<Error><Code>RequestTimeTooSkewed</Code><Message>The difference between the request time and the current time is too large.</Message><RequestTime>20130524T000000Z</RequestTime><ServerTime>2013-05-24T00:17:03Z</ServerTime><MaxAllowedSkewMilliseconds>900000</MaxAllowedSkewMilliseconds></Error>")
        })
        .await;
        let said = s3(&url, "b").list("b", "", None).await.err().unwrap();
        assert!(said.contains("this computer's clock is off by 17 minutes"), "{said}");
        assert!(!said.contains("signature"), "{said}");
    }

    #[tokio::test]
    async fn lists_page_and_fold_prefixes() {
        let (url, seen) = serve(|r| {
            if r.has("continuation-token=tok%2B1%2F%3D") {
                Reply::ok("<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>logs/z.txt</Key><Size>5</Size><LastModified>2024-02-01T10:00:00.000Z</LastModified></Contents></ListBucketResult>")
            } else {
                Reply::ok("<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><EncodingType>url</EncodingType><IsTruncated>true</IsTruncated><NextContinuationToken>tok+1/=</NextContinuationToken><Contents><Key>logs/</Key><Size>0</Size></Contents><Contents><Key>logs/..</Key><Size>1</Size></Contents><Contents><Key>logs/.</Key><Size>1</Size></Contents><Contents><Key>logs/%FF%FE</Key><Size>1</Size></Contents><Contents><Key>logs/a.txt</Key><Size>12</Size><LastModified>2024-01-02T03:04:05.000Z</LastModified></Contents><CommonPrefixes><Prefix>logs/2024/</Prefix></CommonPrefixes><CommonPrefixes><Prefix>logs//</Prefix></CommonPrefixes></ListBucketResult>")
            }
        })
        .await;
        let s = s3(&url, "b");
        let Page { items: first, more: next, hidden } = s.list("b", "logs/", None).await.unwrap();
        let shown: Vec<_> = first.iter().map(|i| (i.name.as_str(), i.dir, i.size)).collect();
        // The folder's own marker is left out (it is the folder); a folder with no name (`logs//`),
        // `..` and `.` and a name that isn't text can't be shown, and are counted.
        assert_eq!(shown, [("a.txt", false, 12), ("2024", true, 0)]);
        assert_eq!(hidden, 4);
        assert_eq!(first[0].secs, 1_704_164_645);
        assert_eq!(next.as_deref(), Some("tok+1/="));
        let Page { items: second, more: last, hidden } = s.list("b", "logs/", next).await.unwrap();
        assert_eq!((second.len(), second[0].name.as_str(), last, hidden), (1, "z.txt", None, 0));
        let asked = seen.lock().unwrap();
        assert!(asked[0].has("delimiter=%2F") && asked[0].has("list-type=2") && asked[0].has("max-keys=1000"), "{}", asked[0].target);
        assert!(!asked[0].has("continuation-token"));
    }

    fn started(r: &stub::Req) -> bool {
        r.method == "POST" && r.has("uploads")
    }

    /// `read_timeout` counts from a request's start: it must not cover the sending of a file.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_upload_is_not_cut_off() {
        let (url, _) = serve(|_| {
            tokio::task::block_in_place(|| std::thread::sleep(std::time::Duration::from_millis(900)));
            Reply::ok("")
        })
        .await;
        let mut s = s3(&url, "b");
        s.http = reqwest::Client::builder().read_timeout(std::time::Duration::from_millis(300)).build().unwrap();
        assert_eq!(s.put("b", "slow", &b"data"[..], &|_| Ok(())).await, Ok(4));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_is_heard_while_a_file_is_sent() {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (url, _) = serve(move |_| {
            flag.store(true, Relaxed);
            tokio::task::block_in_place(|| std::thread::sleep(std::time::Duration::from_secs(3)));
            Reply::ok("")
        })
        .await;
        let (sent, began) = (std::sync::atomic::AtomicU64::new(0), std::time::Instant::now());
        let step = |n: u64| {
            sent.fetch_add(n, Relaxed);
            if stop.load(Relaxed) { Err("stopped".to_string()) } else { Ok(()) }
        };
        assert_eq!(s3(&url, "b").put("b", "k", &b"data"[..], &step).await.unwrap_err(), "stopped");
        assert!(began.elapsed() < std::time::Duration::from_secs(2), "the request was dropped");
        assert_eq!(sent.load(Relaxed), 0, "nothing is shown as sent before it is");
    }

    /// A policy may let a key list only under one folder: the session still opens.
    #[tokio::test]
    async fn a_key_for_one_folder_connects() {
        let (url, _) = serve(|r| match r.has("prefix=team%2F") {
            true => Reply::ok("<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>"),
            false => Reply::status(403, "<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>"),
        })
        .await;
        let s = s3(&url, "b");
        assert_eq!(s.check().await, Ok(()));
        assert!(s.list("b", "team/", None).await.is_ok());
        assert!(s.list("b", "", None).await.is_err(), "and the rest says it may not");
    }

    /// 40 MB, stopped after the first part: one upload begun, one part sent, one abort, no complete.
    #[tokio::test]
    async fn a_stopped_upload_leaves_no_parts() {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (url, seen) = serve(move |r| match (r.method.as_str(), r.has("uploadId")) {
            ("POST", false) if started(r) => Reply::ok("<InitiateMultipartUploadResult><Bucket>b</Bucket><Key>k</Key><UploadId>U1</UploadId></InitiateMultipartUploadResult>"),
            ("PUT", true) => {
                flag.store(true, Relaxed);
                Reply::ok("").with("etag", "\"e1\"")
            }
            ("DELETE", true) => Reply::status(204, ""),
            _ => Reply::status(500, "<Error><Code>InternalError</Code><Message>no</Message></Error>"),
        })
        .await;
        let src = tokio::io::AsyncReadExt::take(tokio::io::repeat(7), 40 << 20);
        let step = |_: u64| if stop.load(Relaxed) { Err("stopped".to_string()) } else { Ok(()) };
        assert_eq!(s3(&url, "b").put("b", "big", src, &step).await.unwrap_err(), "stopped");
        let all = seen.lock().unwrap();
        let count = |f: &dyn Fn(&stub::Req) -> bool| all.iter().filter(|r| f(r)).count();
        assert_eq!(count(&started), 1);
        assert_eq!(count(&|r| r.method == "PUT"), 1, "one part");
        assert_eq!(count(&|r| r.method == "DELETE"), 1, "one abort");
        assert_eq!(count(&|r| r.method == "POST" && r.has("uploadId")), 0, "no complete");
        assert!(all.iter().all(|r| r.signed_by(ID, SECRET, "us-east-1")));
    }

    /// Up to one part is one request, with its hash signed; whole, it arrives whole.
    #[tokio::test]
    async fn a_small_file_is_one_request() {
        let (url, seen) = serve(|_| Reply::ok("")).await;
        let data = vec![9u8; 100_000];
        let n = s3(&url, "b").put("b", "k k", &data[..], &|_| Ok(())).await.unwrap();
        let all = seen.lock().unwrap();
        assert_eq!((n, all.len(), all[0].method.as_str(), all[0].path()), (100_000, 1, "PUT", "/b/k%20k"));
        assert_eq!(all[0].body, data);
        assert_eq!(all[0].header("x-amz-content-sha256"), Some(sha256_hex(&data).as_str()));
    }

    /// A read that fails midway, or a complete that answers 200 with an error, is a failure, and
    /// the parts are aborted.
    #[tokio::test]
    async fn a_failed_multipart_upload_is_aborted() {
        struct Fails(usize);
        impl AsyncRead for Fails {
            fn poll_read(mut self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> std::task::Poll<std::io::Result<()>> {
                if self.0 == 0 {
                    return std::task::Poll::Ready(Err(std::io::Error::other("disk gone")));
                }
                let n = self.0.min(buf.remaining()).min(65536);
                buf.put_slice(&vec![1u8; n]);
                self.0 -= n;
                std::task::Poll::Ready(Ok(()))
            }
        }
        for complete_says_error in [false, true] {
            let (url, seen) = serve(move |r| match (r.method.as_str(), r.has("uploadId")) {
                ("POST", false) => Reply::ok("<InitiateMultipartUploadResult><UploadId>U2</UploadId></InitiateMultipartUploadResult>"),
                ("PUT", true) => Reply::ok("").with("etag", "\"e\""),
                ("POST", true) => Reply::ok("<Error><Code>InternalError</Code><Message>We encountered an internal error.</Message></Error>"),
                ("DELETE", true) => Reply::status(204, ""),
                _ => Reply::status(500, ""),
            })
            .await;
            let s = s3(&url, "b");
            let said = if complete_says_error {
                // 17 MB: a part of 16 and one of 1; the end says it failed.
                s.put("b", "k", tokio::io::AsyncReadExt::take(tokio::io::repeat(1), 17 << 20), &|_| Ok(())).await.unwrap_err()
            } else {
                s.put("b", "k", Fails(33 << 20), &|_| Ok(())).await.unwrap_err()
            };
            assert!(said.contains("internal error") || said.contains("disk gone"), "{said}");
            let all = seen.lock().unwrap();
            assert_eq!(all.iter().filter(|r| r.method == "DELETE").count(), 1, "aborted ({said})");
            assert_eq!(all.iter().filter(|r| r.method == "POST" && r.has("uploadId")).count(), usize::from(complete_says_error));
        }
    }

    /// What does not parse is said plainly, and never connects; hosts with a port or an IPv6 address do.
    #[test]
    fn endpoints_are_checked() {
        for bad in ["ftp://host", "https://", "http://user:pw@host", "https://host/path", "https://host?x=1", "https://host#a", "http://[::1", "ht!tp://x", "https://ho st", "file:///x"] {
            assert!(S3::new(bad, "", "b", true, ID.into(), SECRET.into()).is_err(), "{bad}");
        }
        for good in ["", "https://s3.example.com", "s3.example.com", "http://127.0.0.1:9000", "http://[::1]:3900", "https://[2001:db8::1]", "https://s3.example.com/", "HTTP://MinIO.lan:9000"] {
            assert!(S3::new(good, "", "b", true, ID.into(), SECRET.into()).is_ok(), "{good}");
        }
        let said = parse_endpoint("http://user:pw@host").err().unwrap();
        assert!(!said.contains("pw"), "{said}");
    }

    /// Never followed to another host with the signature on it; a region that is wrong is named.
    #[tokio::test]
    async fn a_redirect_is_named_not_followed() {
        let (other, hits) = serve(|_| Reply::ok("")).await;
        let to = other.clone();
        let (url, _) = serve(move |r| match r.path() {
            "/b/moved" => Reply::status(301, "<Error><Code>PermanentRedirect</Code><Message>The bucket you are attempting to access must be addressed using the specified endpoint.</Message></Error>").with("location", &format!("{to}/b/moved")).with("x-amz-bucket-region", "eu-west-1"),
            _ => Reply::status(400, "<Error><Code>AuthorizationHeaderMalformed</Code><Message>The authorization header is malformed; the region 'us-east-1' is wrong; expecting 'eu-north-1'</Message><Region>eu-north-1</Region></Error>"),
        })
        .await;
        let s = s3(&url, "b");
        let said = s.head("b", "moved").await.unwrap_err();
        assert!(said.contains("eu-west-1") && said.contains("region"), "{said}");
        let said = s.list("b", "", None).await.unwrap_err();
        assert!(said.contains("eu-north-1") && said.contains("region"), "{said}");
        assert!(hits.lock().unwrap().is_empty(), "nothing was sent to the other host");
    }

    /// The secret is never in a message, whatever the server echoes; nor an address with a login.
    #[tokio::test]
    async fn errors_keep_the_secret_out() {
        let (url, _) = serve(|r| Reply::status(403, &format!("<Error><Code>SignatureDoesNotMatch</Code><Message>wrong: {} {}</Message></Error>", SECRET, r.header("authorization").unwrap_or_default()))).await;
        let s = s3(&url, "b");
        let said = s.list("b", "", None).await.unwrap_err();
        assert!(!said.contains(SECRET) && !said.contains("Signature=") && !said.contains(ID), "{said}");
        assert!(s.refused());
        // A host that isn't there.
        let said = s3("http://127.0.0.1:1", "b").list("b", "", None).await.unwrap_err();
        assert!(!said.contains("http://") && !said.contains(SECRET), "{said}");
    }

    /// A body shorter than it said is a failed download, not a short file.
    #[tokio::test]
    async fn a_short_body_is_an_error() {
        let (url, _) = serve(|_| Reply::ok("four").with("content-length", "10")).await;
        let mut body = s3(&url, "b").get("b", "k").await.unwrap();
        let mut got = 0;
        let end = loop {
            match body.chunk().await {
                Ok(Some(c)) => got += c.len(),
                Ok(None) => break Ok(got),
                Err(e) => break Err(e),
            }
        };
        assert!(end.is_err(), "a short body is never a whole file: {end:?}");
    }

    /// A bucket with a dot in its name breaks the certificate in the host's name: the path has it.
    #[tokio::test]
    async fn a_dotted_bucket_goes_in_the_path_on_https() {
        let s = S3::new("https://s3.example.com", "", "my.bucket", false, ID.into(), SECRET.into()).unwrap();
        assert_eq!(s.url("my.bucket", "k", ""), "https://s3.example.com/my.bucket/k");
        let s = S3::new("https://s3.example.com", "", "plain", false, ID.into(), SECRET.into()).unwrap();
        assert_eq!(s.url("plain", "k", ""), "https://plain.s3.example.com/k");
        let s = S3::new("http://s3.example.com:9000", "", "my.bucket", false, ID.into(), SECRET.into()).unwrap();
        assert_eq!(s.url("my.bucket", "k", ""), "http://my.bucket.s3.example.com:9000/k");
        // An address of numbers has no names to put a bucket in front of.
        let s = S3::new("http://[::1]:3900", "", "plain", false, ID.into(), SECRET.into()).unwrap();
        assert_eq!(s.url("plain", "k", "x=1"), "http://[::1]:3900/plain/k?x=1");
        let s = S3::new("", "eu-west-1", "plain", false, ID.into(), SECRET.into()).unwrap();
        assert_eq!(s.url("plain", "k", ""), "https://plain.s3.eu-west-1.amazonaws.com/k");
    }


    /// A flat run has every key, `a//b` among them; one that isn't text is an error, not another name.
    #[tokio::test]
    async fn a_flat_listing_has_every_key_and_refuses_a_name_that_is_not_text() {
        let (url, seen) = serve(|r| {
            if r.has("continuation-token") {
                Reply::ok("<ListBucketResult><EncodingType>url</EncodingType><IsTruncated>false</IsTruncated><Contents><Key>d%2Fz</Key></Contents></ListBucketResult>")
            } else if r.has("prefix=bad%2F") {
                Reply::ok("<ListBucketResult><EncodingType>url</EncodingType><IsTruncated>false</IsTruncated><Contents><Key>bad%2F%FF</Key></Contents></ListBucketResult>")
            } else {
                Reply::ok("<ListBucketResult><EncodingType>url</EncodingType><IsTruncated>true</IsTruncated><NextContinuationToken>t</NextContinuationToken><Contents><Key>d%2F</Key></Contents><Contents><Key>d%2F%2Fb</Key></Contents><Contents><Key>d%2Fa+b</Key></Contents></ListBucketResult>")
            }
        })
        .await;
        let s = s3(&url, "b");
        let keys = s.keys_under("b", "d/", 100, &|| Ok(())).await.unwrap();
        assert_eq!(keys, ["d/", "d//b", "d/a b", "d/z"]);
        assert!(!seen.lock().unwrap()[0].has("delimiter"), "no folders are folded");
        let said = s.keys_under("b", "bad/", 100, &|| Ok(())).await.unwrap_err();
        assert!(said.contains("isn't text") && said.contains("nothing was done"), "{said}");
        assert_eq!(s.keys_under("b", "d/", 100, &|| Err("stopped".into())).await.unwrap_err(), "stopped");
    }

    #[test]
    fn names_that_hide_others_are_found() {
        let k = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(first_odd(&k(&["d/", "d/a", "d/s/", "d/s/b"]), "d/").is_none());
        assert!(first_odd(&k(&["d/a", "d//b"]), "d/").unwrap().contains("d//b"));
        assert!(first_odd(&k(&["d/a", "d/../b"]), "d/").is_some() && first_odd(&k(&["d/./b"]), "d/").is_some());
        assert!(first_odd(&k(&["d/x", "d/x/y"]), "d/").unwrap().contains("d/x"), "a file and a folder of one name");
        assert!(first_odd(&k(&["d/x", "d/x-y/z", "d/xy"]), "d/").is_none());
        assert!(first_odd(&k(&["d/x", "d/x/"]), "d/").is_some(), "a file and the marker of a folder");
    }

    #[test]
    fn places_are_one_whatever_the_style() {
        let at = |endpoint: &str, region: &str, bucket: &str| place(endpoint, region, bucket);
        let aws = Some(("logs@s3.amazonaws.com".to_string(), 443));
        assert_eq!(at("", "eu-west-1", "logs"), aws);
        assert_eq!(at("", "", "logs"), aws);
        assert_eq!(at("https://s3.amazonaws.com", "", "logs"), aws);
        assert_eq!(at("https://s3.eu-central-1.amazonaws.com/", "x", "logs"), aws);
        assert_eq!(at("", "", ""), Some(("s3.amazonaws.com".into(), 443)));
        // A bucket's own address typed as the server is the same place as the bucket (named, or not).
        for host in ["logs.s3.amazonaws.com", "logs.s3.eu-west-1.amazonaws.com", "logs.s3-eu-west-1.amazonaws.com"] {
            assert_eq!(at(&format!("https://{host}"), "", ""), aws, "{host}");
            assert_eq!(at(&format!("https://{host}"), "", "logs"), aws, "{host}");
        }
        assert_eq!(at("https://my.logs.s3.amazonaws.com", "", ""), Some(("my.logs@s3.amazonaws.com".into(), 443)));
        // Another bucket named beside it, or a host that is not a bucket's, stays as it is written.
        assert_eq!(at("https://logs.s3.amazonaws.com", "", "other"), Some(("other@logs.s3.amazonaws.com".into(), 443)));
        assert_eq!(at("https://s3.amazonaws.com", "", ""), Some(("s3.amazonaws.com".into(), 443)));
        assert_eq!(at("https://logs.example.amazonaws.com", "", ""), Some(("logs.example.amazonaws.com".into(), 443)));
        assert_eq!(at("http://MinIO.lan:9000", "", "my.bucket"), Some(("my.bucket@minio.lan".into(), 9000)));
        assert_eq!(at("http://[::1]:3900", "", "b"), Some(("b@[::1]".into(), 3900)));
        assert_eq!(at("minio.lan", "", ""), Some(("minio.lan".into(), 443)));
        assert_eq!(at("https://not a host", "", "b"), None);
        assert_eq!(at("ftp://x", "", "b"), None);
    }
}
// </tests>
