//! OpenSSH certificates: a person's own (`id_x-cert.pub` beside a key, or in the SSH agent), which
//! ssh.rs offers before the bare key, and servers' ones, trusted only when a certificate authority
//! (CA) the person added in Settings › Security signed them (`Known::ca`).

use crate::config::Known;
use anyhow::{Context, Result, ensure};
use russh::keys::ssh_key::public::KeyData;
use russh::keys::{Algorithm, Certificate, EcdsaCurve, HashAlg, PublicKey};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Why a certificate beside a key isn't offered.
#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Problem {
    Unreadable,
    /// For another key: the key was made again, or the files were mixed up.
    Other,
    /// It names a server, not a person.
    Host,
    Early,
    Expired,
}

/// A key's certificate as Settings › SSH keys shows it.
#[derive(Serialize, Default)]
pub struct Info {
    /// The authority's name for it.
    pub key_id: String,
    /// The logins it's for; none: none named.
    pub principals: Vec<String>,
    /// Validity in Unix seconds; None: no limit on that side.
    pub from: Option<u64>,
    pub until: Option<u64>,
    /// The authority's key, SHA256:….
    pub ca: String,
    /// None: it's offered to servers.
    pub problem: Option<Problem>,
}

/// `<key>-cert.pub`, where `ssh-keygen -s` writes a key's certificate and ssh looks for it.
pub fn beside(key: &Path) -> PathBuf {
    let mut name = key.as_os_str().to_owned();
    name.push("-cert.pub");
    name.into()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Why `cert` can't log anyone in, if so. `key`: the key it should belong to (an agent has
/// matched its own already).
pub fn problem(cert: &Certificate, key: Option<&KeyData>) -> Option<Problem> {
    if key.is_some_and(|k| k != cert.public_key()) {
        Some(Problem::Other)
    } else if !cert.cert_type().is_user() {
        Some(Problem::Host)
    } else if now() < cert.valid_after() {
        Some(Problem::Early)
    } else if now() >= cert.valid_before() {
        Some(Problem::Expired)
    } else {
        None
    }
}

/// The certificate beside the key file `path`: None without one, else itself or the sentence that
/// says why it isn't used.
pub fn of_key(path: &Path, key: &KeyData) -> Option<Result<Certificate, String>> {
    let text = std::fs::read_to_string(beside(path)).ok()?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Some(match Certificate::from_openssh(&text) {
        Err(_) => Err(unused(&name, None, Problem::Unreadable)),
        Ok(c) => match problem(&c, Some(key)) {
            Some(p) => Err(unused(&name, Some(&c), p)),
            None => Ok(c),
        },
    })
}

/// For Settings › SSH keys: the certificate whose file holds `text`, beside a key with `key`.
pub fn info(text: &str, key: &KeyData) -> Info {
    let Ok(c) = Certificate::from_openssh(text) else {
        return Info { problem: Some(Problem::Unreadable), ..Default::default() };
    };
    Info {
        key_id: c.key_id().into(),
        principals: c.valid_principals().to_vec(),
        from: Some(c.valid_after()).filter(|t| *t > 0),
        until: Some(c.valid_before()).filter(|t| *t < u64::MAX),
        ca: c.signature_key().fingerprint(HashAlg::Sha256).to_string(),
        problem: problem(&c, Some(key)),
    }
}

/// Unix seconds as the person's clock shows them.
fn when(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .map_or("an unknown date".into(), |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
}

/// "The certificate of id_x wasn't used: it expired on …", for the password prompt and the error.
pub fn unused(name: &str, cert: Option<&Certificate>, p: Problem) -> String {
    let (after, before) = cert.map_or((0, 0), |c| (c.valid_after(), c.valid_before()));
    let why = match p {
        Problem::Unreadable => "its file can't be read".into(),
        Problem::Other => "it belongs to another key".into(),
        Problem::Host => "it's a server's certificate, not one to log in with".into(),
        Problem::Early => format!("it isn't valid before {}", when(after)),
        Problem::Expired => format!("it expired on {}", when(before)),
    };
    format!("The certificate of {name} wasn't used: {why}.")
}

/// What the person can check when a server refuses a valid certificate.
pub fn refused(name: &str, cert: &Certificate, user: &str) -> String {
    let logins = cert.valid_principals();
    let whose = if logins.is_empty() {
        "it names no login".into()
    } else if logins.iter().any(|p| p == user) {
        format!("it's for {}, so the server may not trust the authority that signed it", logins.join(", "))
    } else {
        format!("it's for {}, not for {user}", logins.join(", "))
    };
    format!("The server refused the certificate of {name}: {whose}.")
}

// ---- servers' certificates ----

/// OpenSSH's wildcards: `*` for any run of characters, `?` for one.
// ponytail: backtracking, slow only for many `*` in one pattern; those come from the person or
// from an authority they trust, never from an unknown server.
pub(crate) fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len()).any(|i| glob(rest, &text[i..])),
        Some((c, rest)) => text.split_first().is_some_and(|(t, text)| (*c == b'?' || c == t) && glob(rest, text)),
    }
}

fn glob_host(pattern: &str, host: &str) -> bool {
    glob(pattern.to_lowercase().as_bytes(), host.to_lowercase().as_bytes())
}

/// `host` is one `patterns` names: `*.example.com,!old.example.com`, as in known_hosts.
fn covers(patterns: &str, host: &str) -> bool {
    let mut yes = false;
    for p in patterns.split(',') {
        match p.strip_prefix('!') {
            Some(not) if glob_host(not, host) => return false,
            None if glob_host(p, host) => yes = true,
            _ => {}
        }
    }
    yes
}

/// The host key algorithms to ask `host` (known as `id`) to show a certificate for: none unless a
/// trusted authority covers it, so every other host goes on showing its bare key. One whose key is
/// already remembered is asked for that kind only, or a certificate on another of its keys would
/// look like a changed key.
pub fn host_algorithms(host: &str, id: &str) -> Vec<Algorithm> {
    let Ok((true, pinned)) = Known::with(|k| (k.ca.values().any(|p| covers(p, host)), k.ssh.get(id).cloned())) else {
        return vec![];
    };
    let pinned = pinned.as_ref().and_then(|k| k.split(' ').next());
    [
        Algorithm::Ed25519,
        Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 },
        Algorithm::Ecdsa { curve: EcdsaCurve::NistP384 },
        Algorithm::Ecdsa { curve: EcdsaCurve::NistP521 },
        Algorithm::Rsa { hash: Some(HashAlg::Sha512) },
        Algorithm::Rsa { hash: Some(HashAlg::Sha256) },
    ]
    .into_iter()
    .filter(|a| pinned.is_none_or(|p| of_kind(a, p)))
    .collect()
}

/// Whether `a` signs with a key written as `kind` in a known_hosts line: an RSA key is `ssh-rsa`
/// there, whichever hash signs.
pub fn of_kind(a: &Algorithm, kind: &str) -> bool {
    kind == a.as_str() || (kind == "ssh-rsa" && matches!(a, Algorithm::Rsa { .. }))
}

/// Whether `cert` proves it's `host`: signed by an authority trusted for that host, now valid, and
/// naming it. Err says what's wrong; the caller then treats the key in it as any bare host key.
pub fn check_host(cert: &Certificate, host: &str) -> Result<(), String> {
    let cas = Known::with(|k| k.ca.clone()).map_err(|e| e.to_string())?;
    check_host_with(cert, host, &cas)
}

fn check_host_with(cert: &Certificate, host: &str, cas: &BTreeMap<String, String>) -> Result<(), String> {
    let no = |why: &str| Err(format!("It came with a certificate that can't be trusted: {why}."));
    let ca = cert.signature_key();
    if !cas.iter().any(|(key, hosts)| covers(hosts, host) && PublicKey::from_openssh(key).is_ok_and(|k| k.key_data() == ca)) {
        return no("you don't trust the authority that signed it for this host");
    }
    // SHA-1: forgeable, and refused by ssh too (CASignatureAlgorithms).
    if cert.signature().algorithm() == (Algorithm::Rsa { hash: None }) || cert.verify_signature().is_err() {
        return no("its signature isn't valid");
    }
    if !cert.cert_type().is_host() {
        return no("it's for logging in, not for a server");
    }
    if now() < cert.valid_after() {
        return no(&format!("it isn't valid before {}", when(cert.valid_after())));
    }
    if now() >= cert.valid_before() {
        return no(&format!("it expired on {}", when(cert.valid_before())));
    }
    // Stricter than ssh, which takes a certificate naming no host for every host.
    let names = cert.valid_principals();
    if !names.iter().any(|p| glob_host(p, host)) {
        return no(&format!("it's for {}, not for {host}", if names.is_empty() { "no host".into() } else { names.join(", ") }));
    }
    // "Critical" means: refuse what you don't understand. None are defined for servers.
    if !cert.critical_options().is_empty() {
        return no("it has conditions xtermium doesn't know");
    }
    Ok(())
}

/// Trusts an authority for `hosts` (patterns, comma separated): `line` is its public key, or a
/// whole `@cert-authority <hosts> <key>` line of a known_hosts. Returns its fingerprint.
pub fn add_ca(line: &str, hosts: &str) -> Result<String> {
    let (key, hosts, fingerprint) = parse_ca(line, hosts)?;
    Known::with(|k| k.ca.insert(key, hosts))?;
    Ok(fingerprint)
}

fn parse_ca(line: &str, hosts: &str) -> Result<(String, String, String)> {
    let line = line.trim();
    let (listed, key) = match line.strip_prefix("@cert-authority") {
        Some(rest) => rest.trim().split_once(char::is_whitespace).unwrap_or_default(),
        None => ("", line),
    };
    let key = PublicKey::from_openssh(key.trim()).context("That isn't a public key. Paste the authority's .pub line, such as ssh-ed25519 AAAA…")?;
    let hosts = if hosts.trim().is_empty() { listed } else { hosts };
    let hosts: Vec<String> = hosts.split([',', ' ']).map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect();
    let fits = |h: &String| h.chars().all(|c| c.is_alphanumeric() || ".-_*?!:".contains(c));
    ensure!(hosts.iter().all(fits), "Write hosts as names or patterns, such as *.example.com, without ports.");
    ensure!(hosts.iter().any(|h| !h.starts_with('!')), "Name the hosts this authority may vouch for, such as *.example.com.");
    let text = key.to_openssh()?;
    let text = text.split(' ').take(2).collect::<Vec<_>>().join(" ");
    Ok((text, hosts.join(","), key.fingerprint(HashAlg::Sha256).to_string()))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use russh::keys::PrivateKey;
    use russh::keys::ssh_key::certificate::{Builder, CertType};

    pub fn key() -> PrivateKey {
        PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
    }

    /// A certificate for `key` by `ca`, for `names`, valid from `valid.0` to `valid.1` seconds from now.
    pub fn cert(ca: &PrivateKey, key: &PublicKey, kind: CertType, names: &[&str], valid: (i64, i64)) -> Certificate {
        let at = |d: i64| now().saturating_add_signed(d);
        let mut b = Builder::new_with_random_nonce(&mut rand::rng(), key, at(valid.0), at(valid.1)).unwrap();
        b.cert_type(kind).unwrap();
        b.key_id("test").unwrap();
        for n in names {
            b.valid_principal(*n).unwrap();
        }
        if names.is_empty() {
            b.all_principals_valid().unwrap();
        }
        b.sign(ca).unwrap()
    }

    /// Only a person's certificate, for this key and valid now, is offered; the others say why.
    #[test]
    fn user_certificates_checked() {
        let (ca, k) = (key(), key());
        let data = k.public_key().key_data();
        let p = |kind, valid| problem(&cert(&ca, k.public_key(), kind, &["sotiris"], valid), Some(data));
        assert_eq!(p(CertType::User, (-60, 60)), None);
        assert_eq!(p(CertType::User, (-60, -30)), Some(Problem::Expired));
        assert_eq!(p(CertType::User, (30, 60)), Some(Problem::Early));
        assert_eq!(p(CertType::Host, (-60, 60)), Some(Problem::Host));
        let c = cert(&ca, k.public_key(), CertType::User, &["sotiris"], (-60, 60));
        assert_eq!(problem(&c, Some(key().public_key().key_data())), Some(Problem::Other));
        assert!(refused("id", &c, "root").contains("it's for sotiris, not for root"));
        assert!(unused("id", Some(&c), Problem::Expired).contains("expired on 20"));
        let i = info(&c.to_openssh().unwrap(), data);
        assert!(i.problem.is_none() && i.principals == ["sotiris"] && i.ca == ca.fingerprint(HashAlg::Sha256).to_string());
        assert_eq!(info("nonsense", data).problem, Some(Problem::Unreadable));
    }

    /// A server's certificate counts only from an authority trusted for that host, within its
    /// dates, naming the host, and untouched.
    #[test]
    fn host_certificates_checked() {
        let (ca, k) = (key(), key());
        let line = format!("@cert-authority *.example.com,!old.example.com {}", ca.public_key().to_openssh().unwrap());
        let (text, hosts, _) = parse_ca(&line, "").unwrap();
        let cas = BTreeMap::from([(text, hosts)]);
        let check = |ca: &PrivateKey, kind, names: &[&str], valid, host: &str| check_host_with(&cert(ca, k.public_key(), kind, names, valid), host, &cas);
        let (h, u, ok) = (CertType::Host, CertType::User, (-60, 60));
        assert_eq!(check(&ca, h, &["web.example.com"], ok, "web.example.com"), Ok(()));
        assert_eq!(check(&ca, h, &["*.example.com"], ok, "WEB.example.com"), Ok(()));
        for (bad, why) in [
            (check(&key(), h, &["web.example.com"], ok, "web.example.com"), "don't trust the authority"),
            (check(&ca, h, &["web.example.org"], ok, "web.example.org"), "don't trust the authority"),
            (check(&ca, h, &["old.example.com"], ok, "old.example.com"), "don't trust the authority"),
            (check(&ca, u, &["web.example.com"], ok, "web.example.com"), "not for a server"),
            (check(&ca, h, &["db.example.com"], ok, "web.example.com"), "not for web.example.com"),
            (check(&ca, h, &[], ok, "web.example.com"), "for no host"),
            (check(&ca, h, &["web.example.com"], (-60, -30), "web.example.com"), "expired"),
            (check(&ca, h, &["web.example.com"], (30, 60), "web.example.com"), "isn't valid before"),
        ] {
            assert!(bad.as_ref().is_err_and(|e| e.contains(why)), "{bad:?} lacks {why}");
        }
        // One changed byte of the key id: the signature no longer holds.
        let mut raw = cert(&ca, k.public_key(), h, &["web.example.com"], ok).to_bytes().unwrap();
        let at = raw.windows(8).position(|w| w == b"\0\0\0\x04test").unwrap();
        raw[at + 4] = b'b';
        let forged = Certificate::from_bytes(&raw).unwrap();
        assert!(check_host_with(&forged, "web.example.com", &cas).is_err_and(|e| e.contains("signature")));
    }

    /// An authority needs a key and at least one host to vouch for.
    #[test]
    fn authorities_need_hosts() {
        let line = key().public_key().to_openssh().unwrap();
        assert!(parse_ca(&line, "").is_err() && parse_ca(&line, "!a.b").is_err() && parse_ca(&line, "a b/c").is_err());
        assert!(parse_ca("ssh-ed25519 nope", "*").is_err() && parse_ca("@cert-authority", "*").is_err());
        assert_eq!(parse_ca(&line, " *.Example.com, 192.0.2.? ").unwrap().1, "*.example.com,192.0.2.?");
        assert!(covers("*", "anything") && !covers("*.example.com", "example.com") && covers("192.0.2.?", "192.0.2.7"));
    }
}
