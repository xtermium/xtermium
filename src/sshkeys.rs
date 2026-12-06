//! Settings › SSH keys: the key pairs in `~/.ssh` (where SSH sessions look for keys), their public
//! halves to copy onto servers, and new pairs made here.

use anyhow::{Context, Result, bail};
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PrivateKey, PublicKey};
use serde::Serialize;
use std::path::PathBuf;

/// A key pair as Settings shows it.
#[derive(Serialize)]
pub struct Key {
    /// The private key's file name in `~/.ssh` (`id_ed25519`).
    pub name: String,
    /// "ssh-ed25519", "ecdsa-sha2-nistp256", "ssh-rsa"…
    pub kind: String,
    pub comment: String,
    /// SHA256:…, as `ssh-keygen -l` prints it.
    pub fingerprint: String,
    /// The public key's line, for a server's `authorized_keys`.
    pub public: String,
    /// The private key needs its passphrase.
    pub encrypted: bool,
    /// How safe the key type and size are (`strength`): "quantum" (post-quantum hybrid),
    /// "broken" (crackable or refused by current OpenSSH), "weak" (usable, below today's guidance
    /// for new keys) or "" (sound classical key).
    pub strength: &'static str,
}

/// What Settings › SSH keys lists: the folder, the keys, and the comment a new key gets.
#[derive(Serialize)]
pub struct Keys {
    pub dir: String,
    pub keys: Vec<Key>,
    pub comment: String,
}

/// The keys folder Settings › SSH keys names (`Settings::ssh_keys_dir`), set by `set_dir`.
static DIR: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Takes the keys folder from the settings; "" goes back to `~/.ssh`.
pub fn set_dir(folder: &str) {
    *DIR.lock().unwrap() = folder.trim().to_string();
}

/// Where key pairs are listed, made, synced and looked for by SSH sessions: the folder in
/// Settings › SSH keys (`~` allowed), else `~/.ssh`.
pub fn dir() -> Result<PathBuf> {
    let set = DIR.lock().unwrap().clone();
    if !set.is_empty() {
        return Ok(crate::paths::local(&set));
    }
    Ok(directories::UserDirs::new().context("no home folder")?.home_dir().join(".ssh"))
}

/// `user@computer`, as `ssh-keygen` comments a new key.
fn whoami() -> String {
    let var = |names: &[&str]| names.iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty())).unwrap_or_default();
    format!("{}@{}", var(&["USERNAME", "USER"]), var(&["COMPUTERNAME", "HOSTNAME"]).to_lowercase())
}

/// `comment`: the public key's own, else the private key's (an encrypted one hides it).
fn info(name: String, key: &PublicKey, comment: &str, encrypted: bool) -> Key {
    let own: &str = key.comment().as_ref();
    let comment = if own.is_empty() { comment.trim() } else { own }.to_string();
    let mut key = key.clone();
    key.set_comment(comment.as_str());
    let (kind, fingerprint) = (key.algorithm().to_string(), key.fingerprint(HashAlg::Sha256).to_string());
    let strength = strength(&key);
    Key { name, kind, comment, fingerprint, public: key.to_openssh().unwrap_or_default(), encrypted, strength }
}

/// Grades a public key: ML-DSA hybrids are post-quantum; DSA (1024-bit, dropped by OpenSSH 9.8)
/// and RSA under 2048 bits are crackable; RSA under 3072 bits is below NIST's guidance past 2030.
fn strength(key: &PublicKey) -> &'static str {
    match key.algorithm() {
        Algorithm::MlDsa44Ed25519 | Algorithm::MlDsa87P384 => "quantum",
        Algorithm::Dsa => "broken",
        Algorithm::Rsa { .. } => match key.key_data().rsa().map_or(0, |k| k.key_size()) {
            0..2048 => "broken",
            2048..3072 => "weak",
            _ => "",
        },
        _ => "",
    }
}

/// A file name that stays in `~/.ssh`: letters, digits, `.`, `_` and `-`, not starting with a dot.
fn valid(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if !ok {
        bail!("Name the key with letters, digits, dots, dashes and underscores only.");
    }
    Ok(())
}

/// The private key files in `dir` (name and text) and the `.pub` text beside each, if any:
/// small files with a valid name holding a PRIVATE KEY block (not known_hosts, config…). By name.
fn pairs(dir: &std::path::Path) -> Vec<(String, String, Option<String>)> {
    let mut pairs = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let small = e.metadata().is_ok_and(|m| m.is_file() && m.len() < 64 << 10);
        if !small || name.ends_with(".pub") || valid(&name).is_err() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        if text.contains("PRIVATE KEY") {
            let public = std::fs::read_to_string(dir.join(format!("{name}.pub"))).ok();
            pairs.push((name, text, public));
        }
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
}

/// The key pairs in `~/.ssh`: each private key with the `.pub` beside it, or without one, the
/// public half inside it (OpenSSH's format keeps it readable even when encrypted). By name.
pub fn list() -> Result<Keys> {
    let dir = dir()?;
    let mut keys = vec![];
    for (name, text, public) in pairs(&dir) {
        let private = PrivateKey::from_openssh(&text).ok();
        let encrypted = private.as_ref().map_or(text.contains("ENCRYPTED"), |k| k.is_encrypted());
        let public = public.and_then(|l| PublicKey::from_openssh(l.trim()).ok());
        let comment = private.as_ref().map(|k| AsRef::<str>::as_ref(k.comment()).to_string()).unwrap_or_default();
        if let Some(p) = public.as_ref().or(private.as_ref().map(|k| k.public_key())) {
            keys.push(info(name, p, &comment, encrypted));
        }
    }
    Ok(Keys { dir: dir.display().to_string(), keys, comment: whoami() })
}

/// One key pair as cloud sync carries it (`ssh-keys`, docs/sync.md): the files' text as they are,
/// so a passphrase-protected key stays protected by its own passphrase as well.
#[derive(Serialize, serde::Deserialize, PartialEq, Debug)]
struct Pair {
    name: String,
    private: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    public: String,
}

#[derive(Serialize, serde::Deserialize, Default)]
struct Bundle {
    #[serde(default)]
    key: Vec<Pair>,
}

/// The key pairs of `~/.ssh` as TOML for sync, by name; None when there are none.
pub fn bundle() -> Option<String> {
    bundle_of(&dir().ok()?)
}

fn bundle_of(dir: &std::path::Path) -> Option<String> {
    let key: Vec<Pair> = pairs(dir).into_iter().map(|(name, private, public)| Pair { name, private, public: public.unwrap_or_default() }).collect();
    (!key.is_empty()).then(|| toml::to_string(&Bundle { key }).ok()).flatten()
}

/// Writes the key pairs of a synced bundle that `~/.ssh` lacks. A name already there (private or
/// public file) is left alone, even with other content, and nothing is ever deleted: a sync can
/// add keys to this computer, never take one away or replace it. Returns how many it added.
pub fn add_missing(text: &str) -> Result<usize> {
    add_missing_in(&dir()?, text)
}

fn add_missing_in(dir: &std::path::Path, text: &str) -> Result<usize> {
    let bundle: Bundle = toml::from_str(text).context("the synced SSH keys")?;
    let mut added = 0;
    for p in bundle.key {
        // The bundle comes from this account's own devices, but a name must still stay in ~/.ssh.
        if valid(&p.name).is_err() || !p.private.contains("PRIVATE KEY") {
            continue;
        }
        let (private, public) = (dir.join(&p.name), dir.join(format!("{}.pub", p.name)));
        if private.exists() || public.exists() {
            continue;
        }
        std::fs::create_dir_all(dir)?;
        write_new(&private, p.private.as_bytes(), true)?;
        if !p.public.is_empty() {
            write_new(&public, p.public.as_bytes(), false)?;
        }
        added += 1;
    }
    Ok(added)
}

/// Makes a key pair `~/.ssh/<name>` and `<name>.pub`: `kind` "mldsa44_ed25519" (the default:
/// ML-DSA-44 with Ed25519, post-quantum, which few servers accept yet), "ed25519", "ecdsa"
/// (P-256) or "rsa" (4096 bits); encrypted with `passphrase` unless it's empty. Never overwrites.
pub fn create(name: &str, kind: &str, comment: &str, passphrase: &str) -> Result<Key> {
    valid(name)?;
    let dir = dir()?;
    let (private, public) = (dir.join(name), dir.join(format!("{name}.pub")));
    if private.exists() || public.exists() {
        bail!("There is a key named {name} already.");
    }
    let algorithm = match kind {
        "ecdsa" => Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 },
        "rsa" => Algorithm::Rsa { hash: None },
        "ed25519" => Algorithm::Ed25519,
        _ => Algorithm::MlDsa44Ed25519,
    };
    let mut rng = rand::rng();
    let mut key = PrivateKey::random(&mut rng, algorithm)?;
    key.set_comment(comment.trim());
    let made = info(name.into(), key.public_key(), comment, !passphrase.is_empty());
    let key = if passphrase.is_empty() { key } else { key.encrypt(&mut rng, passphrase)? };
    let text = key.to_openssh(LineEnding::LF)?;
    std::fs::create_dir_all(&dir)?;
    write_new(&private, text.as_bytes(), true)?;
    write_new(&public, format!("{}\n", made.public).as_bytes(), false)?;
    Ok(made)
}

/// Writes a file that mustn't exist yet; `secret`: readable by its owner only (Unix; on Windows
/// the profile folder's permissions already are).
fn write_new(path: &std::path::Path, data: &[u8], secret: bool) -> Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(if secret { 0o600 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = secret;
    o.open(path).with_context(|| format!("writing {}", path.display()))?.write_all(data)?;
    Ok(())
}

/// Deletes the key pair `name` (its `.pub` too).
pub fn delete(name: &str) -> Result<()> {
    valid(name)?;
    let dir = dir()?;
    std::fs::remove_file(dir.join(name)).with_context(|| format!("deleting {name}"))?;
    let _ = std::fs::remove_file(dir.join(format!("{name}.pub")));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new key reads back as it was made: its public line, encrypted or not, and names that
    /// would leave `~/.ssh` are refused.
    #[test]
    fn keys_made_read_back() {
        for (algorithm, prefix) in [
            (Algorithm::Ed25519, "ssh-ed25519 "),
            (Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }, "ecdsa-sha2-nistp256 "),
            (Algorithm::MlDsa44Ed25519, "ssh-mldsa44-ed25519 "),
        ] {
            for pass in ["", "pw"] {
                let mut key = PrivateKey::random(&mut rand::rng(), algorithm.clone()).unwrap();
                key.set_comment("me@box");
                let key = if pass.is_empty() { key } else { key.encrypt(&mut rand::rng(), pass).unwrap() };
                let back = PrivateKey::from_openssh(key.to_openssh(LineEnding::LF).unwrap()).unwrap();
                let k = info("id".into(), back.public_key(), " me@box ", back.is_encrypted());
                assert!(k.public.starts_with(prefix) && k.public.ends_with(" me@box"), "{}", k.public);
                assert!(k.fingerprint.starts_with("SHA256:") && k.encrypted == !pass.is_empty());
                if !pass.is_empty() {
                    assert!(back.decrypt(pass).is_ok());
                }
            }
        }
        for bad in ["", "../x", "a/b", ".hidden", "a b", "a\\b"] {
            assert!(valid(bad).is_err(), "{bad}");
        }
        assert!(valid("id_ed25519.work-2").is_ok());
    }

    /// Keys are graded by type and size: hybrids are post-quantum, small RSA is flagged.
    #[test]
    fn keys_graded() {
        let grade = |line: &str| strength(&PublicKey::from_openssh(line).unwrap());
        let rsa1024 = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQDmPXzdWXFDhiD9IoCx5ntQh4CpHfXj4+FZUMfV1ShbNrMNh1GbKSFfSKewgvZBwDJ5Y9iD1qgl8JR3MOFlu3SAPOX4sBALT2MvwxdcccJgptU4MCw9Rgn+vz831IV9iM+1toDuz4BJf/vvx/ebu5UrYKTJKnK1Sgd75Los+sDd1w==";
        let rsa2048 = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQCcq6AQSJwRejVd9K308elfS2QU9c7v9fgYT8SH6wfq6ZJVpPJ0B2sDGXiIlcx+XF6YuePAgZtNn12OBaUjlV2BE6UCBnGE/6sWvxUYjqylYjynsYKpoj5zoj+FMgE9X1h6qn2kCvNgBbpaPlnx3LZ5vAvLcnwguSyDq+36B8OexIL89sLTOZtCqjEZfQy7BnaddUH2y8g4RQ8/UWaghWDv6KTvuXC+Vt7a4/kg0RopekQwCTFGVfjYlkuIIFwcMBAK7DYozuxGwlJXavdQwbsulmndN68QCREy8e6ogsmC6rHFQfRIweBQV+XkrbZu5tAUx2KnFisXP3M3+vGaZf2D";
        assert_eq!((grade(rsa1024), grade(rsa2048)), ("broken", "weak"));
        let made = |a: Algorithm| strength(PrivateKey::random(&mut rand::rng(), a).unwrap().public_key());
        assert_eq!(made(Algorithm::Ed25519), "");
        assert_eq!(made(Algorithm::MlDsa44Ed25519), "quantum");
    }

    /// The keys folder is the one Settings names, `~` expanded, and `~/.ssh` when it names none.
    #[test]
    fn keys_folder_follows_the_setting() {
        set_dir("~/work-keys");
        let named = dir().unwrap();
        set_dir("  ");
        let usual = dir().unwrap();
        assert!(named.ends_with("work-keys") && !named.to_string_lossy().contains('~'), "{}", named.display());
        assert!(usual.ends_with(".ssh"), "{}", usual.display());
    }

    /// Sync carries every key pair and only ever adds: a name this computer has keeps its own
    /// files, a name that would leave ~/.ssh is skipped, and nothing is deleted.
    #[test]
    fn synced_keys_only_add() {
        let scratch = |n: &str| {
            let d = std::env::temp_dir().join(format!("xtermium-sshkeys-{n}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            d
        };
        let (a, b) = (scratch("a"), scratch("b"));
        let key = |c: &str| PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap().to_openssh(LineEnding::LF).unwrap().to_string() + c;
        std::fs::write(a.join("id_ed25519"), key("")).unwrap();
        std::fs::write(a.join("id_ed25519.pub"), "ssh-ed25519 AAAA a@x
").unwrap();
        std::fs::write(a.join("work"), key("")).unwrap();
        std::fs::write(a.join("known_hosts"), "github.com ssh-ed25519 AAAA
").unwrap();
        std::fs::write(b.join("work"), "mine").unwrap();
        let text = bundle_of(&a).unwrap();
        assert!(!text.contains("known_hosts"));
        assert_eq!(add_missing_in(&b, &text).unwrap(), 1, "only id_ed25519 is new to b");
        assert_eq!(std::fs::read_to_string(b.join("id_ed25519")).unwrap(), std::fs::read_to_string(a.join("id_ed25519")).unwrap());
        assert_eq!(std::fs::read_to_string(b.join("id_ed25519.pub")).unwrap(), "ssh-ed25519 AAAA a@x
");
        assert_eq!(std::fs::read_to_string(b.join("work")).unwrap(), "mine", "a key already there is never replaced");
        let evil = toml::to_string(&Bundle { key: vec![Pair { name: "../evil".into(), private: key(""), public: String::new() }] }).unwrap();
        assert_eq!(add_missing_in(&b, &evil).unwrap(), 0);
        assert!(bundle_of(&scratch("empty")).is_none());
        for d in [a, b] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
