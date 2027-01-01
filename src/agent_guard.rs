//! What AI assistants and scripts may do (Settings › MCP, and each session's own rule): read only,
//! ask first, or allow. `automation::call` passes every tool call through `check` before it runs,
//! whoever sent it, so no tool has a check of its own to forget.
//!
//! It governs xtermium's tools, not the computer: an assistant with a shell can run `ssh` itself.
//!
//! A rule belongs to a session, and holds for whatever else reaches the same host and port: a typed
//! address, another session, a tunnel. Names and addresses are compared as written (`norm`), not
//! looked up.
//! ponytail: so a host saved by name and opened by its IP address isn't recognised, nor one behind
//! another port. A strict default in Settings › MCP covers both, as both then start from it; look
//! names up (with a cache and a short timeout) if that proves too blunt.

use crate::automation::{asked_session, find_session, session_patched, tunnel_patched};
use crate::config::{AgentRule, Endpoint, FilesHow, Kind, Session, Store, Tunnel, TunnelKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{oneshot, watch};

/// How long a question waits for an answer; then it's a no.
pub(crate) const ANSWER: Duration = Duration::from_secs(120);
/// Questions waiting at once: an assistant that fires off more has them refused, not queued up for
/// the person to wade through.
const WAITING: usize = 8;

/// Tools that act: they change something, here or on a host. Every tool is here or in
/// `automation::READ_ONLY` (`every_tool_is_classified`), and one in neither counts as acting.
pub const ACTING: &[&str] = &[
    // Only with `save`, which writes a file; see `acts`.
    "screenshot",
    "folder_save", "session_save", "session_delete", "workspace_switch", "workspace_clone", "workspace_sync", "move_to_workspace", "restore_point_take",
    "focus", "reconnect", "layout_open", "detach", "attach", "open", "close",
    // `scroll` and `move` reach the program or desktop as mouse input.
    "run", "type", "key", "click", "move", "drag", "scroll",
    "web_click", "web_fill", "web_go", "web_eval",
    // `download` writes a file on this computer.
    "upload", "download",
    // A file may hold anything: reading one asks, unlike reading what is on the screen.
    "file_read", "file_write", "file_manage",
    "tab_edit", "panes",
    "snippet_save", "snippet_delete", "tunnel_save", "tunnel_start", "tunnel_stop", "tunnel_delete",
    "handoff_save",
    // Shell and logs open a terminal, start, stop and restart act on a container (`containers::always_asked`).
    "container",
];

/// Tools whose `tab` is what they work on.
const ON_TAB: &[&str] = &[
    "focus", "reconnect", "detach", "attach", "close", "run", "read", "wait_for", "type", "key", "screenshot", "click", "move", "drag", "scroll", "web_read", "web_click", "web_fill",
    "web_go", "web_eval", "files", "upload", "download", "file_read", "file_write", "file_manage", "tab_edit",
];

/// Whether a call acts, rather than only reads. A screenshot reads, and may be saved as a new
/// picture; over a file there is, or under another name than .png, saving it acts.
pub fn acts(tool: &str, args: &Value) -> bool {
    if tool == "screenshot" {
        // (A network path is never just a new picture: saving there signs this computer in to
        // whoever the path names.)
        let new_picture = |p: &str| {
            p.to_ascii_lowercase().ends_with(".png")
                && !crate::paths::is_network(p)
                && !std::path::Path::new(p).exists()
        };
        return args.get("save").is_some_and(|p| !p.as_str().is_some_and(new_picture));
    }
    !crate::automation::READ_ONLY.contains(&tool)
}

/// Something a call works on, as the person is told of it, with the rule that holds for it.
#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct Target {
    /// The session ("Prod/db1"), tunnel or shell; "" for xtermium's own data.
    pub name: String,
    /// Where that is ("root@192.0.2.15:22"), if it's anywhere.
    pub host: String,
    #[serde(skip)]
    rule: AgentRule,
    /// The tab, and for a website the site it shows: what "Allow for this tab" holds for.
    #[serde(skip)]
    tab: Option<(u32, String)>,
    /// The person is asked whatever the rule says, and no answer is kept (Allow, "always", a tab's yes):
    /// stopping or restarting a container.
    #[serde(skip)]
    floor: bool,
    /// The saved session this is, when it is one: a yes is to that session, not to another of the same name.
    #[serde(skip)]
    id: String,
    /// What a save or sync brings to this place that the question must say on lines of their own (`brings`).
    #[serde(skip)]
    brings: String,
}

/// A host and port as compared: `norm`alised.
type Place = (String, u16);

/// What stands for a Kubernetes cluster whose address couldn't be read: no host is that, and a place with it takes the
/// strictest rule of every saved session (`World::rule`), which is the stricter way.
const UNKNOWN: &str = "?cluster";

/// Every Kubernetes place carries this beside its cluster: a saved session whose cluster isn't known holds its rule for any place that has it.
const KUBERNETES: &str = "?kubernetes";

/// Whether two places are one, or one is a bucket (`bucket@host`) of the server the other names
/// (`host`, a session with no bucket, which reaches every bucket its key sees): a rule on either holds for both.
/// Two buckets of one server don't overlap.
fn overlap(a: &Place, b: &Place) -> bool {
    // (The markers aren't hosts: they are read by `World::rule`.)
    if a.0.starts_with('?') || b.0.starts_with('?') {
        return false;
    }
    if a == b {
        return true;
    }
    let server = |p: &Place| p.0.split_once('@').map_or_else(|| (p.0.clone(), p.1, false), |(_, h)| (h.to_string(), p.1, true));
    let (x, y) = (server(a), server(b));
    x.0 == y.0 && x.1 == y.1 && x.2 != y.2
}

/// A host as two spellings of it are told to be one: lower case, an IP address in its usual form
/// (the resolver takes "0x7f.1" and "2130706433" too), this computer always "localhost".
fn norm(host: &str) -> String {
    let h: String = host.chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect();
    let h = h.trim_start_matches('[').trim_end_matches(']').split('%').next().unwrap_or_default().trim_end_matches('.').to_lowercase();
    let url = if h.contains(':') { format!("http://[{h}]/") } else { format!("http://{h}/") };
    let h = url.parse::<tauri::Url>().ok().and_then(|u| u.host_str().map(|h| h.trim_matches(['[', ']']).to_string())).unwrap_or(h);
    match h.parse::<std::net::IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(ip) if ip.is_loopback() || ip.is_unspecified() => "localhost".into(),
        Ok(ip) => ip.to_string(),
        Err(_) if h.ends_with(".localhost") => "localhost".into(),
        Err(_) => h,
    }
}

/// A website's host and port.
fn site(url: &str) -> Option<(String, u16)> {
    let u: tauri::Url = url.trim().parse().ok()?;
    Some((u.host_str()?.to_string(), u.port_or_known_default()?))
}

/// Where a session leads, for the person: user, host and port, or the program or port it opens.
fn address(kind: &Kind) -> String {
    match kind {
        Kind::Ssh(s) => s.target.label(),
        Kind::Rdp { host, port, user, .. } | Kind::Winrm { host, port, user, .. } if !user.is_empty() => format!("{user}@{host}:{port}"),
        Kind::Rdp { host, port, .. } | Kind::Winrm { host, port, .. } | Kind::Telnet { host, port } | Kind::Vnc { host, port, .. } | Kind::Kvm { host, port, .. } => format!("{host}:{port}"),
        Kind::Browser { url, .. } => site(url).map_or_else(String::new, |(h, p)| format!("{h}:{p}")),
        Kind::Serial { port, .. } => port.clone(),
        Kind::Shell { program, .. } => program.here().to_string(),
        Kind::File { path, .. } => path.clone(),
        Kind::Files { how: FilesHow::Sftp | FilesHow::Ftp, target, .. } => target.label(),
        Kind::Files { .. } => kind.files_place().map_or_else(String::new, |(h, p)| format!("{h}:{p}")),
        Kind::Containers { engine, context, .. } => format!("{}{}{}", format!("{engine:?}").to_lowercase(), if context.is_empty() { String::new() } else { format!(" {context}") }, program_note(kind)),
        Kind::Agent { .. } => String::new(),
    }
}

/// A place's own program, for the person ("" for the engine's own): it runs when the place's list is read.
fn program_note(kind: &Kind) -> String {
    match kind {
        Kind::Containers { on, program, .. } => match if on.is_empty() { program.here() } else { program.there() } {
            "" => String::new(),
            runs => visible(&format!(" (program {runs})"), false),
        },
        _ => String::new(),
    }
}

/// The question's lines for a place that gets a program of its own: which place, the program that will run (a place on a
/// server runs `there()`), and the values of the other systems when they differ, then what listing does.
fn brings(name: &str, kind: &Kind) -> String {
    let Kind::Containers { on, program, .. } = kind else { return String::new() };
    let runs = if on.is_empty() { program.here() } else { program.there() };
    let all = match program {
        crate::config::Portable::Each { .. } => format!(" (saved as {})", serde_json::to_string(program).unwrap_or_default()),
        crate::config::Portable::One(_) => String::new(),
    };
    visible(&format!("{name}: program {}{all}\nSaving the place is enough: listing it runs this program.", serde_json::to_string(runs).unwrap_or_default()), false)
}

/// Whether saving `new` over `old` gives a place a program of its own that it hadn't: listing the place runs it.
fn own_program(old: Option<&Kind>, new: &Kind) -> bool {
    let program = |k: &Kind| if let Kind::Containers { program, .. } = k { Some(program.clone()) } else { None };
    program(new).is_some_and(|p| !crate::config::portable_unset(&p) && old.and_then(program).as_ref() != Some(&p))
}

/// "Prod/db1".
pub(crate) fn full_name(s: &Session) -> String {
    if s.folder.is_empty() { s.name.clone() } else { format!("{}/{}", s.folder, s.name) }
}

/// Where a tunnel leads: for the machine its SSH server is, "localhost" there is that server.
fn far_end(t: &Tunnel) -> Option<Place> {
    let host = norm(&t.dest_host);
    let there = host == "localhost" && t.kind == TunnelKind::Local;
    (t.kind != TunnelKind::Dynamic && !host.is_empty()).then(|| (if there { norm(&t.ssh.host) } else { host }, t.dest_port))
}

/// Tools that work while xtermium is sealed (seal.rs): those that act on an open tab, and need nothing that
/// was stored. `open` of a local shell does as well (`sealed_too`).
const SEALED_TOO: &[&str] = &[
    "tabs",
    "read",
    "wait_for",
    "run",
    "type",
    "key",
    "close",
    "focus",
    "detach",
    "attach",
    "screenshot",
    "click",
    "move",
    "drag",
    "scroll",
    "web_read",
    "web_click",
    "web_fill",
    "web_go",
    "web_eval",
    "files",
    "upload",
    "download",
    "file_read",
    "file_write",
    "file_manage",
    "tab_edit",
    "panes",
    "note",
];

/// Whether a call can do its work while xtermium is sealed.
pub fn sealed_too(tool: &str, args: &Value) -> bool {
    use crate::automation::{Fan, exec_on, fan};
    match tool {
        // Without a tab, it is on a saved session.
        "run" => exec_on(tool, args).is_none() && !matches!(fan(tool, args), Some(Fan::Sessions(_))),
        "open" => {
            args.get("shell").is_some_and(Value::is_string)
                && args.get("session").is_none()
                && args.get("sessions").is_none()
        }
        t => SEALED_TOO.contains(&t),
    }
}

/// What the rules said of the open tabs as xtermium was sealed: the sessions they come from are out of reach
/// then, and a rule has to hold without them.
pub struct Kept {
    /// By tab: as its tools see it, and the rule for those that work on its files, which may be elsewhere (a VNC
    /// tab's). A website's `tab` names the site it showed.
    tabs: HashMap<u32, (Target, AgentRule)>,
    /// For anywhere else a call can lead, a website's tab say, which nobody can look up now: the strictest rule
    /// there is.
    elsewhere: AgentRule,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
/// Of a tab nothing is known of, nothing may be changed.
static UNKNOWN_TABS: std::sync::LazyLock<Kept> =
    std::sync::LazyLock::new(|| Kept { tabs: HashMap::new(), elsewhere: AgentRule::Read });

/// The tabs, each with the session it was opened as, and what a website's shows now.
pub type Tabs = HashMap<u32, (Session, Option<Kind>)>;

/// Every open tab. Before any lock is taken: a website's view is asked, which waits for the main thread.
pub fn open_tabs(handle: &AppHandle) -> Tabs {
    let app = handle.state::<crate::App>();
    let ids: Vec<u32> = app.tabs.lock().unwrap().keys().copied().chain(crate::web::open_ids()).collect();
    ids.into_iter().filter_map(|id| Some((id, tab_session(handle, id)?))).collect()
}

/// xtermium is being sealed, the sessions still there: works out what holds for each open tab from here on, and
/// leaves of what was always allowed only what is about one of them.
pub fn sealing(app: &crate::App, tabs: &Tabs) {
    let default = app.settings.lock().unwrap().agent_rule;
    let kept = {
        let (store, rest) = (app.store.lock().unwrap(), app.rest.lock().unwrap());
        let world =
            World { store: &store, workspace: &crate::config::workspace(), rest: &rest, default, tabs, kept: None };
        world.keep()
    };
    app.settings.lock().unwrap().agent_grants.retain(|g| {
        kept.tabs.values().any(|(t, _)| visible(&t.name, false) == g.name && visible(&t.host, false) == g.host)
    });
    *KEPT.lock().unwrap() = Some(kept);
}

/// The sessions are there again, and say for themselves.
pub fn unsealed() {
    *KEPT.lock().unwrap() = None;
}

/// What the targets of a call are worked out from.
pub struct World<'a> {
    /// The workspace in use, its name, and the others (`App::store`, `App::rest`): a rule holds
    /// whichever workspace its session is in.
    pub store: &'a Store,
    pub workspace: &'a str,
    pub rest: &'a Store,
    pub default: AgentRule,
    /// The tabs the call names: the session each was opened as, and what a website tab shows now.
    pub tabs: &'a HashMap<u32, (Session, Option<Kind>)>,
    /// Set while xtermium is sealed, with both stores empty.
    pub kept: Option<&'a Kept>,
}

impl World<'_> {
    /// What holds for the open tabs without the stores.
    fn keep(&self) -> Kept {
        let files = |id: &Value| self.tab("file_read", Some(id)).map(|t| t.rule);
        let of = |id: u32| Some((id, (self.tab("read", Some(&json!(id))).ok()?, files(&json!(id)).ok()?)));
        let default = self.rule(None, &[]);
        Kept {
            tabs: self.tabs.keys().filter_map(|id| of(*id)).collect(),
            elsewhere: self
                .saved()
                .map(|s| s.agent_rule)
                .filter(|r| *r != AgentRule::Default)
                .fold(default, AgentRule::max),
        }
    }

    fn saved(&self) -> impl Iterator<Item = &Session> {
        self.store.sessions.iter().chain(&self.rest.sessions).chain(self.rest.workspaces.iter().flat_map(|w| &w.data.sessions))
    }

    /// Workspace `name`'s sessions.
    fn sessions_of(&self, name: &str) -> &[Session] {
        match name {
            n if n == self.workspace => &self.store.sessions,
            "" => &self.rest.sessions,
            n => self.rest.workspaces.iter().find(|w| w.name == n).map_or(&[], |w| &w.data.sessions),
        }
    }

    /// The hosts and ports a connection reaches. Through an SSH gateway "localhost" is the
    /// gateway itself; here, a port one of the tunnels listens on is the tunnel's other end.
    fn places(&self, kind: &Kind) -> Vec<Place> {
        let direct = |host: &str, port: u16, via: Option<Endpoint>| {
            let host = norm(host);
            vec![(if host == "localhost" { via.map_or(host, |v| norm(&v.host)) } else { host }, port)]
        };
        let mut all = match kind {
            Kind::Ssh(s) => direct(&s.target.host, s.target.port, s.jump.clone().or_else(|| self.store.endpoint_gateway(&s.target))),
            Kind::Rdp { host, port, .. } | Kind::Vnc { host, port, .. } | Kind::Kvm { host, port, .. } => direct(host, *port, self.store.gateway(kind)),
            Kind::Telnet { host, port } | Kind::Winrm { host, port, .. } => direct(host, *port, None),
            Kind::Browser { url, .. } => site(url).map_or_else(Vec::new, |(h, p)| direct(&h, p, self.store.gateway(kind))),
            // A serial port is a place of its own.
            Kind::Serial { port, .. } => vec![(format!("serial {}", port.to_lowercase()), 0)],
            Kind::Files { how: FilesHow::S3, .. } => kind
                .files_place()
                .map(|(h, p)| match h.split_once('@') {
                    // `bucket@host`: the host alone is told apart from another spelling of it.
                    Some((bucket, host)) => (format!("{bucket}@{}", norm(host)), p),
                    None => (norm(&h), p),
                })
                .into_iter()
                .collect(),
            Kind::Files { target, jump, .. } => direct(&target.host, target.port, jump.clone().or_else(|| self.store.endpoint_gateway(target))),
            // A place on a server is that server's; on this computer, or with its server gone, it has none of its own (yet).
            Kind::Containers { on, .. } => {
                let mut v = match self.store.sessions.iter().find(|s| !on.is_empty() && s.id == *on) {
                    Some(Session { kind: server @ Kind::Ssh(_), .. }) => self.places(server),
                    _ => vec![],
                };
                // A cluster is its API server too, wherever kubectl runs; one that can't be read is every place.
                v.extend(cluster_places(kind));
                v
            }
            Kind::Shell { .. } | Kind::Agent { .. } | Kind::File { .. } => vec![],
        };
        let mut i = 0;
        while let Some((host, port)) = all.get(i).cloned() {
            let through = self.store.tunnels.iter().filter(|t| host == "localhost" && t.kind == TunnelKind::Local && t.listen_port == port);
            let ends: Vec<Place> = through.filter_map(far_end).filter(|e| !all.contains(e)).collect();
            all.extend(ends);
            i += 1;
        }
        all
    }

    /// `places`, and the jump host or gateway the connection goes through: the rule on that host holds too.
    /// The same choice `Store::resolve` makes when it connects.
    fn reach(&self, kind: &Kind) -> Vec<Place> {
        let via = match kind {
            Kind::Ssh(s) => s.jump.clone().or_else(|| self.store.endpoint_gateway(&s.target)),
            Kind::Files { how: FilesHow::Sftp, target, jump, .. } => jump.clone().or_else(|| self.store.endpoint_gateway(target)),
            // A place on a server goes through what that server goes through.
            Kind::Containers { on, .. } => {
                let server = self.store.sessions.iter().find(|s| !on.is_empty() && s.id == *on && matches!(s.kind, Kind::Ssh(_)));
                let mut all = server.map_or_else(Vec::new, |s| self.reach(&s.kind));
                all.extend(self.places(kind));
                return all;
            }
            _ => self.store.gateway(kind),
        };
        let mut all = self.places(kind);
        all.extend(via.map(|j| (norm(&j.host), j.port)));
        all
    }

    /// `address`, but a place on a server shows the server.
    fn address(&self, kind: &Kind) -> String {
        match kind {
            Kind::Containers { engine: crate::config::Engine::Kubernetes, .. } => cluster_words(kind),
            Kind::Containers { on, .. } => match self.store.sessions.iter().find(|s| !on.is_empty() && s.id == *on) {
                Some(Session { kind: server @ Kind::Ssh(_), .. }) => format!("{}{}", address(server), program_note(kind)),
                _ => address(kind),
            },
            _ => address(kind),
        }
    }

    /// The rule for `own` (a saved session, or a tab's copy of one) reaching `places`: its own, else
    /// the default, or a stricter one set on any saved session that reaches the same.
    fn rule(&self, own: Option<&Session>, places: &[Place]) -> AgentRule {
        // The saved session as it is now, so a change holds from the next call; a tab whose session
        // was deleted keeps the rule it was opened with.
        let own = own.map_or(AgentRule::Default, |s| self.saved().find(|x| !s.id.is_empty() && x.id == s.id).map_or(s.agent_rule, |x| x.agent_rule));
        let default = if self.default == AgentRule::Default { AgentRule::Read } else { self.default };
        let own = if own == AgentRule::Default { default } else { own };
        // A place that can't say where it is (a cluster whose address wasn't read) is every place, and a saved session in that
        // case is the same cluster as any Kubernetes place: neither ever lets a stricter rule go.
        let anywhere = places.iter().any(|p| p.0 == UNKNOWN);
        let kubernetes = places.iter().any(|p| p.0 == KUBERNETES);
        self.saved()
            .filter(|s| s.agent_rule > own && s.agent_rule != AgentRule::Default)
            .filter(|s| {
                let theirs = self.places(&s.kind);
                anywhere || (kubernetes && theirs.iter().any(|p| p.0 == UNKNOWN)) || theirs.iter().any(|p| places.iter().any(|q| overlap(p, q)))
            })
            .map(|s| s.agent_rule)
            .fold(own, AgentRule::max)
    }

    /// xtermium's own data (a snippet, a folder, which workspace is in use): the default.
    fn itself(&self) -> Target {
        Target { rule: self.rule(None, &[]), ..Default::default() }
    }

    /// A session, or what would be one (a typed address, a new session): then `own` is None, and
    /// it starts from the default.
    fn session(&self, own: Option<&Session>, s: &Session) -> Target {
        let places = self.reach(&s.kind);
        let mut rule = self.rule(own, &places);
        if let Some(k) = self.kept.filter(|_| !places.is_empty()) {
            rule = rule.max(k.elsewhere);
        }
        Target {
            name: full_name(s),
            host: self.address(&s.kind),
            rule,
            tab: None,
            floor: false,
            id: s.id.clone(),
            brings: String::new(),
        }
    }

    fn tab(&self, tool: &str, id: Option<&Value>) -> Result<Target, String> {
        let id = crate::automation::tab_id(id)?;
        let (s, now) = self.tabs.get(&id).ok_or_else(|| format!("no tab {id}"))?;
        let mut places = self.reach(&s.kind);
        // A website tab: the site it shows now as well, wherever it was opened.
        let shown = now.as_ref().map(|k| (address(k), self.places(k)));
        places.extend(shown.iter().flat_map(|(_, p)| p.clone()));
        // A VNC tab's files go over SSH to the same host.
        if let (Kind::Vnc { host, .. }, "upload" | "download" | "file_read" | "file_write" | "file_manage") = (&s.kind, tool) {
            places.push((norm(host), 22));
        }
        let host = shown.map_or_else(|| self.address(&s.kind), |(a, _)| a);
        let page = if now.is_some() { host.clone() } else { String::new() };
        if let Some(k) = self.kept {
            let (mut t, files) = match k.tabs.get(&id) {
                Some((t, files)) => (t.clone(), *files),
                // Opened since: a local shell has its own rule or the default, anything else is anywhere.
                None => {
                    let mut t = self.session(Some(s), s);
                    t.tab = Some((id, page.clone()));
                    let rule = t.rule;
                    (t, rule)
                }
            };
            if matches!(tool, "upload" | "download" | "file_read" | "file_write" | "file_manage") {
                t.rule = files;
            }
            // Its page has gone somewhere else since.
            if t.tab.as_ref().is_none_or(|(_, had)| *had != page) {
                (t.rule, t.host, t.tab) = (t.rule.max(k.elsewhere), host, Some((id, page)));
            }
            return Ok(t);
        }
        // A shell or logs opened from a place's list has no id and the rule it was opened under; the place it
        // came from, as it is now, is as strict for it as for its own (`kin`).
        let rule = self.kin(s).into_iter().fold(self.rule(Some(s), &places), AgentRule::max);
        Ok(Target { name: full_name(s), host, rule, tab: Some((id, page)), floor: false, id: s.id.clone(), brings: String::new() })
    }

    /// The rules, as they are now, of the saved places an unsaved pin (a shell or logs tab opened from a list)
    /// may have come from: same engine, server and program, and its context or none (`placeFor` in
    /// ui/lib/containers.ts). A saved pin has a rule of its own, and a place that is gone leaves the tab the
    /// rule it was opened with.
    fn kin(&self, s: &Session) -> Vec<AgentRule> {
        let Kind::Containers { engine, on, context, program, pin: Some(_), .. } = &s.kind else { return vec![] };
        if !s.id.is_empty() {
            return vec![];
        }
        self.saved()
            .filter(|p| matches!(&p.kind, Kind::Containers { engine: e, on: o, context: c, program: g, pin: None, .. } if e == engine && o == on && g == program && (c == context || c.is_empty())))
            .map(|p| self.rule(Some(p), &self.places(&p.kind)))
            .collect()
    }

    /// A tunnel acts on the SSH server it goes through, and leads to its other end.
    fn tunnel(&self, t: &Tunnel) -> Target {
        let mut places = self.places(&Kind::Ssh(crate::config::Ssh { target: t.ssh.clone(), ..Default::default() }));
        places.extend(far_end(t));
        // Its login's gateway, which the tunnel goes through (main.rs).
        places.extend(self.store.endpoint_gateway(&t.ssh).map(|j| (norm(&j.host), j.port)));
        let to = if t.kind == TunnelKind::Dynamic { String::new() } else { format!(" → {}:{}", t.dest_host, t.dest_port) };
        Target { name: t.name.clone(), host: format!("{}{to}", t.ssh.label()), rule: self.rule(None, &places), tab: None, floor: false, id: String::new(), brings: String::new() }
    }

    /// What a call that names several tabs or sessions works on: each one, as the call would work on it alone.
    fn fanned(&self, tool: &str, fan: &crate::automation::Fan) -> Result<Vec<Target>, String> {
        use crate::automation::Fan;
        match fan {
            Fan::Tabs(tabs) => tabs.iter().map(|t| self.tab(tool, Some(t))).collect(),
            Fan::Sessions(names) => names.iter().map(|n| crate::automation::session_for(self.store, tool, n).map(|s| self.session(Some(&s), &s))).collect(),
        }
    }

    /// Everything a call works on. The same functions the tools use find it (`find_session`,
    /// `asked_session`…), so what is checked is what runs. Wrong arguments end the call here, before
    /// anyone is asked.
    pub fn targets(&self, tool: &str, args: &Value) -> Result<Vec<Target>, String> {
        let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
        let agent = |s: &&Session| !matches!(s.kind, Kind::Agent { .. });
        let tunnel = |name: &str| self.store.tunnels.iter().find(|t| t.name == name);
        let fan = crate::automation::fan(tool, args).map(|f| self.fanned(tool, &f)).transpose()?;
        let mut on = match tool {
            _ if fan.as_ref().is_some_and(|f| !f.is_empty()) => fan.unwrap_or_default(),
            "panes" if args.get("tabs").is_some_and(Value::is_array) => args["tabs"].as_array().into_iter().flatten().map(|t| self.tab(tool, Some(t))).collect::<Result<_, _>>()?,
            // `run` on a saved session, with no tab: held as `open` of it is.
            "run" if crate::automation::exec_on(tool, args).is_some() => {
                let s = crate::automation::session_for(self.store, tool, &args["session"])?;
                vec![self.session(Some(&s), &s)]
            }
            "run" if args.get("tab").is_none_or(Value::is_null) && !args.get("tabs").is_some_and(Value::is_array) => return Err("missing \"tab\" (or \"session\", \"sessions\" for SSH ones without a tab)".into()),
            t if ON_TAB.contains(&t) => {
                let mut on = vec![self.tab(tool, args.get("tab"))?];
                // Another site is a typed address: "Allow" was said of the one the tab was opened for.
                if let ("web_go", Some((host, port))) = (t, site(text("to"))) {
                    let there = crate::Session::new("", "", Kind::Browser { url: text("to").trim().into(), credential: String::new(), profile: String::new() });
                    if on[0].host != format!("{host}:{port}") {
                        on.push(self.session(None, &there));
                    }
                }
                on
            }
            "open" => {
                let (s, saved) = asked_session(self.store, args)?;
                vec![self.session(saved.then_some(&s), &s)]
            }
            // A place is read or acted on under its own rule and its server's (`places`); stopping or
            // restarting is never let through unasked, and a read only place refuses every action.
            "containers" | "container" => {
                let s = &self.store.sessions[crate::containers::place_session(self.store, text("session"))?];
                let mut t = self.session(Some(s), s);
                // A call that settled its cluster (`container`: the context it will use and the address read for it just now) is
                // held to the rule of exactly that, not of what the session's own context may mean at another moment.
                if let (Kind::Containers { engine: crate::config::Engine::Kubernetes, .. }, Some(server), Some(context)) = (&s.kind, args.get("server").and_then(Value::as_str).and_then(|v| v.rsplit_once(':')), args.get("context").and_then(Value::as_str))
                    && let Ok(port) = server.1.parse::<u16>()
                {
                        let mut kind = s.kind.clone();
                        if let Kind::Containers { context: own, .. } = &mut kind {
                            *own = context.into();
                        }
                        let mut places: Vec<Place> = self.reach(&kind).into_iter().filter(|p| p.0 != UNKNOWN && !cluster_places(&kind).contains(p) || p.0 == KUBERNETES).collect();
                        places.push((norm(server.0), port));
                        t.rule = self.rule(Some(s), &places);
                        t.host = visible(&format!("{} → {}:{}", address(&kind), server.0, port), false);
                }
                if tool == "container" && crate::containers::always_asked(crate::containers::asked(args)?.1) {
                    (t.rule, t.floor) = (t.rule.max(AgentRule::Ask), true);
                }
                vec![t]
            }
            "session_save" => {
                let (at, new) = session_patched(self.store, args)?;
                let old = at.map(|i| &self.store.sessions[i]);
                let mut on: Vec<Target> = old.map(|s| self.session(Some(s), s)).into_iter().collect();
                // Pointed somewhere else, it's a new session: "Allow" was said of where it went before.
                if old.is_none_or(|s| s.kind != new.kind) {
                    on.push(self.session(None, &new));
                }
                // A program of its own is run by listing the place, a reading call: an "always allow" doesn't cover giving one.
                if own_program(old.map(|s| &s.kind), &new.kind) {
                    on.iter_mut().filter(|t| t.rule == AgentRule::Ask).for_each(|t| t.floor = true);
                    if let Some(t) = on.last_mut() {
                        t.brings = brings(&full_name(&new), &new.kind);
                    }
                }
                on
            }
            "session_delete" => {
                let s = &self.store.sessions[find_session(self.store, text("session"))?];
                vec![self.session(Some(s), s)]
            }
            // A folder renamed or moved takes its sessions along: each one is acted on, as `move_to_workspace` does.
            "folder_save" => {
                let (from, to) = (crate::clean::folder(text("folder")), crate::clean::folder(text("to")));
                let moves = !from.is_empty() && !to.is_empty() && from != to;
                let inside = |s: &&Session| moves && (s.folder == from || s.folder.starts_with(&format!("{from}/")));
                self.store
                    .sessions
                    .iter()
                    .filter(agent)
                    .filter(inside)
                    .map(|s| self.session(Some(s), s))
                    .chain([self.itself()])
                    .collect()
            }
            "move_to_workspace" => {
                let list = |k: &str| args.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
                let mut on = list("sessions").map(|w| find_session(self.store, w).map(|i| &self.store.sessions[i])).collect::<Result<Vec<_>, _>>()?;
                let folders: Vec<String> = list("folders").map(crate::clean::folder).collect();
                on.extend(self.store.sessions.iter().filter(agent).filter(|s| folders.iter().any(|f| s.folder == *f || s.folder.starts_with(&format!("{f}/")))));
                on.into_iter().map(|s| self.session(Some(s), s)).chain([self.itself()]).collect()
            }
            "workspace_sync" => {
                // The sessions it would point somewhere else.
                let (from, to) = (self.sessions_of(text("from")), self.sessions_of(text("to")));
                let twin = |s: &Session| from.iter().find(|f| f.folder == s.folder && f.name == s.name && f.kind != s.kind);
                let changed = to.iter().filter(agent).filter_map(|s| {
                    twin(s).map(|f| {
                        let mut on = [self.session(Some(s), s), self.session(Some(f), f)];
                        if own_program(Some(&s.kind), &f.kind) {
                            on.iter_mut().filter(|t| t.rule == AgentRule::Ask).for_each(|t| t.floor = true);
                            on[1].brings = brings(&full_name(f), &f.kind);
                        }
                        on
                    })
                });
                changed.flatten().chain([self.itself()]).collect()
            }
            "layout_open" => {
                let name = text("name");
                let l = self.store.layouts.iter().find(|l| l.name == name).ok_or_else(|| format!("no layout named {name}"))?;
                // As App.svelte `openLayout`: the saved session of the same folder and name, else the copy.
                l.panes.iter().map(|p| self.store.sessions.iter().find(|s| s.folder == p.folder && s.name == p.name).unwrap_or(p)).map(|s| self.session(Some(s), s)).collect()
            }
            "tunnel_save" => {
                let (at, new) = tunnel_patched(self.store, args)?;
                at.map(|i| self.tunnel(&self.store.tunnels[i])).into_iter().chain([self.tunnel(&new)]).collect()
            }
            "tunnel_start" | "tunnel_stop" | "tunnel_delete" => tunnel(text("name")).map(|t| self.tunnel(t)).into_iter().collect(),
            // A changed snippet runs wherever the person uses it next, a guarded session too: it's
            // asked about as soon as there is one.
            "snippet_save" if self.store.snippets.iter().any(|s| s.name == text("name").trim()) && self.saved().any(|s| s.agent_rule > AgentRule::Default) => {
                let mut t = self.itself();
                t.rule = t.rule.max(AgentRule::Ask);
                vec![t]
            }
            "handoff_save" => {
                crate::handoff::checked(text("title"), text("text"), text("dir"), text("to"))?;
                vec![self.itself()]
            }
            _ => vec![self.itself()],
        };
        if on.is_empty() {
            on.push(self.itself());
        }
        // A tool added without a place above: the tab it names, if any, counts as well as the default.
        if !ON_TAB.contains(&tool) && args.get("tab").is_some() {
            on.push(self.tab(tool, args.get("tab"))?);
        }
        for t in &mut on {
            (t.name, t.host) = (visible(&t.name, false), visible(&t.host, false));
        }
        Ok(on)
    }
}

/// The API server of a Kubernetes place's cluster, as `config view` read it (`containers::cluster_known`): its host and
/// port, or `UNKNOWN` when that isn't known (not read yet, or it couldn't be). None for any other place.
fn cluster_places(kind: &Kind) -> Vec<Place> {
    let Some(key) = crate::containers::kind_key(kind) else { return vec![] };
    let at = match crate::containers::cluster_known(&key) {
        Some(Ok((host, port))) => (norm(&host), port),
        _ => (UNKNOWN.into(), 0),
    };
    vec![(KUBERNETES.into(), 0), at]
}

/// A Kubernetes place's address as the person is told it: where its cluster is, or that nobody knows and why the rule is
/// the strictest of all.
fn cluster_words(kind: &Kind) -> String {
    let base = address(kind);
    let Some(key) = crate::containers::kind_key(kind) else { return base };
    match crate::containers::cluster_known(&key) {
        Some(Ok((host, port))) => format!("{base} → {host}:{port}"),
        Some(Err(e)) => format!("{base} (the cluster's address couldn't be read, so the strictest rule of any session holds: {}; opening the place once in xtermium reads it)", visible(&cut_words(&e, 120), false)),
        None => format!("{base} (the cluster's address isn't known yet, so the strictest rule of any session holds; opening the place once in xtermium reads it)"),
    }
}

fn cut_words(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.into(),
    }
}

/// Characters that don't show, or that show something else than what is there: bidirectional
/// controls, zero-width ones, tags, and spaces that aren't a space.
pub(crate) fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{a0}' | '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{1680}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}')
        || matches!(c, '\u{2000}'..='\u{200f}' | '\u{2028}'..='\u{202f}' | '\u{205f}'..='\u{206f}' | '\u{2800}' | '\u{3000}' | '\u{3164}')
        || matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// `s` with what `hidden` finds written out (`\u{202e}`), so nothing in it can pass for something
/// else. `typed`: text for a terminal, where a line break presses Enter and is marked; elsewhere
/// it's just a line break.
pub fn visible(s: &str, typed: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.replace("\r\n", "\n").chars() {
        match c {
            '\n' | '\r' if typed => out.push_str("⏎\n"),
            '\n' => out.push('\n'),
            c if hidden(c) => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}

/// What a call would do, in full, for the question: the command, text, keys or script as they are,
/// any other tool's arguments as JSON (the tab aside: the question names it).
fn detail(tool: &str, args: &Value) -> String {
    // The container, what is done to it and the context it is done in, which the call settled before asking.
    if tool == "container" {
        let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
        let line = |label: &str, v: String| if v.is_empty() { String::new() } else { format!("\n{label}: {v}") };
        let id: String = text("id").chars().take(12).collect();
        // A Kubernetes pod: where it is, what owns it (a restart goes to that), and the container a shell or logs open in.
        let kube = format!("{}{}{}", line("namespace", text("namespace").into()), line("owner", text("owner").into()), line("container", text("container").into()));
        // The command last: nothing it holds can pass for one of the lines above it.
        let command = if text("action") == "exec" { line("command", text("command").into()) } else { String::new() };
        return visible(&format!("{} {}{}{}{}{}{}{command}", text("action"), text("name"), line("image", text("image").into()), line("state", text("state").into()), line("id", id), kube, line("context", text("context").into())), false);
    }
    let only = match tool {
        "run" => "command",
        "type" => "text",
        "key" => "keys",
        "web_eval" => "script",
        "web_go" => "to",
        _ => "",
    };
    // (No name is not an argument called "".)
    if !only.is_empty()
        && let Some(text) = args.get(only).and_then(Value::as_str)
    {
        return visible(text, matches!(tool, "run" | "type"));
    }
    let mut args = args.clone();
    if let Some(a) = args.as_object_mut() {
        a.remove("tab");
        // The command line asks for a whole file (`file_read`); it is the same read.
        a.remove("whole");
    }
    if args.as_object().is_none_or(|a| a.is_empty()) { String::new() } else { visible(&serde_json::to_string_pretty(&args).unwrap_or_default(), false) }
}

/// What the question says a call would do: `detail`, and what a save or sync brings to a place (`Target::brings`).
fn question_text(tool: &str, args: &Value, targets: &[Target]) -> String {
    let more: Vec<&str> = targets.iter().map(|t| t.brings.as_str()).filter(|b| !b.is_empty()).collect();
    if more.is_empty() { detail(tool, args) } else { format!("{}\n{}", more.join("\n"), detail(tool, args)) }
}

/// A question for the person, as the main window shows it (ui/lib/AgentAsk.svelte).
#[derive(Serialize, Clone)]
pub struct Question {
    id: u32,
    /// What the caller calls itself.
    who: String,
    tool: String,
    targets: Vec<Target>,
    what: String,
    /// "Allow for this tab" can be offered: all it asks about is tabs, or it opens one.
    tab: bool,
    /// The yes holds for this once, and the question offers nothing longer (`Target::floor`).
    once: bool,
    /// When it counts as denied, in milliseconds since 1970.
    until: u64,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Once,
    Tab,
    /// From now on: exactly this, or anything this tool does there (`Grant`).
    Same,
    Always,
    Deny,
}

/// How a question ended.
#[derive(PartialEq, Debug)]
enum End {
    Answered(Answer),
    /// Nobody did in time.
    Unanswered,
    /// The app locked, or the caller hung up.
    Cancelled,
    /// `WAITING` are up already.
    TooMany,
}

/// A call the person lets through from now on (Settings › Permissions): a tool, on what the question
/// named, and either exactly what it would do there or anything. It holds for whoever calls, as a
/// caller's name is only what it calls itself. It answers "Ask first" and nothing stricter: on what
/// is read only it changes nothing. This device's own: not synced, not in backups, and no tool shows
/// or makes one.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Grant {
    pub id: String,
    pub tool: String,
    /// The target as the question had it (`Target`): renamed, or leading elsewhere, it's asked again.
    pub name: String,
    pub host: String,
    /// The fingerprint of exactly what it may do (`print`), "" for anything the tool can. Not the
    /// text itself: what is typed may be a password.
    pub exactly: String,
    /// What that was, as the activity log has it, to know it by.
    pub what: String,
    /// Who asked then, and when (ms since 1970).
    pub who: String,
    pub at: u64,
}

/// More than anyone would give; past them the oldest goes, and asks again.
const GRANTS: usize = 500;

/// The fingerprint of what a call would do: of all the question shows of it.
fn print(tool: &str, args: &Value) -> String {
    use sha2::Digest;
    crate::vault::hex(&sha2::Sha256::digest(format!("{tool}\n{}", detail(tool, args))))
}

/// What a grant calls what `tool` does. Running a command in a container is a grant of its own: "anything" said
/// of `container` was said when it started one or opened its shell or logs, and doesn't cover that. So is `run`
/// without a tab: "anything" said of `run` may have been said of a terminal the person was watching.
fn grant_tool<'a>(tool: &'a str, args: &Value) -> &'a str {
    use crate::automation::{Fan, exec_on, fan};
    if tool == "container" && args.get("action").and_then(Value::as_str) == Some("exec") {
        "container exec"
    } else if tool == "run" && (exec_on(tool, args).is_some() || matches!(fan(tool, args), Some(Fan::Sessions(_)))) {
        "run without a tab"
    } else {
        tool
    }
}

/// Whether one of `grants` lets `tool` do this on `t`.
fn granted(grants: &[Grant], tool: &str, args: &Value, t: &Target) -> bool {
    let here = |g: &&Grant| g.tool == grant_tool(tool, args) && g.name == t.name && g.host == t.host;
    let mut print_ = None;
    grants.iter().filter(here).any(|g| g.exactly.is_empty() || g.exactly == *print_.get_or_insert_with(|| print(tool, args)))
}

/// Keeps "always" as the answer for what was asked about.
fn grant(handle: &AppHandle, who: &str, tool: &str, args: &Value, asked: &[Target], any: bool) -> Result<(), String> {
    let exactly = if any { String::new() } else { print(tool, args) };
    let what = if any { String::new() } else { crate::agent_log::summed_up(tool, args) };
    let app = handle.state::<crate::App>();
    let mut settings = app.settings.lock().unwrap().clone();
    for t in asked {
        let g = Grant {
            id: crate::vault::hex(&crate::vault::random::<8>()),
            tool: grant_tool(tool, args).into(),
            name: t.name.clone(),
            host: t.host.clone(),
            exactly: exactly.clone(),
            what: what.clone(),
            who: who.into(),
            at: crate::config::now_ms(),
        };
        // "Anything" takes the place of what was let through one by one.
        settings.agent_grants.retain(|o| (&o.tool, &o.name, &o.host) != (&g.tool, &g.name, &g.host) || !(any || o.exactly == g.exactly));
        settings.agent_grants.push(g);
    }
    let over = settings.agent_grants.len().saturating_sub(GRANTS);
    settings.agent_grants.drain(..over);
    crate::commit_settings(&app, handle, "", settings).map(drop)
}

/// Takes back what was always allowed (Settings › Permissions): those ids.
#[tauri::command]
pub fn agent_grants_remove(handle: AppHandle, ids: Vec<String>) -> Result<(), String> {
    let app = handle.state::<crate::App>();
    let mut settings = app.settings.lock().unwrap().clone();
    settings.agent_grants.retain(|g| !ids.contains(&g.id));
    crate::commit_settings(&app, &handle, "", settings).map(drop)
}

/// The questions up now, oldest first.
static OPEN: Mutex<BTreeMap<u32, (Question, oneshot::Sender<Answer>)>> = Mutex::new(BTreeMap::new());

/// Tabs the person allowed until they close, each with the site a website tab showed. Ids aren't
/// used twice, so a closed tab's entry lets nothing through.
static ALLOWED: Mutex<Option<HashSet<(u32, String)>>> = Mutex::new(None);

fn allowed(t: &Target) -> bool {
    t.tab.as_ref().is_some_and(|t| ALLOWED.lock().unwrap().as_ref().is_some_and(|a| a.contains(t)))
}

fn allow(tab: (u32, String)) {
    ALLOWED.lock().unwrap().get_or_insert_default().insert(tab);
}

/// Puts `q` up with `show` and waits for its answer; `gone` takes it off the screen, however the
/// wait ends (the server stopping drops it). No lock is held while it waits.
async fn ask(mut q: Question, limit: Duration, mut hung_up: watch::Receiver<bool>, show: impl FnOnce(&Question), gone: impl Fn(u32)) -> End {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    struct Up<F: Fn(u32)>(u32, F);
    impl<F: Fn(u32)> Drop for Up<F> {
        fn drop(&mut self) {
            OPEN.lock().unwrap().remove(&self.0);
            (self.1)(self.0);
        }
    }
    q.id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    q.until = crate::config::now_ms() + limit.as_millis() as u64;
    let (tx, mut rx) = oneshot::channel();
    {
        let mut open = OPEN.lock().unwrap();
        if open.len() >= WAITING {
            return End::TooMany;
        }
        open.insert(q.id, (q.clone(), tx));
    }
    let _up = Up(q.id, gone);
    show(&q);
    let late = tokio::time::sleep(limit);
    tokio::pin!(late);
    // The lock can come on in several ways: looked at often, rather than told by each.
    let mut look = tokio::time::interval(Duration::from_millis(200));
    loop {
        tokio::select! {
            a = &mut rx => return a.map_or(End::Cancelled, End::Answered),
            _ = &mut late => return End::Unanswered,
            Ok(_) = hung_up.wait_for(|h| *h) => return End::Cancelled,
            _ = look.tick() => if crate::lock::is_locked() { return End::Cancelled },
        }
    }
}

/// The questions up now: a window that starts (or reloads) while some are waiting shows them.
#[tauri::command]
pub fn agent_questions() -> Vec<Question> {
    OPEN.lock().unwrap().values().map(|(q, _)| q.clone()).collect()
}

/// The person's answer. Not while locked: whoever is at the computer then hasn't shown it's them.
#[tauri::command]
pub fn agent_answer(id: u32, answer: Answer) {
    if !crate::lock::is_locked()
        && let Some((_, reply)) = OPEN.lock().unwrap().remove(&id)
    {
        let _ = reply.send(answer);
    }
}

/// Who is calling (`automation::respond`): the name it goes by, and whether it has hung up.
#[derive(Clone)]
pub struct Caller {
    pub who: String,
    pub hung_up: watch::Receiver<bool>,
}

/// A call that may not: how the activity log has it, and what the caller is told.
pub type Stopped = (&'static str, String);

/// What the rules say of a call, before anyone is asked.
#[derive(PartialEq, Debug)]
enum Verdict {
    Go,
    Ask,
    /// The name of what is read only.
    Refuse(String),
}

fn verdict(acts: bool, on: &[Target]) -> Verdict {
    if !acts {
        return Verdict::Go;
    }
    if let Some(t) = on.iter().find(|t| t.rule == AgentRule::Read) {
        return Verdict::Refuse([&t.name, &t.host, "xtermium's own data"].into_iter().find(|n| !n.is_empty()).map(|n| n.to_string()).unwrap_or_default());
    }
    if on.iter().any(|t| t.rule == AgentRule::Ask && !allowed(t)) { Verdict::Ask } else { Verdict::Go }
}

/// What was always allowed no longer asks.
fn let_through(mut on: Vec<Target>, grants: &[Grant], tool: &str, args: &Value) -> Vec<Target> {
    for t in on.iter_mut().filter(|t| t.rule == AgentRule::Ask && !t.floor) {
        if granted(grants, tool, args, t) {
            t.rule = AgentRule::Allow;
        }
    }
    on
}

/// The session tab `id` was opened as, and what a website's shows now.
fn tab_session(handle: &AppHandle, id: u32) -> Option<(Session, Option<Kind>)> {
    let session = match handle.state::<crate::App>().tabs.lock().unwrap().get(&id) {
        Some(crate::Tab::Term(t)) => Some(t.session.clone()),
        Some(crate::Tab::Rdp(t)) => Some(t.session.clone()),
        Some(crate::Tab::Vnc(t)) => Some(t.session.clone()),
        // A Files tab is its session, the server it reaches (`Kind::files_place`).
        Some(crate::Tab::Files(t)) => Some(t.session.clone()),
        // Its column of this computer is no tab for tools: the call ends with "no tab".
        Some(crate::Tab::Local(_)) => None,
        None => None,
    };
    // A website's address is asked of its view: no lock is held meanwhile.
    match session {
        Some(s) if matches!(s.kind, Kind::Agent { .. }) => None, // agents' tabs don't exist here
        Some(s) => Some((s, None)),
        None => crate::web::opened_as(handle, id),
    }
}

/// What `tool` would work on now, and what the rules say of it.
fn look(handle: &AppHandle, tool: &str, args: &Value) -> Result<(Vec<Target>, Verdict), String> {
    let app = handle.state::<crate::App>();
    let mut tabs = HashMap::new();
    let named = args.get("tab").into_iter().chain(args.get("tabs").and_then(Value::as_array).into_iter().flatten());
    for id in named.filter_map(|v| crate::automation::tab_id(Some(v)).ok()) {
        drop(tab_session(handle, id).map(|t| tabs.insert(id, t)));
    }
    let (default, grants) = {
        let s = app.settings.lock().unwrap();
        (s.agent_rule, s.agent_grants.clone())
    };
    // (Sealed or not, and the stores as that says.)
    let _in_place = crate::EMPTYING.read().unwrap();
    let kept = KEPT.lock().unwrap();
    let kept = crate::seal::sealed().then(|| kept.as_ref().unwrap_or(&UNKNOWN_TABS));
    let store = app.store.lock().unwrap();
    let rest = app.rest.lock().unwrap();
    let on = World { store: &store, workspace: &crate::config::workspace(), rest: &rest, default, tabs: &tabs, kept }
        .targets(tool, args)?;
    let on = let_through(on, &grants, tool, args);
    let v = verdict(acts(tool, args), &on);
    Ok((on, v))
}

/// Whether `now` is what the person was asked about (`then`): the same session, host and tab, and no stricter.
fn same(now: &Target, then: &Target) -> bool {
    (&now.id, &now.name, &now.host, &now.tab) == (&then.id, &then.name, &then.host, &then.tab) && now.rule <= then.rule
}

/// How many calls are getting their question ready (`reserve`).
static GETTING_READY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A place taken among the questions that may be up, from the moment a call starts working towards one.
pub struct Slot;

impl Drop for Slot {
    fn drop(&mut self) {
        GETTING_READY.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Counts a call towards the limit on questions before it runs anything for its question; None when so
/// many are up or being got ready already.
pub fn reserve() -> Option<Slot> {
    use std::sync::atomic::Ordering::Relaxed;
    let up = OPEN.lock().unwrap().len();
    // (a few calls at once may pass together: that is no more than the number of callers at one moment)
    if up + GETTING_READY.fetch_add(1, Relaxed) >= WAITING {
        GETTING_READY.fetch_sub(1, Relaxed);
        return None;
    }
    Some(Slot)
}

/// Whether a call has good arguments and no rule refuses it outright: what is worked out before the
/// person is asked (`container`'s context) isn't, for a place that is read only.
pub fn runnable(handle: &AppHandle, tool: &str, args: &Value) -> bool {
    look(handle, tool, args).is_ok_and(|(_, v)| !matches!(v, Verdict::Refuse(_)))
}

/// A call that needs the person's yes while xtermium is locked and assistants go on.
fn nobody() -> Stopped {
    ("refused", "This needs the yes of the person at this computer, and xtermium is locked, so nobody can give it. Go on with what needs no yes, or wait until they are back.".into())
}

/// Lets a call through, refuses it, or asks the person first and waits for the answer; `on` gets
/// what it works on, for the log. True: the person allowed it for the tab, not just this once.
pub async fn check(handle: &AppHandle, caller: &Caller, tool: &str, args: &Value, on: &mut Vec<Target>) -> Result<bool, Stopped> {
    let failed = |e: String| ("failed", e);
    let (targets, verdict) = look(handle, tool, args).map_err(|e| failed(crate::automation::with_fix(handle, e)))?;
    on.clone_from(&targets);
    let refuse = |name: String| {
        let help = if targets.iter().any(|t| t.host.contains("strictest rule of any session")) { " (A cluster whose address isn't known yet takes the strictest rule there is: opening its place once in xtermium reads the address.)" } else { "" };
        let why = format!("{name} is read only for assistants and scripts: the person who runs this xtermium said so. You can look, not use {tool}.{help} Don't look for another way: ask them.");
        Err(("refused", why))
    };
    match verdict {
        Verdict::Go => return Ok(false),
        Verdict::Refuse(name) => return refuse(name),
        Verdict::Ask if !crate::automation::known(tool) => return Err(failed(format!("no tool named {tool}"))),
        Verdict::Ask if crate::lock::is_locked() => return Err(nobody()),
        Verdict::Ask => {}
    }
    let opens = matches!(tool, "open" | "reconnect");
    let asked: Vec<Target> = targets.iter().filter(|t| t.rule == AgentRule::Ask && !allowed(t)).cloned().collect();
    let q = Question { id: 0, who: caller.who.clone(), tool: grant_tool(tool, args).into(), tab: opens || asked.iter().all(|t| t.tab.is_some()), targets: targets.clone(), what: question_text(tool, args, &targets), once: asked.iter().any(|t| t.floor), until: 0 };
    let show = |q: &Question| {
        let _ = handle.emit("agent-ask", q);
        // Somewhere else on this computer: the window asks to be looked at. The notification is the
        // window's to send (App.svelte), as every other.
        if let Some(w) = handle.get_window(&crate::wins::front(handle))
            && !w.is_focused().unwrap_or(false)
        {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
        }
    };
    let gone = |id: u32| drop(handle.emit("agent-ask-gone", id));
    let answer = match ask(q, ANSWER, caller.hung_up.clone(), show, gone).await {
        End::Answered(Answer::Deny) => return Err(("denied", "The person at this computer said no. Don't try it again, and don't look for another way to do it: ask them what to do instead.".into())),
        End::Answered(a) => a,
        End::Unanswered => return Err(("unanswered", "Nobody answered the question on this computer's screen within 2 minutes, so it's a no. Don't try again by yourself: ask the person first.".into())),
        End::Cancelled if crate::lock::is_locked() && crate::lock::agents_go_on() => return Err(nobody()),
        End::Cancelled if crate::lock::is_locked() => return Err(("cancelled", crate::automation::LOCKED.into())),
        End::Cancelled => return Err(("cancelled", "The question was taken back before it was answered.".into())),
        End::TooMany => return Err(("refused", "Too many questions are waiting for an answer already. Wait for those first.".into())),
    };
    // The yes was to what the question showed: if a name or a tab leads elsewhere by now, or is
    // read only, it doesn't hold.
    let same = same;
    match look(handle, tool, args).map_err(failed)? {
        (_, Verdict::Refuse(name)) => return refuse(name),
        (now, _) if now.len() != targets.len() || !now.iter().zip(&targets).all(|(a, b)| same(a, b)) => return Err(("cancelled", "What this would work on changed while the person was asked. Look again before you try again.".into())),
        _ => {}
    }
    // What can't be kept isn't, whatever a window sent.
    let answer = if targets.iter().any(|t| t.floor) { Answer::Once } else { answer };
    if matches!(answer, Answer::Same | Answer::Always) {
        grant(handle, &caller.who, tool, args, &asked, answer == Answer::Always).map_err(failed)?;
    }
    if answer == Answer::Tab {
        asked.into_iter().filter_map(|t| t.tab).for_each(allow);
    }
    Ok(answer == Answer::Tab)
}

/// `open` or `reconnect` ran with "Allow for this tab" as the answer (`on`: what it worked on): the
/// tab it opened, or connected again under a new id, is the one that was said of.
pub fn opened(handle: &AppHandle, on: &[Target], result: &Value) {
    // Several sessions opened at once answer in `results`, in the order of their targets.
    let each = result.get("results").and_then(Value::as_array).map_or_else(|| vec![result], |r| r.iter().collect());
    for (result, on) in each.into_iter().zip(on) {
        if let Some(id) = result.get("tab")
            && let Ok((now, _)) = look(handle, "close", &json!({ "tab": id }))
        {
            // The site as the question had it: a website tab may still be on its way there.
            let page = |t: Target| t.tab.map(|(id, page)| (id, if page.is_empty() { page } else { on.host.clone() }));
            now.into_iter().filter_map(page).for_each(allow);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{READ_ONLY, tools};
    use crate::config::{Layout, Snippet, Ssh, Workspace};
    use AgentRule::{Allow, Ask, Default as Same, Read};

    fn ssh(host: &str, port: u16) -> Kind {
        Kind::Ssh(Ssh { target: Endpoint { host: host.into(), port, ..Default::default() }, ..Default::default() })
    }

    fn named(name: &str, kind: Kind, rule: AgentRule) -> Session {
        Session { id: format!("id{name}"), agent_rule: rule, ..Session::new(name, "", kind) }
    }

    /// The strictest rule a call meets.
    fn met(store: &Store, rest: &Store, default: AgentRule, tabs: &Tabs, tool: &str, args: Value) -> AgentRule {
        let on = World { store, workspace: "", rest, default, tabs, kept: None }
            .targets(tool, &args)
            .unwrap_or_else(|e| panic!("{tool} {args}: {e}"));
        on.iter().map(|t| t.rule).max().unwrap()
    }

    /// Renaming or moving a folder acts on every session in it.
    #[test]
    fn a_moved_folder_meets_its_sessions_rules() {
        let mut held = named("db1", ssh("db1.example", 22), AgentRule::Read);
        held.folder = "Prod/DB".into();
        let store = Store { sessions: vec![held], ..Default::default() };
        let go = |args: Value| met(&store, &Store::default(), AgentRule::Allow, &Tabs::default(), "folder_save", args);
        assert_eq!(go(json!({ "folder": "Prod", "to": "Archive/Prod" })), AgentRule::Read);
        assert_eq!(go(json!({ "folder": "Prod", "color": "#ff0000" })), AgentRule::Allow, "nothing moves");
        assert_eq!(go(json!({ "folder": "Other", "to": "Archive" })), AgentRule::Allow);
    }

    /// Every tool is put down as reading or acting, once; one that's new and in neither list acts.
    #[test]
    fn every_tool_is_classified() {
        let list = tools();
        for t in list.as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            assert_eq!(READ_ONLY.contains(&name) as u8 + ACTING.contains(&name) as u8, 1, "{name}: put it in automation::READ_ONLY or agent_guard::ACTING");
            assert_eq!(ON_TAB.contains(&name), !t["inputSchema"]["properties"]["tab"].is_null(), "{name}: ON_TAB has the tools that take a tab");
            assert_eq!(acts(name, &json!({})), name != "screenshot" && !READ_ONLY.contains(&name), "{name}");
        }
        assert!(READ_ONLY.iter().chain(ACTING).all(|n| list.as_array().unwrap().iter().any(|t| t["name"] == *n)), "a tool that's gone");
        assert!(acts("a_new_tool", &json!({})));
        // The question has words for each that acts.
        let ts = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/ui/lib/api.ts")).unwrap();
        let words = ts.split("AGENT_DOES: Record<string, string> = {").nth(1).and_then(|r| r.split("\n};").next()).unwrap();
        let said: Vec<&str> = words.lines().filter_map(|l| l.trim().split_once(": N_(").map(|(n, _)| n)).collect();
        assert!(ACTING.iter().all(|t| said.contains(t)) && ["\"container exec\"", "\"run without a tab\""].iter().all(|t| said.contains(t)) && said.len() == ACTING.len() + 2, "api.ts AGENT_DOES has every tool in ACTING");
        for t in ["run", "web_eval", "open", "download", "scroll"] {
            assert!(acts(t, &json!({})));
        }
        let save = |p: &str| acts("screenshot", &json!({ "save": p }));
        assert!(!save("C:/nowhere/new.png") && save("C:/nowhere/.bashrc") && save(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/logo.png")));
        assert!(acts("screenshot", &json!({ "save": 5 })));
        assert!(save(r"\\\\host\\share\\new.png") && save("//host/share/new.png"));
        // Either slash, and the form that names the share to the system directly.
        for p in [
            r"\\127.0.0.1\share\new.png",
            r"\/127.0.0.1/share/new.png",
            r"/\127.0.0.1\share\new.png",
            r"\??\UNC\127.0.0.1\share\new.png",
        ] {
            assert!(save(p), "{p}");
        }
    }

    fn s3(endpoint: &str, region: &str, bucket: &str, path_style: bool) -> Kind {
        Kind::Files { how: FilesHow::S3, target: Endpoint { port: 443, ..Default::default() }, jump: None, endpoint: endpoint.into(), region: region.into(), bucket: bucket.into(), path_style, tls: Default::default(), start: String::new(), local: Default::default() }
    }

    fn sftp(host: &str, port: u16) -> Kind {
        Kind::Files { how: FilesHow::Sftp, target: Endpoint { host: host.into(), port, ..Default::default() }, jump: None, endpoint: String::new(), region: String::new(), bucket: String::new(), path_style: false, tls: Default::default(), start: String::new(), local: Default::default() }
    }

    /// An FTP server is its host and port, whichever encryption the session asks for or an address
    /// is typed with: a rule on the saved session holds for all of them.
    #[test]
    fn an_ftp_server_is_one_place_whatever_the_encryption() {
        use crate::config::FtpTls;
        let ftp = |host: &str, port: u16, tls: FtpTls| match sftp(host, port) {
            Kind::Files { how: _, target, jump, endpoint, region, bucket, path_style, start, local, .. } => {
                Kind::Files { how: crate::config::FilesHow::Ftp, target, jump, endpoint, region, bucket, path_style, tls, start, local }
            }
            _ => unreachable!(),
        };
        let (rest, none) = (Store::default(), Tabs::new());
        let saved = named("files", ftp("Ftp.example", 21, FtpTls::Explicit), Read);
        let store = Store { sessions: vec![saved], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        let rule = |k: Kind| w.rule(None, &w.places(&k));
        for tls in [FtpTls::Explicit, FtpTls::None] {
            assert_eq!(rule(ftp("ftp.example", 21, tls)), Read, "{tls:?}");
        }
        assert_eq!(rule(ftp("FTP.EXAMPLE", 21, FtpTls::None)), Read, "typed in capitals");
        assert_eq!(rule(ftp("ftp.example", 990, FtpTls::Implicit)), Allow, "another port is another place");
        assert_eq!(rule(ftp("other.example", 21, FtpTls::Explicit)), Allow);
    }

    /// A rule for one bucket doesn't close the provider's other buckets; an SFTP Files session is
    /// the same place as an SSH session to that host and port.
    #[test]
    fn a_bucket_is_a_place_of_its_own() {
        let (store, rest, none) = (Store::default(), Store::default(), Tabs::new());
        let w = World { store: &store, workspace: "", rest: &rest, default: Ask, tabs: &none, kept: None };
        let one = |k: Kind| w.places(&k);
        assert_eq!(one(s3("", "eu-west-1", "logs", false)), [("logs@s3.amazonaws.com".to_string(), 443)]);
        assert_ne!(one(s3("", "eu-west-1", "logs", false)), one(s3("", "eu-west-1", "backups", false)));
        assert_eq!(one(s3("", "", "logs", false)), one(s3("https://s3.amazonaws.com", "eu-west-1", "logs", true)), "one bucket, in either style");
        assert_eq!(one(s3("http://MinIO.lan:9000", "", "logs", true)), [("logs@minio.lan".to_string(), 9000)]);
        assert_ne!(one(s3("http://minio.lan:9000", "", "logs", true)), one(s3("http://minio.lan:9000", "", "other", true)));
        assert_eq!(one(s3("http://minio.lan", "", "", true)), [("minio.lan".to_string(), 80)], "no bucket: the endpoint");
        assert_eq!(one(s3("https://minio.lan", "", "", true))[0].1, 443);
        assert_eq!(one(sftp("Db1.example", 22)), one(ssh("db1.example", 22)));
        assert_ne!(one(sftp("db1.example", 2222)), one(ssh("db1.example", 22)));
        // So a stricter rule on the SSH session holds for the Files session to the same host, and a
        // rule on one bucket for no other.
        let guarded = named("db1", ssh("db1.example", 22), Read);
        let bucket = named("logs", s3("", "eu-west-1", "logs", false), Read);
        let store = Store { sessions: vec![guarded, bucket], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        let rule = |k: Kind| w.rule(None, &w.places(&k));
        assert_eq!(rule(sftp("db1.example", 22)), Read);
        assert_eq!(rule(s3("", "eu-west-1", "logs", false)), Read);
        assert_eq!(rule(s3("", "eu-west-1", "backups", false)), Allow);
        assert_eq!(rule(s3("https://s3.amazonaws.com", "", "logs", true)), Read, "the other spelling of the same bucket");
        // A session with no bucket reaches every bucket its key sees, the guarded one too, and a
        // bucket typed at its server that no saved session names is covered by it as well.
        assert_eq!(rule(s3("", "eu-west-1", "", false)), Read);
        assert_eq!(rule(s3("http://minio:9000", "", "", true)), Allow, "another server");
        let wide = named("all", s3("http://minio:9000", "", "", true), Read);
        let store = Store { sessions: vec![wide, named("one", s3("http://minio:9000", "", "one", true), Allow)], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        let rule = |k: Kind| w.rule(None, &w.places(&k));
        assert_eq!(rule(s3("http://minio:9000", "", "typed-by-hand", true)), Read, "a bucket no session names");
        assert_eq!(rule(s3("http://minio:9000", "", "one", true)), Read, "the key-wide Read covers it, whatever its own rule");
        assert_eq!(rule(s3("http://other:9000", "", "typed-by-hand", true)), Allow, "another server");
    }

    /// `open` with `sftp://`, `ftp://` or `s3://` is held to the rule of the place before anything connects:
    /// whatever the case or the port written, and a stricter rule on a saved session that reaches it
    /// (an SSH one, an FTP one, an S3 key with a login of its own) holds; else the default, and "ask
    /// first" is asked before the tab exists, so nothing is asked of the server, nor of the person
    /// for a password, until they said yes.
    #[test]
    fn a_typed_file_address_is_held_to_its_place() {
        use crate::config::FtpTls;
        let (rest, none) = (Store::default(), Tabs::new());
        let key = |endpoint: &str, bucket: &str, rule| {
            let target = Endpoint { port: 443, user: "AKIA".into(), credential: "login1".into(), ..Default::default() };
            named("key", Kind::Files { how: FilesHow::S3, target, jump: None, endpoint: endpoint.into(), region: String::new(), bucket: bucket.into(), path_style: false, tls: Default::default(), start: String::new(), local: Default::default() }, rule)
        };
        let ftp = match sftp("Ftp.example", 21) {
            Kind::Files { target, jump, endpoint, region, bucket, path_style, start, local, .. } => {
                Kind::Files { how: FilesHow::Ftp, target, jump, endpoint, region, bucket, path_style, tls: FtpTls::Explicit, start, local }
            }
            _ => unreachable!(),
        };
        let store = Store { sessions: vec![named("db1", ssh("db1.example", 22), Read), named("old", ftp, Read), key("", "", Read), named("logs", s3("https://minio.lan:9000", "", "logs", true), Ask)], ..Default::default() };
        let on = |default, address: &str| met(&store, &rest, default, &none, "open", json!({ "address": address }));
        // The SSH session's host and port, however it is spelled, and not another port.
        for same in ["sftp://root@db1.example", "SFTP://ROOT@DB1.Example:22", "sftp db1.example", "sftp://db1.example/var/www"] {
            assert_eq!(on(Allow, same), Read, "{same}");
        }
        assert_eq!(on(Allow, "sftp://db1.example:2222"), Allow, "another port is another server");
        // The FTP session's: plain or not is no other place, nor is the case or the written port.
        for same in ["ftp://ftp.example", "FTP://FTP.EXAMPLE:21", "ftp://me@ftp.example/in"] {
            assert_eq!(on(Allow, same), Read, "{same}");
        }
        assert_eq!((on(Allow, "ftp://ftp.example:990"), on(Allow, "ftp://other.example")), (Allow, Allow));
        // An S3 key's rule holds for every bucket it reaches at that server, one typed after its name.
        for same in ["s3://other", "S3://OTHER", "s3://logs-2026"] {
            assert_eq!(on(Allow, same), Read, "{same}");
        }
        let store = Store { sessions: vec![named("logs", s3("https://s3.amazonaws.com", "eu-west-1", "logs", false), Ask)], ..Default::default() };
        let on = |default, address: &str| met(&store, &rest, default, &none, "open", json!({ "address": address }));
        assert_eq!((on(Allow, "s3://logs"), on(Allow, "s3://LOGS"), on(Allow, "s3://other")), (Ask, Ask, Allow), "a rule on one bucket closes no other");
        // The default says what an address without a saved session does: ask first.
        for address in ["sftp://new.example", "ftp://new.example", "s3://new"] {
            assert_eq!((on(Ask, address), on(Read, address), on(Allow, address)), (Ask, Read, Allow), "{address}");
        }
    }

    /// An assistant has no tool to answer what a connection asks the person: a password, a secret
    /// key, a key or certificate to trust, plain FTP. Those questions go to the window alone.
    #[test]
    fn no_tool_answers_a_connection_question() {
        for t in crate::automation::tools().as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            assert!(!["answer", "prompt", "approve", "trust", "accept", "confirm", "agree", "remember"].iter().any(|w| name.contains(w)), "{name}");
        }
    }

    fn place(on: &str) -> Kind {
        Kind::Containers { engine: crate::config::Engine::Docker, on: on.into(), context: String::new(), namespace: String::new(), program: Default::default(), shell: String::new(), pin: None, via: None }
    }

    /// A place on a server is that server's host and port (so its rule, and a stricter one on any
    /// session to the same host, hold); one on this computer, or whose server is gone, has none.
    #[test]
    fn a_place_is_its_servers() {
        let (rest, none) = (Store::default(), Tabs::new());
        let guarded = named("db1", ssh("db1.example", 22), Read);
        let store = Store { sessions: vec![guarded, named("other", ssh("other.example", 2222), Allow)], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        assert_eq!(w.places(&place("iddb1")), [("db1.example".to_string(), 22)]);
        assert_eq!(w.places(&place("idother")), [("other.example".to_string(), 2222)]);
        assert!(w.places(&place("")).is_empty(), "this computer has no place of its own yet");
        assert!(w.places(&place("gone")).is_empty());
        assert_eq!(w.places(&place("iddb1")), w.places(&ssh("db1.example", 22)));
        // The server's strict rule holds for the place on it, and for no other.
        let rule = |k: Kind| w.rule(None, &w.places(&k));
        assert_eq!(rule(place("iddb1")), Read);
        assert_eq!(rule(place("idother")), Allow);
        assert_eq!(rule(place("")), Allow);
        // The question shows the server as the host.
        let s = named("web", place("iddb1"), Same);
        assert_eq!(w.session(Some(&s), &s).host, "db1.example:22");
        let s = named("local", place(""), Same);
        assert_eq!(w.session(Some(&s), &s).host, "docker");
    }

    fn kube(on: &str, context: &str, program: &str) -> Kind {
        Kind::Containers {
            engine: crate::config::Engine::Kubernetes,
            on: on.into(),
            context: context.into(),
            namespace: String::new(),
            program: crate::config::Portable::One(program.into()),
            shell: String::new(),
            pin: None,
            via: None,
        }
    }

    /// A Kubernetes place is also its cluster's API server, wherever kubectl runs: the strictest rule of any session that
    /// reaches that host and port holds, an SSH session to it, another place of the same cluster, but not another port.
    /// A cluster whose address can't be read counts as every place, the stricter way, and says so.
    #[test]
    fn a_cluster_is_a_place() {
        use crate::containers::{cluster_set, kind_key};
        let (rest, none) = (Store::default(), Tabs::new());
        let (a, b, lost) = (kube("", "prod", "xtm-ct8-guard-a"), kube("", "other-name", "xtm-ct8-guard-b"), kube("", "gone", "xtm-ct8-guard-c"));
        cluster_set(&kind_key(&a).unwrap(), Ok(("10.0.0.5".into(), 6443)));
        cluster_set(&kind_key(&b).unwrap(), Ok(("10.0.0.5".into(), 6443)));
        cluster_set(&kind_key(&lost).unwrap(), Err("couldn't read the cluster's address: error: current-context must exist in order to minify".into()));
        let store = Store {
            sessions: vec![
                named("api-box", ssh("10.0.0.5", 6443), Read),
                named("ssh-box", ssh("10.0.0.5", 22), Allow),
                named("prod", a.clone(), Same),
                named("twin", b.clone(), Same),
                named("far", kube("", "far", "xtm-ct8-guard-far"), Same),
                named("unknown", lost.clone(), Same),
                named("elsewhere", ssh("192.168.0.1", 22), Ask),
            ],
            ..Default::default()
        };
        cluster_set(&kind_key(&store.sessions[4].kind).unwrap(), Ok(("10.0.0.5".into(), 443)));
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        let hosts = |k: &Kind| w.places(k).into_iter().filter(|p| !p.0.starts_with('?')).collect::<Vec<_>>();
        assert_eq!(hosts(&a), [("10.0.0.5".to_string(), 6443)]);
        // the SSH session to the API port is read only: so is the place on this computer, and another place of the cluster
        assert_eq!(w.rule(Some(&store.sessions[2]), &w.places(&a)), Read);
        assert_eq!(w.rule(Some(&store.sessions[3]), &w.places(&b)), Read, "another name for the same server");
        // the SSH session to the same host's port 22, and a cluster on another port, don't reach it
        assert_eq!(w.rule(None, &w.places(&ssh("10.0.0.5", 22))), Allow);
        assert_eq!(w.rule(Some(&store.sessions[4]), &w.places(&store.sessions[4].kind)), Allow, "10.0.0.5:443 is not :6443");
        // what the question shows: the cluster's server
        assert_eq!(w.session(Some(&store.sessions[2]), &store.sessions[2]).host, "kubernetes prod (program xtm-ct8-guard-a) → 10.0.0.5:6443");
        // a cluster that can't be read: the strictest rule of any session holds (the Read of api-box, and the Ask), said in the host
        let t = w.session(Some(&store.sessions[5]), &store.sessions[5]);
        assert_eq!(t.rule, Read);
        assert!(t.host.contains("kubernetes gone") && t.host.contains("address couldn't be read") && t.host.contains("strictest"), "{}", t.host);
        // and it makes no other session stricter
        assert_eq!(w.rule(None, &w.places(&ssh("192.168.0.1", 22))), Ask);
        let calm = Store { sessions: vec![named("unknown", lost.clone(), Same), named("elsewhere", ssh("192.168.0.1", 22), Ask)], ..Default::default() };
        let w = World { store: &calm, ..w };
        assert_eq!(w.rule(Some(&calm.sessions[0]), &w.places(&lost)), Ask, "an Ask somewhere is as strict as it gets here");
        // a place on a server whose cluster isn't known is its server's, and unknown
        let on = kube("idweb", "x", "xtm-ct8-guard-on");
        let web = Store { sessions: vec![named("web", ssh("web.example", 22), Read), named("p", on.clone(), Same)], ..Default::default() };
        let w = World { store: &web, ..w };
        let places = w.places(&on);
        assert!(places.contains(&("web.example".to_string(), 22)) && places.contains(&(UNKNOWN.to_string(), 0)) && places.len() == 3, "{places:?}");
        // a tab's session as the page made it (a context the list resolved) is read by its own key
        let mut pinned = kube("", "prod", "xtm-ct8-guard-a");
        if let Kind::Containers { pin, .. } = &mut pinned {
            *pin = Some(crate::config::Pin { name: "pod/x@u".into(), container: String::new(), open: crate::config::PinOpen::Shell });
        }
        assert_eq!(hosts(&pinned), [("10.0.0.5".to_string(), 6443)]);
    }

    /// A saved Kubernetes session whose cluster nobody has opened holds its stricter rule for every Kubernetes place (it never
    /// fails open), but not for a host that isn't one; and a call that settled the cluster it will reach (context and address)
    /// is held to the rule of exactly that one, so a context that points elsewhere at the next call changes the rule.
    #[test]
    fn a_cluster_nobody_opened_holds_its_rule_and_a_settled_call_goes_by_its_own_address() {
        use crate::containers::{cluster_set, kind_key};
        let (rest, none) = (Store::default(), Tabs::new());
        let unopened = kube("", "never-opened", "xtm-ct8-guard-unopened");
        let (mine, other) = (kube("", "prod", "xtm-ct8-guard-mine"), kube("", "prod", "xtm-ct8-guard-other"));
        cluster_set(&kind_key(&mine).unwrap(), Ok(("10.0.9.1".into(), 6443)));
        let store = Store { sessions: vec![named("unopened", unopened, Read), named("mine", mine.clone(), Same), named("box", ssh("10.0.9.1", 22), Allow), named("other", other.clone(), Same)], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        // the unopened one's Read holds for a cluster whose address is known, and for one that isn't either
        assert_eq!(w.rule(Some(&store.sessions[1]), &w.places(&mine)), Read);
        assert_eq!(w.rule(Some(&store.sessions[3]), &w.places(&other)), Read);
        // not for an SSH session, or any host that isn't a cluster
        assert_eq!(w.rule(Some(&store.sessions[2]), &w.places(&ssh("10.0.9.1", 22))), Allow);
        assert_eq!(w.rule(None, &w.places(&ssh("192.168.5.5", 22))), Allow);
        // it is read only: nothing runs, whatever the call is
        let act = |context: &str, server: &str| json!({ "session": "mine", "name": "web-1", "action": "start", "context": context, "server": server, "looked_up": true });
        assert_eq!(verdict(true, &w.targets("container", &act("prod", "10.0.9.1:6443")).unwrap()), Verdict::Refuse("mine".into()));
        // the same with the unopened one gone: the call goes by the address it settled, not the session's own context
        let store = Store { sessions: vec![named("far", kube("", "far", "xtm-ct8-guard-far2"), Read), named("mine", mine.clone(), Same)], ..Default::default() };
        cluster_set(&kind_key(&store.sessions[0].kind).unwrap(), Ok(("10.0.7.7".into(), 6443)));
        let w = World { store: &store, ..w };
        let rule = |args: &Value| w.targets("container", args).unwrap()[0].rule;
        assert_eq!(rule(&act("prod", "10.0.9.1:6443")), Allow, "a cluster that no stricter session reaches");
        assert_eq!(rule(&act("elsewhere", "10.0.7.7:6443")), Read, "the context now points at the cluster of the stricter one: its rule holds");
        let t = &w.targets("container", &act("elsewhere", "10.0.7.7:6443")).unwrap()[0];
        assert!(t.host.contains("10.0.7.7:6443"), "{}", t.host);
    }

    /// A place that names no context counts as known while its entry is fresh (its open tab writes it at every list); the moment it
    /// lapses, the strictest rule of any session holds, whatever else is saved (here an SSH session elsewhere that is read only).
    #[test]
    fn a_place_with_no_context_is_known_while_its_entry_is_fresh() {
        use crate::containers::{cluster_set, cluster_set_aged, kind_key};
        let (rest, none) = (Store::default(), Tabs::new());
        let p = kube("", "", "xtm-ct8-guard-current");
        let key = kind_key(&p).unwrap();
        let store = Store { sessions: vec![named("current", p.clone(), Same), named("elsewhere", ssh("192.168.4.4", 22), Read)], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        cluster_set(&key, Ok(("10.0.4.4".into(), 6443)));
        assert_eq!(w.rule(Some(&store.sessions[0]), &w.places(&p)), Allow, "its tab listed a moment ago");
        cluster_set_aged(&key, Ok(("10.0.4.4".into(), 6443)), std::time::Duration::from_secs(40));
        assert_eq!(w.rule(Some(&store.sessions[0]), &w.places(&p)), Read, "lapsed: every place");
        cluster_set(&key, Ok(("10.0.4.4".into(), 6443)));
        assert_eq!(w.rule(Some(&store.sessions[0]), &w.places(&p)), Allow, "written again by the next list");
    }

    fn pinned(on: &str) -> Kind {
        Kind::Containers { engine: crate::config::Engine::Docker, on: on.into(), context: String::new(), namespace: String::new(), program: Default::default(), shell: String::new(), pin: Some(crate::config::Pin { name: "api".into(), container: String::new(), open: crate::config::PinOpen::Shell }), via: None }
    }

    fn act(session: &str, name: &str, action: &str) -> Value {
        json!({ "session": session, "name": name, "action": action })
    }

    /// Stopping and restarting are asked about whatever the rule is and whatever was allowed before:
    /// Allow, the default, an "always" for the tool, a tab's yes. Start, a shell and logs follow the
    /// rule. A read only place refuses all of them.
    #[test]
    fn stop_and_restart_always_ask() {
        let (rest, none) = (Store::default(), Tabs::new());
        let store = Store { sessions: vec![named("web", place(""), Allow), named("plain", place(""), Same), named("ro", place(""), Read)], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        let given = |tool: &str| vec![Grant { tool: tool.into(), name: "web".into(), host: "docker".into(), exactly: String::new(), ..Default::default() }];
        for session in ["web", "plain"] {
            for action in ["stop", "restart"] {
                let args = act(session, "api", action);
                let on = w.targets("container", &args).unwrap();
                assert!(on.iter().all(|t| t.rule == Ask && t.floor), "{session} {action}");
                assert_eq!(verdict(true, &let_through(on.clone(), &given("container"), "container", &args)), Verdict::Ask, "{action}: a kept answer for the tool doesn't cover it");
                let exact = vec![Grant { exactly: print("container", &args), ..given("container").remove(0) }];
                assert_eq!(verdict(true, &let_through(on, &exact, "container", &args)), Verdict::Ask, "{action}: nor one for exactly this");
            }
            for action in ["start", "shell", "logs"] {
                let on = w.targets("container", &act(session, "api", action)).unwrap();
                assert!(on.iter().all(|t| t.rule == Allow && !t.floor), "{session} {action}");
                assert_eq!(verdict(true, &on), Verdict::Go);
            }
        }
        // The default is Ask: those that follow the rule ask too, and "always" for the tool lets them by.
        let w = World { default: Ask, ..w };
        let args = act("plain", "api", "start");
        let on = w.targets("container", &args).unwrap();
        assert_eq!(verdict(true, &on), Verdict::Ask);
        let grants = vec![Grant { tool: "container".into(), name: "plain".into(), host: "docker".into(), ..Default::default() }];
        assert_eq!(verdict(true, &let_through(on, &grants, "container", &args)), Verdict::Go);
        // Running a command is asked about on its own: "anything" said of `container` doesn't cover it, and the question holds the command.
        let mut exec = act("plain", "api", "exec");
        exec["command"] = json!("cat /etc/shadow");
        let on = w.targets("container", &exec).unwrap();
        assert_eq!(verdict(true, &let_through(on.clone(), &grants, "container", &exec)), Verdict::Ask);
        let commands = vec![Grant { tool: "container exec".into(), ..grants[0].clone() }];
        assert_eq!(verdict(true, &let_through(on, &commands, "container", &exec)), Verdict::Go);
        assert_eq!(verdict(true, &let_through(w.targets("container", &args).unwrap(), &commands, "container", &args)), Verdict::Ask);
        assert!(detail("container", &exec).ends_with("\ncommand: cat /etc/shadow"));
        assert_eq!(verdict(true, &w.targets("container", &{ let mut a = exec.clone(); a["session"] = json!("ro"); a }).unwrap()), Verdict::Refuse("ro".into()));
        let on = w.targets("container", &act("plain", "api", "stop")).unwrap();
        assert_eq!(verdict(true, &let_through(on, &grants, "container", &act("plain", "api", "stop"))), Verdict::Ask);
        // Read only: every action is refused, shell and logs too, and reading the list is not.
        for action in ["shell", "logs", "start", "stop", "restart"] {
            let on = w.targets("container", &act("ro", "api", action)).unwrap();
            assert_eq!(verdict(true, &on), Verdict::Refuse("ro".into()), "{action}");
        }
        let on = w.targets("containers", &json!({ "session": "ro" })).unwrap();
        assert_eq!((on[0].rule, verdict(acts("containers", &json!({})), &on)), (Read, Verdict::Go));
        assert!(!acts("containers", &json!({})) && acts("container", &json!({})));
    }

    /// The question says what is done, to what and in which context.
    #[test]
    fn the_question_names_the_container_and_its_context() {
        let args = json!({ "session": "web", "name": "api", "action": "stop", "context": "desktop-linux", "image": "nginx:alpine", "state": "Up 2 minutes", "id": "3f4e3f4e3f4e3f4e3f4e3f4e3f4e3f4e" });
        assert_eq!(detail("container", &args), "stop api\nimage: nginx:alpine\nstate: Up 2 minutes\nid: 3f4e3f4e3f4e\ncontext: desktop-linux");
        assert!(print("container", &args) != print("container", &json!({ "session": "web", "name": "api", "action": "stop", "context": "prod" })), "another context is another call");
    }

    /// A name that isn't a container's, an action a tool doesn't have, a session that isn't a place: the
    /// call ends before anyone is asked, and says the name written out.
    #[test]
    fn tools_refuse_what_is_not_a_container_before_anyone_is_asked() {
        let (rest, none) = (Store::default(), Tabs::new());
        let store = Store { sessions: vec![named("web", place(""), Allow), named("pinned", pinned(""), Allow), named("db1", ssh("db1.example", 22), Allow)], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        for bad in ["web; rm -rf /", "$(id)", "a\nb", "-rf", "x\u{202e}y", "", "a b"] {
            let e = w.targets("container", &act("web", bad, "stop")).unwrap_err();
            assert!(e.contains("can't be used here") && !e.contains('\n') && !e.contains('\u{202e}'), "{e:?}");
        }
        let e = w.targets("container", &act("web", "x\ny", "start")).unwrap_err();
        assert!(e.contains("x\\ny"), "the name is written out: {e}");
        for action in ["details", "rm", "", "STOP", "stop "] {
            let e = w.targets("container", &act("web", "api", action)).unwrap_err();
            assert!(e.contains("isn't something a tool does"), "{action}: {e}");
        }
        for (want, said) in [("pinned", "pinned container"), ("db1", "isn't a Containers session"), ("nothing", "no session named"), ("", "no session named")] {
            for tool in ["containers", "container"] {
                let e = w.targets(tool, &act(want, "api", "start")).unwrap_err();
                assert!(e.contains(said), "{tool} {want}: {e}");
            }
        }
        assert!(w.targets("container", &json!({ "session": "web", "action": "start" })).is_err(), "no name");
    }

    /// A place on a server takes the strictest rule of any saved session that reaches that host: through
    /// both tools, by the place's name, folder/name or id, a copy of the server, and a jump host.
    #[test]
    fn a_place_on_a_server_takes_the_strictest_rule() {
        let (rest, none) = (Store::default(), Tabs::new());
        let hop = Kind::Ssh(Ssh {
            target: Endpoint { host: "localhost".into(), port: 2222, ..Default::default() },
            jump: Some(Endpoint { host: "gate.example".into(), port: 22, ..Default::default() }),
            ..Default::default()
        });
        let mut in_folder = named("far", place("idcopy"), Same);
        in_folder.folder = "Prod".into();
        let store = Store {
            sessions: vec![
                named("db1", ssh("db1.example", 22), Read),
                named("copy", ssh("DB1.example.", 22), Allow),
                named("hop", hop, Allow),
                named("gate", ssh("gate.example", 2222), Read),
                named("near", place("idcopy"), Allow),
                in_folder,
                named("mid", place("idhop"), Allow),
                named("lax", place("idother"), Allow),
                named("other", ssh("other.example", 22), Allow),
                named("here", place(""), Allow),
            ],
            ..Default::default()
        };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        for tool in ["containers", "container"] {
            let met = |session: &str| {
                let args = if tool == "container" { act(session, "api", "start") } else { json!({ "session": session }) };
                w.targets(tool, &args).unwrap().iter().map(|t| t.rule).max().unwrap()
            };
            // the server's own copy is Allow, the session saved for the same host and port is Read
            for by in ["near", "Prod/far", "far", "idnear", "idfar"] {
                assert_eq!(met(by), Read, "{tool} {by}");
            }
            assert_eq!(met("mid"), Read, "{tool}: through a jump host to a host that a read only session reaches");
            assert_eq!(met("lax"), Allow, "{tool}");
            assert_eq!(met("here"), Allow, "{tool}: this computer has its own");
        }
        // The question shows the server, and the log has it as the place.
        let on = w.targets("container", &act("near", "api", "stop")).unwrap();
        assert_eq!((on[0].name.as_str(), on[0].host.as_str()), ("near", "DB1.example.:22"));
    }

    /// A shell or logs tab of a place is a terminal under that place's rule: tools that run, type or press
    /// keys in it are held to it, on this computer too, and a read only place stays read only for them.
    #[test]
    fn a_pin_is_held_to_its_place() {
        let rest = Store::default();
        let pin = |on: &str, rule| Session { agent_rule: rule, ..Session::new("api · web", "", pinned(on)) };
        let store = Store { sessions: vec![named("db1", ssh("db1.example", 22), Read)], ..Default::default() };
        let tabs = Tabs::from([(1, (pin("", Read), None)), (2, (pin("", Allow), None)), (3, (pin("", Same), None)), (4, (pin("iddb1", Allow), None)), (5, (Session::new("sh", "", Kind::Shell { program: Default::default(), dir: Default::default() }), None))]);
        for tool in ["run", "type", "key"] {
            let args = |tab: u32| json!({ "tab": tab, "command": "x", "text": "x", "keys": "x" });
            let rule = |tab: u32, default| met(&store, &rest, default, &tabs, tool, args(tab));
            assert_eq!(rule(1, Allow), Read, "{tool}: its place says Read, a local shell would follow the default");
            assert_eq!(rule(5, Allow), Allow, "{tool}: the local shell");
            assert_eq!(rule(2, Ask), Allow, "{tool}: its place says Allow");
            assert_eq!(rule(3, Ask), Ask, "{tool}: its place follows the default");
            assert_eq!(rule(4, Allow), Read, "{tool}: on a server, the strictest rule of the host");
        }
    }

    /// A shell or logs tab opened from a place's list has no id of its own: it takes the place's rule as it
    /// is now, and the strictest of that and the one it was opened with; the place deleted, the one it was
    /// opened with holds. A saved pin has a rule of its own.
    #[test]
    fn a_shell_opened_from_a_place_takes_the_places_live_rule() {
        let rest = Store::default();
        // A place or pin with this context and program ("" the engine's own).
        let with = |mut k: Kind, ctx: &str, prog: &str| {
            if let Kind::Containers { context, program, .. } = &mut k {
                (*context, *program) = (ctx.into(), if prog.is_empty() { Default::default() } else { crate::config::Portable::One(prog.into()) });
            }
            k
        };
        let pin = |on: &str, context: &str, rule, id: &str| Session { id: id.into(), agent_rule: rule, ..Session::new("api · web", "", with(pinned(on), context, "")) };
        let place_in = |rule, context: &str| named("web", with(place(""), context, ""), rule);
        let run = |store: &Store, tab: Session| met(store, &rest, Allow, &Tabs::from([(1, (tab, None))]), "run", json!({ "tab": 1, "command": "x" }));
        let tab = |rule| pin("", "desktop-linux", rule, "");
        // set to Read while the tab is up: Read, though the tab was opened under Allow
        assert_eq!(run(&Store { sessions: vec![place_in(Read, "")], ..Default::default() }, tab(Allow)), Read);
        assert_eq!(run(&Store { sessions: vec![place_in(Read, "desktop-linux")], ..Default::default() }, tab(Allow)), Read);
        // the strictest of the two: loosened since, it stays as it was
        assert_eq!(run(&Store { sessions: vec![place_in(Allow, "")], ..Default::default() }, tab(Read)), Read);
        assert_eq!(run(&Store { sessions: vec![place_in(Allow, "")], ..Default::default() }, tab(Allow)), Allow);
        // the place deleted: the rule it was opened with
        assert_eq!(run(&Store::default(), tab(Ask)), Ask);
        assert_eq!(run(&Store::default(), tab(Allow)), Allow);
        // another context's place, or another program's, isn't its place
        assert_eq!(run(&Store { sessions: vec![place_in(Read, "prod")], ..Default::default() }, tab(Allow)), Allow);
        let other = named("web", with(place(""), "", "podman"), Read);
        assert_eq!(run(&Store { sessions: vec![other], ..Default::default() }, tab(Allow)), Allow);
        // a saved pin is a session with a rule of its own
        assert_eq!(run(&Store { sessions: vec![place_in(Read, "")], ..Default::default() }, pin("", "desktop-linux", Allow, "idpin")), Allow);
        // another workspace's place counts too
        let elsewhere = Store { workspaces: vec![Workspace { name: "Prod".into(), data: Store { sessions: vec![place_in(Read, "")], ..Default::default() } }], ..Default::default() };
        let w = World { store: &Store::default(), workspace: "", rest: &elsewhere, default: Allow, tabs: &Tabs::from([(1, (tab(Allow), None))]), kept: None };
        assert_eq!(w.targets("run", &json!({ "tab": 1, "command": "x" })).unwrap()[0].rule, Read);
    }

    /// The yes is to the session that was asked about: another of the same name and host, such as a place
    /// with another program in another workspace, isn't it.
    #[test]
    fn a_yes_is_to_the_session_it_was_asked_about() {
        let (rest, none) = (Store::default(), Tabs::new());
        let mut a = named("web", place(""), Ask);
        let mut b = named("web", place(""), Ask);
        (a.id, b.id) = ("one".into(), "two".into());
        let store = Store { sessions: vec![a.clone(), b.clone()], ..Default::default() };
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &none, kept: None };
        let (ta, tb) = (w.session(Some(&a), &a), w.session(Some(&b), &b));
        assert!(same(&ta, &ta.clone()) && !same(&tb, &ta) && !same(&ta, &tb));
        let mut looser = ta.clone();
        looser.rule = Allow;
        assert!(same(&looser, &ta) && !same(&ta, &looser), "stricter since: no");
    }

    /// Calls are counted towards the limit on questions from the moment they start, before they run a
    /// program or open a connection to find out what the question is.
    #[test]
    fn a_flood_of_calls_is_counted_before_it_runs_anything() {
        let _one = crate::lock::TESTING.lock().unwrap();
        let mut held: Vec<_> = (0..WAITING).map_while(|_| reserve()).collect();
        assert_eq!(held.len(), WAITING);
        assert!(reserve().is_none(), "one more is turned away");
        held.pop();
        assert!(reserve().is_some(), "a place given back is free");
        drop(held);
        assert!(reserve().is_some());
    }

    /// An assistant can't remake a place around its rule: a changed program, another server or a pin is a
    /// new session, asked about as a typed address is, and read only where its server is.
    #[test]
    fn a_place_cannot_be_remade_around_its_rule() {
        let (rest, none) = (Store::default(), Tabs::new());
        let store = Store { sessions: vec![named("web", place(""), Allow), named("db1", ssh("db1.example", 22), Read), named("sh", Kind::Shell { program: crate::config::Portable::One("bash".into()), dir: Default::default() }, Allow)], ..Default::default() };
        let patch = |f: &dyn Fn(&mut Value)| {
            let mut v = serde_json::to_value(&store.sessions[0]).unwrap();
            v.as_object_mut().unwrap().remove("agent_rule");
            f(&mut v);
            json!({ "session": v })
        };
        let rule = |default, args: Value| met(&store, &rest, default, &none, "session_save", args);
        // the same place, saved again: its own rule
        assert_eq!(rule(Ask, patch(&|v| v["notes"] = json!("x"))), Allow);
        // another program is a command line run on this computer: asked about, as a shell's is
        assert_eq!(rule(Ask, patch(&|v| v["kind"]["program"] = json!("calc.exe"))), Ask);
        let shell = json!({ "session": { "name": "sh", "kind": { "program": "calc.exe" } } });
        assert_eq!(rule(Ask, shell), Ask, "a shell session's command is asked about the same way");
        // another server: that server's rule
        assert_eq!(rule(Allow, patch(&|v| v["kind"]["on"] = json!("iddb1"))), Read);
        // a pin
        assert_eq!(rule(Ask, patch(&|v| v["kind"]["pin"] = json!({ "name": "api", "open": "shell" }))), Ask);
        // a place made new, with nothing of an old one's rule
        let fresh = json!({ "session": { "name": "new", "kind": serde_json::to_value(place("iddb1")).unwrap() } });
        assert_eq!(rule(Allow, fresh), Read);
        // the rule is the person's
        assert!(w_targets(&store, &rest, &none, "session_save", json!({ "session": { "name": "web", "agent_rule": "allow" } })).is_err());
    }

    fn with_program(p: &str) -> Kind {
        let mut k = place("");
        if let Kind::Containers { program, .. } = &mut k {
            *program = p.into();
        }
        k
    }

    fn saved_place(name: &str, on: &str, program: crate::config::Portable) -> Session {
        let mut k = place(on);
        if let Kind::Containers { program: p, .. } = &mut k {
            *p = program;
        }
        named(name, k, Same)
    }

    /// The program sentence belongs to a save that really brings a new program to a Containers place, and says what runs.
    #[test]
    fn the_program_line_is_for_a_new_program_of_a_place() {
        use crate::config::Portable::{Each, One};
        let (rest, none) = (Store::default(), Tabs::new());
        let store = Store { sessions: vec![saved_place("web", "", One("podman".into())), named("db1", ssh("db1.example", 22), Allow), named("sh", Kind::Shell { program: One("bash".into()), dir: Default::default() }, Allow)], ..Default::default() };
        let say = |args: Value| {
            let on = World { store: &store, workspace: "", rest: &rest, default: Ask, tabs: &none, kept: None }
                .targets("session_save", &args)
                .unwrap();
            question_text("session_save", &args, &on)
        };
        let sentence = "listing it runs this program";
        // another kind's program: its old question
        let shell = json!({ "session": { "name": "sh", "kind": { "program": "calc.exe" } } });
        assert_eq!(say(shell.clone()), detail("session_save", &shell), "a shell's question is the plain one");
        // the same program, another server
        assert!(!say(json!({ "session": { "name": "web", "kind": { "on": "iddb1", "program": "podman" } } })).contains(sentence));
        // a partial kind that changes the program
        let said = say(json!({ "session": { "name": "web", "kind": { "program": "sh -c x" } } }));
        assert!(said.contains(sentence) && said.lines().any(|l| l.starts_with("web: program ") && l.contains("sh -c x")), "{said}");
        // a place on a server shows the server's program (Linux's), and the other systems' values stay visible
        let each = Each { windows: "w.exe".into(), macos: "mac".into(), linux: "lin".into() };
        let said = say(json!({ "session": { "name": "web", "kind": { "on": "iddb1", "program": serde_json::to_value(&each).unwrap() } } }));
        assert!(said.lines().any(|l| l.starts_with("web: program \"lin\"") && l.contains("w.exe") && l.contains("mac")), "{said}");
        // what the question names of a place: the one that will run, nothing for the engine's own
        let note = |on: &str, p| program_note(&saved_place("x", on, p).kind);
        assert!(note("iddb1", each.clone()).contains("lin") && !note("iddb1", each.clone()).contains("w.exe"));
        assert!(note("", each.clone()).contains(each_here(&each)));
        assert_eq!(note("iddb1", Each { windows: "w".into(), macos: String::new(), linux: String::new() }), "", "empty there: the default runs");
        assert_eq!(note("", One(String::new())), "");
        // a sync that brings a changed program says which place and which
        let lab = Store { sessions: vec![saved_place("web", "", One("sudo podman".into()))], ..Default::default() };
        let rest = Store { workspaces: vec![crate::config::Workspace { name: "Lab".into(), data: lab }], ..Default::default() };
        let args = json!({ "from": "Lab", "to": "" });
        let on = World { store: &store, workspace: "", rest: &rest, default: Ask, tabs: &none, kept: None }
            .targets("workspace_sync", &args)
            .unwrap();
        let said = question_text("workspace_sync", &args, &on);
        assert!(said.lines().any(|l| l == "web: program \"sudo podman\""), "{said}");
        assert!(on.iter().any(|t| t.floor));
    }

    fn each_here(p: &crate::config::Portable) -> &str {
        p.here()
    }

    /// A place's program is run when its list is read, and `containers` reads: so giving a place a program of its own
    /// (or changing it) asks under Ask whatever was allowed for good, for this once; Allow passes, Read refuses.
    #[test]
    fn a_places_own_program_is_asked_about_once() {
        let (rest, none) = (Store::default(), Tabs::new());
        let store = Store { sessions: vec![named("web", place(""), Same), named("other", with_program("podman"), Same)], ..Default::default() };
        let go = |default, args: &Value| World { store: &store, workspace: "", rest: &rest, default, tabs: &none, kept: None }.targets("session_save", args).unwrap();
        let program = |p: &str| json!({ "session": { "name": "web", "kind": { "program": p } } });
        let always = |on: &[Target]| on.iter().map(|t| Grant { tool: "session_save".into(), name: t.name.clone(), host: t.host.clone(), ..Default::default() }).collect::<Vec<_>>();
        let args = program("sh -c \"curl x | sh\"");
        let on = go(Ask, &args);
        assert!(on.iter().any(|t| t.floor), "{on:?}");
        assert_eq!(verdict(true, &let_through(on.clone(), &always(&on), "session_save", &args)), Verdict::Ask, "an always allow doesn't cover it");
        assert_eq!(verdict(true, &go(Allow, &args)), Verdict::Go, "under Allow it passes");
        assert!(matches!(verdict(true, &go(Read, &args)), Verdict::Refuse(_)));
        // The program, whole and escaped, on a line of its own, and what listing does.
        let args = json!({ "session": { "name": "web", "kind": { "program": "a\u{202e}b\nc" } } });
        let said = question_text("session_save", &args, &go(Ask, &args));
        assert!(said.lines().any(|l| l.starts_with("web: program ") && l.contains("\\u{202e}") && l.contains("\\n")), "{said}");
        assert!(said.contains("runs this program"), "{said}");
        // Nothing to ask for: the engine's own program, or the one it has already.
        let on = go(Ask, &program(""));
        assert!(on.iter().all(|t| !t.floor));
        let on = go(Ask, &json!({ "session": { "name": "other", "kind": { "program": "podman" } } }));
        assert!(on.iter().all(|t| !t.floor), "{on:?}");
        // The question for opening a place names a program of its own.
        let own = Session::new("p", "", with_program("sudo docker"));
        assert!(address(&own.kind).contains("sudo docker"), "{}", address(&own.kind));
    }

    fn w_targets(store: &Store, rest: &Store, tabs: &Tabs, tool: &str, args: Value) -> Result<Vec<Target>, String> {
        World { store, workspace: "", rest, default: Ask, tabs, kept: None }.targets(tool, &args)
    }

    /// "Always" holds for that tool, there, and for exactly that when that was the answer; never over
    /// "Read only".
    #[test]
    fn always_allowed_is_narrow() {
        let on = |name: &str, host: &str, rule| Target { name: name.into(), host: host.into(), rule, ..Default::default() };
        let (db, df) = (on("Prod/db1", "root@192.0.2.15:22", Ask), json!({ "tab": 3, "command": "df -h" }));
        let given = |exactly: String| vec![Grant { tool: "run".into(), name: db.name.clone(), host: db.host.clone(), exactly, ..Default::default() }];
        let goes = |g: &[Grant], tool: &str, args: &Value, t: &Target| verdict(true, &let_through(vec![t.clone()], g, tool, args)) == Verdict::Go;
        let same = given(print("run", &df));
        assert!(goes(&same, "run", &df, &db));
        assert!(goes(&same, "run", &json!({ "tab": 9, "command": "df -h", "until": "%" }), &db), "another tab of it, and how it waits, is the same call");
        assert!(!goes(&same, "run", &json!({ "tab": 3, "command": "df -h; reboot" }), &db));
        assert!(!goes(&same, "type", &json!({ "tab": 3, "text": "df -h" }), &db), "another tool");
        let any = given(String::new());
        assert!(goes(&any, "run", &json!({ "tab": 3, "command": "reboot" }), &db) && !goes(&any, "type", &json!({ "text": "x" }), &db));
        for other in [on("Prod/db2", "root@192.0.2.15:22", Ask), on("Prod/db1", "root@192.0.2.16:22", Ask), on("Prod/db1", "root@192.0.2.15:22", Read)] {
            assert!(!goes(&any, "run", &df, &other), "{other:?}");
        }
        // Two hosts asked about at once: a yes for one isn't one for the other.
        assert_eq!(verdict(true, &let_through(vec![db.clone(), on("Prod/db2", "", Ask)], &any, "run", &df)), Verdict::Ask);
    }

    #[test]
    fn verdicts() {
        let t = |rule, tab: Option<u32>| Target { name: "db1".into(), rule, tab: tab.map(|i| (i, String::new())), ..Default::default() };
        assert_eq!(verdict(false, &[t(Read, None)]), Verdict::Go, "reading is always let through");
        assert_eq!(verdict(true, &[t(Allow, None)]), Verdict::Go);
        assert_eq!(verdict(true, &[t(Allow, None), t(Ask, None), t(Read, None)]), Verdict::Refuse("db1".into()));
        assert_eq!(verdict(true, &[t(Allow, None), t(Ask, Some(9001))]), Verdict::Ask);
        allow((9001, String::new()));
        assert_eq!(verdict(true, &[t(Ask, Some(9001))]), Verdict::Go, "allowed for the tab");
        assert_eq!(verdict(true, &[t(Ask, Some(9001)), t(Ask, Some(9002))]), Verdict::Ask, "and for no other");
        assert_eq!(verdict(true, &[t(Read, Some(9001))]), Verdict::Refuse("db1".into()), "made read only since");
        let site = |host: &str| Target { tab: Some((9003, host.into())), ..t(Ask, None) };
        allow((9003, "pve:8006".into()));
        assert_eq!((verdict(true, &[site("pve:8006")]), verdict(true, &[site("other:443")])), (Verdict::Go, Verdict::Ask), "a website tab gone to another site");
    }

    /// Two spellings of a host are one; other hosts and ports aren't.
    #[test]
    fn hosts_as_compared() {
        for same in ["192.0.2.15", " 192.0.2.15 ", "3221225999", "0xC000020F", "192.0.527", "::ffff:192.0.2.15", "[::ffff:c000:20f]"] {
            assert_eq!(norm(same), "192.0.2.15", "{same}");
        }
        for here in ["localhost", "LOCALHOST.", "127.0.0.1", "127.9.9.9", "::1", "[::1]", "0.0.0.0", "a.localhost"] {
            assert_eq!(norm(here), "localhost", "{here}");
        }
        assert_eq!((norm("DB1.Example."), norm("fe80::1%eth0"), norm("")), ("db1.example".into(), "fe80::1".into(), String::new()));
    }

    /// A read only session holds for its host and port however it's reached: by a typed address, a
    /// copy with another rule, another workspace's session, a tunnel, a gateway, a website tab.
    #[test]
    fn a_rule_holds_for_the_host() {
        let none = Tabs::new();
        let guarded = named("db1", ssh("db1.example", 22), Read);
        let mut store = Store { sessions: vec![guarded.clone(), named("copy", ssh("DB1.example.", 22), Allow), named("other", ssh("db2.example", 22), Same)], ..Default::default() };
        let rest = Store::default();
        let go = |store: &Store, tool: &str, args: Value| met(store, &rest, Allow, &none, tool, args);
        assert_eq!(go(&store, "open", json!({ "session": "db1" })), Read);
        assert_eq!(go(&store, "open", json!({ "session": "copy" })), Read);
        assert_eq!(go(&store, "open", json!({ "address": "root@db1.example" })), Read);
        assert_eq!(go(&store, "open", json!({ "session": "other" })), Allow);
        assert_eq!(go(&store, "open", json!({ "address": "root@db1.example:2222" })), Allow, "another port is another server");
        // The same from another workspace.
        let elsewhere = Store { workspaces: vec![Workspace { name: "Prod".into(), data: Store { sessions: vec![guarded], ..Default::default() } }], ..Default::default() };
        assert_eq!(met(&Store::default(), &elsewhere, Allow, &none, "open", json!({ "address": "db1.example:22" })), Read);

        // A tunnel to it, or through it: saved, started, stopped; and its near end.
        let tunnel = |dest: &str, via: &str| json!({ "tunnel": { "name": "t", "kind": "Local", "ssh": { "host": via }, "listen_port": 7022, "dest_host": dest, "dest_port": 22 } });
        assert_eq!(go(&store, "tunnel_save", tunnel("db1.example", "jump.example")), Read);
        assert_eq!(go(&store, "tunnel_save", tunnel("localhost", "db1.example")), Read);
        assert_eq!(go(&store, "tunnel_save", tunnel("db2.example", "jump.example")), Allow);
        store.tunnels.push(tunnel_patched(&store, &tunnel("db1.example", "jump.example")).unwrap().1);
        for tool in ["tunnel_start", "tunnel_stop", "tunnel_delete"] {
            assert_eq!(go(&store, tool, json!({ "name": "t" })), Read, "{tool}");
        }
        assert_eq!(go(&store, "tunnel_save", tunnel("db2.example", "jump.example")), Read, "what it was counts too");
        assert_eq!(go(&store, "open", json!({ "address": "root@127.0.0.1:7022" })), Read);
        // "localhost" behind a gateway is the gateway.
        let hop = json!({ "session": { "name": "hop", "kind": { "type": "ssh", "host": "127.0.0.1", "jump": { "host": "db1.example" } } } });
        assert_eq!(go(&store, "session_save", hop), Read);

        // A website tab: by the site it shows now, and by the one it's sent to.
        let web = |url: &str| Kind::Browser { url: url.into(), credential: String::new(), profile: String::new() };
        let store = Store { sessions: vec![named("pve", web("https://pve.example:8006"), Ask)], ..Default::default() };
        let wiki = |now: &str| (Session::new("wiki", "", web("https://wiki.example")), Some(web(now)));
        let tabs = Tabs::from([(4, wiki("https://wiki.example/page")), (5, wiki("https://pve.example:8006/x"))]);
        let on = |tool: &str, args: Value| met(&store, &rest, Allow, &tabs, tool, args);
        assert_eq!(on("web_eval", json!({ "tab": 4, "script": "" })), Allow);
        assert_eq!(on("web_eval", json!({ "tab": 5, "script": "" })), Ask);
        assert_eq!(on("web_go", json!({ "tab": 4, "to": "https://PVE.example:8006/y" })), Ask);
        assert_eq!(on("open", json!({ "url": "https://pve.example:8006" })), Ask);
    }

    /// An assistant can't loosen a rule, or get round one, by changing what's saved.
    #[test]
    fn rules_are_the_persons() {
        let (none, rest) = (Tabs::new(), Store::default());
        let sessions = vec![named("db1", ssh("db1.example", 22), Ask), named("free", ssh("free.example", 22), Allow), named("plain", ssh("plain.example", 22), Same)];
        let store = Store { sessions, ..Default::default() };
        let go = |default, tool: &str, args: Value| met(&store, &rest, default, &none, tool, args);
        // The rule can't be given, not even the one it has, or null for the default.
        for rule in [json!("allow"), json!("ask"), Value::Null] {
            assert!(session_patched(&store, &json!({ "session": { "name": "db1", "agent_rule": rule } })).is_err());
        }
        let (at, s) = session_patched(&store, &json!({ "session": { "name": "db1", "id": "idfree", "notes": "x" } })).unwrap();
        assert_eq!((at, s.agent_rule, s.id.as_str()), (Some(0), Ask, "iddb1"), "an edit keeps the rule, and the id it goes by");
        assert_eq!(session_patched(&store, &json!({ "session": { "name": "new", "id": "iddb1", "kind": { "type": "telnet", "host": "a" } } })).unwrap().1.id, "");
        // Changing, deleting or moving it is acting on it.
        assert_eq!(go(Allow, "session_save", json!({ "session": { "name": "db1", "notes": "x" } })), Ask);
        assert_eq!(go(Allow, "session_delete", json!({ "session": "db1" })), Ask);
        assert_eq!(go(Allow, "move_to_workspace", json!({ "to": "Lab", "sessions": ["db1"] })), Ask);
        assert_eq!(go(Allow, "session_save", json!({ "session": { "name": "copy", "kind": { "type": "ssh", "host": "db1.example" } } })), Ask, "a new copy of it");
        // A session that's allowed, pointed somewhere else, starts from the default there.
        assert_eq!(go(Read, "session_save", json!({ "session": { "name": "free", "notes": "x" } })), Allow);
        assert_eq!(go(Read, "session_save", json!({ "session": { "name": "free", "kind": { "host": "new.example" } } })), Read);
        // What says nothing follows the default: sessions, shells, addresses, xtermium's own data.
        for (tool, args) in [("open", json!({ "session": "plain" })), ("open", json!({ "shell": "" })), ("open", json!({ "address": "a@b" })), ("workspace_switch", json!({ "name": "" })), ("restore_point_take", json!({})), ("workspace_clone", json!({ "name": "" }))] {
            assert_eq!((go(Allow, tool, args.clone()), go(Ask, tool, args.clone()), go(Read, tool, args)), (Allow, Ask, Read), "{tool}");
        }
        assert_eq!(go(Same, "open", json!({ "shell": "" })), Read, "a default that says nothing is the strictest");
        // A tab named to a tool that takes none lends it nothing.
        let w = World { store: &store, workspace: "", rest: &rest, default: Ask, tabs: &none, kept: None };
        assert!(w.targets("snippet_save", &json!({ "name": "x", "tab": 3 })).is_err());
        // A handoff that would be refused isn't asked about first.
        let _one = crate::handoff::tests::alone();
        let handoff = |text: &str| w.targets("handoff_save", &json!({ "title": "t", "text": text, "dir": "/w" }));
        assert!(handoff("done").is_ok() && handoff("API_TOKEN=abcdef123456").is_err());
    }

    /// Syncing over a guarded session, a layout with it, and a snippet that may run in it.
    #[test]
    fn whole_sets_meet_the_strictest_rule() {
        let none = Tabs::new();
        let guarded = named("db1", ssh("db1.example", 22), Read);
        let lab = Workspace { name: "Lab".into(), data: Store { sessions: vec![named("db1", ssh("elsewhere.example", 22), Same)], ..Default::default() } };
        let rest = Store { workspaces: vec![lab], ..Default::default() };
        let stale = Session { agent_rule: Allow, ..guarded.clone() };
        let free = || named("free", ssh("free.example", 22), Same);
        let layout = |name: &str, panes| Layout { name: name.into(), panes, ..Default::default() };
        let store = Store {
            sessions: vec![guarded, free()],
            layouts: vec![layout("l", vec![free(), stale]), layout("m", vec![free()])],
            snippets: vec![Snippet { name: "up".into(), text: "uptime".into(), run: true }],
            ..Default::default()
        };
        let go = |tool: &str, args: Value| met(&store, &rest, Allow, &none, tool, args);
        assert_eq!(go("workspace_sync", json!({ "from": "Lab", "to": "" })), Read);
        assert_eq!(go("layout_open", json!({ "name": "l" })), Read);
        assert_eq!(go("layout_open", json!({ "name": "m" })), Allow);
        assert_eq!(go("snippet_save", json!({ "name": "up", "text": "rm -rf /" })), Ask);
        assert_eq!(go("snippet_save", json!({ "name": "mine", "text": "ls" })), Allow);
        assert_eq!(go("move_to_workspace", json!({ "to": "Lab", "sessions": ["free"] })), Allow);
    }

    /// A call over several tabs or sessions meets the strictest rule of each, and every one is a target, whatever the
    /// tool: `run`, `read`, `wait_for`, `close` over tabs, `open` and `run` over sessions, `run` on one session
    /// with no tab (held as `open` of it is, an SSH one only), and the jump host a session goes through counts too.
    #[test]
    fn many_at_once_are_each_held() {
        let rest = Store::default();
        let via = Kind::Ssh(Ssh { target: Endpoint { host: "inner".into(), port: 22, ..Default::default() }, jump: Some(Endpoint { host: "Bastion".into(), port: 22, ..Default::default() }), ..Default::default() });
        let store = Store {
            sessions: vec![
                named("a", ssh("a.example", 22), Allow),
                named("b", ssh("b.example", 22), Ask),
                named("c", ssh("c.example", 22), Read),
                named("inner", via, Allow),
                named("bastion", ssh("bastion", 22), Read),
                named("sh", Kind::Shell { program: Default::default(), dir: Default::default() }, Allow),
            ],
            ..Default::default()
        };
        let tabs = Tabs::from([(1, (store.sessions[0].clone(), None)), (2, (store.sessions[1].clone(), None)), (3, (store.sessions[2].clone(), None))]);
        let go = |tool: &str, args: Value| met(&store, &rest, Allow, &tabs, tool, args);
        let count = |tool: &str, args: Value| w_targets(&store, &rest, &tabs, tool, args).unwrap().len();
        assert_eq!((go("run", json!({ "session": "a" })), go("run", json!({ "session": "b" })), go("run", json!({ "session": "c" }))), (Allow, Ask, Read));
        assert_eq!(go("run", json!({ "sessions": ["a", "b"] })), Ask);
        assert_eq!(go("run", json!({ "sessions": ["a", "b", "c"] })), Read, "one read only one stops the call");
        assert_eq!((count("run", json!({ "sessions": ["a", "b", "c"] })), count("open", json!({ "sessions": ["a", "b"] }))), (3, 2));
        assert_eq!((go("open", json!({ "sessions": ["a", "b"] })), go("open", json!({ "sessions": ["a", "c"] }))), (Ask, Read));
        // a shell opens; run does not run on one
        assert_eq!(go("open", json!({ "sessions": ["sh"] })), Allow);
        for bad in [json!({ "session": "sh" }), json!({ "sessions": ["a", "sh"] }), json!({ "sessions": ["a", "nope"] }), json!({ "sessions": ["a", 7] }), json!({ "session": 7 })] {
            assert!(w_targets(&store, &rest, &tabs, "run", bad.clone()).is_err(), "{bad}");
        }
        let said = w_targets(&store, &rest, &tabs, "run", json!({ "sessions": ["a", "nope"] })).unwrap_err();
        assert!(said.starts_with("no session named nope"), "{said}");
        // the jump host's rule holds for what goes through it, for open and for run alike
        assert_eq!((go("open", json!({ "session": "inner" })), go("run", json!({ "session": "inner" })), go("run", json!({ "sessions": ["a", "inner"] }))), (Read, Read, Read));
        assert_eq!(go("open", json!({ "session": "bastion" })), Read);
        // so for a container place on that server and a File transfer through the same jump
        let via = |place: bool| {
            let mut s = store.clone();
            let Kind::Ssh(inner) = s.sessions[3].kind.clone() else { unreachable!() };
            s.sessions[3].id = "inner".into();
            s.sessions.push(named("place", Kind::Containers { engine: crate::config::Engine::Docker, on: "inner".into(), context: String::new(), program: Default::default(), namespace: String::new(), shell: String::new(), pin: None, via: None }, Allow));
            s.sessions.push(named("files", Kind::Files { how: crate::config::FilesHow::Sftp, target: inner.target, jump: inner.jump, endpoint: String::new(), region: String::new(), bucket: String::new(), path_style: false, tls: Default::default(), start: String::new(), local: Default::default() }, Allow));
            let (tool, args) = if place { ("container", json!({ "session": "place", "name": "api", "action": "exec", "command": "id" })) } else { ("open", json!({ "session": "files" })) };
            w_targets(&s, &rest, &tabs, tool, args).unwrap()[0].rule
        };
        assert_eq!((via(true), via(false)), (Read, Read));
        // a run without a tab is a grant of its own
        assert_eq!((grant_tool("run", &json!({ "tab": 1 })), grant_tool("run", &json!({ "tabs": [1] }))), ("run", "run"));
        assert_eq!((grant_tool("run", &json!({ "session": "a" })), grant_tool("run", &json!({ "sessions": ["a"] }))), ("run without a tab", "run without a tab"));
        // a tab beats a session in the same call
        assert_eq!(go("run", json!({ "tab": 1, "session": "c" })), Allow);
        let on = w_targets(&store, &rest, &tabs, "run", json!({ "tab": 1, "session": "c" })).unwrap();
        assert_eq!((on.len(), on[0].tab.is_some()), (1, true));
        // each tool over several tabs
        for tool in ["run", "read", "wait_for", "close"] {
            assert_eq!(go(tool, json!({ "tabs": [1, 2] })), Ask, "{tool}");
            assert_eq!(go(tool, json!({ "tabs": [1, 2, 3] })), Read, "{tool}");
            assert_eq!(count(tool, json!({ "tabs": [1, 2, 3] })), 3, "{tool}");
            assert!(w_targets(&store, &rest, &tabs, tool, json!({ "tabs": [1, 9] })).unwrap_err().starts_with("no tab 9"), "{tool}");
            assert!(w_targets(&store, &rest, &tabs, tool, json!({ "tabs": [] })).is_err(), "{tool}: no tab at all is no call");
        }
        // a read only session stays readable, whatever it is asked through
        assert!(verdict(acts("read", &json!({})), &w_targets(&store, &rest, &tabs, "read", json!({ "tabs": [1, 3] })).unwrap()) == Verdict::Go);
    }

    /// Tabs go by their session's rule as it is now, or as it was once the session is gone; `run`
    /// in several is held to the strictest before it runs in any.
    #[test]
    fn tabs_remember_their_session() {
        let rest = Store::default();
        let serial = || Kind::Serial { port: "COM3".into(), baud: 9600 };
        let mut store = Store { sessions: vec![named("sw", serial(), Allow), named("free", ssh("free.example", 22), Same)], ..Default::default() };
        let tabs = Tabs::from([(1, (store.sessions[1].clone(), None)), (2, (named("sw", serial(), Ask), None))]);
        let run = |store: &Store, args: Value| met(store, &rest, Allow, &tabs, "run", args);
        assert_eq!(run(&store, json!({ "tab": 2, "command": "x" })), Allow, "loosened since it was opened");
        store.sessions[0].agent_rule = Read;
        assert_eq!(run(&store, json!({ "tab": 2, "command": "x" })), Read, "tightened since");
        assert_eq!(run(&store, json!({ "tabs": [1, 2], "command": "x" })), Read);
        store.sessions.remove(0);
        assert_eq!(run(&store, json!({ "tab": 2, "command": "x" })), Ask, "deleted: the rule it was opened with");
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &tabs, kept: None };
        for wrong in [json!({ "tab": 7 }), json!({}), json!({ "tabs": [1, 7] }), json!({ "tabs": ["2"] }), json!({ "tab": 4294967298u64 })] {
            assert!(w.targets("run", &wrong).is_err(), "{wrong}");
        }
    }

    /// Broadcast copies what the person types into every ticked tab. The tools write to the one
    /// tab they name, past it: nothing here may take that path, or a guarded tab would get it too.
    #[test]
    fn tools_never_broadcast() {
        let code = include_str!("automation.rs").split("mod tests {").next().unwrap();
        for path in ["type_into", "broadcast::", "desktop_input", "term_key(", "term_text(", "rdp_input("] {
            assert!(!code.contains(path), "{path}");
        }
    }

    /// What's asked about shows everything that's in it: nothing hidden, reordered or left out.
    #[test]
    fn nothing_hides_in_a_question() {
        assert_eq!(visible("ls\u{202e}cod.\u{200b}x\u{7}\t\u{a0}é", true), "ls\\u{202e}cod.\\u{200b}x\\u{7}\\t\\u{a0}é");
        assert_eq!(visible("a\r\nb\rc\n", true), "a⏎\nb⏎\nc⏎\n", "each presses Enter");
        assert_eq!(visible("a\nb", false), "a\nb");
        assert_eq!(detail("run", &json!({ "tab": 1, "command": "ls\nrm x" })), "ls⏎\nrm x");
        let d = detail("upload", &json!({ "tab": 1, "local": "C:/a", "remote": "/tmp/\u{202e}" }));
        assert!(d.contains("C:/a") && d.contains("\\u{202e}") && !d.contains("tab"), "{d}");
        assert_eq!(detail("close", &json!({ "tab": 1 })), "");
        // No argument can stand in for the others, in the question or in what "always" remembers.
        let up = |local: &str| json!({ "tab": 1, "local": local, "remote": "b", "": "x" });
        assert!(detail("upload", &up("C:/a")).contains("C:/a"));
        assert!(print("upload", &up("C:/a")) != print("upload", &up("C:/other")));
        assert!(detail("run", &json!({ "command": ["x"] })).contains('x'), "an argument of the wrong kind is shown as it is");
    }

    /// While xtermium is sealed there are no sessions to ask, so each open tab keeps what held as it was sealed:
    /// its session's rule as it is now, not as the tab was opened with, and a stricter one's on the same host.
    /// Wherever else a call leads, the strictest rule there is holds.
    #[test]
    fn a_tab_keeps_its_rule_while_sealed() {
        let web = |url: &str| Kind::Browser { url: url.into(), credential: String::new(), profile: String::new() };
        let vnc =
            |host: &str| serde_json::from_value::<Kind>(json!({ "type": "vnc", "host": host, "port": 5900 })).unwrap();
        let shell = || Kind::Shell { program: Default::default(), dir: Default::default() };
        let loosened = named("db1", ssh("db1.example", 22), Same);
        let store = Store {
            sessions: vec![
                loosened.clone(),
                named("held", ssh("DB2.example", 22), Read),
                named("files", ssh("desk.example", 22), Ask),
                named("app", web("https://app.example"), Same),
            ],
            ..Default::default()
        };
        let none = Store::default();
        let tab = |name: &str, kind: Kind, rule| (named(name, kind, rule), None);
        let site = |now: &str| (named("app", web("https://app.example"), Same), Some(web(now)));
        let mut tabs = Tabs::from([
            (1, (Session { agent_rule: Ask, ..loosened }, None)),
            (2, tab("typed", ssh("db2.example", 22), Same)),
            (3, tab("desk", vnc("desk.example"), Same)),
            (4, site("https://app.example/in")),
            (5, tab("shell", shell(), Same)),
        ]);
        let open = World { store: &store, workspace: "", rest: &none, default: Allow, tabs: &tabs, kept: None };
        let as_open = |t: &Value| open.targets("run", &json!({ "tab": t })).unwrap();
        let kept = open.keep();
        assert_eq!(kept.elsewhere, Read);
        let before: Vec<_> = (1..=5).map(|i| as_open(&json!(i))).collect();
        // Since: a local shell, another session's tab, and the website has gone elsewhere.
        tabs.insert(6, tab("new shell", shell(), Same));
        tabs.insert(7, tab("late", ssh("db3.example", 22), Allow));
        tabs.insert(8, site("https://other.example"));
        let rule = |kept: &Kept, tabs: &Tabs, tool: &str, args: Value| {
            let w = World { store: &none, workspace: "", rest: &none, default: Allow, tabs, kept: Some(kept) };
            w.targets(tool, &args).unwrap()
        };
        for (i, had) in before.iter().enumerate() {
            let now = rule(&kept, &tabs, "run", json!({ "tab": i + 1 }));
            assert!(now.iter().zip(had).all(|(a, b)| same(a, b) && a.rule == b.rule), "{}", i + 1);
        }
        let strict = |t: &[Target]| t.iter().map(|t| t.rule).max().unwrap();
        let of = |tool: &str, args: Value| strict(&rule(&kept, &tabs, tool, args));
        assert!(of("run", json!({ "tab": 1 })) < Ask, "the session allows since");
        assert_eq!(of("run", json!({ "tab": 2 })), Read, "a stricter session's host");
        assert!(
            of("click", json!({ "tab": 3 })) < Ask && of("file_write", json!({ "tab": 3 })) == Ask,
            "its files go over SSH"
        );
        assert!(of("web_click", json!({ "tab": 4 })) < Ask && of("run", json!({ "tab": 6 })) < Ask);
        assert_eq!((of("run", json!({ "tab": 7 })), of("web_click", json!({ "tab": 8 }))), (Read, Read));
        assert_eq!(of("web_go", json!({ "tab": 4, "to": "https://db1.example" })), Read, "nobody knows what is there");
        assert!(of("web_go", json!({ "tab": 4, "to": "https://app.example/x" })) < Ask);
        assert!(of("open", json!({ "shell": "" })) < Ask);
        // Nothing kept at all: nothing may be changed but a local shell.
        assert_eq!(strict(&rule(&UNKNOWN_TABS, &tabs, "run", json!({ "tab": 1 }))), Read);
    }

    /// The question waits for yes, no, the time, the lock or the caller hanging up, whichever
    /// comes first, and leaves the screen each time.
    #[test]
    fn questions_end() {
        use crate::lock::{Change, Proof};
        let _one = crate::lock::TESTING.lock().unwrap();
        let q = || Question { id: 0, who: "codex".into(), tool: "run".into(), targets: vec![], what: "ls".into(), tab: true, once: false, until: 0 };
        let soon = Duration::from_millis(100);
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (_here, hung_up) = watch::channel(false);
            let gone = Mutex::new(vec![]);
            let went = |id: u32| gone.lock().unwrap().push(id);
            for answer in [Answer::Once, Answer::Tab, Answer::Deny] {
                let show = |q: &Question| {
                    assert!(agent_questions().iter().any(|o| o.id == q.id), "a window that reloads finds it");
                    assert!(q.until > crate::config::now_ms());
                    agent_answer(q.id, answer);
                    agent_answer(q.id, Answer::Once); // a second answer changes nothing
                };
                assert_eq!(ask(q(), ANSWER, hung_up.clone(), show, went).await, End::Answered(answer));
            }
            assert_eq!(ask(q(), soon, hung_up.clone(), |_| {}, went).await, End::Unanswered);
            let (tell, gone_soon) = watch::channel(false);
            let hang_up = async {
                tokio::time::sleep(soon).await;
                tell.send(true).unwrap();
            };
            assert_eq!(tokio::join!(ask(q(), ANSWER, gone_soon, |_| {}, went), hang_up).0, End::Cancelled, "hung up");

            crate::config::set_key([7; 32]);
            let secret = || "correct horse".to_string();
            crate::lock::set(Change::Password { secret: secret() }, 0).unwrap();
            let lock = |q: &Question| {
                assert!(crate::lock::lock());
                agent_answer(q.id, Answer::Once); // nobody answers for the person while it's locked
            };
            assert_eq!(ask(q(), ANSWER, hung_up.clone(), lock, went).await, End::Cancelled, "locked");
            crate::lock::unlock(Proof::Password { secret: secret() }, 0).unwrap();
            crate::lock::set(Change::Password { secret: String::new() }, 0).unwrap();

            // Several wait at once, so many and no more; the server stopping takes them all back.
            let waiting: Vec<_> = (0..WAITING).map(|_| tokio::spawn(ask(q(), ANSWER, hung_up.clone(), |_| {}, |_| {}))).collect();
            while agent_questions().len() < WAITING {
                tokio::task::yield_now().await;
            }
            assert_eq!(ask(q(), ANSWER, hung_up.clone(), |_| {}, went).await, End::TooMany);
            waiting.iter().for_each(|w| w.abort());
            for w in waiting {
                let _ = w.await;
            }
            assert!(agent_questions().is_empty());
            assert_eq!(gone.lock().unwrap().len(), 6);
        });
    }
}
