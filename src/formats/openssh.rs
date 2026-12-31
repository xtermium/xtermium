//! OpenSSH client config (`~/.ssh/config`). Each concrete `Host` becomes an SSH session with what
//! ssh would use for it (wildcard blocks, options outside a `Host` and included files too), and its
//! `LocalForward` / `RemoteForward` / `DynamicForward` lines become tunnels. `Match` blocks are
//! left alone. Exports mark folders and tunnels
//! with `# xtermium` comments, so they come back the same.

use super::{Export, Import, endpoint, host_port, ssh, tunnel_name};
use crate::certs::glob;
use crate::config::{Endpoint, Kind, Store, Tunnel, TunnelKind};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write;
use std::path::{Component, Path, PathBuf};

const FOLDER: &str = "# xtermium folder:";
const TUNNEL: &str = "# xtermium tunnel";

/// ssh's own limit on `Include` inside `Include`, and ours on how many files are read in all.
const DEPTH: usize = 16;
const INCLUDED: usize = 256;

/// The `Host` patterns a line stands under: every list has to match, and an empty one never does.
type Under = Vec<Vec<String>>;

/// A host a `Host` line names, which becomes a session (or, marked so, a tunnel).
struct Named {
    alias: String,
    under: Under,
    folder: String,
    tunnel: bool,
}

/// A config and the files it includes, as one list of lines.
#[derive(Default)]
struct Config {
    named: Vec<Named>,
    /// Where each stands, its lower-case keyword, its value.
    lines: Vec<(Under, String, String)>,
    files: usize,
    unread: BTreeSet<&'static str>,
}

/// The words of a value as ssh splits it: `"` keeps spaces together, and a `#` that starts a word
/// begins a comment.
fn words(v: &str) -> Vec<String> {
    let (mut out, mut word, mut quoted, mut open) = (vec![], String::new(), false, false);
    for c in v.chars() {
        match c {
            '"' => (quoted, open) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if std::mem::take(&mut open) {
                    out.push(std::mem::take(&mut word));
                }
            }
            '#' if !open => break,
            c => {
                word.push(c);
                open = true;
            }
        }
    }
    if open {
        out.push(word);
    }
    out
}

fn matches(under: &Under, name: &str) -> bool {
    let is = |p: &str| glob(p.as_bytes(), name.as_bytes());
    under.iter().all(|patterns| {
        !patterns.iter().any(|p| p.strip_prefix('!').is_some_and(is))
            && patterns.iter().any(|p| !p.starts_with('!') && is(p))
    })
}

/// `%h` and `%%`, the tokens filled in here; others stay as written.
fn expand(v: &str, host: &str) -> String {
    let (mut out, mut chars) = (String::new(), v.chars());
    while let Some(c) = chars.next() {
        match (c, if c == '%' { chars.next() } else { None }) {
            ('%', Some('h')) => out.push_str(host),
            ('%', Some('%')) => out.push('%'),
            (c, next) => {
                out.push(c);
                out.extend(next);
            }
        }
    }
    out
}

/// The files `path` names, its `*` and `?` filled in as a shell would.
fn found(path: &Path) -> Vec<PathBuf> {
    let mut out = vec![PathBuf::new()];
    for part in path.components() {
        let pattern = part.as_os_str().to_string_lossy();
        if !matches!(part, Component::Normal(_)) || !pattern.contains(['*', '?']) {
            out.iter_mut().for_each(|p| p.push(part));
            continue;
        }
        out = out
            .iter()
            .flat_map(|dir| {
                let mut names: Vec<String> = std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.ok()?.file_name().into_string().ok())
                    .filter(|n| {
                        (!n.starts_with('.') || pattern.starts_with('.')) && glob(pattern.as_bytes(), n.as_bytes())
                    })
                    .collect();
                names.sort();
                names.into_iter().map(|n| dir.join(n))
            })
            .collect();
    }
    out
}

impl Config {
    /// `outer`: what the `Include` that brought `text` stands under. `folder`: where relative
    /// includes are looked for; None for a file picked without a path, which includes nothing.
    fn read(&mut self, text: &str, outer: &Under, folder: Option<&Path>, depth: usize) {
        let (mut marked, mut tunnel) = (String::new(), false);
        let mut under = outer.clone();
        for raw in text.lines() {
            let line = raw.trim();
            if let Some(f) = line.strip_prefix(FOLDER) {
                marked = f.trim().into();
                continue;
            }
            if line == TUNNEL {
                tunnel = true;
                continue;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, rest) = line.split_once(|c: char| c.is_whitespace() || c == '=').unwrap_or((line, ""));
            let key = key.to_lowercase();
            let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
            match key.as_str() {
                "host" => {
                    let patterns = words(rest);
                    let alias = patterns.iter().find(|p| !p.contains(['*', '?', '!'])).cloned();
                    under = [outer.clone(), vec![patterns]].concat();
                    if let Some(alias) =
                        alias.filter(|a| matches(&under, a) && !self.named.iter().any(|n| n.alias == *a))
                    {
                        self.named.push(Named {
                            alias,
                            under: under.clone(),
                            folder: std::mem::take(&mut marked),
                            tunnel,
                        });
                    }
                    tunnel = false;
                }
                "match" => {
                    under = outer.clone();
                    if words(rest) != ["all"] {
                        under.push(vec![]);
                        self.unread.insert("Match blocks");
                    }
                }
                "include" => {
                    for name in words(rest) {
                        self.include(&name, &under, folder, depth);
                    }
                }
                // ssh takes these as the rest of the line, `#` and quotes included.
                "remotecommand" | "localcommand" | "proxycommand" => self.lines.push((under.clone(), key, rest.into())),
                _ => self.lines.push((under.clone(), key, words(rest).join(" "))),
            }
        }
    }

    fn include(&mut self, name: &str, under: &Under, folder: Option<&Path>, depth: usize) {
        const UNREAD: &str = "some Include lines";
        let home = directories::UserDirs::new().map(|d| d.home_dir().to_path_buf());
        let path = match (name.strip_prefix('~'), folder) {
            // No variables, tokens or other people's homes.
            _ if name.contains(['%', '$']) => None,
            (_, None) => None,
            (Some(rest), _) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                home.map(|h| h.join(rest.trim_start_matches(['/', '\\'])))
            }
            (Some(_), _) => None,
            (None, Some(folder)) => Some(folder.join(name)),
        };
        let Some(path) = path.filter(|_| depth < DEPTH) else {
            self.unread.insert(UNREAD);
            return;
        };
        // One that isn't there is nothing to ssh either.
        for file in found(&path).into_iter().filter(|f| f.exists()) {
            let small = std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() < 1 << 20);
            match std::fs::read(&file).ok().filter(|_| small && self.files < INCLUDED) {
                Some(data) => {
                    self.files += 1;
                    self.read(&super::decode(&data), under, folder, depth + 1);
                }
                None => {
                    self.unread.insert(UNREAD);
                }
            }
        }
    }

    /// The options ssh would use for `name`: the lines that match it, in order, the first value
    /// given winning. Port forwards add up, but only those of a block that names the host: one
    /// shared by many would become as many tunnels on one port.
    fn options(&self, name: &str) -> (BTreeMap<&str, Vec<&str>>, bool) {
        let (mut out, mut shared) = (BTreeMap::<&str, Vec<&str>>::new(), false);
        for (under, key, value) in self.lines.iter().filter(|l| matches(&l.0, name)) {
            if key.ends_with("forward")
                && key != "forwardagent"
                && !under.last().is_some_and(|p| p.iter().any(|p| p == name))
            {
                shared = true;
                continue;
            }
            // Of these two ssh takes the one it reads first, `ProxyCommand none` included.
            if key.starts_with("proxy") && (out.contains_key("proxyjump") || out.contains_key("proxycommand")) {
                continue;
            }
            out.entry(key).or_default().push(value);
        }
        (out, shared)
    }

    /// Where `name` leads, by its options.
    fn target(&self, name: &str) -> Endpoint {
        let (opts, _) = self.options(name);
        let get = |k: &str| opts.get(k).and_then(|v| v.first()).copied().filter(|v| *v != "none");
        let host = get("hostname").map_or_else(|| name.to_string(), |h| expand(h, name));
        // A certificate is found beside its key, so one given alone names the key too.
        // ponytail: a `CertificateFile` kept elsewhere is left out; it would take a field of its
        // own on every login.
        let key = get("identityfile")
            .or_else(|| get("certificatefile")?.strip_suffix("-cert.pub"))
            .map(|k| expand(k, &host))
            .unwrap_or_default();
        Endpoint {
            port: get("port").and_then(|p| p.parse().ok()).unwrap_or(22),
            user: get("user").unwrap_or("").into(),
            key: key.as_str().into(),
            host,
            ..Default::default()
        }
    }
}

pub fn parse(text: &str, folder: Option<&Path>) -> Import {
    let mut config = Config::default();
    config.read(text, &vec![], folder, 0);
    let mut out = Import::default();
    let mut unread = config.unread.clone();
    for n in config.named.iter().filter(|n| matches(&n.under, &n.alias)) {
        let (opts, shared) = config.options(&n.alias);
        if shared {
            unread.insert("port forwards set for several hosts at once");
        }
        let get = |k: &str| opts.get(k).and_then(|v| v.first()).copied();
        if get("proxycommand").is_some_and(|c| c != "none") {
            unread.insert("ProxyCommand lines");
        }
        let ep = config.target(&n.alias);
        // ponytail: one jump host; for `ProxyJump a,b` only `a` is used.
        let jump = get("proxyjump")
            .filter(|j| *j != "none")
            .map(|j| endpoint(j.split(',').next().unwrap_or(j), 0))
            // Under `Host *` the jump host is told to jump through itself.
            .filter(|e| e.host != n.alias)
            .map(|e| {
                // A jump named after a host of the config takes its settings.
                let o = config.target(&e.host);
                Endpoint {
                    user: if e.user.is_empty() { o.user } else { e.user },
                    port: if e.port == 0 { o.port } else { e.port },
                    ..o
                }
            });
        let mut forwards = vec![];
        for (k, kind) in [
            ("localforward", TunnelKind::Local),
            ("remoteforward", TunnelKind::Remote),
            ("dynamicforward", TunnelKind::Dynamic),
        ] {
            for v in opts.get(k).into_iter().flatten() {
                if let Some(t) = forward(kind, v, &ep) {
                    forwards.push(t);
                }
            }
        }
        if n.tunnel && forwards.len() == 1 {
            forwards[0].name = n.alias.clone();
        } else {
            for t in &mut forwards {
                t.name = tunnel_name(&n.alias, t.kind, t.listen_port);
            }
        }
        out.tunnels.extend(forwards);
        if !n.tunnel {
            let command = get("remotecommand").filter(|c| *c != "none").unwrap_or("");
            let mut s = ssh(&n.alias, &n.folder, ep, jump, command.into());
            if let Kind::Ssh(o) = &mut s.kind {
                o.ciphers = get("ciphers").map(ciphers).unwrap_or_default();
                o.compression = get("compression").map(|v| v.eq_ignore_ascii_case("yes"));
                o.keepalive = get("serveraliveinterval").and_then(|v| v.parse().ok());
                o.agent_forward = get("forwardagent").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
            }
            out.sessions.push(s);
        }
    }
    out.unread = unread.into_iter().collect();
    out
}

/// OpenSSH `Ciphers`: a list, or the defaults with some added (`+`), removed (`-`) or put first
/// (`^`). Only ciphers xtermium has are kept; none left means the defaults.
fn ciphers(v: &str) -> Vec<String> {
    let names = |s: &str| -> Vec<String> {
        s.split(',').map(str::trim).filter(|c| crate::ssh::CIPHERS.contains(c)).map(String::from).collect()
    };
    let mut d = crate::ssh::default_ciphers();
    match v.as_bytes().first() {
        Some(b'+') => {
            let more: Vec<String> = names(&v[1..]).into_iter().filter(|c| !d.contains(c)).collect();
            d.extend(more);
        }
        Some(b'-') => {
            let gone = names(&v[1..]);
            d.retain(|c| !gone.contains(c));
        }
        Some(b'^') => {
            let first = names(&v[1..]);
            d.retain(|c| !first.contains(c));
            d.splice(0..0, first);
        }
        _ => return names(v),
    }
    d
}

/// `[bind:]port host:port` (or `[bind:]port` for dynamic) → a tunnel over `ssh`.
fn forward(kind: TunnelKind, v: &str, ssh: &Endpoint) -> Option<Tunnel> {
    let mut parts = v.split_whitespace();
    let listen = endpoint(parts.next()?, 0);
    let (bind, listen_port) = match listen.port {
        0 => ("127.0.0.1".to_string(), listen.host.parse().ok()?),
        p => (if listen.host == "*" { "0.0.0.0".into() } else { listen.host }, p),
    };
    let dest = parts.next().map(|d| endpoint(d, 0)).unwrap_or_default();
    if kind != TunnelKind::Dynamic && dest.host.is_empty() {
        return None;
    }
    Some(Tunnel {
        name: String::new(),
        kind,
        ssh: ssh.clone(),
        bind,
        listen_port,
        dest_host: dest.host,
        dest_port: dest.port,
        autostart: false,
    })
}

pub fn export(store: &Store) -> Export {
    let mut out = String::from("# Exported from xtermium\n");
    let mut used = HashSet::new();
    // Host aliases are single words and must be unique.
    let mut alias = |name: &str| {
        // `*`, `?` and `!` make a Host a pattern: ssh wouldn't take it as this host, and neither
        // would an import. Quotes and a `#` before it would be taken for something else too.
        let mut base = name.split_whitespace().collect::<Vec<_>>().join("-").replace(['*', '?', '!', '"'], "_");
        if base.starts_with('#') {
            base.replace_range(..1, "_");
        }
        let a = (1..)
            .map(|i| if i == 1 { base.clone() } else { format!("{base}-{i}") })
            .find(|a| !used.contains(a))
            .unwrap();
        used.insert(a.clone());
        a
    };
    let common = |out: &mut String, e: &Endpoint| {
        // `%` starts a token to ssh.
        let _ = writeln!(out, "    HostName {}", e.host.replace('%', "%%"));
        if e.port != 22 {
            let _ = writeln!(out, "    Port {}", e.port);
        }
        if !e.user.is_empty() {
            let _ = writeln!(out, "    User {}", e.user);
        }
        if !e.key.is_empty() {
            let _ = writeln!(out, "    IdentityFile \"{}\"", e.key.here().replace('%', "%%"));
        }
    };
    let mut skipped = 0;
    for s in &store.sessions {
        let Kind::Ssh(ssh) = &s.kind else {
            skipped += 1;
            continue;
        };
        out.push('\n');
        if !s.folder.is_empty() {
            let _ = writeln!(out, "{FOLDER} {}", s.folder);
        }
        let _ = writeln!(out, "Host {}", alias(&s.name));
        common(&mut out, &ssh.target);
        if let Some(j) = &ssh.jump {
            let user = if j.user.is_empty() { String::new() } else { format!("{}@", j.user) };
            let _ = writeln!(out, "    ProxyJump {user}{}", host_port(&j.host, j.port));
        }
        if !ssh.command.is_empty() {
            let _ = writeln!(out, "    RemoteCommand {}\n    RequestTTY yes", ssh.command);
        }
        if !ssh.ciphers.is_empty() {
            let _ = writeln!(out, "    Ciphers {}", ssh.ciphers.join(","));
        }
        if let Some(on) = ssh.compression {
            let _ = writeln!(out, "    Compression {}", if on { "yes" } else { "no" });
        }
        if let Some(secs) = ssh.keepalive {
            let _ = writeln!(out, "    ServerAliveInterval {secs}");
        }
        if ssh.agent_forward {
            let _ = writeln!(out, "    ForwardAgent yes");
        }
    }
    for t in &store.tunnels {
        let _ = writeln!(out, "\n{TUNNEL}\nHost {}", alias(&t.name));
        common(&mut out, &t.ssh);
        let listen = host_port(&t.bind, t.listen_port);
        let _ = match t.kind {
            TunnelKind::Local => writeln!(out, "    LocalForward {listen} {}", host_port(&t.dest_host, t.dest_port)),
            TunnelKind::Remote => writeln!(out, "    RemoteForward {listen} {}", host_port(&t.dest_host, t.dest_port)),
            TunnelKind::Dynamic => writeln!(out, "    DynamicForward {listen}"),
        };
    }
    Export { files: vec![("config".into(), out.into_bytes())], skipped }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Import {
        super::parse(text, None)
    }

    const CONFIG: &str = "\
Host bastion
    HostName 203.0.113.10
    User me
    Port 2200

Host db db.internal
    HostName 192.0.2.15
    User=root
    IdentityFile ~/.ssh/id_ed25519
    ProxyJump bastion
    LocalForward 15432 localhost:5432
    DynamicForward 0.0.0.0:1080

Match host *.corp
    User corp

Host *.example
    User web

Host *
    User nobody
    ServerAliveInterval 30
";

    #[test]
    fn imports_ssh_config() {
        let r = parse(CONFIG);
        assert_eq!(r.sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["bastion", "db"]);
        let Kind::Ssh(db) = &r.sessions[1].kind else { panic!() };
        assert_eq!(
            (db.target.host.as_str(), db.target.user.as_str(), db.target.key.here()),
            ("192.0.2.15", "root", "~/.ssh/id_ed25519")
        );
        let j = db.jump.as_ref().unwrap();
        assert_eq!(
            (j.host.as_str(), j.port, j.user.as_str()),
            ("203.0.113.10", 2200, "me"),
            "jump resolved through its Host entry"
        );
        let t = &r.tunnels;
        assert_eq!(
            (t[0].name.as_str(), t[0].listen_port, t[0].dest_host.as_str(), t[0].dest_port),
            ("db L15432", 15432, "localhost", 5432)
        );
        assert_eq!((t[1].kind, t[1].bind.as_str(), t[1].listen_port), (TunnelKind::Dynamic, "0.0.0.0", 1080));
        assert_eq!(t[1].ssh.host, "192.0.2.15");
    }

    #[test]
    fn a_certificate_names_its_key() {
        let key = |text: &str| {
            let Kind::Ssh(s) = parse(text).sessions.remove(0).kind else { panic!() };
            s.target.key.here().to_string()
        };
        assert_eq!(key("Host a\n    CertificateFile ~/.ssh/id_work-cert.pub\n"), "~/.ssh/id_work");
        assert_eq!(key("Host a\n    IdentityFile ~/.ssh/id_x\n    CertificateFile ~/certs/x.pub\n"), "~/.ssh/id_x");
        assert_eq!(key("Host a\n    CertificateFile ~/certs/x.pub\n"), "");
    }

    #[test]
    fn imports_connection_options() {
        let r = parse("Host old\n    Ciphers +aes128-cbc,3des-cbc\n    Compression yes\n    ServerAliveInterval 15\n    ForwardAgent yes\n");
        let Kind::Ssh(o) = &r.sessions[0].kind else { panic!() };
        assert!(o.agent_forward);
        let back = parse(std::str::from_utf8(&export(&Store { sessions: r.sessions.clone(), ..Default::default() }).files[0].1).unwrap());
        assert!(matches!(&back.sessions[0].kind, Kind::Ssh(s) if s.agent_forward), "exported too");
        let r = parse("Host old\n    Ciphers +aes128-cbc,3des-cbc\n    Compression yes\n    ServerAliveInterval 15\n");
        let Kind::Ssh(o) = &r.sessions[0].kind else { panic!() };
        assert_eq!(o.ciphers.last().map(String::as_str), Some("3des-cbc"), "old ones too, where asked for");
        assert_eq!((o.compression, o.keepalive), (Some(true), Some(15)));
        assert_eq!(ciphers("^aes128-gcm@openssh.com")[..2], ["aes128-gcm@openssh.com", "aes256-gcm@openssh.com"]);
        assert!(!ciphers("-chacha20-poly1305@openssh.com").iter().any(|c| c.starts_with("chacha")));
        assert_eq!(ciphers("aes256-ctr,blowfish-cbc"), ["aes256-ctr"]);
        let Kind::Ssh(db) = &parse(CONFIG).sessions[1].kind else { panic!() };
        assert_eq!((&db.ciphers, db.compression, db.keepalive), (&vec![], None, Some(30)), "Host * fills what is left");
    }

    /// Comments, tokens and the wildcard blocks are read as `ssh -G` reads them.
    #[test]
    fn reads_as_ssh_does() {
        let r = parse(
            "Host web # front\n  HostName 10.0.0.1   # the web server\n  IdentityFile ~/.ssh/%h#1\n\
             Host cluster-a cluster-b\n  HostName %h.internal.example.com\n  ProxyJump web\n\
             Host cluster-a\n  Port 2222\n\
             Match host x\n  User matched\n\
             Host !web *\n  User ops\n  LocalForward 80 a:80\n\
             Host *\n  User root\n  IdentityFile ~/.ssh/all\n  ProxyJump web\n",
        );
        let all: Vec<_> = r
            .sessions
            .iter()
            .map(|s| {
                let Kind::Ssh(o) = &s.kind else { panic!() };
                let jump = o.jump.as_ref().map(|j| format!("{}@{}:{}", j.user, j.host, j.port));
                (
                    s.name.as_str(),
                    o.target.host.as_str(),
                    o.target.port,
                    o.target.user.as_str(),
                    o.target.key.here().to_string(),
                    jump,
                )
            })
            .collect();
        assert_eq!(
            all,
            [
                ("web", "10.0.0.1", 22, "root", "~/.ssh/10.0.0.1#1".to_string(), None),
                (
                    "cluster-a",
                    "cluster-a.internal.example.com",
                    2222,
                    "ops",
                    "~/.ssh/all".to_string(),
                    Some("root@10.0.0.1:22".to_string())
                ),
            ]
        );
        assert!(r.tunnels.is_empty());
        assert_eq!(r.unread, ["Match blocks", "port forwards set for several hosts at once"]);
    }

    #[test]
    fn follows_includes() {
        let dir = crate::config::dir().join("include-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config.d")).unwrap();
        std::fs::write(dir.join("config.d/b"), "Host second\n  HostName 2.2.2.2\n").unwrap();
        std::fs::write(dir.join("config.d/a"), "Host first\n  HostName 1.1.1.1\n").unwrap();
        std::fs::write(dir.join("config.d/.hidden"), "Host hidden\n").unwrap();
        std::fs::write(dir.join("only-web"), "User webuser\n").unwrap();
        std::fs::write(dir.join("loop"), "Include loop\n").unwrap();
        let text = "Include config.d/* missing\nHost web\n  Include only-web\n  Port 2\nHost other\n";
        let r = super::parse(text, Some(&dir));
        let got: Vec<_> = r
            .sessions
            .iter()
            .map(|s| {
                let Kind::Ssh(o) = &s.kind else { panic!() };
                (s.name.as_str(), o.target.user.as_str(), o.target.port)
            })
            .collect();
        assert_eq!(got, [("first", "", 22), ("second", "", 22), ("web", "webuser", 2), ("other", "", 22)]);
        assert!(r.unread.is_empty(), "{:?}", r.unread);
        assert_eq!(super::parse("Include loop\n", Some(&dir)).unread, ["some Include lines"], "too deep");
        let picked = parse(text);
        assert_eq!(
            (picked.sessions.len(), picked.unread),
            (2, vec!["some Include lines"]),
            "no path, nothing included"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pattern_characters_stay_out_of_aliases() {
        use crate::config::{Session, Ssh};
        let ssh = |name: &str| {
            Session::new(
                name,
                "",
                Kind::Ssh(Ssh { target: Endpoint { host: "h".into(), ..Default::default() }, ..Default::default() }),
            )
        };
        let store = Store { sessions: vec![ssh("web?"), ssh("db (prod!)"), ssh("*")], ..Default::default() };
        let text = String::from_utf8(export(&store).files.remove(0).1).unwrap();
        assert_eq!(
            parse(&text).sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["web_", "db-(prod_)", "_"],
            "{text}"
        );
    }

    #[test]
    fn export_round_trips() {
        let src = super::super::tests::sample();
        let out = export(&src);
        assert_eq!(out.skipped, 4, "only SSH sessions");
        let back = parse(std::str::from_utf8(&out.files[0].1).unwrap());
        super::super::tests::same(&src, &back.sessions, &["db1", "web"]);
        assert_eq!(back.sessions.len(), 2, "the tunnel is not a session");
        let t = &back.tunnels[0];
        assert_eq!(
            (t.name.as_str(), t.listen_port, t.dest_host.as_str(), t.ssh.host.as_str()),
            ("pg", 15432, "192.0.2.15", "bastion")
        );
    }

    /// A host kept out of a jump that `Host *` sets, and names ssh would take for something else.
    #[test]
    fn proxies_and_odd_names() {
        let i = parse(
            "Host direct\n  ProxyCommand none\nHost own\n  ProxyCommand nc %h 22\nHost far\nHost *\n  ProxyJump bastion\n",
        );
        let jump = |n: &str| match &i.sessions.iter().find(|s| s.name == n).unwrap().kind {
            Kind::Ssh(s) => s.jump.is_some(),
            _ => unreachable!(),
        };
        assert_eq!((jump("direct"), jump("own"), jump("far")), (false, false, true));
        assert!(i.unread.contains(&"ProxyCommand lines"), "{:?}", i.unread);
        let named = |n: &str| {
            ssh(n, "", Endpoint { host: "10.0.0.1".into(), port: 22, ..Default::default() }, None, String::new())
        };
        let store = Store { sessions: vec![named("#1 server"), named("a \"b\"")], ..Default::default() };
        let back = parse(&String::from_utf8_lossy(&export(&store).files[0].1)).sessions;
        assert_eq!(back.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["_1-server", "a-_b_"]);
    }
}
