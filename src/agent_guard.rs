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
use crate::config::{AgentRule, Endpoint, Kind, Session, Store, Tunnel, TunnelKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{oneshot, watch};

/// How long a question waits for an answer; then it's a no.
const ANSWER: Duration = Duration::from_secs(120);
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
        let new_picture = |p: &str| p.to_ascii_lowercase().ends_with(".png") && !p.starts_with(r"\\") && !p.starts_with("//") && !std::path::Path::new(p).exists();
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
}

/// A host and port as compared: `norm`alised.
type Place = (String, u16);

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
        Kind::Agent { .. } => String::new(),
    }
}

/// "Prod/db1".
fn full_name(s: &Session) -> String {
    if s.folder.is_empty() { s.name.clone() } else { format!("{}/{}", s.folder, s.name) }
}

/// Where a tunnel leads: for the machine its SSH server is, "localhost" there is that server.
fn far_end(t: &Tunnel) -> Option<Place> {
    let host = norm(&t.dest_host);
    let there = host == "localhost" && t.kind == TunnelKind::Local;
    (t.kind != TunnelKind::Dynamic && !host.is_empty()).then(|| (if there { norm(&t.ssh.host) } else { host }, t.dest_port))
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
}

impl World<'_> {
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

    /// The rule for `own` (a saved session, or a tab's copy of one) reaching `places`: its own, else
    /// the default, or a stricter one set on any saved session that reaches the same.
    fn rule(&self, own: Option<&Session>, places: &[Place]) -> AgentRule {
        // The saved session as it is now, so a change holds from the next call; a tab whose session
        // was deleted keeps the rule it was opened with.
        let own = own.map_or(AgentRule::Default, |s| self.saved().find(|x| !s.id.is_empty() && x.id == s.id).map_or(s.agent_rule, |x| x.agent_rule));
        let default = if self.default == AgentRule::Default { AgentRule::Read } else { self.default };
        let own = if own == AgentRule::Default { default } else { own };
        self.saved()
            .filter(|s| s.agent_rule > own && s.agent_rule != AgentRule::Default)
            .filter(|s| self.places(&s.kind).iter().any(|p| places.contains(p)))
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
        Target { name: full_name(s), host: address(&s.kind), rule: self.rule(own, &self.places(&s.kind)), tab: None }
    }

    fn tab(&self, tool: &str, id: Option<&Value>) -> Result<Target, String> {
        let id = crate::automation::tab_id(id)?;
        let (s, now) = self.tabs.get(&id).ok_or_else(|| format!("no tab {id}"))?;
        let mut places = self.places(&s.kind);
        // A website tab: the site it shows now as well, wherever it was opened.
        let shown = now.as_ref().map(|k| (address(k), self.places(k)));
        places.extend(shown.iter().flat_map(|(_, p)| p.clone()));
        // A VNC tab's files go over SSH to the same host.
        if let (Kind::Vnc { host, .. }, "upload" | "download" | "file_read" | "file_write" | "file_manage") = (&s.kind, tool) {
            places.push((norm(host), 22));
        }
        let host = shown.map_or_else(|| address(&s.kind), |(a, _)| a);
        let page = if now.is_some() { host.clone() } else { String::new() };
        Ok(Target { name: full_name(s), host, rule: self.rule(Some(s), &places), tab: Some((id, page)) })
    }

    /// A tunnel acts on the SSH server it goes through, and leads to its other end.
    fn tunnel(&self, t: &Tunnel) -> Target {
        let mut places = self.places(&Kind::Ssh(crate::config::Ssh { target: t.ssh.clone(), ..Default::default() }));
        places.extend(far_end(t));
        let to = if t.kind == TunnelKind::Dynamic { String::new() } else { format!(" → {}:{}", t.dest_host, t.dest_port) };
        Target { name: t.name.clone(), host: format!("{}{to}", t.ssh.label()), rule: self.rule(None, &places), tab: None }
    }

    /// Everything a call works on. The same functions the tools use find it (`find_session`,
    /// `asked_session`…), so what is checked is what runs. Wrong arguments end the call here, before
    /// anyone is asked.
    pub fn targets(&self, tool: &str, args: &Value) -> Result<Vec<Target>, String> {
        let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
        let agent = |s: &&Session| !matches!(s.kind, Kind::Agent { .. });
        let tunnel = |name: &str| self.store.tunnels.iter().find(|t| t.name == name);
        let mut on = match tool {
            "run" | "panes" if args.get("tabs").is_some_and(Value::is_array) => args["tabs"].as_array().into_iter().flatten().map(|t| self.tab(tool, Some(t))).collect::<Result<_, _>>()?,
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
            "session_save" => {
                let (at, new) = session_patched(self.store, args)?;
                let old = at.map(|i| &self.store.sessions[i]);
                let mut on: Vec<Target> = old.map(|s| self.session(Some(s), s)).into_iter().collect();
                // Pointed somewhere else, it's a new session: "Allow" was said of where it went before.
                if old.is_none_or(|s| s.kind != new.kind) {
                    on.push(self.session(None, &new));
                }
                on
            }
            "session_delete" => {
                let s = &self.store.sessions[find_session(self.store, text("session"))?];
                vec![self.session(Some(s), s)]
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
                let changed = to.iter().filter(agent).filter_map(|s| twin(s).map(|f| [self.session(Some(s), s), self.session(Some(f), f)])).flatten();
                changed.chain([self.itself()]).collect()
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

/// Characters that don't show, or that show something else than what is there: bidirectional
/// controls, zero-width ones, tags, and spaces that aren't a space.
fn hidden(c: char) -> bool {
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
    let only = match tool {
        "run" => "command",
        "type" => "text",
        "key" => "keys",
        "web_eval" => "script",
        "web_go" => "to",
        _ => "",
    };
    if let Some(text) = args.get(only).and_then(Value::as_str) {
        return visible(text, matches!(tool, "run" | "type"));
    }
    let mut args = args.clone();
    if let Some(a) = args.as_object_mut() {
        a.remove("tab");
    }
    if args.as_object().is_none_or(|a| a.is_empty()) { String::new() } else { visible(&serde_json::to_string_pretty(&args).unwrap_or_default(), false) }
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

/// Whether one of `grants` lets `tool` do this on `t`.
fn granted(grants: &[Grant], tool: &str, args: &Value, t: &Target) -> bool {
    let here = |g: &&Grant| g.tool == tool && g.name == t.name && g.host == t.host;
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
            tool: tool.into(),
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
    for t in on.iter_mut().filter(|t| t.rule == AgentRule::Ask) {
        if granted(grants, tool, args, t) {
            t.rule = AgentRule::Allow;
        }
    }
    on
}

/// What `tool` would work on now, and what the rules say of it.
fn look(handle: &AppHandle, tool: &str, args: &Value) -> Result<(Vec<Target>, Verdict), String> {
    let app = handle.state::<crate::App>();
    let mut tabs = HashMap::new();
    let named = args.get("tab").into_iter().chain(args.get("tabs").and_then(Value::as_array).into_iter().flatten());
    for id in named.filter_map(|v| crate::automation::tab_id(Some(v)).ok()) {
        let session = match app.tabs.lock().unwrap().get(&id) {
            Some(crate::Tab::Term(t)) => Some(t.session.clone()),
            Some(crate::Tab::Rdp(t)) => Some(t.session.clone()),
            Some(crate::Tab::Vnc(t)) => Some(t.session.clone()),
            None => None,
        };
        // A website's address is asked of its view: no lock is held meanwhile.
        match session {
            Some(s) if matches!(s.kind, Kind::Agent { .. }) => {} // agents' tabs don't exist here
            Some(s) => drop(tabs.insert(id, (s, None))),
            None => drop(crate::web::opened_as(handle, id).map(|t| tabs.insert(id, t))),
        }
    }
    let (default, grants) = {
        let s = app.settings.lock().unwrap();
        (s.agent_rule, s.agent_grants.clone())
    };
    let store = app.store.lock().unwrap();
    let rest = app.rest.lock().unwrap();
    let on = World { store: &store, workspace: &crate::config::workspace(), rest: &rest, default, tabs: &tabs }.targets(tool, args)?;
    let on = let_through(on, &grants, tool, args);
    let v = verdict(acts(tool, args), &on);
    Ok((on, v))
}

/// Lets a call through, refuses it, or asks the person first and waits for the answer; `on` gets
/// what it works on, for the log. True: the person allowed it for the tab, not just this once.
pub async fn check(handle: &AppHandle, caller: &Caller, tool: &str, args: &Value, on: &mut Vec<Target>) -> Result<bool, Stopped> {
    let failed = |e: String| ("failed", e);
    let (targets, verdict) = look(handle, tool, args).map_err(failed)?;
    on.clone_from(&targets);
    let refuse = |name: String| {
        let why = format!("{name} is read only for assistants and scripts: the person who runs this xtermium said so. You can look, not use {tool}. Don't look for another way: ask them.");
        Err(("refused", why))
    };
    match verdict {
        Verdict::Go => return Ok(false),
        Verdict::Refuse(name) => return refuse(name),
        Verdict::Ask if !crate::automation::known(tool) => return Err(failed(format!("no tool named {tool}"))),
        Verdict::Ask => {}
    }
    let opens = matches!(tool, "open" | "reconnect");
    let asked: Vec<Target> = targets.iter().filter(|t| t.rule == AgentRule::Ask && !allowed(t)).cloned().collect();
    let q = Question { id: 0, who: caller.who.clone(), tool: tool.into(), tab: opens || asked.iter().all(|t| t.tab.is_some()), targets: targets.clone(), what: detail(tool, args), until: 0 };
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
        End::Cancelled if crate::lock::is_locked() => return Err(("cancelled", crate::automation::LOCKED.into())),
        End::Cancelled => return Err(("cancelled", "The question was taken back before it was answered.".into())),
        End::TooMany => return Err(("refused", "Too many questions are waiting for an answer already. Wait for those first.".into())),
    };
    // The yes was to what the question showed: if a name or a tab leads elsewhere by now, or is
    // read only, it doesn't hold.
    let same = |a: &Target, b: &Target| (&a.name, &a.host, &a.tab) == (&b.name, &b.host, &b.tab) && a.rule <= b.rule;
    match look(handle, tool, args).map_err(failed)? {
        (_, Verdict::Refuse(name)) => return refuse(name),
        (now, _) if now.len() != targets.len() || !now.iter().zip(&targets).all(|(a, b)| same(a, b)) => return Err(("cancelled", "What this would work on changed while the person was asked. Look again before you try again.".into())),
        _ => {}
    }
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
    if let Some(id) = result.get("tab")
        && let Ok((now, _)) = look(handle, "close", &json!({ "tab": id }))
    {
        // The site as the question had it: a website tab may still be on its way there.
        let page = |t: Target| t.tab.map(|(id, page)| (id, if page.is_empty() { page } else { on[0].host.clone() }));
        now.into_iter().filter_map(page).for_each(allow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{READ_ONLY, tools};
    use crate::config::{Layout, Snippet, Ssh, Workspace};
    use AgentRule::{Allow, Ask, Default as Same, Read};

    type Tabs = HashMap<u32, (Session, Option<Kind>)>;

    fn ssh(host: &str, port: u16) -> Kind {
        Kind::Ssh(Ssh { target: Endpoint { host: host.into(), port, ..Default::default() }, ..Default::default() })
    }

    fn named(name: &str, kind: Kind, rule: AgentRule) -> Session {
        Session { id: format!("id{name}"), agent_rule: rule, ..Session::new(name, "", kind) }
    }

    /// The strictest rule a call meets.
    fn met(store: &Store, rest: &Store, default: AgentRule, tabs: &Tabs, tool: &str, args: Value) -> AgentRule {
        let on = World { store, workspace: "", rest, default, tabs }.targets(tool, &args).unwrap_or_else(|e| panic!("{tool} {args}: {e}"));
        on.iter().map(|t| t.rule).max().unwrap()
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
        assert!(ACTING.iter().all(|t| said.contains(t)) && said.len() == ACTING.len(), "api.ts AGENT_DOES has every tool in ACTING");
        for t in ["run", "web_eval", "open", "download", "scroll"] {
            assert!(acts(t, &json!({})));
        }
        let save = |p: &str| acts("screenshot", &json!({ "save": p }));
        assert!(!save("C:/nowhere/new.png") && save("C:/nowhere/.bashrc") && save(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/logo.png")));
        assert!(acts("screenshot", &json!({ "save": 5 })));
        assert!(save(r"\\\\host\\share\\new.png") && save("//host/share/new.png"));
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
        let w = World { store: &store, workspace: "", rest: &rest, default: Ask, tabs: &none };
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
        let w = World { store: &store, workspace: "", rest: &rest, default: Allow, tabs: &tabs };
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
        assert!(detail("run", &json!({ "command": ["x"] })).contains('x'), "an argument of the wrong kind is shown as it is");
    }

    /// The question waits for yes, no, the time, the lock or the caller hanging up, whichever
    /// comes first, and leaves the screen each time.
    #[test]
    fn questions_end() {
        use crate::lock::{Change, Proof};
        let _one = crate::lock::TESTING.lock().unwrap();
        let q = || Question { id: 0, who: "codex".into(), tool: "run".into(), targets: vec![], what: "ls".into(), tab: true, until: 0 };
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
