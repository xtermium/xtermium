//! Container sessions: the command line of every action, what a program's output says, and the
//! runner that starts the program here or on a server (`docs/superpowers/specs/
//! 2026-12-26-containers-design.md`).
#![allow(dead_code)] // the place's tab (task 4) and the tools use the rest

use crate::config::{Engine, Kind, Ssh};
use crate::prompt::Prompter;
use crate::ssh;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, PartialEq)]
pub struct Place {
    pub engine: Engine,
    pub program: Vec<String>,
    pub context: String,
    pub namespace: String,
}

pub enum Action {
    List,
    /// Which context Docker is using (`docker context show`): never given a context itself.
    Context,
    Shell { shell: String },
    Logs,
    /// The last lines of the logs, answered as text (a tool's).
    Tail(usize),
    /// One command through the container's `sh -c`, answered as text (a tool's). The command is one argument.
    Exec(String),
    Start,
    Stop,
    Restart,
    Details,
    /// Podman's own account of itself: whether its service is remote (Windows and macOS: always a machine).
    Remote,
    /// Docker's own account of this node (`info`): whether it is a Swarm's manager.
    Info,
    /// The Swarm's services, asked of a manager.
    Services,
    /// The tasks of these services (every one's, in one program).
    Tasks(Vec<String>),
    /// Kubernetes: the contexts of the kubeconfig, the namespaces of a context, the uid a pod has now, and the
    /// cluster's address (what the guard reads).
    Contexts,
    Namespaces,
    Uid,
    Events,
    Cluster,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Container,
    Service,
    Task,
    Pod,
}

#[derive(Clone, Deserialize)]
pub struct Target {
    pub kind: ItemKind,
    pub name: String,
    #[serde(default)]
    pub container: String,
    #[serde(default)]
    pub namespace: String,
    /// The container's own id, as the list gave it: acting goes by it when it is here. For a Swarm
    /// service, the service's; for a task, its container's.
    #[serde(default)]
    pub id: String,
    /// A Swarm task that runs on another node: that node's name ("" for one that runs on this node, and for
    /// everything that isn't a task). Such a task has no shell or logs here.
    #[serde(default)]
    pub elsewhere: String,
    /// A Kubernetes pod's owner as its row named it (`deployment/web`): what a restart goes to. The pod's own uid
    /// is `id`, and a restart checks it first.
    #[serde(default)]
    pub owner: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    pub id: String,
    pub name: String,
    pub group: String,
    pub image: String,
    pub state: String,
    pub running: bool,
    pub ports: String,
    pub node: String,
    pub here: bool,
    pub containers: Vec<String>,
    pub namespace: String,
    pub restarts: u32,
    /// A pod's ready containers of all its containers (`1/2`); "" for what isn't a pod.
    pub ready: String,
    /// A pod's owner as `kind/name` in lower case (`deployment/web`, a ReplicaSet of a Deployment read as the
    /// Deployment); "" for a bare pod.
    pub owner: String,
    /// The containers of a pod whose logs can be read (init ones too): `containers` are those a shell can open.
    pub logged: Vec<String>,
    /// Which of `logged` are init containers (the page says so beside them).
    pub init: Vec<String>,
}

/// The program a session names, as words: "" is the engine's own; spaces split (`sudo docker`);
/// double quotes keep a path with spaces whole (`"C:\Program Files\Docker\docker.exe"`), and so
/// does a path that exists as written. (That check looks at this computer, so on a server a
/// path with spaces needs its quotes.)
pub fn program_words(engine: Engine, program: &str) -> Vec<String> {
    let p = program.trim();
    if p.is_empty() {
        return vec![match engine {
            Engine::Docker => "docker",
            Engine::Podman => "podman",
            Engine::Kubernetes => "kubectl",
        }
        .into()];
    }
    if p.contains(char::is_whitespace) && std::path::Path::new(p).exists() {
        return vec![p.into()];
    }
    let (mut words, mut word, mut quoted) = (vec![], String::new(), false);
    for c in p.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// What a name from a list may be: `[A-Za-z0-9][A-Za-z0-9_.:/@-]*`, at most 253 characters
/// (Kubernetes' limit). Anything else is refused before a program is started.
pub fn named(name: &str) -> Result<&str, String> {
    let mut chars = name.chars();
    let ok = name.len() <= 253
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "_.:/@-".contains(c));
    if ok {
        Ok(name)
    } else {
        // Written out between quotes and cut short: a line break in it can't forge this message.
        Err(format!(
            "the name \"{}\" can't be used here (letters, digits and _ . : / @ -, starting with a letter or digit)",
            shown(&cut(name, 64), false)
        ))
    }
}

/// A container's id as `docker ps --no-trunc` gives it: 12 to 64 lower case hex digits.
fn container_id(id: &str) -> Result<&str, String> {
    if (12..=64).contains(&id.len()) && id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        Ok(id)
    } else {
        Err(format!("the container id \"{}\" isn't one a list gives", shown(&cut(id, 64), false)))
    }
}

/// Docker's context names: `[A-Za-z0-9][A-Za-z0-9_.+-]*`, so never an option. Podman's connections are
/// held to the same rule (a name outside it is refused, not passed).
pub fn context(c: &str) -> Result<(), String> {
    named_context(c, "context", "Docker context's")
}

fn named_context(c: &str, word: &str, whose: &str) -> Result<(), String> {
    let mut chars = c.chars();
    if chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) && chars.all(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c)) {
        Ok(())
    } else {
        Err(format!("the {word} \"{}\" isn't a {whose} name", shown(&cut(c, 64), false)))
    }
}

/// A Swarm service's id as `service ls` gives it: 12 (as listed) to 25 (as inspected) lower case letters and digits.
fn service_id(id: &str) -> Result<&str, String> {
    if (12..=25).contains(&id.len()) && id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='z')) {
        Ok(id)
    } else {
        Err(format!("the service id \"{}\" isn't one a list gives", shown(&cut(id, 64), false)))
    }
}

/// The session's shell as words (`/bin/ash -l`). After the container's name `docker exec` takes
/// every word as the command's own, so only the first can't be an option.
fn shell_words(shell: &str) -> Result<Vec<String>, String> {
    if shell.chars().any(char::is_control) {
        return Err(format!("the shell \"{}\" holds a control character", shown(&cut(shell, 64), false)));
    }
    let words: Vec<String> = shell.split_whitespace().map(String::from).collect();
    match words.first() {
        None => Ok(vec!["sh".into(), "-c".into(), "command -v bash >/dev/null 2>&1 && exec bash || exec sh".into()]),
        Some(w) if w.starts_with('-') => Err(format!("the shell \"{}\" starts like an option", shown(&cut(w, 64), false))),
        Some(_) => Ok(words),
    }
}

/// The words of a program and its arguments for `action`. A name goes in only through `named`.
pub fn argv(place: &Place, action: &Action, target: Option<&Target>) -> Result<Vec<String>, String> {
    let podman = place.engine == Engine::Podman;
    let mut out = if place.program.is_empty() { program_words(place.engine, "") } else { place.program.clone() };
    if out[0].is_empty() {
        return Err(format!("the program is empty: name it in the session, or leave it blank for {}", name_of(place.engine)));
    }
    if out[0].starts_with('-') || out.iter().any(|w| w.chars().any(char::is_control)) {
        return Err(format!("the program \"{}\" can't be used", shown(&cut(&out.join(" "), 64), false)));
    }
    if place.engine == Engine::Kubernetes {
        return kube_argv(place, out, action, target);
    }
    let words = |rest: &[&str]| rest.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    if matches!(action, Action::Context) {
        out.extend(if podman { words(&["system", "connection", "list", "--format", "json"]) } else { words(&["context", "show"]) });
        return Ok(out);
    }
    if matches!(action, Action::Remote) {
        if !podman {
            return Err("only Podman is asked whether it is a remote client".into());
        }
        out.extend(words(&["info", "--format", "{{.Host.ServiceIsRemote}}"]));
        return Ok(out);
    }
    if !place.context.is_empty() {
        if podman {
            named_context(&place.context, "connection", "Podman connection's")?;
            out.extend(["--connection".into(), place.context.clone()]);
        } else {
            context(&place.context)?;
            out.extend(["--context".into(), place.context.clone()]);
        }
    }
    let t = match action {
        Action::List => {
            out.extend(if podman { words(&["ps", "-a", "--pod", "--format", "json"]) } else { words(&["ps", "-a", "--no-trunc", "--format", "json"]) });
            return Ok(out);
        }
        Action::Contexts | Action::Namespaces | Action::Uid | Action::Events | Action::Cluster => return Err("that is Kubernetes'".into()),
        Action::Info | Action::Services | Action::Tasks(_) if podman => return Err("Swarm is Docker's: Podman has no services".into()),
        Action::Info => {
            out.extend(words(&["info", "--format", "json"]));
            return Ok(out);
        }
        Action::Services => {
            out.extend(words(&["service", "ls", "--format", "json"]));
            return Ok(out);
        }
        Action::Tasks(services) => {
            out.extend(words(&["service", "ps", "--no-trunc", "--filter", "desired-state=running", "--format", "json"]));
            for s in services {
                out.push(named(s)?.to_string());
            }
            return Ok(out);
        }
        _ => target.ok_or("no container was chosen")?,
    };
    let name = named(&t.name)?;
    match t.kind {
        ItemKind::Container => {
            // The container's own id when the list gave it: Docker takes a name, or the start of an id, for the
            // same word, so only the id says which container was meant.
            let name = if t.id.is_empty() { name } else { container_id(&t.id)? };
            match action {
                Action::Shell { shell } => {
                    out.extend(words(&["exec", "-it", name]));
                    out.extend(shell_words(shell)?);
                }
                Action::Logs => out.extend(words(&["logs", "-f", "--tail", "500", name])),
                Action::Tail(n) => out.extend(words(&["logs", "--tail", &n.to_string(), name])),
                Action::Exec(c) => out.extend(words(&["exec", name, "sh", "-c", c])),
                Action::Start => out.extend(words(&["start", name])),
                Action::Stop => out.extend(words(&["stop", name])),
                Action::Restart => out.extend(words(&["restart", name])),
                Action::Details => out.extend(words(&["inspect", "--type", "container", name])),
                _ => return Err("not something to do to a container".into()),
            }
        }
        ItemKind::Service if !podman => {
            let who = if t.id.is_empty() { name } else { service_id(&t.id)? };
            match action {
                Action::Logs => out.extend(words(&["service", "logs", "-f", "--tail", "500", who])),
                Action::Tail(n) => out.extend(words(&["service", "logs", "--tail", &n.to_string(), who])),
                Action::Exec(_) => return Err("A service has no shell. Run it in one of its tasks.".into()),
                Action::Details => out.extend(words(&["service", "inspect", who])),
                Action::Shell { .. } => return Err("A service has no shell. Open one in one of its tasks.".into()),
                _ => return Err("Swarm runs a service's tasks: start, stop or scale a service with docker service commands, not from here.".into()),
            }
        }
        // A task is its container on the node it runs on, named `<service>.<slot>.<task id>`.
        ItemKind::Task if !podman => {
            let for_what = match action {
                Action::Shell { .. } | Action::Exec(_) => "a shell",
                Action::Logs | Action::Tail(_) => "its logs",
                _ => return Err("Swarm starts and stops a task by itself: change its service with docker service commands, not from here.".into()),
            };
            if !t.elsewhere.is_empty() {
                return Err(format!("It runs on {}. Open a place on that node for {for_what}.", shown(&cut(&t.elsewhere, 64), false)));
            }
            let name = if t.id.is_empty() { name } else { container_id(&t.id)? };
            match action {
                Action::Shell { shell } => {
                    out.extend(words(&["exec", "-it", name]));
                    out.extend(shell_words(shell)?);
                }
                Action::Exec(c) => out.extend(words(&["exec", name, "sh", "-c", c])),
                Action::Tail(n) => out.extend(words(&["logs", "--tail", &n.to_string(), name])),
                _ => out.extend(words(&["logs", "-f", "--tail", "500", name])),
            }
        }
        _ => return Err("not something this engine has".into()),
    }
    Ok(out)
}

/// The most of a program's answer that is read (a list of thousands of containers is far less).
const MAX_OUT: usize = 4 << 20;
/// The most of a program's own words, and of one field, that is kept.
const MAX_SAID: usize = 2000;
const MAX_FIELD: usize = 512;

fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.into(),
    }
}

/// `s` with what doesn't show written out (`\n`, `\u{1b}`, a right-to-left override), by the
/// same rule as the question to the person (`agent_guard::hidden`); `lines` keeps line breaks and
/// tabs, for a program's own words.
fn shown(s: &str, lines: bool) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' | '\t' if lines => o.push(c),
            '\r' if lines => {}
            c if crate::agent_guard::hidden(c) => o.extend(c.escape_default()),
            c => o.push(c),
        }
    }
    o
}

impl Item {
    /// Whether `argv` would take this item's name. A name it refuses is still listed (it is
    /// drawn as text), so the page keeps that item's actions off by asking this.
    pub fn actionable(&self) -> bool {
        named(&self.name).is_ok()
    }
}

/// `0.0.0.0:8080->80/tcp, [::]:8080->80/tcp, 443/tcp` as `8080→80, 443`: host first, as Docker
/// prints it, the address and the IPv6 twin dropped, `/udp` kept, what isn't understood as
/// written.
fn ports(s: &str) -> String {
    let digits = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit() || c == '-');
    let mut seen: Vec<String> = vec![];
    for e in s.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (left, proto) = e.rsplit_once('/').unwrap_or((e, "tcp"));
        let suffix = if proto == "tcp" { String::new() } else { format!("/{proto}") };
        let one = match left.split_once("->") {
            Some((host, cont)) => match host.rsplit_once(':') {
                Some((_, hp)) if digits(hp) && digits(cont) => format!("{hp}→{cont}{suffix}"),
                _ => e.to_string(),
            },
            None if digits(left) => format!("{left}{suffix}"),
            None => e.to_string(),
        };
        if !seen.contains(&one) {
            seen.push(one);
        }
    }
    seen.join(", ")
}

fn field(v: &serde_json::Value, key: &str) -> String {
    shown(&cut(v.get(key).and_then(|x| x.as_str()).unwrap_or(""), MAX_FIELD), false)
}

/// An item of the common shape, every text bounded and shown as text.
fn item(kind: ItemKind, id: String, name: &str, image: String, state: String, running: bool, ports: String) -> Item {
    Item {
        kind,
        id,
        name: shown(&cut(name, MAX_FIELD), false),
        group: String::new(),
        image,
        state,
        running,
        ports: shown(&cut(&ports, MAX_FIELD), false),
        node: String::new(),
        here: true,
        containers: vec![],
        namespace: String::new(),
        restarts: 0,
        ready: String::new(),
        owner: String::new(),
        logged: vec![],
        init: vec![],
    }
}

/// One `docker ps --format json` line, if it is a container. (The line of a container that isn't listed
/// at all, as a pod's infra, is `Some(None)` in Podman's.)
fn container(v: &serde_json::Value) -> Option<Option<Item>> {
    let name = v.get("Names")?.as_str()?.split(',').next().unwrap_or("");
    if name.is_empty() {
        return None;
    }
    let state = field(v, "Status");
    // Compose's project label isn't read: compose isn't in this version
    Some(Some(item(
        ItemKind::Container,
        field(v, "ID"),
        name,
        field(v, "Image"),
        if state.is_empty() { field(v, "State") } else { state },
        v.get("State").and_then(|x| x.as_str()) == Some("running"),
        ports(v.get("Ports").and_then(|x| x.as_str()).unwrap_or("")),
    )))
}

/// Podman's ports are objects (`host_ip`, `host_port`, `container_port`, `range`, `protocol`): written as
/// Docker prints them and read by `ports`.
fn podman_ports(v: &serde_json::Value) -> String {
    let n = |p: &serde_json::Value, k: &str| p.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
    let span = |first: u64, range: u64| if range > 1 { format!("{first}-{}", first.saturating_add(range - 1)) } else { first.to_string() };
    let one = |p: &serde_json::Value| {
        let (host, cont, range) = (n(p, "host_port"), n(p, "container_port"), n(p, "range").max(1));
        let proto = p.get("protocol").and_then(|x| x.as_str()).filter(|x| !x.is_empty()).unwrap_or("tcp");
        let ip = p.get("host_ip").and_then(|x| x.as_str()).unwrap_or("");
        match (host, cont) {
            (_, 0) => String::new(),
            (0, c) => format!("{}/{proto}", span(c, range)),
            (h, c) => format!("{ip}:{}->{}/{proto}", span(h, range), span(c, range)),
        }
    };
    let all: Vec<String> = v.get("Ports").and_then(|p| p.as_array()).map(|a| a.iter().map(one).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    ports(&all.join(", "))
}

/// One container of `podman ps -a --pod --format json`. A pod's infra container is Podman's own (it holds the
/// pod's network and its published ports, which show on the pod's containers as well): left out.
fn podman_container(v: &serde_json::Value) -> Option<Option<Item>> {
    let name = v.get("Names")?.as_array()?.first()?.as_str().filter(|n| !n.is_empty())?;
    if v.get("IsInfra").and_then(|x| x.as_bool()) == Some(true) {
        return Some(None);
    }
    let state = field(v, "Status");
    let mut i = item(
        ItemKind::Container,
        field(v, "Id"),
        name,
        field(v, "Image"),
        if state.is_empty() { field(v, "State") } else { state },
        v.get("State").and_then(|x| x.as_str()) == Some("running"),
        podman_ports(v),
    );
    i.group = field(v, "PodName");
    Some(Some(i))
}

/// One `docker service ls --format json` line: `3/3` is "3 of 3 replicas".
fn service(v: &serde_json::Value) -> Option<Option<Item>> {
    let name = v.get("Name")?.as_str().filter(|n| !n.is_empty())?;
    let replicas = field(v, "Replicas");
    let head = replicas.split_once(' ').map_or(replicas.as_str(), |(h, _)| h);
    let (state, running) = match head.split_once('/').and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))) {
        Some((up, want)) => {
            // Only a replicated service has replicas; a global one has a task on every node, a job runs to the end: their own words.
            let mode = field(v, "Mode");
            let text = if mode == "replicated" || mode.is_empty() {
                let rest = replicas.split_once(' ').map_or(String::new(), |(_, r)| format!(" {r}"));
                format!("{up} of {want} replicas{rest}")
            } else {
                format!("{mode}: {replicas}")
            };
            (text, up == want && want > 0)
        }
        None => (replicas, false),
    };
    Some(Some(item(ItemKind::Service, field(v, "ID"), name, field(v, "Image"), state, running, ports(v.get("Ports").and_then(|x| x.as_str()).unwrap_or("")))))
}

/// One `docker service ps --format json` line. The task is its container's name, `<service>.<slot>.<task id>`; it is
/// on `node` when that is the node it was given.
fn task(v: &serde_json::Value, node: &str) -> Option<Option<Item>> {
    let (name, id) = (v.get("Name")?.as_str().filter(|n| !n.is_empty())?, v.get("ID")?.as_str().filter(|n| !n.is_empty())?);
    let (state, error) = (field(v, "CurrentState"), field(v, "Error"));
    let on = field(v, "Node");
    let mut i = item(
        ItemKind::Task,
        String::new(),
        &format!("{name}.{id}"),
        field(v, "Image").split('@').next().unwrap_or_default().to_string(),
        if error.is_empty() { state.clone() } else { format!("{state}: {error}") },
        state.starts_with("Running"),
        String::new(),
    );
    i.group = shown(&cut(name.rsplit_once('.').map_or(name, |(s, _)| s), MAX_FIELD), false);
    i.here = !on.is_empty() && on == node;
    i.node = on;
    Some(Some(i))
}

/// A program's own words: standard error, else standard output, trimmed, bounded, with what
/// doesn't show written out. None when there are none (blanks aren't words).
fn words_of(err: &[u8], out: &[u8]) -> Option<String> {
    [err, out].into_iter().find_map(|b| {
        let text = String::from_utf8_lossy(b);
        let text = text.trim_matches(|c: char| c.is_whitespace() || c.is_control());
        (!text.is_empty()).then(|| cut(&shown(text, true), MAX_SAID))
    })
}

/// What a program that ended with `code` (not 0) says went wrong: its own words, bounded; with
/// none, the code. A `sudo` that wanted a password gets what to do about it.
pub fn failure(program: &str, code: u32, out: &[u8], err: &[u8]) -> String {
    let Some(said) = words_of(err, out) else {
        return format!("{program} ended with exit code {code} and said nothing");
    };
    let lower = said.to_lowercase();
    let hint = if program.rsplit(['/', '\\']).next() == Some("sudo") && (lower.contains("password") || lower.contains("terminal is required")) {
        "\nsudo has to work without asking for a password (NOPASSWD) here: xtermium can't type one."
    } else {
        ""
    };
    format!("{said}{hint}")
}

fn name_of(engine: Engine) -> &'static str {
    match engine {
        Engine::Docker => "docker",
        Engine::Podman => "podman",
        Engine::Kubernetes => "kubectl",
    }
}

/// What a program's list says; `out` is its standard output, `err` its standard error, `code` how
/// it ended (0 is well). Returns the items and what else was said, for the page to show beside them.
/// - A program that ended badly is an error: its own words (`failure`).
/// - Nothing on `out` is an empty list, with `err`'s words (a warning) as the note.
/// - A line that isn't a container is never dropped silently: it is counted in the note ("1 line
///   of docker's list couldn't be read"). When no line is one, that is the error: `err`'s words,
///   else that the program answered with something that isn't a list.
/// - More than 4 MiB of output isn't read.
///
/// Docker's list is a JSON document for each line, Podman's one array.
pub fn read(engine: Engine, out: &[u8], err: &[u8], code: u32) -> Result<(Vec<Item>, String), String> {
    match engine {
        Engine::Docker => read_with("docker", "docker's list", out, err, code, false, &container),
        Engine::Podman => read_with("podman", "podman's list", out, err, code, true, &podman_container),
        Engine::Kubernetes => read_pods(out, err, code, true),
    }
}

/// A Swarm manager's services (`service ls --format json`), by the rules of `read`.
pub fn read_services(out: &[u8], err: &[u8], code: u32) -> Result<(Vec<Item>, String), String> {
    read_with("docker", "docker's service list", out, err, code, false, &service)
}

/// The tasks of those services (`service ps`), by the rules of `read`. A task is the container of the same name on its
/// node: when it runs on `node` (this one) it takes that container's id, and the container is taken out of
/// `containers`, so it is shown once, as the task. Nothing is taken out when the tasks can't be read.
pub fn read_tasks(out: &[u8], err: &[u8], code: u32, node: &str, containers: &mut Vec<Item>) -> Result<(Vec<Item>, String), String> {
    let (mut tasks, said) = read_with("docker", "docker's task list", out, err, code, false, &|v| task(v, node))?;
    for t in &mut tasks {
        if let Some(at) = containers.iter().position(|c| c.kind == ItemKind::Container && c.name == t.name) {
            let c = containers.remove(at);
            (t.id, t.here) = (c.id, true);
        }
    }
    Ok((tasks, said))
}

fn read_with(
    name: &str,
    what: &str,
    out: &[u8],
    err: &[u8],
    code: u32,
    array: bool,
    parse: &dyn Fn(&serde_json::Value) -> Option<Option<Item>>,
) -> Result<(Vec<Item>, String), String> {
    if code != 0 {
        return Err(failure(name, code, out, err));
    }
    if out.len() > MAX_OUT {
        return Err(format!("{name} answered with a list too long to read (over 4 MiB)"));
    }
    let text = String::from_utf8_lossy(out);
    let warning = words_of(err, b"");
    let isnt = |first: &str| warning.clone().unwrap_or_else(|| format!("{name} answered with something that isn't a list: {}", shown(&cut(first, 200), false)));
    // what was said, one for each entry: the entry (None when it didn't read as JSON) and the line it was said on
    // (an element of Podman's array has none: it is written out only if it is the first that can't be read)
    let entries: Vec<(Option<serde_json::Value>, Option<&str>)> = if array {
        match text.trim() {
            "" => vec![],
            t => match serde_json::from_str::<serde_json::Value>(t) {
                Ok(serde_json::Value::Array(a)) => a.into_iter().map(|v| (Some(v), None)).collect(),
                _ => return Err(isnt(t)),
            },
        }
    } else {
        text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| (serde_json::from_str(l).ok(), Some(l))).collect()
    };
    let mut items = vec![];
    let (mut unread, mut first): (usize, Option<String>) = (0, None);
    for (v, raw) in entries {
        match v.as_ref().and_then(parse) {
            Some(Some(i)) => items.push(i),
            Some(None) => {}
            None => {
                unread += 1;
                if first.is_none() {
                    first = raw.map(String::from).or_else(|| v.as_ref().map(|v| v.to_string()));
                }
            }
        }
    }
    if items.is_empty()
        && let Some(l) = first
    {
        return Err(isnt(&l));
    }
    items.sort_by_key(|i| !i.running); // stable: running first, the program's order within
    let mut said = vec![];
    said.extend(warning);
    if unread > 0 {
        said.push(format!("{unread} line{} of {what} couldn't be read", if unread == 1 { "" } else { "s" }));
    }
    Ok((items, said.join("\n")))
}

/// Whether this node is a Swarm manager, from `docker info --format json`: its own name when it is (what the
/// tasks that run on it name as their node), nothing for a worker, for a node in no Swarm and for what isn't an answer.
pub fn swarm_of(info: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(info).ok()?;
    let s = v.get("Swarm")?;
    (s.get("LocalNodeState").and_then(|x| x.as_str()) == Some("active") && s.get("ControlAvailable").and_then(|x| x.as_bool()) == Some(true)).then(|| field(&v, "Name"))
}

/// Whether Podman's service is remote (`info --format {{.Host.ServiceIsRemote}}`): true for the client of Windows and macOS (always a
/// machine) and wherever `CONTAINER_HOST` or `CONTAINER_CONNECTION` is set; false for Podman on Linux, which goes to its own socket
/// and ignores a default connection (tried on Podman 6).
pub fn remote_of(out: &[u8], err: &[u8], code: u32) -> Result<bool, String> {
    let said = |why: String| format!("couldn't tell whether podman is a remote client: {why}");
    if code != 0 {
        return Err(said(failure("podman", code, out, err)));
    }
    match String::from_utf8_lossy(out).trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(said(format!("it answered \"{}\"", shown(&cut(other, 64), false)))),
    }
}

/// The connection Podman uses when none is named (`podman system connection list --format json`): its name, or ""
/// when none is the default, where Podman uses its own local socket and nothing is passed.
pub fn connection_of(out: &[u8], err: &[u8], code: u32) -> Result<String, String> {
    let said = |why: String| format!("couldn't tell which connection podman uses: {why}");
    if code != 0 {
        return Err(said(failure("podman", code, out, err)));
    }
    let text = String::from_utf8_lossy(out);
    if text.trim().is_empty() {
        return Ok(String::new());
    }
    let Ok(serde_json::Value::Array(all)) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return Err(said(format!("it answered \"{}\"", shown(&cut(text.trim(), 64), false))));
    };
    let Some(name) = all.iter().find(|c| c.get("Default").and_then(|d| d.as_bool()) == Some(true)).map(|c| c.get("Name").and_then(|n| n.as_str()).unwrap_or("")) else {
        return Ok(String::new());
    };
    named_context(name, "connection", "Podman connection's").map_err(said)?;
    Ok(name.into())
}

/// What the program printed so far, when it stopped at a question: its last line has no line
/// break and ends like one (`Password: `, `Continue? [y/N] `). That is all that is known of a
/// program that waits for input, since its own input is closed and a question can be asked
/// through the terminal or a browser instead; anything else is "took too long".
fn question(out: &[u8], err: &[u8]) -> Option<String> {
    [err, out].into_iter().find_map(|b| {
        let text = String::from_utf8_lossy(b);
        let last = text.rsplit('\n').next().unwrap_or("");
        let end = last.trim_end();
        let asks = !last.is_empty() && !text.ends_with('\n') && end.ends_with([':', '?', ']', '>']) && last.chars().count() <= 200;
        asks.then(|| shown(end.trim_start(), false))
    })
}

/// The tab says a program couldn't be found: the command looked for, and on a server why a
/// shell there might not find what a login would.
fn missing(program: &str, host: Option<&str>) -> String {
    match host {
        None => format!("{program} isn't installed or isn't on the PATH"),
        Some(h) => format!(
            "{program} isn't installed or isn't on the PATH of {h}. A command run over SSH doesn't read the login files that may add /usr/local/bin: give its full path as the session's program"
        ),
    }
}

/// Whether the words of a program that ended with `code` on a server say that the shell there
/// couldn't find (127) or couldn't run (126) `program`, rather than the program itself failing:
/// they have to name it, and the engine's own errors (`OCI runtime`, `Error response`) aren't that.
pub fn lacks(program: &str, host: &str, code: u32, said: &str) -> Option<String> {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let l = said.to_lowercase();
    if !matches!(code, 126 | 127) || !l.contains(&name.to_lowercase()) || l.contains("oci runtime") || l.contains("error response") {
        return None;
    }
    // A Windows server's cmd.exe or PowerShell, and a shell that isn't POSIX, answer in their own words.
    let not_posix = l.contains("is not recognized") || l.contains("the term '");
    let note = " This server's shell doesn't look like a POSIX one (sh, bash, zsh): the words are sent quoted for those.";
    if code == 127 || not_posix {
        return Some(format!("{}{}", missing(program, Some(host)), if not_posix { note } else { "" }));
    }
    if l.contains("permission denied") || l.contains("cannot execute") {
        return Some(format!("{program} can't be run on {host}: it may not be run by this user"));
    }
    None
}

/// A pinned container's tab, here: a program that wasn't found is told as the runner tells it.
pub fn here_ended(e: anyhow::Error, program: &str) -> anyhow::Error {
    if e.to_string().contains("wasn't found") { anyhow::anyhow!(missing(program, None)) } else { e }
}

/// A pinned container's tab, on `host`: what the program ended with, told as the runner tells it.
pub fn there_ended(e: anyhow::Error, program: &str, host: &str) -> anyhow::Error {
    match e.downcast_ref::<ssh::Ended>().and_then(|n| lacks(program, host, n.code, &n.tail)) {
        Some(m) => anyhow::anyhow!(m),
        None => e,
    }
}

/// A pinned container's tab, for what is said when it ends.
pub struct Pinned {
    pub name: String,
    /// Where it runs: the server's host, or "this computer".
    pub place: String,
    pub logs: bool,
}

pub fn pin_of(kind: &Kind) -> Option<Pinned> {
    let Kind::Containers { pin: Some(pin), via, .. } = kind else { return None };
    let place = via.as_ref().map_or_else(|| "this computer".to_string(), |v| v.target.host.clone());
    Some(Pinned { name: pin.name.split('@').next().unwrap_or_default().to_string(), place, logs: pin.open == crate::config::PinOpen::Logs })
}

/// How a pinned container's tab ends: `said` is what to add in the tab's own words ("" leaves it to
/// the program's), `ended` whether the tab closes by itself (only a shell that was left), and `refused`
/// whether trying again on its own is no use. `printed` is the last of what the program printed.
pub struct Ending {
    pub said: String,
    pub ended: bool,
    pub refused: bool,
}

/// Whether `printed` (what this run printed, nothing before it) is the engine saying, and nothing else, that
/// `name` isn't there: one line, in Docker's shape (`Error response from daemon: No such container: NAME`)
/// or Podman's, naming the pinned container. A shell or logs that got going print more than that (a prompt,
/// output), and so does anything that merely holds these words.
fn says_gone(printed: &str, name: &str) -> bool {
    let mut lines = printed.lines().map(str::trim).filter(|l| !l.is_empty());
    let (Some(line), None) = (lines.next(), lines.next()) else { return false };
    let (line, name) = (line.to_lowercase(), name.to_lowercase());
    let said = line.strip_prefix("error response from daemon: ").or_else(|| line.strip_prefix("error: ")).unwrap_or(&line);
    said == format!("no such container: {name}") || said == format!("no container with name or id \"{name}\" found: no such container")
}

/// `code` is the program's exit code when it is known: the engine ends with 1 (Docker) or 125 (Podman) for a container that isn't there.
pub fn ending(pin: &Pinned, failed: bool, code: Option<u32>, printed: &str) -> Ending {
    // Docker ends with 1 for a container that isn't there, Podman with 125 (checked on Podman 6).
    if failed && matches!(code, Some(1 | 125)) && says_gone(printed, &pin.name) {
        return Ending { said: format!("There is no container named {} on {}.", pin.name, pin.place), ended: false, refused: true };
    }
    // Logs end when the container does: nobody left them, so the tab stays to be read.
    if !failed && pin.logs {
        return Ending { said: format!("The logs of {} on {} ended.", pin.name, pin.place), ended: false, refused: false };
    }
    Ending { said: String::new(), ended: !failed, refused: false }
}

/// The place's engine and the words of its program, for the tab of a Containers session.
pub fn place_of(kind: &Kind) -> Result<(Place, String), String> {
    let Kind::Containers { engine, on, context, namespace, program, shell, via, .. } = kind else { return Err("not a Containers session".into()) };
    if !on.is_empty() && via.is_none() {
        return Err("the server this runs on isn't in this workspace (its saved SSH session was removed or changed): pick the server again".into());
    }
    let program = program_words(*engine, if via.is_some() { program.there() } else { program.here() });
    Ok((Place { engine: *engine, program, context: context.clone(), namespace: namespace.clone() }, shell.clone()))
}

/// The words a pinned container's tab runs, the server (with its login filled in) it runs them on,
/// and the command looked for (for what is said when it isn't there). Always by the pin's name,
/// never an id kept from a list.
pub fn pinned(kind: &Kind) -> Result<(Vec<String>, Option<Ssh>, String), String> {
    let Kind::Containers { pin: Some(pin), via, .. } = kind else { return Err("not a pinned container".into()) };
    if kube_pin(kind) {
        return Err("a Kubernetes pin looks its pod up when it opens (resolve)".into());
    }
    let (place, shell) = place_of(kind)?;
    // A Swarm service is `service/NAME` (no container is named with a slash); a task is its container, by its name.
    let (kind, name) = match pin.name.strip_prefix("service/") {
        Some(n) if place.engine == Engine::Docker => (ItemKind::Service, n.to_string()),
        _ => (ItemKind::Container, pin.name.clone()),
    };
    let target = Target { kind, name, container: pin.container.clone(), namespace: place.namespace.clone(), id: String::new(), elsewhere: String::new(), owner: String::new() };
    let action = match pin.open {
        crate::config::PinOpen::Shell => Action::Shell { shell },
        crate::config::PinOpen::Logs => Action::Logs,
    };
    let words = argv(&place, &action, Some(&target))?;
    let looked_for = words[0].clone();
    Ok((words, via.as_deref().cloned(), looked_for))
}

// ---- Kubernetes

/// The jsonpath of a pod list (`kubectl get pods -o jsonpath=…`): a line for each pod with sixteen tab-separated
/// fields (`pod`). `-o json` is 9.8 KB for each running pod, which passes `MAX_OUT` at about 420 pods; this is
/// about 0.3 KB, so 2,000 pods are some 0.7 MB, and it travels over a server's SSH in a moment.
const PODS: &str = include_str!("containers/pods.jsonpath");

/// At most this many pods are shown; the note says how many there are.
const MAX_PODS: usize = 2000;

/// What the note of a cut list says (`cut_note` looks for it).
const CUT_WORDS: &str = "are shown";

/// A Kubernetes name: what pods, containers and namespaces are called (a DNS subdomain: lower case letters,
/// digits, `-` and `.`). Stricter than `named`: no `/`, which `kubectl exec NAME` would read as `type/name`
/// and reach another thing than the pod.
pub fn kube_name(name: &str) -> Result<&str, String> {
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if name.len() <= 253 && edge(name.chars().next()) && edge(name.chars().last()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-.".contains(c)) {
        Ok(name)
    } else {
        Err(format!("the name \"{}\" can't be a pod's, container's or namespace's (lower case letters, digits, - and .)", shown(&cut(name, 64), false)))
    }
}

/// A kubeconfig context's name: `named`'s rule and `+` and `=` (EKS and GKE names are `arn:aws:eks:…/x`, `user@cluster`).
pub fn kube_context(c: &str) -> Result<&str, String> {
    let mut chars = c.chars();
    if c.len() <= 253 && chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) && chars.all(|c| c.is_ascii_alphanumeric() || "_.:/@+=-".contains(c)) {
        Ok(c)
    } else {
        Err(format!("the context \"{}\" isn't a kubeconfig context's name", shown(&cut(c, 64), false)))
    }
}

/// What `rollout restart` takes.
fn restartable(kind: &str) -> bool {
    matches!(kind, "deployment" | "statefulset" | "daemonset")
}

/// Why a pod's owner can't be restarted, in words (`owner` is `kind/name`, "" for a bare pod).
pub fn no_restart(owner: &str) -> String {
    match owner.split_once('/').map(|(k, _)| k) {
        None => "A pod with no owner has nothing to restart: delete it and make it again with kubectl.".into(),
        Some("job") => "A Job runs once, so there is nothing to restart. Run it again from its CronJob, or apply it again.".into(),
        Some("replicaset") => "A ReplicaSet that no Deployment owns can't be restarted from here.".into(),
        Some(k) => format!("{} isn't something kubectl rollout restarts: use its own tools.", shown(&cut(k, 40), false)),
    }
}

/// The words of a Kubernetes action; `out` is the program (checked by `argv`). The context goes first
/// on every line that goes to a cluster, so the click is made where the list was read.
fn kube_argv(place: &Place, mut out: Vec<String>, action: &Action, target: Option<&Target>) -> Result<Vec<String>, String> {
    let words = |rest: &[&str]| rest.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match action {
        Action::Context => {
            out.extend(words(&["config", "current-context"]));
            return Ok(out);
        }
        Action::Contexts => {
            out.extend(words(&["config", "get-contexts", "-o", "name"]));
            return Ok(out);
        }
        Action::Start | Action::Stop => return Err("Kubernetes has no start or stop; use restart".into()),
        Action::Info | Action::Services | Action::Tasks(_) | Action::Remote => return Err("that is Docker's or Podman's, not Kubernetes'".into()),
        _ => {}
    }
    if !place.context.is_empty() {
        out.extend(["--context".into(), kube_context(&place.context)?.to_string()]);
    }
    let t = match action {
        Action::Cluster => {
            out.extend(words(&["config", "view", "--minify", "-o", "json"]));
            return Ok(out);
        }
        Action::Namespaces => {
            out.extend(words(&["get", "namespaces", "-o", "name"]));
            return Ok(out);
        }
        Action::List => {
            out.extend(words(&["get", "pods", "-o"]));
            out.push(format!("jsonpath={}", PODS.trim()));
            if place.namespace.is_empty() {
                out.push("-A".into());
            } else {
                out.extend(["-n".into(), kube_name(&place.namespace)?.to_string()]);
            }
            return Ok(out);
        }
        _ => target.ok_or("no pod was chosen")?,
    };
    if t.kind != ItemKind::Pod {
        return Err("Kubernetes lists pods".into());
    }
    let (name, ns) = (kube_name(&t.name)?, kube_name(&t.namespace)?);
    let with_container = |out: &mut Vec<String>| -> Result<(), String> {
        if !t.container.is_empty() {
            out.extend(["-c".into(), kube_name(&t.container)?.to_string()]);
        }
        Ok(())
    };
    match action {
        Action::Shell { shell } => {
            out.extend(words(&["exec", "-it", name]));
            with_container(&mut out)?;
            out.extend(["-n".into(), ns.into(), "--".into()]);
            out.extend(shell_words(shell)?);
        }
        Action::Logs => {
            out.extend(words(&["logs", "-f", "--tail=500", name]));
            with_container(&mut out)?;
            out.extend(["-n".into(), ns.into()]);
        }
        Action::Tail(n) => {
            out.extend(words(&["logs", &format!("--tail={n}"), name]));
            with_container(&mut out)?;
            out.extend(["-n".into(), ns.into()]);
        }
        Action::Exec(c) => {
            out.extend(words(&["exec", name]));
            with_container(&mut out)?;
            out.extend(["-n".into(), ns.into(), "--".into(), "sh".into(), "-c".into(), c.clone()]);
        }
        Action::Details => out.extend(words(&["get", "pod", name, "-n", ns, "-o", "json"])),
        Action::Events => {
            // by the pod's uid: another pod of the same name has other events
            if t.id.is_empty() || !t.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') || t.id.len() > 64 {
                return Err("the pod's uid isn't known, so its events can't be asked for".into());
            }
            out.extend(words(&["get", "events", "-n", ns, "--field-selector"]));
            out.push(format!("involvedObject.uid={}", t.id));
            out.extend(words(&["-o", "json"]));
        }
        Action::Uid => out.extend(words(&["get", "pod", name, "-n", ns, "-o", "jsonpath={.metadata.uid}"])),
        Action::Restart => {
            let (kind, owner) = t.owner.split_once('/').filter(|(k, _)| restartable(k)).ok_or_else(|| no_restart(&t.owner))?;
            out.extend(words(&["rollout", "restart"]));
            out.push(format!("{kind}/{}", kube_name(owner)?));
            out.extend(["-n".into(), ns.into()]);
        }
        _ => return Err("not something to do to a pod".into()),
    }
    Ok(out)
}

/// One container's status from a pod line: `name=ready=restarts=startedAt=waiting=terminated=lastTerminated`,
/// and `=started` for an init container.
#[derive(Default, Clone, Copy)]
struct Cs<'a> {
    name: &'a str,
    ready: bool,
    restarts: u32,
    running: bool,
    waiting: &'a str,
    terminated: &'a str,
    last: &'a str,
    started: bool,
}

impl Cs<'_> {
    /// Whether it ever ran: a running or ended container, or one that was started again.
    fn ran(&self) -> bool {
        self.running || !self.terminated.is_empty() || !self.last.is_empty() || self.restarts > 0
    }
}

fn statuses(s: &str) -> Vec<Cs<'_>> {
    s.split(',')
        .filter(|e| !e.is_empty())
        .map(|e| {
            let mut f = e.split('=');
            let mut next = || f.next().unwrap_or("");
            Cs {
                name: next(),
                ready: next() == "true",
                restarts: next().parse().unwrap_or(0),
                running: !next().is_empty(),
                waiting: next(),
                terminated: next(),
                last: next(),
                started: next() == "true",
            }
        })
        .collect()
}

/// A pod's owner as `(group, owner)`: `Deployment web` and `deployment/web`. A ReplicaSet named as a Deployment's
/// controller names it (the Deployment's name and the pod's `pod-template-hash`) is read as that Deployment; any other
/// is its own. A bare pod has neither.
fn owner_of(kind: &str, name: &str, hash: &str) -> (String, String) {
    if kind.is_empty() || name.is_empty() {
        return (String::new(), String::new());
    }
    if kind == "ReplicaSet"
        && !hash.is_empty()
        && let Some(deployment) = name.strip_suffix(hash).and_then(|n| n.strip_suffix('-')).filter(|n| !n.is_empty())
    {
        return (format!("Deployment {deployment}"), format!("deployment/{deployment}"));
    }
    (format!("{kind} {name}"), format!("{}/{name}", kind.to_lowercase()))
}

/// One line of the pod list (`PODS`), if it is a pod. The state is what `kubectl get pods` calls STATUS:
/// the phase, or what a container waits or ended with (`CrashLoopBackOff`, `Completed`), `Init:0/1` while an init
/// container runs, `Terminating` once it is being deleted.
fn pod(line: &str) -> Option<Option<Item>> {
    let f: Vec<&str> = line.split('\t').collect();
    let [ns, name, uid, phase, reason, deleted, owner_kind, owner_name, hash, node, specs, inits, ephemerals, cs, ics, ecs] = f[..] else { return None };
    if name.is_empty() || uid.is_empty() || ns.is_empty() {
        return None;
    }
    let (cs, ics, ecs) = (statuses(cs), statuses(ics), statuses(ecs));
    let specs: Vec<(&str, &str)> = specs.split(',').filter(|e| !e.is_empty()).map(|e| e.split_once(' ').unwrap_or((e, ""))).collect();
    let list = |s: &str| s.split(',').filter(|e| !e.is_empty()).map(String::from).collect::<Vec<_>>();
    let (inits, ephemerals) = (list(inits), list(ephemerals));
    // `name=restartPolicy`: an init container that is always restarted is a sidecar, which stays running
    let sidecars: Vec<&str> = inits.iter().filter_map(|e| e.strip_suffix("=Always")).collect();
    let inits: Vec<&str> = inits.iter().map(|e| e.split_once('=').map_or(e.as_str(), |(n, _)| n)).collect();
    let deleting = !deleted.is_empty();
    // kubectl's own order: what is wrong with an init container first, then the containers from the last
    let mut state = if reason.is_empty() { phase.to_string() } else { reason.to_string() };
    let mut initializing = false;
    for (n, c) in ics.iter().enumerate() {
        // a sidecar that has started holds nothing up: kubectl counts it with the containers
        if c.terminated == "Completed" || (c.started && sidecars.contains(&c.name)) {
            continue;
        }
        state = match (c.terminated, c.waiting) {
            ("", w) if !w.is_empty() && w != "PodInitializing" => format!("Init:{w}"),
            (t, _) if !t.is_empty() => format!("Init:{t}"),
            _ => format!("Init:{n}/{}", inits.len()),
        };
        initializing = true;
        break;
    }
    if !initializing {
        let mut running = false;
        for c in cs.iter().rev() {
            if !c.waiting.is_empty() {
                state = c.waiting.into();
            } else if !c.terminated.is_empty() {
                state = c.terminated.into();
            } else if c.running {
                running = true;
            }
        }
        if state == "Completed" && running {
            state = "Running".into();
        }
    }
    if deleting {
        state = "Terminating".into();
    }
    let side = || ics.iter().filter(|c| sidecars.contains(&c.name));
    let total = specs.len() + sidecars.len();
    let ready_n = cs.iter().chain(side()).filter(|c| c.ready).count();
    let ready = !deleting && phase == "Running" && !specs.is_empty() && ready_n == total;
    let (group, owner) = owner_of(owner_kind, owner_name, hash);
    let text = |s: &str| shown(&cut(s, MAX_FIELD), false);
    let known = |n: &str, all: &[Cs], ok: &dyn Fn(&Cs) -> bool| all.iter().any(|c| c.name == n && ok(c));
    // a shell opens in a container that runs (none while the pod is being deleted); logs are read of any that ran
    let shell: Vec<String> = if deleting {
        vec![]
    } else {
        specs
            .iter()
            .map(|(n, _)| *n)
            .chain(sidecars.iter().copied())
            .chain(ephemerals.iter().map(String::as_str))
            .filter(|n| {
                known(n, &cs, &|c| c.running)
                    || known(n, &ics, &|c| c.running && sidecars.contains(&c.name))
                    || known(n, &ecs, &|c| c.running)
            })
            .map(text)
            .collect()
    };
    let init: Vec<String> = inits.iter().copied().filter(|n| known(n, &ics, &|c| c.ran())).map(text).collect();
    let logged: Vec<String> = inits
        .iter()
        .copied()
        .filter(|n| known(n, &ics, &|c| c.ran()))
        .chain(specs.iter().map(|(n, _)| *n).chain(ephemerals.iter().map(String::as_str)).filter(|n| known(n, &cs, &|c| c.ran()) || known(n, &ecs, &|c| c.ran())))
        .map(text)
        .collect();
    let image = match specs.as_slice() {
        [] => String::new(),
        [(_, one)] => (*one).into(),
        [(_, first), rest @ ..] => format!("{first} +{}", rest.len()),
    };
    let mut i = item(ItemKind::Pod, text(uid), name, text(&image), text(&state), ready, String::new());
    i.group = if group.is_empty() { String::new() } else { format!("{} · {ns}", text(&group)) };
    (i.owner, i.namespace, i.node) = (text(&owner), text(ns), text(node));
    i.ready = format!("{ready_n}/{total}");
    i.restarts = cs.iter().chain(side()).fold(0, |sum: u32, c| sum.saturating_add(c.restarts));
    (i.containers, i.logged, i.init) = (shell, logged, init);
    Some(Some(i))
}

/// A pod list (`PODS`'s output), by the rules of `read`: a program that ended badly says its own words, a line that
/// isn't a pod is counted, not dropped, and at most `MAX_PODS` are kept (`all`: no namespace was named), with a note
/// of how many there were.
pub fn read_pods(out: &[u8], err: &[u8], code: u32, all: bool) -> Result<(Vec<Item>, String), String> {
    if code != 0 {
        return Err(failure("kubectl", code, out, err));
    }
    if out.len() > MAX_OUT {
        return Err("kubectl answered with a list too long to read (over 4 MiB)".into());
    }
    let text = String::from_utf8_lossy(out);
    let warning = words_of(err, b"");
    let (mut items, mut unread, mut first) = (vec![], 0usize, None::<&str>);
    for l in text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.trim().is_empty()) {
        match pod(l) {
            Some(Some(i)) => items.push(i),
            Some(None) => {}
            None => {
                unread += 1;
                first.get_or_insert(l);
            }
        }
    }
    if items.is_empty()
        && let Some(l) = first
    {
        return Err(warning.unwrap_or_else(|| format!("kubectl answered with something that isn't a list of pods: {}", shown(&cut(l, 200), false))));
    }
    let mut said: Vec<String> = warning.into_iter().collect();
    if items.len() > MAX_PODS {
        let n = items.len();
        // what the page shows first (the ready ones) is what is kept
        items.sort_by_key(|i| !i.running);
        items.truncate(MAX_PODS);
        said.push(if all {
            format!("{n} pods run here; the first {MAX_PODS} are shown (ready ones first). Pick a namespace to see the rest.")
        } else {
            format!("{n} pods run in this namespace; the first {MAX_PODS} are shown (ready ones first).")
        });
    }
    if unread > 0 {
        said.push(format!("{unread} line{} of kubectl's list couldn't be read", if unread == 1 { "" } else { "s" }));
    }
    items.sort_by_key(|i| !i.running);
    Ok((items, said.join("\n")))
}

/// A kubectl answer that lists names one on a line (`get namespaces -o name`: `namespace/shop`, `config get-contexts -o name`):
/// the names, with a leading `type/` taken off when `strip` says so, each one a name `ok` takes.
pub fn read_names(out: &[u8], strip: &str, ok: fn(&str) -> bool) -> Vec<String> {
    let mut names: Vec<String> = String::from_utf8_lossy(out).lines().map(|l| l.trim().trim_start_matches(strip).to_string()).filter(|n| ok(n)).collect();
    names.dedup();
    names
}

/// The API server of the context in use, from `config view --minify -o json` (which leaves secrets out of what it
/// prints by itself): its host and port, and nothing else of the file is kept.
pub fn server_of(out: &[u8], err: &[u8], code: u32) -> Result<(String, u16), String> {
    let said = |why: String| format!("couldn't read the cluster's address: {why}");
    if code != 0 {
        return Err(said(failure("kubectl", code, out, err)));
    }
    let v: serde_json::Value = serde_json::from_slice(out).map_err(|_| said("kubectl's config view wasn't JSON".into()))?;
    let server = v.pointer("/clusters/0/cluster/server").and_then(|s| s.as_str()).ok_or_else(|| said("the context names no cluster with a server".into()))?;
    let url: tauri::Url = server.parse().map_err(|_| said(format!("\"{}\" isn't an address", shown(&cut(server, 64), false))))?;
    match (url.host_str(), url.port_or_known_default()) {
        (Some(h), Some(p)) => Ok((h.trim_matches(['[', ']']).to_string(), p)),
        _ => Err(said(format!("\"{}\" has no host and port", shown(&cut(server, 64), false)))),
    }
}

/// Whether a session is a pinned Kubernetes pod or owner: its pod is looked for (`resolve`) each time it opens.
pub fn kube_pin(kind: &Kind) -> bool {
    matches!(kind, Kind::Containers { engine: Engine::Kubernetes, pin: Some(_), .. })
}

/// What a Kubernetes pin names: `pod/NAME` (that pod; with `@UID` only while it is the one with that uid) or
/// `kind/NAME`, an owner (`deployment/web`), whose first ready pod is the one.
enum Want {
    Pod(String, Option<String>),
    Owner(String),
}

fn want(pin: &str) -> Result<Want, String> {
    let (kind, rest) = pin.split_once('/').filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase())).ok_or_else(|| format!("the pin \"{}\" isn't kind/name (deployment/web, pod/web-0)", shown(&cut(pin, 64), false)))?;
    if kind == "pod" {
        let (name, uid) = match rest.split_once('@') {
            Some((n, u)) => (n, Some(u.to_string())),
            None => (rest, None),
        };
        return Ok(Want::Pod(kube_name(name)?.to_string(), uid.filter(|u| !u.is_empty() && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))));
    }
    Ok(Want::Owner(format!("{kind}/{}", kube_name(rest)?)))
}

/// The pod a pinned session opens now, among the pods of its place (`pods` as listed), and the words that open it.
fn choose(place: &Place, open: crate::config::PinOpen, shell: &str, pin: &crate::config::Pin, pods: &[Item], said: &str) -> Result<Vec<String>, String> {
    use crate::config::PinOpen;
    let in_ns = if place.namespace.is_empty() { "any namespace".to_string() } else { place.namespace.clone() };
    let pod = match want(&pin.name)? {
        Want::Pod(name, uid) => {
            let named: Vec<&Item> = pods.iter().filter(|p| p.name == name).collect();
            // A name alone, with no uid, is taken only when it is one pod's: in two namespaces it is neither.
            let spaces: std::collections::BTreeSet<&str> = named.iter().map(|p| p.namespace.as_str()).collect();
            if uid.is_none() && spaces.len() > 1 {
                return Err(format!("A pod named {name} is in several namespaces ({}): name one in the session.", spaces.into_iter().collect::<Vec<_>>().join(", ")));
            }
            let found = named.first().copied().ok_or_else(|| format!("There is no pod named {name} in {in_ns}.{}", cut_note(said)))?;
            let found = uid.as_deref().and_then(|u| named.iter().copied().find(|p| p.id == u)).unwrap_or(found);
            if uid.as_deref().is_some_and(|u| u != found.id) {
                return Err(format!("{name} was made again since this tab was opened, so it is another pod now. Open it from the list again."));
            }
            found
        }
        Want::Owner(owner) => {
            let mine: Vec<&Item> = pods.iter().filter(|p| p.owner == owner).collect();
            let spaces: std::collections::BTreeSet<&str> = mine.iter().map(|p| p.namespace.as_str()).collect();
            if spaces.len() > 1 {
                return Err(format!("{owner} exists in several namespaces ({}): name one in the session.", spaces.into_iter().collect::<Vec<_>>().join(", ")));
            }
            if mine.is_empty() {
                return Err(format!("There is no pod of {owner} in {in_ns}.{}", cut_note(said)));
            }
            // a Job's pod that ended has logs to read; for the rest a pod has to be ready
            let ended = open == PinOpen::Logs && owner.starts_with("job/");
            mine.iter().find(|p| p.running).or_else(|| mine.iter().find(|p| ended && !p.logged.is_empty())).copied().ok_or_else(|| {
                let says: Vec<String> = mine.iter().take(3).map(|p| format!("{} {}", p.name, p.state)).collect();
                format!("None of the {} pod{} of {owner} in {} is ready ({}{}). Press R to try again when one is.", mine.len(), if mine.len() == 1 { "" } else { "s" }, mine[0].namespace, says.join(", "), if mine.len() > 3 { ", …" } else { "" })
            })?
        }
    };
    let open_in = if open == PinOpen::Shell { &pod.containers } else { &pod.logged };
    let container = match (pin.container.as_str(), open_in.as_slice()) {
        ("", [one]) => one.clone(),
        ("", []) if open == PinOpen::Shell => return Err(format!("No container of {} runs, so there is no shell to open.", pod.name)),
        ("", []) => return Err(format!("{} has no logs yet.", pod.name)),
        ("", many) => return Err(format!("{} has containers {}: name one in the pin, so the tab opens in it.", pod.name, many.join(", "))),
        (c, _) if !open_in.iter().any(|n| n == c) => {
            return Err(format!("{} has no container named {} that {} (it has {}).", pod.name, shown(&cut(c, 64), false), if open == PinOpen::Shell { "runs" } else { "has logs" }, if open_in.is_empty() { "none".into() } else { open_in.join(", ") }));
        }
        (c, _) => c.to_string(),
    };
    let target = Target { kind: ItemKind::Pod, name: pod.name.clone(), container, namespace: pod.namespace.clone(), id: pod.id.clone(), elsewhere: String::new(), owner: pod.owner.clone() };
    let action = if open == PinOpen::Shell { Action::Shell { shell: shell.into() } } else { Action::Logs };
    argv(place, &action, Some(&target))
}

/// The words a pinned Kubernetes session runs: its pods are listed (by `go`, which starts a program here or on the
/// server and answers as `Runner::go` does), the one it names is chosen (`choose`), and the shell or logs line is made
/// for it. Done at every start and every Reconnect, so `deployment/web` is whatever pod of it is ready then; with none
/// ready, the words say so and nothing is tried again by itself. The context is the session's, as it is.
pub async fn resolve<F, Fut>(kind: &Kind, go: F) -> Result<Vec<String>, String>
where
    F: FnOnce(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Done, String>>,
{
    let Kind::Containers { pin: Some(pin), .. } = kind else { return Err("not a pinned pod".into()) };
    let (place, shell) = place_of(kind)?;
    // Held to the rules before anything runs.
    want(&pin.name)?;
    let done = go(argv(&place, &Action::List, None)?).await?;
    let (pods, said) = read_pods(&done.out, &done.err, done.code, place.namespace.is_empty())?;
    choose(&place, pin.open, &shell, pin, &pods, &said)
}

// ---- running

/// What a program answered when it ended: its output, its error text and its exit code.
pub struct Done {
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub code: u32,
}

/// How a start failed, before it is said in words (`Runner::go` knows the program).
enum Fail {
    Start(String),
    Missing,
    Closed,
    TooLong(Vec<u8>, Vec<u8>),
}

/// How a command ended, and whether that was at `limit` (then what it had printed).
fn ended(ran: Result<Done, Fail>, program: &str, limit: Duration) -> Result<(Done, bool), String> {
    match ran {
        Ok(done) => Ok((done, false)),
        Err(Fail::TooLong(out, err)) => Ok((Done { out, err, code: 0 }, true)),
        Err(f) => Err(fail_text(f, program, limit)),
    }
}

/// A failed start in words.
fn fail_text(f: Fail, program: &str, limit: Duration) -> String {
    match f {
        Fail::Start(why) => why,
        Fail::Missing => missing(program, None),
        Fail::Closed => "the tab was closed".into(),
        Fail::TooLong(out, err) => match question(&out, &err) {
            Some(q) => format!("{program} may have been waiting for input (its last words were \"{q}\") and was ended after {} seconds", limit.as_secs().max(1)),
            None => format!("{program} took longer than {} seconds and was ended", limit.as_secs().max(1)),
        },
    }
}

/// The 20 seconds a list or an action is given.
const LIMIT: Duration = Duration::from_secs(20);

/// Starts a place's programs: here, or on the server of a saved SSH session over a connection of
/// its own, kept for the next one and ended with the runner (`close`). Every program has its input
/// closed and `limit` to answer, and is ended, with what it started, when that runs out or the
/// runner is closed. Has no `Debug`: the server's login can hold a password.
pub struct Runner {
    how: How,
    limit: Duration,
    closed: tokio::sync::watch::Sender<bool>,
}

enum How {
    Here,
    On(Box<Remote>),
}

struct Remote {
    ssh: Ssh,
    prompt: Prompter,
    conn: tokio::sync::Mutex<Option<Arc<ssh::Conn>>>,
}

impl Runner {
    fn new(how: How, closed: tokio::sync::watch::Sender<bool>) -> Self {
        Self { how, limit: LIMIT, closed }
    }

    /// Programs of this computer, found as a local shell's are (`term.rs` `run_argv`).
    pub fn here() -> Self {
        Self::new(How::Here, tokio::sync::watch::channel(false).0)
    }

    /// Programs of `ssh`'s host, on a connection opened when first needed, with its login, jump host,
    /// gateway and host key rules; its questions go to `prompt` and are taken away when the runner is closed.
    pub fn on(ssh: Ssh, prompt: Prompter) -> Self {
        let closed = tokio::sync::watch::channel(false).0;
        let prompt = prompt.until(closed.subscribe());
        Self::new(How::On(Box::new(Remote { ssh, prompt, conn: Default::default() })), closed)
    }

    #[cfg(test)]
    pub fn with_limit(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    /// The server this runs its programs on, as it was when the runner was made; None: this computer.
    fn server(&self) -> Option<&Ssh> {
        match &self.how {
            How::On(r) => Some(&r.ssh),
            How::Here => None,
        }
    }

    /// Ends what runs (and what waits for a question or a connection) and the connection; nothing runs after.
    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    fn host(&self) -> Option<&str> {
        match &self.how {
            How::Here => None,
            How::On(r) => Some(&r.ssh.target.host),
        }
    }

    /// The connection to the server, opened when there isn't a live one. Several asks at once
    /// open one (and ask its questions once).
    async fn conn(&self, r: &Remote) -> Result<Arc<ssh::Conn>, String> {
        let mut slot = r.conn.lock().await;
        if let Some(c) = slot.as_ref().filter(|c| !c.handle.is_closed()) {
            return Ok(c.clone());
        }
        *slot = None;
        let opts = ssh::Options { agent: false, ..ssh::Options::of(Some(&r.ssh)) };
        let mut closed = self.closed.subscribe();
        let connecting = ssh::connect(&r.ssh.target, r.ssh.jump.as_ref(), &opts, &r.prompt, None);
        let conn = tokio::select! {
            c = connecting => c.map_err(|e| format!("couldn't connect to {}: {e:#}", r.ssh.target.label()))?,
            _ = closed.wait_for(|c| *c) => return Err("the tab was closed".into()),
        };
        let conn = Arc::new(conn);
        *slot = Some(conn.clone());
        Ok(conn)
    }

    /// Runs `words`; the program's answer whatever its exit code, an error when it can't be started,
    /// isn't found, takes longer than the limit or is closed on.
    pub async fn go(&self, words: Vec<String>) -> Result<Done, String> {
        let program = words.first().cloned().unwrap_or_default();
        let done = self.ran(words, self.limit).await?.map_err(|f| fail_text(f, &program, self.limit))?;
        if let Some(host) = self.host()
            && let Some(m) = lacks(&program, host, done.code, &words_of(&done.err, b"").unwrap_or_default())
        {
            return Err(m);
        }
        Ok(done)
    }

    /// Opens the connection now, so a tool can bound the wait for it and its questions before it runs anything.
    pub async fn connected(&self) -> Result<(), String> {
        match &self.how {
            How::Here => Ok(()),
            How::On(r) => self.conn(r).await.map(drop),
        }
    }

    /// Runs `words` for an assistant, here or on the server: what it printed and its exit code whatever that is, and
    /// whether it was ended at `limit` (then what it had printed). Input closed, no terminal.
    pub async fn within(&self, words: Vec<String>, limit: Duration) -> Result<(Done, bool), String> {
        let program = words.first().cloned().unwrap_or_default();
        ended(self.ran(words, limit).await?, &program, limit)
    }

    /// [`Runner::within`] for a command line, which the server's shell runs (ssh.rs `run_shell`).
    pub async fn shell(&self, command: &str, limit: Duration) -> Result<(Done, bool), String> {
        match &self.how {
            How::Here => self.within(vec!["sh".into(), "-c".into(), command.into()], limit).await,
            How::On(r) => {
                let ran = self.ran_on(r, "the command", async |c| ssh::run_shell(c, command, limit).await).await?;
                ended(ran, "the command", limit)
            }
        }
    }

    /// `words` run to their end or to `limit`; the outer error is the connection's.
    async fn ran(&self, words: Vec<String>, limit: Duration) -> Result<Result<Done, Fail>, String> {
        let program = words.first().cloned().unwrap_or_default();
        if *self.closed.borrow() {
            return Err("the tab was closed".into());
        }
        let ran = match &self.how {
            How::Here => {
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let _end = Stopper(stop.clone());
                // The runner's close reaches the program's thread through the same flag.
                let (mut closed, watch) = (self.closed.subscribe(), stop.clone());
                let relay = tokio::spawn(async move {
                    let _ = closed.wait_for(|c| *c).await;
                    watch.store(true, std::sync::atomic::Ordering::Relaxed);
                });
                let r = tokio::task::spawn_blocking({
                    let words = words.clone();
                    move || run_here(words, limit, None, &stop)
                })
                .await;
                relay.abort();
                r.unwrap_or_else(|_| Err(Fail::Start("the program couldn't be waited for".into())))
            }
            How::On(r) => self.ran_on(r, &program, async |c| ssh::run_on(c, &words, limit).await).await?,
        };
        Ok(ran)
    }

    /// `run` on the server's connection, until the tab closes; `what` names it in an error.
    async fn ran_on(
        &self,
        r: &Remote,
        what: &str,
        run: impl AsyncFnOnce(&ssh::Conn) -> anyhow::Result<(Vec<u8>, Vec<u8>, u32)>,
    ) -> Result<Result<Done, Fail>, String> {
        if *self.closed.borrow() {
            return Err("the tab was closed".into());
        }
        let conn = self.conn(r).await?;
        let mut closed = self.closed.subscribe();
        let ran = tokio::select! {
            ran = run(&conn) => ran,
            _ = closed.wait_for(|c| *c) => return Err("the tab was closed".into()),
        };
        match ran {
            Ok((out, err, code)) => Ok(Ok(Done { out, err, code })),
            Err(e) => match e.downcast::<ssh::TimedOut>() {
                Ok(t) => Ok(Err(Fail::TooLong(t.out, t.err))),
                Err(e) if e.is::<ssh::Lost>() => {
                    *r.conn.lock().await = None;
                    Err(format!("the connection to {} was lost", r.ssh.target.host))
                }
                Err(e) => Err(format!("{what} couldn't be run on {}: {e:#}", r.ssh.target.host)),
            },
        }
    }

    /// Runs `words`; its output and error text when it ended well, an error with its own words when it didn't.
    pub async fn run(&self, words: Vec<String>) -> Result<(Vec<u8>, Vec<u8>), String> {
        let program = words.first().cloned().unwrap_or_default();
        let d = self.go(words).await?;
        match d.code {
            0 => Ok((d.out, d.err)),
            code => Err(failure(&program, code, &d.out, &d.err)),
        }
    }
}

/// Runs `words` on `host` over a connection that is up, as `Runner::go` does on a server (a pinned pod's tab, which
/// asks the server which pod is ready on the connection that will run its shell).
pub async fn on_conn(conn: &ssh::Conn, words: Vec<String>, host: &str) -> Result<Done, String> {
    let program = words.first().cloned().unwrap_or_default();
    let done = match ssh::run_on(conn, &words, LIMIT).await {
        Ok((out, err, code)) => Done { out, err, code },
        Err(e) => {
            return Err(match e.downcast::<ssh::TimedOut>() {
                Ok(t) => fail_text(Fail::TooLong(t.out, t.err), &program, LIMIT),
                Err(e) if e.is::<ssh::Lost>() => format!("the connection to {host} was lost"),
                Err(e) => format!("{program} couldn't be run on {host}: {e:#}"),
            });
        }
    };
    match lacks(&program, host, done.code, &words_of(&done.err, b"").unwrap_or_default()) {
        Some(m) => Err(m),
        None => Ok(done),
    }
}

/// Tells a program's thread to stop when the call waiting for it is dropped.
struct Stopper(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Stopper {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The most of a stream that is kept: a hair over what `read` takes, so it can say it was too long.
const MAX_OUT_RAW: usize = MAX_OUT + 1;

/// Starts `words` here and waits for it, on this thread: input closed, output kept (4 MiB of each
/// stream), ended with what it started at `limit` or when `stop` is set. `path` is where a
/// program is looked for (a test's); else the shell's PATH, else the app's.
fn run_here(words: Vec<String>, limit: Duration, path: Option<&std::ffi::OsStr>, stop: &std::sync::atomic::AtomicBool) -> Result<Done, Fail> {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let path = path
        .map(std::ffi::OsString::from)
        .or_else(|| crate::support::shell_env().iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.into()))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let (argv, beside) = crate::term::through_cmd_whole(words, &path).map_err(Fail::Start)?;
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    crate::support::with_shell_env(&mut cmd);
    // No folder is chosen here, so cmd would look in the one xtermium was started in.
    if beside.is_some() || crate::term::is_script(&argv[0]) {
        cmd.env(crate::term::NOT_HERE, "1");
    }
    // cmd looks a `.cmd` up again by its name: the folder it was found in goes first, plainly.
    if let Some(dir) = beside
        && let Ok(p) = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&path)))
    {
        cmd.env("PATH", p);
    }
    let mut cmd = crate::flatpak::on_host(cmd).map_err(|e| Fail::Start(format!("{} couldn't be started on this computer: {e}", argv[0])))?;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    crate::term::no_window(&mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A session of its own: no terminal for a program to ask on, and one group to end.
        // SAFETY: setsid is safe to call between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            })
        };
    }
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Fail::Missing,
        std::io::ErrorKind::PermissionDenied => Fail::Start(format!("{} may not be run here: {e}", argv[0])),
        _ if e.raw_os_error() == Some(193) => {
            Fail::Start(format!("{} on your PATH is a script Windows can't start: give the path of a .exe as the session's program", argv[0]))
        }
        _ => Fail::Start(format!("{} couldn't be started: {e}", argv[0])),
    })?;
    let read = |mut from: Box<dyn Read + Send>| {
        let (buf, done) = (Arc::new(Mutex::new(Vec::<u8>::new())), Arc::new(AtomicBool::new(false)));
        let (b, d) = (buf.clone(), done.clone());
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n @ 1..) = from.read(&mut chunk) {
                ssh::keep_end(&mut b.lock().unwrap(), &chunk[..n], MAX_OUT_RAW);
            }
            d.store(true, Relaxed);
        });
        (buf, done)
    };
    let (out, out_done) = read(Box::new(child.stdout.take().unwrap()));
    let (err, err_done) = read(Box::new(child.stderr.take().unwrap()));
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if stop.load(Relaxed) => {
                end_tree(&mut child);
                return Err(Fail::Closed);
            }
            Ok(None) if started.elapsed() >= limit => {
                // What it printed so far, for telling a question from a slow answer.
                let (mut o, mut e) = (out.lock().unwrap().clone(), err.lock().unwrap().clone());
                ssh::last(&mut o, MAX_OUT_RAW);
                ssh::last(&mut e, MAX_OUT_RAW);
                end_tree(&mut child);
                return Err(Fail::TooLong(o, e));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(Fail::Start(format!("{} couldn't be waited for: {e}", argv[0]))),
        }
    };
    // The rest of what it wrote is on its way; a program it left running may keep the pipes open.
    let waited = std::time::Instant::now();
    while !(out_done.load(Relaxed) && err_done.load(Relaxed)) && waited.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let taken = |b: &Arc<Mutex<Vec<u8>>>| {
        let mut b = std::mem::take(&mut *b.lock().unwrap());
        ssh::last(&mut b, MAX_OUT_RAW);
        b
    };
    // On the host the program is started by its `sh`, which answers 127 for one it can't find.
    if crate::flatpak::inside() && status.code() == Some(127) && String::from_utf8_lossy(&err.lock().unwrap()).contains("not found") {
        return Err(Fail::Missing);
    }
    Ok(Done { out: taken(&out), err: taken(&err), code: status.code().map_or(1, |c| c as u32) })
}

/// Ends the program and what it started. Windows: `taskkill /T` (the child of a `.cmd` shim, which
/// killing the shim alone leaves running). Elsewhere the program's own session (`setsid`) gets
/// TERM, which `sudo` passes on, and KILL two seconds later if anything is still there.
fn end_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let mut kill = std::process::Command::new("taskkill");
        kill.args(["/PID", &child.id().to_string(), "/T", "/F"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        crate::term::no_window(&mut kill);
        let _ = kill.status();
        let _ = child.kill();
        let _ = child.wait();
    }
    #[cfg(unix)]
    {
        let group = -(child.id() as i32);
        // SAFETY: a signal to the group this program started.
        unsafe { libc::kill(group, libc::SIGTERM) };
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < until && !matches!(child.try_wait(), Ok(Some(_))) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Only while the leader is still there: once it is reaped, the group's number may be
        // another's, and nothing is sent to it.
        if matches!(child.try_wait(), Ok(None)) {
            // SAFETY: as above.
            unsafe { libc::kill(group, libc::SIGKILL) };
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// ---- a cluster's address, which the guard reads

/// How long an address read from `config view` is taken as it is (a failed read, a short while, so a kubeconfig put right shows soon).
const CLUSTER_FRESH: Duration = Duration::from_secs(300);
const CLUSTER_FAILED: Duration = Duration::from_secs(30);

pub type Cluster = Result<(String, u16), String>;

static CLUSTERS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, (std::time::Instant, Cluster)>>> = std::sync::LazyLock::new(Default::default);

/// What names a Kubernetes place for its cluster's address: the server it runs on ("" is this computer), the
/// program and the session's own context ("" is the current one). A picked context isn't part of it.
pub fn cluster_key(on: &str, place: &Place) -> String {
    format!("{on}\u{1}{}\u{1}{}", place.program.join("\u{2}"), place.context)
}

/// The key of a saved Kubernetes session, as its tab makes it; None for any other.
pub fn kind_key(kind: &Kind) -> Option<String> {
    let Kind::Containers { engine: Engine::Kubernetes, on, context, program, .. } = kind else { return None };
    let words = program_words(Engine::Kubernetes, if on.is_empty() { program.here() } else { program.there() });
    Some(cluster_key(on, &Place { engine: Engine::Kubernetes, program: words, context: context.clone(), namespace: String::new() }))
}

/// The address last read for `key`, while it counts.
pub fn cluster_known(key: &str) -> Option<Cluster> {
    let map = CLUSTERS.lock().unwrap();
    let (at, r) = map.get(key)?;
    // (A place that names no context goes where the current one points, which can move: its entry is short.)
    let fresh = if r.is_err() || key.ends_with('\u{1}') { CLUSTER_FAILED } else { CLUSTER_FRESH };
    (at.elapsed() < fresh).then(|| r.clone())
}

pub fn cluster_set(key: &str, r: Cluster) {
    cluster_set_aged(key, r, Duration::ZERO);
}

/// `cluster_set` for an answer that is already `age` old (the clock of the tests, which don't sleep).
pub fn cluster_set_aged(key: &str, r: Cluster, age: Duration) {
    let at = std::time::Instant::now().checked_sub(age).unwrap_or_else(std::time::Instant::now);
    CLUSTERS.lock().unwrap().insert(key.into(), (at, r));
}

// ---- what a place's tab does

/// What the page's list shows: the items, the context they came from (to hand back with every
/// action and tab opened from it), what else was said beside them, and for each item whether an
/// action may be offered (`Item::actionable`).
#[derive(Serialize, Clone, Debug)]
pub struct Listed {
    pub items: Vec<Item>,
    pub actionable: Vec<bool>,
    pub context: String,
    /// Kubernetes: the namespace this list was read in, "" for every one.
    pub namespace: String,
    pub said: String,
    /// The server the programs run on ("user@host:port"), "" for this computer: the tab's own, as it was when it opened.
    pub server: String,
}

/// What the pickers offer: the kubeconfig's contexts and the one in use.
#[derive(Serialize, Clone, Debug)]
pub struct Choices {
    pub contexts: Vec<String>,
    pub current: String,
    /// Contexts of the kubeconfig whose names xtermium won't pass to kubectl (written out, cut): not offered.
    pub skipped: Vec<String>,
}

type Answer = Option<Result<Listed, String>>;

/// A place's tab: its engine, its program and the runner that starts it. One list runs at a time:
/// a second ask while one runs gets that one's answer, unless an action finished since (then it
/// starts a fresh list). No `Debug`: the runner may hold a password.
pub struct PlaceTab {
    place: Place,
    runner: Runner,
    /// Counted up each time an action ends: a list that began before it isn't joined after it.
    epoch: std::sync::atomic::AtomicU64,
    seq: std::sync::atomic::AtomicU64,
    listing: Mutex<Option<(u64, u64, tokio::sync::watch::Receiver<Answer>)>>,
    /// The contexts this tab's own lists resolved: an action in a context of none of them is refused.
    resolved: Mutex<std::collections::HashSet<String>>,
    /// What `docker info` said of this node's Swarm, in which context and when: the manager's own name, or nothing
    /// (a worker, no Swarm). A manager stays one until its service list fails; the others are asked again after five
    /// minutes, at a refresh (`recheck`), and in another context, so the poll adds no program for the many who have no Swarm.
    swarm: Mutex<Option<(String, std::time::Instant, Option<String>)>>,
    recheck: std::sync::atomic::AtomicBool,
    /// Whether Podman here is a remote client: asked once (what the program is doesn't change while the tab is open).
    remote: Mutex<Option<bool>>,
    /// Kubernetes: the context and the namespace this tab's pickers chose, for this tab alone (None: the session's own).
    picked: Mutex<(Option<String>, Option<String>)>,
    /// The saved session this tab was opened for (its id, and the server's id): how a tool finds the
    /// tab that is open for a place rather than starting a second program and connection.
    owner: (String, String),
}

/// Takes the running list out of its slot when the one running it ends, however it ends.
struct Slot<'a>(&'a PlaceTab, u64);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut l = self.0.listing.lock().unwrap();
        if l.as_ref().is_some_and(|(seq, ..)| *seq == self.1) {
            *l = None;
        }
    }
}

impl PlaceTab {
    pub fn new(place: Place, runner: Runner) -> Self {
        Self { place, runner, epoch: 0.into(), seq: 0.into(), listing: Mutex::new(None), resolved: Default::default(), swarm: Default::default(), recheck: false.into(), remote: Default::default(), picked: Default::default(), owner: Default::default() }
    }

    /// Says which saved session (`id`, its server's id `on`) this tab is the list of.
    pub fn owned_by(mut self, id: &str, on: &str) -> Self {
        self.owner = (id.into(), on.into());
        self
    }

    /// Whether this is the open tab of the saved session `id` as it is now: same server, same engine,
    /// program, context and namespace, and the server as it connects now (a session changed since the tab opened has another place).
    pub fn serves(&self, id: &str, on: &str, place: &Place, via: Option<&Ssh>) -> bool {
        // A tab whose pickers moved to another cluster or namespace isn't the session's place: what a tool is allowed
        // there was said of the place as saved.
        !id.is_empty() && self.owner.0 == id && self.owner.1 == on && self.place == *place && self.runner.server() == via && *self.picked.lock().unwrap() == (None, None)
    }

    /// Takes `context` as one this tab's lists would have resolved: for a caller that read it itself
    /// (a tool, which shows it to the person before it acts) and acts in exactly that one.
    pub fn knows(&self, context: &str) {
        self.resolved.lock().unwrap().insert(context.into());
    }

    /// Ends the running program and the connection; the tab's asks end with an error.
    pub fn close(&self) {
        self.runner.close();
    }

    /// `list`, after asking again whether this node is a Swarm manager (a person's refresh).
    pub async fn list_fresh(&self) -> Result<Listed, String> {
        self.recheck.store(true, std::sync::atomic::Ordering::Relaxed);
        self.list().await
    }

    /// The place's containers. A second ask while one runs gets its answer.
    pub async fn list(&self) -> Result<Listed, String> {
        use std::sync::atomic::Ordering::Relaxed;
        let epoch = self.epoch.load(Relaxed);
        // The lock is held only in here, never across an await.
        let ask = {
            let mut slot = self.listing.lock().unwrap();
            match slot.as_ref().filter(|(_, e, _)| *e == epoch) {
                Some((_, _, rx)) => Err(rx.clone()),
                None => {
                    let (tx, rx) = tokio::sync::watch::channel(None);
                    let seq = self.seq.fetch_add(1, Relaxed) + 1;
                    *slot = Some((seq, epoch, rx));
                    Ok((tx, seq))
                }
            }
        };
        let (tx, seq) = match ask {
            Ok(mine) => mine,
            Err(mut rx) => {
                let got = rx.wait_for(|a| a.is_some()).await.map_err(|_| "the list was interrupted".to_string())?;
                return got.clone().unwrap_or_else(|| Err("the list was interrupted".into()));
            }
        };
        let _slot = Slot(self, seq);
        let r = self.list_now().await;
        tx.send_replace(Some(r.clone()));
        r
    }

    /// The context a list or an action goes to. An empty one is the engine's current one: its name is
    /// looked up once here and every action and tab from this list carries it, so a click can't go where
    /// the current one moved to. With DOCKER_HOST set, `docker context show` says `default`, and
    /// `--context default` is that DOCKER_HOST (checked on Docker 29), so the name stays true to where the list went.
    /// Podman's is its default connection (`system connection list`), or "" when it has none.
    pub async fn context(&self, place: &Place) -> Result<String, String> {
        if place.engine == Engine::Kubernetes {
            // Named by the session or a picker, or the one in use now (`config current-context`): read once for the list,
            // and every click of it carries it, so a click can't go where the current one moved to.
            let name = if place.context.is_empty() {
                let done = self.runner.go(argv(place, &Action::Context, None)?).await?;
                let name = String::from_utf8_lossy(&done.out).lines().next().unwrap_or("").trim().to_string();
                if done.code != 0 || kube_context(&name).is_err() {
                    return Err(format!(
                        "couldn't tell which context kubectl uses: {}",
                        if done.code != 0 {
                            failure("kubectl", done.code, &done.out, &done.err)
                        } else {
                            format!("the current context is named \"{}\", which xtermium won't pass to kubectl (letters, digits and _ . : / @ + = -, starting with a letter or digit): pick another context above, or name one in the session", shown(&cut(&name, 64), false))
                        }
                    ));
                }
                name
            } else {
                kube_context(&place.context)?.to_string()
            };
            self.resolved.lock().unwrap().insert(name.clone());
            return Ok(name);
        }
        if !place.context.is_empty() {
            return Ok(place.context.clone());
        }
        let program = name_of(place.engine);
        let name = if place.engine == Engine::Podman {
            // A local Podman (Linux) ignores connections: nothing is named and nothing is passed, so a default added
            // later can't send a click elsewhere. A remote client always goes to a connection: the default one, named.
            let known = *self.remote.lock().unwrap();
            let remote = match known {
                Some(r) => r,
                None => {
                    let done = self.runner.go(argv(place, &Action::Remote, None)?).await?;
                    let r = remote_of(&done.out, &done.err, done.code)?;
                    *self.remote.lock().unwrap() = Some(r);
                    r
                }
            };
            if remote {
                let done = self.runner.go(argv(place, &Action::Context, None)?).await?;
                // With none (a Linux Podman that `CONTAINER_HOST` points elsewhere, and no saved connection), plain `podman` goes where
                // that says, for the list and for every click alike: nothing is named and nothing is passed.
                connection_of(&done.out, &done.err, done.code)?
            } else {
                String::new()
            }
        } else {
            let done = self.runner.go(argv(place, &Action::Context, None)?).await?;
            let name = String::from_utf8_lossy(&done.out).lines().next().unwrap_or("").trim().to_string();
            if done.code != 0 || context(&name).is_err() {
                return Err(format!(
                    "couldn't tell which context {program} uses: {}",
                    if done.code != 0 {
                        failure(program, done.code, &done.out, &done.err)
                    } else {
                        format!("it answered \"{}\"", shown(&cut(&name, 64), false))
                    }
                ));
            }
            name
        };
        self.resolved.lock().unwrap().insert(name.clone());
        Ok(name)
    }

    async fn list_now(&self) -> Result<Listed, String> {
        let mut place = self.effective();
        // (whether this list follows the context in use: none named by the session or a picker)
        let followed = place.context.is_empty();
        place.context = self.context(&place).await?;
        let done = self.runner.go(argv(&place, &Action::List, None)?).await?;
        if place.engine == Engine::Kubernetes {
            let all = place.namespace.is_empty();
            let (items, said) = read_pods(&done.out, &done.err, done.code, all).map_err(|e| {
                // A plain refusal to list across namespaces: the program's words, and the way on.
                if all && e.to_lowercase().contains("forbidden") { format!("{e}\nPick a namespace above, or type one: this account may not list pods in every namespace.") } else { e }
            })?;
            self.learn_cluster(&place, followed).await;
            return Ok(Listed { actionable: items.iter().map(Item::actionable).collect(), items, context: place.context, namespace: place.namespace, said, server: self.runner.server().map(|s| s.target.label()).unwrap_or_default() });
        }
        let (mut items, mut said) = read(place.engine, &done.out, &done.err, done.code)?;
        if place.engine == Engine::Docker {
            self.swarm_rows(&place, &mut items, &mut said).await;
        }
        Ok(Listed { actionable: items.iter().map(Item::actionable).collect(), items, context: place.context, namespace: place.namespace, said, server: self.runner.server().map(|s| s.target.label()).unwrap_or_default() })
    }

    /// This tab's place with what its pickers chose in it (Kubernetes).
    fn effective(&self) -> Place {
        let picked = self.picked.lock().unwrap();
        let mut place = self.place.clone();
        if let Some(c) = &picked.0 {
            place.context.clone_from(c);
        }
        if let Some(n) = &picked.1 {
            place.namespace.clone_from(n);
        }
        place
    }

    /// The pickers: this tab lists in `context` and `namespace` from now on ("" is the context in use, every namespace;
    /// None leaves one as it is). The saved session isn't changed. A list under way isn't joined by the next one, and
    /// a click on what it listed still goes where it came from.
    pub fn pick(&self, context: Option<&str>, namespace: Option<&str>) -> Result<(), String> {
        if self.place.engine != Engine::Kubernetes {
            return Err("only Kubernetes has contexts and namespaces to pick".into());
        }
        let context = context.map(|c| if c.is_empty() { Ok(c) } else { kube_context(c) }).transpose()?;
        let namespace = namespace.map(|n| if n.is_empty() { Ok(n) } else { kube_name(n) }).transpose()?;
        let mut picked = self.picked.lock().unwrap();
        if let Some(c) = context {
            picked.0 = Some(c.into());
        }
        if let Some(n) = namespace {
            picked.1 = Some(n.into());
        }
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// The contexts of the kubeconfig and the one in use now (empty when there is none).
    pub async fn choices(&self) -> Result<Choices, String> {
        let place = self.effective();
        let done = self.runner.go(argv(&place, &Action::Contexts, None)?).await?;
        if done.code != 0 {
            return Err(failure("kubectl", done.code, &done.out, &done.err));
        }
        let all = read_names(&done.out, "", |n| !n.is_empty());
        let (contexts, skipped): (Vec<String>, Vec<String>) = all.into_iter().partition(|n| kube_context(n).is_ok());
        let skipped = skipped.iter().map(|n| shown(&cut(n, 64), false)).collect();
        let current = match self.runner.go(argv(&place, &Action::Context, None)?).await {
            Ok(d) if d.code == 0 => String::from_utf8_lossy(&d.out).trim().to_string(),
            _ => String::new(),
        };
        Ok(Choices { contexts, current, skipped })
    }

    /// The namespaces of `context` (a name the page was told: held to the rule); of the one this tab lists in when it has none.
    pub async fn namespaces(&self, context: &str) -> Result<Vec<String>, String> {
        let mut place = self.effective();
        if !context.is_empty() {
            place.context = kube_context(context)?.to_string();
        }
        let done = self.runner.go(argv(&place, &Action::Namespaces, None)?).await?;
        if done.code != 0 {
            return Err(failure("kubectl", done.code, &done.out, &done.err));
        }
        Ok(read_names(&done.out, "namespace/", |n| kube_name(n).is_ok()))
    }

    /// What the guard may know of this tab's cluster: its address for the context a list resolved, read here (never by the guard)
    /// when none counts; and for "" when that list followed the context in use.
    async fn learn_cluster(&self, place: &Place, followed_current: bool) {
        let key = cluster_key(&self.owner.1, place);
        let r = match cluster_known(&key) {
            Some(r) => r,
            None => {
                let r = self.read_address(place).await;
                cluster_set(&key, r.clone());
                r
            }
        };
        // A list that resolved the context in use says which cluster that is now, at every list and with no program of its own: the
        // entry for "" (a saved place naming no context) stays known while the tab lists. A list of a picked context says nothing of it.
        if followed_current {
            cluster_set(&cluster_key(&self.owner.1, &Place { context: String::new(), ..place.clone() }), r);
        }
    }

    async fn read_address(&self, place: &Place) -> Cluster {
        match argv(place, &Action::Cluster, None) {
            Ok(words) => match self.runner.go(words).await {
                Ok(d) => server_of(&d.out, &d.err, d.code),
                Err(e) => Err(format!("couldn't read the cluster's address: {e}")),
            },
            Err(e) => Err(e),
        }
    }

    /// The address of the cluster `context` names, read now (a tool's call is held to the rule of exactly this, and is asked again
    /// before it acts); remembered for the guard.
    pub async fn address(&self, context: &str) -> Cluster {
        let mut place = self.place.clone();
        place.context = context.into();
        let r = self.read_address(&place).await;
        cluster_set(&cluster_key(&self.owner.1, &place), r.clone());
        r
    }

    /// Whether Podman here is a remote client, asked once for this tab.
    async fn is_remote(&self, place: &Place) -> Result<bool, String> {
        let known = *self.remote.lock().unwrap();
        if let Some(r) = known {
            return Ok(r);
        }
        let done = self.runner.go(argv(place, &Action::Remote, None)?).await?;
        let r = remote_of(&done.out, &done.err, done.code)?;
        *self.remote.lock().unwrap() = Some(r);
        Ok(r)
    }

    /// A remote Podman whose list was made with no default connection (nothing named, `CONTAINER_HOST` or nothing): a default added since
    /// is where a plain `podman` goes now, so what was clicked in that list isn't sent (the page checks before a shell, logs or pin).
    async fn default_moved(&self, place: &Place, context: &str) -> Result<(), String> {
        // (A tab that hasn't listed, a tool's own, doesn't know yet whether this Podman is a remote client: it asks, once, and a
        // Podman that can't say isn't taken for a local one.)
        if context.is_empty() && self.place.context.is_empty() && place.engine == Engine::Podman && self.is_remote(place).await? {
            let now = self.runner.go(argv(place, &Action::Context, None)?).await?;
            let now = connection_of(&now.out, &now.err, now.code)?;
            if !now.is_empty() {
                return Err(format!("the list was made with no default connection, and \"{}\" is the default now, which podman would use: refresh the list, then try again", shown(&cut(&now, 64), false)));
            }
        }
        Ok(())
    }

    /// Whether the pod `target` is still the one its row was, before something is done to it or a tab opens on it:
    /// kubectl acts by name, so its uid is read again, in the context of the list it was clicked in. Another uid is a pod
    /// made again under the name (a StatefulSet's); the gap that is left is the time of one kubectl call.
    pub async fn check(&self, target: &Target, context: &str) -> Result<(), String> {
        if self.place.engine == Engine::Podman {
            return self.default_moved(&self.place.clone(), context).await;
        }
        if self.place.engine != Engine::Kubernetes {
            return Ok(());
        }
        if !self.resolved.lock().unwrap().contains(context) {
            return Err("this list is out of date or wasn't read yet: refresh it, then try again".into());
        }
        let mut place = self.place.clone();
        place.context = context.into();
        let done = self.runner.go(argv(&place, &Action::Uid, Some(target))?).await?;
        let (name, ns) = (shown(&cut(&target.name, 64), false), shown(&cut(&target.namespace, 64), false));
        if done.code != 0 {
            let said = failure("kubectl", done.code, &done.out, &done.err);
            return Err(if said.contains("NotFound") || said.contains("not found") { format!("{name} is gone from {ns}: {said}") } else { said });
        }
        match String::from_utf8_lossy(&done.out).trim() {
            "" => Err(format!("kubectl didn't say which pod {name} is now: look again")),
            uid if uid == target.id => Ok(()),
            _ => Err(format!("{name} in {ns} was made again since the list was read, so it is another pod now: refresh the list and look again")),
        }
    }

    /// The manager's own name when this node is a Swarm manager. `info` is asked on the first list, at a refresh, after
    /// five minutes for a node that isn't one, and again once the service list says it no longer is.
    async fn manager(&self, place: &Place) -> Option<String> {
        use std::sync::atomic::Ordering::Relaxed;
        let fresh = self.recheck.swap(false, Relaxed);
        if let Some((context, at, manager)) = self.swarm.lock().unwrap().as_ref()
            && *context == place.context
            && !fresh
            && (manager.is_some() || at.elapsed() < Duration::from_secs(300))
        {
            return manager.clone();
        }
        // One that can't say is remembered as a node with no Swarm: asked again at a refresh or after five minutes, not at every poll.
        let done = match argv(place, &Action::Info, None) {
            Ok(words) => self.runner.go(words).await.ok().filter(|d| d.code == 0),
            Err(_) => None,
        };
        let manager = done.and_then(|d| swarm_of(&d.out));
        *self.swarm.lock().unwrap() = Some((place.context.clone(), std::time::Instant::now(), manager.clone()));
        manager
    }

    /// Adds a manager's services, and their tasks under them, to the containers of the list. What fails here is said
    /// beside the list and never costs it: a worker, or no Swarm, asks for nothing more than `info`.
    async fn swarm_rows(&self, place: &Place, items: &mut Vec<Item>, said: &mut String) {
        let Some(node) = self.manager(place).await else { return };
        let mut note = |text: String| {
            if !said.is_empty() {
                said.push('\n');
            }
            said.push_str(&text);
        };
        let asked = async |action: Action| -> Result<Done, String> {
            let done = self.runner.go(argv(place, &action, None)?).await?;
            if done.code != 0 {
                return Err(failure(name_of(place.engine), done.code, &done.out, &done.err));
            }
            Ok(done)
        };
        let (services, more) = match asked(Action::Services).await.and_then(|d| read_services(&d.out, &d.err, d.code)) {
            Ok(r) => r,
            Err(e) => {
                // Maybe no longer a manager (it stepped down, or left; the daemon's words differ while it does): what the
                // node is now is asked at the next list, which costs one program while this keeps failing.
                *self.swarm.lock().unwrap() = None;
                note(format!("The services couldn't be listed: {e}"));
                return;
            }
        };
        if !more.is_empty() {
            note(more);
        }
        let names: Vec<String> = services.iter().filter(|s| s.actionable()).map(|s| s.name.clone()).collect();
        if !names.is_empty() {
            match asked(Action::Tasks(names)).await.and_then(|d| read_tasks(&d.out, &d.err, d.code, &node, items)) {
                Ok((tasks, more)) => {
                    if !more.is_empty() {
                        note(more);
                    }
                    items.extend(services);
                    items.extend(tasks);
                    return;
                }
                Err(e) => note(format!("The tasks couldn't be read: {e}")),
            }
        }
        items.extend(services);
    }

    /// `start`, `stop`, `restart` (the program's own answer, usually the name) or `details`
    /// (the engine's own text, secrets left out), on `target`, in the context `context` the list
    /// came with unless the session names one.
    pub async fn act(&self, target: &Target, action: &str, context: &str) -> Result<String, String> {
        let a = match action {
            "start" => Action::Start,
            "stop" => Action::Stop,
            "restart" => Action::Restart,
            "details" => Action::Details,
            other => return Err(format!("\"{}\" isn't something to do to a container here", shown(&cut(other, 32), false))),
        };
        if self.place.engine == Engine::Kubernetes {
            return self.act_kube(target, a, context).await;
        }
        let mut place = self.place.clone();
        // The session's own context is used as it is. Otherwise the one sent must be one of this
        // tab's lists: an empty or unknown one would act on whatever is current by now.
        if place.context.is_empty() {
            if !self.resolved.lock().unwrap().contains(context) {
                return Err("this list is out of date or wasn't read yet: refresh it, then try again".into());
            }
            place.context = context.into();
            self.default_moved(&place, context).await?;
        }
        let words = argv(&place, &a, Some(target))?;
        let program = words[0].clone();
        let done = self.runner.go(words).await;
        // The next list is a fresh one, the action's outcome in it.
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let done = done?;
        if done.code != 0 {
            return Err(failure(&program, done.code, &done.out, &done.err));
        }
        let text = String::from_utf8_lossy(&done.out);
        Ok(match a {
            Action::Details => details(&text)?,
            _ => shown(text.trim(), true),
        })
    }

    /// `Runner::connected`.
    pub async fn connected(&self) -> Result<(), String> {
        self.runner.connected().await
    }

    /// `Action::Exec` or `Action::Tail` on `target` in `context`, held to the list it came from as `act` is (a pod's uid
    /// is read again first). See `Runner::within` for the answer.
    pub async fn answered(&self, target: &Target, a: Action, context: &str, limit: Duration) -> Result<(Done, bool), String> {
        let mut place = self.place.clone();
        if place.context.is_empty() || place.engine == Engine::Kubernetes {
            if !self.resolved.lock().unwrap().contains(context) {
                return Err("this list is out of date or wasn't read yet: refresh it, then try again".into());
            }
            place.context = context.into();
        }
        let words = argv(&place, &a, Some(target))?;
        self.check(target, context).await?;
        self.runner.within(words, limit).await
    }

    /// `details` or `restart` of the pod `target`, in the context of the list it was clicked in (one of this tab's lists). The
    /// words are made first (a pod whose owner can't restart is refused before anything runs), then the pod's uid is read
    /// again (`check`), then the program runs.
    async fn act_kube(&self, target: &Target, a: Action, context: &str) -> Result<String, String> {
        let mut place = self.place.clone();
        if !self.resolved.lock().unwrap().contains(context) {
            return Err("this list is out of date or wasn't read yet: refresh it, then try again".into());
        }
        place.context = context.into();
        let words = argv(&place, &a, Some(target))?;
        let details = matches!(a, Action::Details);
        // Details read the pod once and compare its own uid; the rest read the uid again first.
        if !details {
            self.check(target, context).await?;
        }
        let program = words[0].clone();
        let done = self.runner.go(words).await;
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let done = done?;
        if done.code != 0 {
            let said = failure(&program, done.code, &done.out, &done.err);
            return Err(if details && (said.contains("NotFound") || said.contains("not found")) { format!("{} is gone from {}: {said}", shown(&cut(&target.name, 64), false), shown(&cut(&target.namespace, 64), false)) } else { said });
        }
        let text = String::from_utf8_lossy(&done.out);
        if details {
            let events = match self.runner.go(argv(&place, &Action::Events, Some(target))?).await {
                Ok(d) if d.code == 0 => Ok(String::from_utf8_lossy(&d.out).into_owned()),
                Ok(d) => Err(failure(&program, d.code, &d.out, &d.err)),
                Err(e) => Err(e),
            };
            return kube_details(&text, &target.id, events.as_deref().map_err(|e| e.clone()));
        }
        Ok(shown(text.trim(), true))
    }
}

// ---- the tools (`containers`, `container`)

/// The place a tool names, among the saved sessions of the workspace in use: by "folder/name", by
/// name or by id, the first of those that is a Containers place. A pinned container isn't one: it is
/// opened as a session. The guard and the tools both find it here, so what is checked is what runs.
pub fn place_session(store: &crate::config::Store, want: &str) -> Result<usize, String> {
    let is_place = |s: &crate::config::Session| matches!(s.kind, Kind::Containers { pin: None, .. });
    let full = |s: &crate::config::Session| if s.folder.is_empty() { s.name.clone() } else { format!("{}/{}", s.folder, s.name) };
    let by: [&dyn Fn(&crate::config::Session) -> bool; 3] = [&|s| full(s) == want, &|s| s.name == want, &|s| !s.id.is_empty() && s.id == want];
    if let Some(i) = by.iter().find_map(|f| store.sessions.iter().position(|s| is_place(s) && f(s))) {
        return Ok(i);
    }
    let shown_want = shown(&cut(want, 64), false);
    match by.iter().find_map(|f| store.sessions.iter().find(|s| f(s) && !matches!(s.kind, Kind::Agent { .. }))) {
        Some(s) if matches!(s.kind, Kind::Containers { .. }) => Err(format!("\"{shown_want}\" is a pinned container: open it with open, and name its place here")),
        Some(_) => Err(format!("\"{shown_want}\" isn't a Containers session")),
        None => Err(format!("no session named {shown_want}")),
    }
}

/// What `container` is asked to do: the container's name (refused unless `named` takes it) and the
/// action, one of those a tool has. `details` is not one: it is a page's.
pub fn asked(args: &serde_json::Value) -> Result<(String, &'static str), String> {
    let text = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or_default();
    let name = named(text("name"))?.to_string();
    let action = match text("action") {
        "shell" => "shell",
        "logs" => "logs",
        "exec" if text("command").trim().is_empty() => return Err("exec needs a \"command\"".into()),
        "exec" => "exec",
        "start" => "start",
        "stop" => "stop",
        "restart" => "restart",
        other => return Err(format!("\"{}\" isn't something a tool does to a container (shell, logs, exec, start, stop or restart)", shown(&cut(other, 32), false))),
    };
    Ok((name, action))
}

/// Whether an action is one the person is asked about whatever the rule says.
pub fn always_asked(action: &str) -> bool {
    matches!(action, "stop" | "restart")
}

/// The row a tool's name means: `service/NAME` is a Swarm service, any other name a container, or a task by its
/// container's name (`web.1.<task id>`). A container and a service may share a name, so the prefix tells them apart.
pub fn find<'a>(items: &'a [Item], name: &str) -> Option<&'a Item> {
    match name.strip_prefix("service/") {
        Some(s) if !s.is_empty() => items.iter().find(|i| i.kind == ItemKind::Service && i.name == s),
        Some(_) => None,
        None => items.iter().find(|i| matches!(i.kind, ItemKind::Container | ItemKind::Task) && i.name == name),
    }
}

/// The pod a tool names: by name, and by namespace when it gives one (the same name in two namespaces is two pods, and
/// a name that fits both is refused with the namespaces, never taken for the first).
pub fn find_pod<'a>(items: &'a [Item], name: &str, namespace: &str, said: &str) -> Result<&'a Item, String> {
    let there = |i: &&Item| i.kind == ItemKind::Pod && i.name == name && (namespace.is_empty() || i.namespace == namespace);
    let mut all = items.iter().filter(there);
    match (all.next(), all.next()) {
        (Some(one), None) => Ok(one),
        (Some(a), Some(b)) => {
            let spaces: Vec<&str> = [a, b].into_iter().chain(all).map(|i| i.namespace.as_str()).collect();
            Err(format!("a pod named {name} is in several namespaces ({}): give one as `namespace`", spaces.join(", ")))
        }
        (None, _) => Err(format!(
            "no pod named \"{}\"{} here: give a name exactly as `containers` lists it (a part of a name isn't one){}",
            shown(&cut(name, 64), false),
            if namespace.is_empty() { String::new() } else { format!(" in namespace {}", shown(&cut(namespace, 64), false)) },
            cut_note(said)
        )),
    }
}

/// What to add to "not found" when the list it was looked for in was cut at `MAX_PODS` (`read_pods`' note).
fn cut_note(said: &str) -> &'static str {
    if said.contains(CUT_WORDS) { " The list was cut at 2,000 pods and the pod may be in the rest: name its namespace." } else { "" }
}

/// The container of `pod` a shell or logs go to: the one asked for, which has to be one that has them, or the only one.
pub fn pod_container(pod: &Item, action: &str, wanted: &str) -> Result<String, String> {
    let here = if action == "shell" { &pod.containers } else { &pod.logged };
    match (wanted, here.as_slice()) {
        ("", [one]) => Ok(one.clone()),
        ("", []) => Err(format!("{} has no container {}", pod.name, if action == "shell" { "that runs, so there is no shell to open" } else { "with logs to read yet" })),
        ("", many) => Err(format!("{} has containers {}: name one as `container`", pod.name, many.join(", "))),
        (w, _) if here.iter().any(|n| n == w) => Ok(w.into()),
        (w, many) => Err(format!("{} has no container named {} that {} (it has {})", pod.name, shown(&cut(w, 64), false), if action == "shell" { "runs" } else { "has logs" }, if many.is_empty() { "none".into() } else { many.join(", ") })),
    }
}

/// The name a tool takes `item` by (`find` finds it again).
pub fn tool_name(i: &Item) -> String {
    if i.kind == ItemKind::Service { format!("service/{}", i.name) } else { i.name.clone() }
}

/// What an action is done to: the row as the list gave it.
pub fn target_of(i: &Item) -> Target {
    Target { kind: i.kind, name: i.name.clone(), container: String::new(), namespace: i.namespace.clone(), id: i.id.clone(), elsewhere: if i.here { String::new() } else { i.node.clone() }, owner: i.owner.clone() }
}

/// Whether a tool may do `action` (shell, logs, start, stop or restart) to `item`, by the words of the command that
/// would run: a refusal is the sentence a person gets, found before anyone is asked.
pub fn allowed(place: &Place, item: &Item, action: &str) -> Result<(), String> {
    let a = match action {
        "shell" => Action::Shell { shell: String::new() },
        "logs" => Action::Logs,
        "exec" => Action::Exec(String::new()),
        "start" => Action::Start,
        "stop" => Action::Stop,
        "restart" => Action::Restart,
        other => return Err(format!("\"{}\" isn't something a tool does to a container", shown(&cut(other, 32), false))),
    };
    argv(place, &a, Some(&target_of(item))).map(|_| ())
}

/// The answer of `containers`: the list's items without their empty fields, those matching `grep`
/// (against name, image, state, group and node), the first `limit`; what was left out is counted.
pub fn answer(l: &Listed, grep: Option<&regex::Regex>, limit: usize) -> serde_json::Value {
    use serde_json::{Value, json};
    let kept: Vec<(&Item, bool)> = l
        .items
        .iter()
        .zip(&l.actionable)
        .filter(|(i, _)| grep.is_none_or(|re| [&i.name, &i.image, &i.state, &i.group, &i.node].iter().any(|f| re.is_match(f))))
        .map(|(i, a)| (i, *a))
        .collect();
    let items: Vec<Value> = kept
        .iter()
        .take(limit)
        .map(|(i, ok)| {
            let mut v = json!({ "name": tool_name(i), "image": i.image, "state": i.state, "ports": i.ports, "group": i.group, "node": i.node, "namespace": i.namespace, "restarts": (i.restarts > 0).then_some(i.restarts), "ready": i.ready, "owner": i.owner });
            if !matches!(i.kind, ItemKind::Container | ItemKind::Pod) {
                v["kind"] = json!(i.kind);
            }
            // Listed, drawn as text, and not something a tool can act on: its name isn't one the engines take.
            v["refused"] = json!(!ok);
            crate::automation::lean(v)
        })
        .collect();
    let mut out = json!({ "context": l.context, "items": items, "said": l.said });
    if kept.len() > items.len() {
        out["more"] = json!(kept.len() - items.len());
    }
    crate::automation::lean(out)
}

/// Environment variables whose values aren't secret and are worth seeing; every other value in an
/// `Env` list is left out (a value may be a secret whatever its name says).
fn plain_env(name: &str) -> bool {
    matches!(name, "PATH" | "HOME" | "LANG" | "LC_ALL" | "TZ" | "TERM" | "HOSTNAME" | "PWD" | "SHELL" | "USER" | "SHLVL")
        || name.ends_with("_VERSION")
        || name.ends_with("_HOME")
}

/// Strings of an `inspect` that say what the engine itself made or what is plainly about the
/// container's identity: kept. Every other string is left out (a person typed it, or may have).
fn harmless_key(key: &str) -> bool {
    matches!(
        key,
        "Id" | "ID" | "Created" | "Path" | "Image" | "Name" | "Driver" | "Platform" | "Status" | "StartedAt" | "FinishedAt" | "Hostname" | "Domainname"
            | "WorkingDir" | "ResolvConfPath" | "HostnamePath" | "HostsPath" | "LogPath" | "Type" | "Source" | "Destination" | "Mode"
            | "Propagation" | "IPAddress" | "Gateway" | "MacAddress" | "NetworkID" | "EndpointID" | "GlobalIPv6Address" | "IPv6Gateway"
            | "MountLabel" | "ProcessLabel" | "AppArmorProfile" | "NetworkMode" | "RestartPolicy" | "Isolation" | "CgroupnsMode"
            | "IpcMode" | "PidMode" | "UsernsMode" | "UTSMode" | "VolumeDriver" | "Health" | "SandboxKey" | "SandboxID" | "Pid"
            // Podman's own: what ran it, where it keeps it, what it was made from
            | "ImageName" | "ImageDigest" | "OCIRuntime" | "OCIConfigPath" | "StaticDir" | "ConmonPidFile" | "PidFile" | "Pod" | "Namespace" | "StopSignal"
            | "Bridge" | "LinkLocalIPv6Address" | "BoundingCaps" | "EffectiveCaps" | "InheritableCaps" | "PermittedCaps" | "AmbientCaps" | "CgroupManager" | "CgroupMode" | "Cgroups" | "Runtime" | "OciVersion" | "CheckpointedAt" | "RestoredAt"
            // a Swarm service's own: how it is published, restarted and updated
            | "Protocol" | "PublishMode" | "Condition" | "FailureAction" | "Order" | "Architecture" | "OS" | "Addr" | "CreatedAt" | "UpdatedAt" | "Target"
    ) || key.starts_with("HostPort") || key == "HostIp"
}

/// Keys whose strings a person may have written (a mount's source, a name): kept only when they hold no login or address (`plain_text`).
fn written(key: &str) -> bool {
    matches!(key, "Name" | "Source" | "Target" | "Destination" | "Namespace")
}

/// A name or a path with no user, password or address in it: no `@` (`//user:pass@host/share`, `user@host:/x`) and no `scheme://`.
fn plain_text(s: &str) -> bool {
    !s.contains('@') && !s.contains("://")
}

/// Labels that say what built or grouped the container, and nothing a person types in: kept.
fn harmless_label(key: &str) -> bool {
    key.starts_with("com.docker.compose.") && !key.ends_with(".config-hash") || key.starts_with("org.opencontainers.image.")
}

/// Every string in `v` left out.
fn blank(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::String(s) => *s = "[left out]".into(),
        serde_json::Value::Array(a) => a.iter_mut().for_each(blank),
        serde_json::Value::Object(m) => m.values_mut().for_each(blank),
        _ => {}
    }
}

/// Hides what `inspect` can't vouch for in `v`, in place; `key` is the name it was found under,
/// `free` whether it is in a map a person fills in (Labels and the like), where a value is kept only
/// for a harmless label.
fn hide(v: &mut serde_json::Value, key: &str, free: bool, kube: bool) {
    use serde_json::Value;
    const LEFT: &str = "[left out]";
    match v {
        Value::String(s) => {
            let keep = match (kube, free) {
                (true, true) => kube_label(key),
                (true, false) => kube_harmless(key, s),
                (false, true) => harmless_label(key),
                (false, false) => harmless_key(key) && (!written(key) || plain_text(s)),
            };
            if !keep {
                *s = LEFT.into();
            }
        }
        Value::Array(a) if key == "Env" && !free => {
            for e in a {
                let entry = e.as_str().map(str::to_string);
                *e = match entry.as_deref().map(|s| (s, s.split_once('='))) {
                    Some((_, Some((name, _)))) if !plain_env(name) => Value::String(format!("{name}={LEFT}")),
                    Some((s, _)) => Value::String(s.into()),
                    None => Value::String(LEFT.into()),
                };
            }
        }
        // A secret's or a config's file name is the name of a secret: nothing of it is kept.
        Value::Array(a) if matches!(key, "Secrets" | "Configs") && !free => a.iter_mut().for_each(blank),
        // A pod's `env` is a list of {name, value}: a value stays only for a plain name, as in Docker's `Env`.
        Value::Array(a) if key == "env" && kube && !free => {
            for e in a {
                let plain = e.get("name").and_then(|n| n.as_str()).is_some_and(plain_env);
                if let Some(o) = e.as_object_mut() {
                    for (k, x) in o.iter_mut() {
                        if k == "value" && plain && x.as_str().is_some() {
                            continue;
                        }
                        hide(x, k, false, true);
                    }
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|e| hide(e, key, free, kube)),
        Value::Object(m) => {
            let is_free = matches!(key, "Labels" | "Annotations" | "Options" | "DriverOpts" | "Sysctls" | "StorageOpt" | "Tmpfs" | "labels" | "annotations" | "nodeSelector" | "matchLabels" | "data" | "stringData" | "binaryData");
            for (k, x) in m.iter_mut() {
                // a log driver's `Config` map is the person's; the container's own `Config` isn't
                let child_free = is_free || free || (k == "Config" && key == "LogConfig");
                // a value in a map the person fills in is looked up by its key, inside it by that key
                hide(x, k, child_free, kube);
            }
        }
        _ => {}
    }
}

/// An engine's description (`docker inspect`'s JSON) with what can't be vouched for left out: the
/// names and the shape stay, every value is `[left out]` but those that are the engine's own
/// (`harmless_key`, a compose or image label, the plain `Env` ones), the numbers and the
/// booleans. That covers `Cmd`, `Entrypoint`, `Args`, a health check's test, the labels, the
/// options of a log driver, mounts and networks the person set up. The logs' filter
/// (`term::redacted`) goes over it as a second pass. What isn't the JSON of an inspect isn't shown
/// raw: the error says it couldn't be read. Keys come out in alphabetical order (the JSON is
/// read into a sorted map), and indented by four as Docker does.
pub fn details(text: &str) -> Result<String, String> {
    use serde::Serialize;
    let mut v: serde_json::Value = serde_json::from_str(text).map_err(|_| "the engine's description couldn't be read as JSON, so it isn't shown")?;
    if !v.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|x| x.is_object())) {
        return Err("the engine's description isn't the list of objects expected, so it isn't shown".into());
    }
    hide(&mut v, "", false, false);
    let mut out = vec![];
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    v.serialize(&mut serde_json::Serializer::with_formatter(&mut out, fmt)).map_err(|e| e.to_string())?;
    Ok(shown(&crate::term::redacted(&String::from_utf8_lossy(&out)), true))
}

/// Whether an image reference carries a login (`user:pass@registry/x`, `https://…`): a digest (`@sha256:…`) isn't one.
fn plain_image(s: &str) -> bool {
    !s.contains("://") && s.match_indices('@').all(|(i, _)| is_digest(&s[i + 1..]))
}

/// What follows an `@` in an image reference when it is a digest: `sha256:` or `sha512:` and at least eight hex digits.
fn is_digest(rest: &str) -> bool {
    rest.strip_prefix("sha256:").or_else(|| rest.strip_prefix("sha512:")).is_some_and(|h| h.chars().take_while(char::is_ascii_hexdigit).count() >= 8)
}

/// What a pod's JSON says that the engine made, by key (a person's words aren't here: commands, arguments, probes, messages,
/// annotations, paths, an environment value, a secret's key). A name or a path stays only when it holds no login or address.
fn kube_harmless(key: &str, s: &str) -> bool {
    match key {
        "name" | "namespace" | "mountPath" | "containerName" => plain_text(s),
        "image" | "imageID" => plain_image(s),
        "uid" | "nodeName" | "phase" | "kind" | "apiVersion" | "resourceVersion" | "generation" | "type" | "status" | "reason" | "lastTransitionTime" | "lastProbeTime" | "creationTimestamp"
        | "deletionTimestamp" | "startTime" | "startedAt" | "finishedAt" | "containerID" | "podIP" | "hostIP" | "ip" | "qosClass" | "restartPolicy" | "dnsPolicy" | "schedulerName"
        | "serviceAccountName" | "serviceAccount" | "preemptionPolicy" | "imagePullPolicy" | "terminationMessagePath" | "terminationMessagePolicy" | "protocol" | "operator" | "effect"
        | "tolerationSeconds" | "cpu" | "memory" | "ephemeral-storage" | "controller" | "blockOwnerDeletion" | "restartPolicyRule" | "hostname" => true,
        _ => false,
    }
}

/// The labels Kubernetes puts on what it makes (a controller's names for its pods); every other label's value is a person's.
fn kube_label(key: &str) -> bool {
    matches!(
        key,
        "pod-template-hash" | "controller-revision-hash" | "controller-uid" | "job-name" | "batch.kubernetes.io/job-name" | "batch.kubernetes.io/controller-uid" | "statefulset.kubernetes.io/pod-name" | "apps.kubernetes.io/pod-index"
    )
}

/// `s` with the login of any address or image reference in it left out: in a word with an `@` that isn't a digest's (`@sha256:`), what
/// stands before the `@` (after a `scheme://`) is `[left out]`.
fn hide_logins(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        // the last `@` that isn't a digest's: a password may hold an `@` of its own
        if let Some((at, _)) = word.rmatch_indices('@').find(|(i, _)| !is_digest(&word[i + 1..])) {
            let from = word.find("://").map_or(0, |i| i + 3);
            if from <= at {
                out.push_str(&word[..from]);
                out.push_str("[left out]");
                out.push_str(&word[at..]);
                word.clear();
                return;
            }
        }
        out.push_str(word);
        word.clear();
    };
    for ch in s.chars() {
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | '(' | ')') {
            flush(&mut word, &mut out);
            out.push(ch);
        } else {
            word.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Events whose message can hold what a probe or a command printed: it is left out. (Every other message goes through the logs' filter.)
fn echoes_output(reason: &str, message: &str) -> bool {
    matches!(reason, "Unhealthy" | "ProbeWarning" | "FailedPostStartHook" | "FailedPreStopHook") || message.to_lowercase().contains("probe failed") || message.contains("exited with")
}

/// A pod's Details: its JSON (`get pod -o json`, its uid the row's) through the walker of the other engines' Details (names and the shape
/// stay, every value goes unless the engine made it, `managedFields` are dropped), and its events (`get events` for its uid; `events` is
/// what that answered, or why it couldn't). A message is free text: it goes through the logs' filter, and the message of a failed probe
/// or command, which can echo output, is left out. The whole is a JSON text with the pod and its events.
pub fn kube_details(pod: &str, uid: &str, events: Result<&str, String>) -> Result<String, String> {
    use serde::Serialize;
    use serde_json::{Value, json};
    const NOT_SHOWN: &str = "kubectl's description of the pod couldn't be read as a pod's, so it isn't shown";
    let mut v: Value = serde_json::from_str(pod).map_err(|_| NOT_SHOWN)?;
    if v.get("kind").and_then(Value::as_str) != Some("Pod") || !v.get("metadata").is_some_and(Value::is_object) {
        return Err(NOT_SHOWN.into());
    }
    if v.pointer("/metadata/uid").and_then(Value::as_str) != Some(uid) {
        return Err("that pod was made again since the list was read, so it is another pod now: refresh the list and look again".into());
    }
    if let Some(m) = v["metadata"].as_object_mut() {
        m.remove("managedFields");
    }
    hide(&mut v, "", false, true);
    let said = |s: &str| shown(&crate::term::redacted(&cut(s, MAX_SAID)), true);
    let events = match events {
        Err(why) => json!(format!("couldn't be read: {}", said(&why))),
        Ok(text) => match serde_json::from_str::<Value>(text).ok().and_then(|e| e.get("items").and_then(Value::as_array).cloned()) {
            None => json!("couldn't be read: kubectl's answer wasn't a list of events"),
            Some(mut items) => {
                let at = |e: &Value| e.get("lastTimestamp").or(e.get("eventTime")).and_then(Value::as_str).unwrap_or("").to_string();
                items.sort_by_key(at);
                let n = items.len().saturating_sub(50);
                Value::Array(
                    items
                        .into_iter()
                        .skip(n)
                        .map(|e| {
                            let s = |p: &str| e.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
                            let (reason, message) = (s("/reason"), s("/message"));
                            let from = [s("/source/component"), s("/reportingComponent")].into_iter().find(|f| !f.is_empty()).unwrap_or_default();
                            json!({
                                "type": said(&s("/type")),
                                "reason": said(&reason),
                                "count": e.get("count").and_then(Value::as_u64).unwrap_or(1),
                                "last": said(&at(&e)),
                                "from": said(&from),
                                "object": said(&s("/involvedObject/fieldPath")),
                                "message": if echoes_output(&reason, &message) { "[left out]".to_string() } else { said(&hide_logins(message.trim())) },
                            })
                        })
                        .collect(),
                )
            }
        },
    };
    let (mut out, fmt) = (vec![], serde_json::ser::PrettyFormatter::with_indent(b"    "));
    json!({ "pod": v, "events": events }).serialize(&mut serde_json::Serializer::with_formatter(&mut out, fmt)).map_err(|e| e.to_string())?;
    Ok(shown(&crate::term::redacted(&String::from_utf8_lossy(&out)), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    const PS: &[u8] = include_bytes!("containers/samples/docker-ps.jsonl");
    const INSPECT: &str = include_str!("containers/samples/docker-inspect.json");

    fn place(program: &[&str], context: &str) -> Place {
        Place {
            engine: Engine::Docker,
            program: program.iter().map(|s| s.to_string()).collect(),
            context: context.into(),
            namespace: String::new(),
        }
    }

    fn target(name: &str) -> Target {
        Target { kind: ItemKind::Container, name: name.into(), container: String::new(), namespace: String::new(), id: String::new(), elsewhere: String::new(), owner: String::new() }
    }

    fn v(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    fn line(p: &Place, a: &Action, t: Option<&Target>) -> Vec<String> {
        argv(p, a, t).unwrap()
    }

    /// What `read` makes of a list that ended well.
    fn items(out: &[u8], err: &[u8]) -> Vec<Item> {
        read(Engine::Docker, out, err, 0).unwrap().0
    }

    /// What `containers` answers: lean, narrowed by a pattern, bounded with the rest counted, and a name the
    /// engines wouldn't take marked, written out.
    #[test]
    fn the_list_a_tool_gets_is_lean_and_bounded() {
        let mut items = items(PS, b"");
        let first = items[0].name.clone();
        items.push(Item { name: "web\u{202e}x; rm".into(), ..items[0].clone() });
        let actionable = items.iter().map(Item::actionable).collect();
        let l = Listed { items, actionable, context: "desktop-linux".into(), namespace: String::new(), said: String::new(), server: String::new() };
        let all = answer(&l, None, 1000);
        assert_eq!(all["context"], "desktop-linux");
        let list = all["items"].as_array().unwrap();
        assert_eq!(list.len(), l.items.len());
        for i in list {
            assert!(i["name"].is_string() && i.get("kind").is_none() && i.get("running").is_none() && i.get("said").is_none(), "empty and known fields left out: {i}");
            assert!(i.as_object().unwrap().values().all(|v| v != "" && v != &serde_json::json!(false)), "{i}");
        }
        assert_eq!(list.last().unwrap()["refused"], true, "{}", list.last().unwrap());
        assert!(list[0].get("refused").is_none());
        assert!(all.get("more").is_none() && all.get("said").is_none());
        // a bound, and what it left out
        let few = answer(&l, None, 2);
        assert_eq!((few["items"].as_array().unwrap().len(), few["more"].as_u64()), (2, Some(l.items.len() as u64 - 2)));
        // a pattern narrows first, on name, image and state
        let re = regex::Regex::new(&regex::escape(&first)).unwrap();
        let some = answer(&l, Some(&re), 1000);
        assert!(some["items"].as_array().unwrap().iter().all(|i| i["name"] == first.as_str()) && !some["items"].as_array().unwrap().is_empty());
        let none = answer(&l, Some(&regex::Regex::new("^no such thing$").unwrap()), 10);
        assert!(none.get("items").is_none() && none["context"] == "desktop-linux", "nothing matched: no items, like every empty field");
    }

    /// What an action goes by is the container's own id when the list gave it (the page's rows and the
    /// tools do), as Docker takes names, and prefixes of ids, for the same word; the name is still checked.
    #[test]
    fn an_action_goes_by_the_containers_id() {
        let listed = items(PS, b"");
        assert!(listed.iter().all(|i| i.id.len() == 64 && i.id.chars().all(|c| c.is_ascii_hexdigit())), "{:?}", listed.iter().map(|i| &i.id).collect::<Vec<_>>());
        let p = place(&[], "prod");
        let id = &listed[0].id;
        let by = |name: &str, id: &str| Target { id: id.into(), ..target(name) };
        for (action, word) in [(Action::Start, "start"), (Action::Stop, "stop"), (Action::Restart, "restart"), (Action::Logs, "logs")] {
            let w = line(&p, &action, Some(&by("web", id)));
            assert_eq!(w.iter().filter(|x| *x == id).count(), 1, "{word}: {w:?}");
            assert!(!w.contains(&"web".to_string()), "{word}: by the id, not the name: {w:?}");
        }
        assert_eq!(line(&p, &Action::Details, Some(&by("web", id))).last(), Some(id));
        // no id: by the name, as before
        assert_eq!(line(&p, &Action::Stop, Some(&target("web"))).last().map(String::as_str), Some("web"));
        // the name is still checked, and an id is only the hex a list gives
        assert!(argv(&p, &Action::Stop, Some(&by("web;id", id))).is_err());
        for bad in ["3f", "3F4E3F4E3F4E", "3f4e3f4e3f4e; id", "--all", "web", &"a".repeat(65)] {
            assert!(argv(&p, &Action::Stop, Some(&by("web", bad))).is_err(), "{bad}");
        }
        let t: Target = serde_json::from_str(r#"{"kind":"container","name":"web"}"#).unwrap();
        assert_eq!(t.id, "");
    }

    /// A tool finds the open tab of a saved place only while it is that place as it is now.
    #[test]
    fn an_open_tab_serves_its_session_as_it_is() {
        let tab = PlaceTab::new(place(&[], "prod"), Runner::here()).owned_by("id1", "");
        assert!(tab.serves("id1", "", &place(&[], "prod"), None));
        assert!(!tab.serves("id2", "", &place(&[], "prod"), None), "another session");
        assert!(!tab.serves("id1", "srv", &place(&[], "prod"), None), "moved to a server");
        assert!(!tab.serves("id1", "", &place(&[], "other"), None), "another context");
        assert!(!tab.serves("id1", "", &place(&["podman"], "prod"), None), "another program");
        assert!(!PlaceTab::new(place(&[], ""), Runner::here()).serves("", "", &place(&[], ""), None), "a place that isn't saved is nobody's");
    }

    /// A server edited after the tab opened (another host, port, user or jump host) is not the one the tab's program runs on.
    #[test]
    fn an_open_tab_serves_only_the_server_it_runs_on() {
        let at = |host: &str, port: u16, jump: Option<&str>| Ssh {
            target: crate::config::Endpoint { host: host.into(), port, user: "u".into(), ..Default::default() },
            jump: jump.map(|h| crate::config::Endpoint { host: h.into(), ..Default::default() }),
            ..Default::default()
        };
        let a = at("a.example", 22, None);
        let tab = PlaceTab::new(place(&[], ""), Runner::on(a.clone(), crate::ssh::tests::yes_prompter())).owned_by("id1", "srv");
        assert!(tab.serves("id1", "srv", &place(&[], ""), Some(&a)));
        for (what, other) in [("host", at("b.example", 22, None)), ("port", at("a.example", 2222, None)), ("jump host", at("a.example", 22, Some("j.example")))] {
            assert!(!tab.serves("id1", "srv", &place(&[], ""), Some(&other)), "another {what}");
        }
        assert!(!tab.serves("id1", "srv", &place(&[], ""), None), "the session now runs on this computer");
        let here = PlaceTab::new(place(&[], ""), Runner::here()).owned_by("id1", "");
        assert!(!here.serves("id1", "", &place(&[], ""), Some(&a)), "the session now runs on a server");
    }

    /// A tool's command is one argument of the container's `sh -c`, never part of a line of ours; logs by number don't follow.
    #[test]
    fn a_tools_command_is_one_argument() {
        let (p, c) = (place(&[], "prod"), "echo \"$(id)\" ; rm x");
        let exec = Action::Exec(c.into());
        assert_eq!(line(&p, &exec, Some(&target("web"))), v(&["docker", "--context", "prod", "exec", "web", "sh", "-c", c]));
        assert_eq!(line(&p, &Action::Tail(20), Some(&target("web"))), v(&["docker", "--context", "prod", "logs", "--tail", "20", "web"]));
        let mut pod = target("web");
        (pod.kind, pod.namespace, pod.container) = (ItemKind::Pod, "shop".into(), "app".into());
        let k = Place { engine: Engine::Kubernetes, program: vec![], context: String::new(), namespace: String::new() };
        assert_eq!(line(&k, &exec, Some(&pod)), v(&["kubectl", "exec", "web", "-c", "app", "-n", "shop", "--", "sh", "-c", c]));
        assert_eq!(line(&k, &Action::Tail(5), Some(&pod)), v(&["kubectl", "logs", "--tail=5", "web", "-c", "app", "-n", "shop"]));
        let mut service = target("api");
        service.kind = ItemKind::Service;
        assert!(argv(&p, &exec, Some(&service)).is_err(), "a service has no shell");
        assert!(asked(&serde_json::json!({ "name": "web", "action": "exec", "command": " " })).is_err());
    }

    #[test]
    fn docker_lines() {
        let t = target("web-1");
        for (program, ctx, head) in [
            (&["docker"][..], "", v(&["docker"])),
            (&[][..], "", v(&["docker"])),
            (&["sudo", "docker"][..], "prod", v(&["sudo", "docker", "--context", "prod"])),
            (&["docker"][..], "prod", v(&["docker", "--context", "prod"])),
        ] {
            let p = place(program, ctx);
            let with = |rest: &[&str]| [head.clone(), v(rest)].concat();
            assert_eq!(line(&p, &Action::List, None), with(&["ps", "-a", "--no-trunc", "--format", "json"]));
            assert_eq!(
                line(&p, &Action::Shell { shell: String::new() }, Some(&t)),
                with(&["exec", "-it", "web-1", "sh", "-c", "command -v bash >/dev/null 2>&1 && exec bash || exec sh"])
            );
            assert_eq!(line(&p, &Action::Shell { shell: "/bin/ash -l".into() }, Some(&t)), with(&["exec", "-it", "web-1", "/bin/ash", "-l"]));
            assert_eq!(line(&p, &Action::Logs, Some(&t)), with(&["logs", "-f", "--tail", "500", "web-1"]));
            assert_eq!(line(&p, &Action::Start, Some(&t)), with(&["start", "web-1"]));
            assert_eq!(line(&p, &Action::Stop, Some(&t)), with(&["stop", "web-1"]));
            assert_eq!(line(&p, &Action::Restart, Some(&t)), with(&["restart", "web-1"]));
            assert_eq!(line(&p, &Action::Details, Some(&t)), with(&["inspect", "--type", "container", "web-1"]));
        }
        // which context is in use is asked of the program itself, with no context of its own
        assert_eq!(line(&place(&["sudo", "docker"], "prod"), &Action::Context, None), v(&["sudo", "docker", "context", "show"]));
        // an action with no container chosen, and one on a kind that isn't one (a pod is Kubernetes')
        let p = place(&[], "");
        assert!(argv(&p, &Action::Logs, None).is_err());
        let mut pod = target("web");
        pod.kind = ItemKind::Pod;
        assert!(argv(&p, &Action::Logs, Some(&pod)).is_err());
    }

    #[test]
    fn a_name_or_option_cannot_ride_along() {
        let t = target("web");
        // a context is a Docker context's name
        for bad in ["-H", "--host=tcp://x", "a b", "a\nb", "a;b", "$(id)", "ctx\u{1b}[0m"] {
            let e = argv(&place(&[], bad), &Action::List, None).unwrap_err();
            assert!(!e.contains('\n') && !e.contains('\u{1b}'), "{e:?}");
        }
        assert!(argv(&place(&[], "desktop-linux"), &Action::List, None).is_ok());
        assert!(argv(&place(&[], "my.ctx+1_x"), &Action::List, None).is_ok());
        // a shell with arguments: none may start an option of `docker exec` itself
        for bad in ["-u root sh", "--user=root sh", "sh\nid", "sh\u{1b}"] {
            assert!(argv(&place(&[], ""), &Action::Shell { shell: bad.into() }, Some(&t)).is_err(), "{bad:?}");
        }
        assert!(argv(&place(&[], ""), &Action::Shell { shell: "sh -c id".into() }, Some(&t)).is_ok(), "after the name, every word is the command's");
        // a program of the session is never an option of its own, nor empty
        assert!(argv(&place(&["-H", "x"], ""), &Action::List, None).is_err());
        for empty in [&[""][..], &["", "docker"][..]] {
            let e = argv(&place(empty, ""), &Action::List, None).unwrap_err();
            assert!(e.contains("program is empty"), "{e}");
        }
    }

    #[test]
    fn programs_are_split_on_spaces_with_quotes_for_paths() {
        assert_eq!(program_words(Engine::Docker, ""), v(&["docker"]));
        assert_eq!(program_words(Engine::Docker, "  "), v(&["docker"]));
        assert_eq!(program_words(Engine::Podman, ""), v(&["podman"]));
        assert_eq!(program_words(Engine::Kubernetes, ""), v(&["kubectl"]));
        assert_eq!(program_words(Engine::Docker, "sudo  docker"), v(&["sudo", "docker"]));
        assert_eq!(
            program_words(Engine::Docker, r#""C:\Program Files\Docker\docker.exe""#),
            v(&[r"C:\Program Files\Docker\docker.exe"])
        );
        assert_eq!(program_words(Engine::Docker, r#"sudo "/opt/my docker/docker" "#), v(&["sudo", "/opt/my docker/docker"]));
        // a path that holds spaces and exists as written needs no quotes
        let dir = std::env::temp_dir().join(format!("xtm ct2 {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("docker.exe");
        std::fs::write(&exe, b"").unwrap();
        let s = exe.to_string_lossy().to_string();
        assert_eq!(program_words(Engine::Docker, &s), vec![s.clone()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn docker_list_is_read() {
        let (items, said) = read(Engine::Docker, PS, b"", 0).unwrap();
        assert_eq!(said, "");
        assert_eq!(items.len(), 3);
        assert_eq!(items.iter().map(|i| i.running).collect::<Vec<_>>(), [true, true, false], "running first");
        let web = items.iter().find(|i| i.name == "xtm-ct2-web").unwrap();
        assert_eq!(web.ports, "18080→80");
        assert_eq!(web.image, "nginx:alpine");
        assert_eq!(web.kind, ItemKind::Container);
        assert!(web.running && web.here && web.group.is_empty() && web.containers.is_empty());
        assert!(web.state.starts_with("Up "), "{}", web.state);
        let cache = items.iter().find(|i| i.name == "xtm-ct2-cache.v1-a").unwrap();
        assert_eq!(cache.ports, "6379", "published nowhere");
        let done = items.iter().find(|i| i.name == "xtm-ct2-done").unwrap();
        assert!(!done.running && done.state.starts_with("Exited (0)"), "{}", done.state);
        assert_eq!(done.ports, "");
        for i in &items {
            assert!(i.actionable(), "{}", i.name);
        }
        // the sample's inspect is one JSON array of one container
        let j: serde_json::Value = serde_json::from_str(INSPECT).unwrap();
        assert_eq!(j.as_array().unwrap().len(), 1);
    }

    #[test]
    fn ports_are_read_as_docker_prints_them() {
        let one = |ports: &str| {
            let l = format!(r#"{{"Names":"a","State":"running","Ports":"{ports}"}}"#);
            items(l.as_bytes(), b"").remove(0).ports
        };
        assert_eq!(one("0.0.0.0:8080->80/tcp, [::]:8080->80/tcp"), "8080→80", "IPv6 twin is dropped");
        assert_eq!(one("0.0.0.0:8000-8002->8000-8002/tcp"), "8000-8002→8000-8002");
        assert_eq!(one("0.0.0.0:53->53/udp, 0.0.0.0:53->53/tcp"), "53→53/udp, 53→53");
        assert_eq!(one("443/tcp, 53/udp"), "443, 53/udp");
        assert_eq!(one("127.0.0.1:18080->80/tcp"), "18080→80");
        assert_eq!(one("0.0.0.0:80->80/tcp, :::80->80/tcp"), "80→80");
        assert_eq!(one("something odd"), "something odd", "what isn't understood is shown as written");
        assert_eq!(one(""), "");
    }

    #[test]
    fn hostile_names_are_refused() {
        for bad in ["web; rm -rf /", "$(id)", "a\nb", "-rm", "", "--privileged", "a b", "`id`", "a\u{1b}[31mb", "a\u{202e}b", "é", "_x", ".x"] {
            for a in [Action::Logs, Action::Start, Action::Stop, Action::Restart, Action::Details, Action::Shell { shell: String::new() }] {
                let e = argv(&place(&[], ""), &a, Some(&target(bad))).unwrap_err();
                assert!(!e.contains('\n') && !e.contains('\u{1b}') && !e.contains('\u{202e}'), "{e:?}");
                assert!(e.contains("name"), "{e}");
            }
            assert!(named(bad).is_err(), "{bad:?}");
        }
        // the message writes the characters out
        let e = named("a\nb").unwrap_err();
        assert!(e.contains(r"a\nb"), "{e}");
        let e = named(&"x".repeat(100_000).replace('x', "-")).unwrap_err();
        assert!(e.len() < 200, "a long name is cut in the message");
        for good in ["web", "web-1", "xtm-ct2-cache.v1-a", "a:b", "registry/app@x", "a_b", "0"] {
            assert_eq!(named(good), Ok(good));
        }
        assert!(named(&"a".repeat(254)).is_err());
        assert!(named(&"a".repeat(253)).is_ok());
    }

    #[test]
    fn a_listed_name_that_is_refused_is_still_shown() {
        let l = "{\"Names\":\"web; rm -rf /\",\"State\":\"running\"}\n{\"Names\":\"a\\nb\\u001b[31m\",\"State\":\"exited\"}";
        let items = items(l.as_bytes(), b"");
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| !i.actionable()));
        assert_eq!(items[0].name, "web; rm -rf /");
        assert_eq!(items[1].name, r"a\nb\u{1b}[31m", "control characters are written out");
    }

    #[test]
    fn what_isnt_json_is_said() {
        let down = "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\n";
        // a program that failed gives its own words, never an empty list
        assert_eq!(read(Engine::Docker, b"", down.as_bytes(), 1), Err(down.trim().to_string()));
        assert_eq!(read(Engine::Docker, PS, b"permission denied", 1), Err("permission denied".into()), "a list from a program that failed isn't one");
        let table = "CONTAINER ID   IMAGE   COMMAND\nabc   nginx   \"x\"\n";
        let e = read(Engine::Docker, table.as_bytes(), b"", 0).unwrap_err();
        assert!(e.starts_with("docker answered with something that isn't a list: CONTAINER ID"), "{e}");
        // its own words win when it said something
        assert_eq!(read(Engine::Docker, table.as_bytes(), b"permission denied", 0).unwrap_err(), "permission denied");
        assert!(read(Engine::Docker, b"[]", b"", 0).is_err(), "a JSON array is not Docker's lines");
        // control characters in what a program said are written out
        let e = read(Engine::Docker, b"", b"denied\x1b[2J", 3).unwrap_err();
        assert!(!e.contains('\u{1b}'), "{e:?}");
    }

    #[test]
    fn a_program_that_ended_badly_gives_its_words_or_its_code() {
        assert_eq!(failure("docker", 1, b"", b"  \n"), "docker ended with exit code 1 and said nothing", "blanks aren't words");
        assert_eq!(failure("docker", 2, b"", b"\xc2\xa0\t\n"), "docker ended with exit code 2 and said nothing", "nor are unusual ones");
        assert_eq!(failure("docker", 1, b"only on stdout", b""), "only on stdout");
        let long = "e".repeat(100_000);
        assert!(failure("docker", 1, b"", long.as_bytes()).chars().count() < 2100);
        let f = failure("docker", 1, b"", b"bad\x1b[31m\nsecond line\x07");
        assert!(!f.contains('\u{1b}') && !f.contains('\u{7}') && f.contains("second line"), "{f:?}");
        // sudo that wants a password is told what to do
        let f = failure("sudo", 1, b"", b"sudo: a terminal is required to read the password\n");
        assert!(f.contains("NOPASSWD"), "{f}");
        assert!(!failure("docker", 1, b"", b"wrong password").contains("NOPASSWD"));
    }

    #[test]
    fn an_empty_list_is_an_empty_list() {
        assert_eq!(read(Engine::Docker, b"", b"", 0), Ok((vec![], String::new())));
        assert_eq!(read(Engine::Docker, b"\n\n", b"  \n", 0), Ok((vec![], String::new())), "blanks on standard error aren't a warning");
        assert_eq!(read(Engine::Docker, b"", b"\xc2\xa0\n", 0), Ok((vec![], String::new())));
        // a warning from a program that ended well is an empty list with a note
        assert_eq!(read(Engine::Docker, b"", b"WARNING: x\n", 0), Ok((vec![], "WARNING: x".into())));
    }

    #[test]
    fn a_warning_beside_a_good_list_is_a_note() {
        let (items, said) = read(Engine::Docker, PS, b"WARNING: Plugin x is not valid\n", 0).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(said, "WARNING: Plugin x is not valid");
    }

    #[test]
    fn a_line_that_is_not_a_container_is_never_dropped_silently() {
        let good = r#"{"Names":"a","State":"running"}"#;
        for bad in ["42", r#"{"Foo":1}"#, r#"["a"]"#, "null", r#"{"Names":""}"#, "not json {"] {
            // alone, nothing is a list
            let alone = read(Engine::Docker, bad.as_bytes(), b"", 0).unwrap_err();
            assert!(alone.contains("isn't a list") && alone.contains(bad), "{alone}");
            // among good lines the list stands, and the note counts what couldn't be read
            let mixed = format!("{good}\n{bad}\n{good}");
            let (items, said) = read(Engine::Docker, mixed.as_bytes(), b"", 0).unwrap();
            assert_eq!(items.len(), 2);
            assert_eq!(said, "1 line of docker's list couldn't be read");
        }
        let two = format!("{good}\nx\ny");
        assert_eq!(read(Engine::Docker, two.as_bytes(), b"w", 0).unwrap().1, "w\n2 lines of docker's list couldn't be read");
        // unknown fields are ignored, missing ones tolerated
        let items = items(br#"{"Names":"a","Zzz":[1,2],"Ports":null}"#, b"");
        assert_eq!((items[0].image.as_str(), items[0].state.as_str(), items[0].running), ("", "", false));
        // the first of several names
        let it = self::items(br#"{"Names":"a,b/a","State":"running","Status":"Up 1 hour"}"#, b"");
        assert_eq!(it[0].name, "a");
        // CRLF lines
        assert_eq!(self::items(format!("{good}\r\n{good}\r\n").as_bytes(), b"").len(), 2);
    }

    #[test]
    fn output_is_bounded() {
        let big = vec![b'x'; MAX_OUT + 1];
        let e = read(Engine::Docker, &big, b"", 0).unwrap_err();
        assert!(e.contains("too long"), "{e}");
        let long = "e".repeat(100_000);
        let e = read(Engine::Docker, b"", long.as_bytes(), 1).unwrap_err();
        assert!(e.chars().count() < 2100, "{}", e.len());
        let line = format!(r#"{{"Names":"a","Image":"{}"}}"#, "i".repeat(100_000));
        assert!(items(line.as_bytes(), b"")[0].image.chars().count() < 600);
    }

    // ---- Podman and Swarm (task 7)

    const PODMAN_PS: &[u8] = include_bytes!("containers/samples/podman-ps.json");
    const PODMAN_PODS: &str = include_str!("containers/samples/podman-pods.json");
    const PODMAN_INSPECT: &str = include_str!("containers/samples/podman-inspect.json");
    const PODMAN_CONNECTIONS: &[u8] = include_bytes!("containers/samples/podman-connections.json");
    const INFO_MANAGER: &[u8] = include_bytes!("containers/samples/docker-info-swarm.json");
    const INFO_WORKER: &[u8] = include_bytes!("containers/samples/docker-info-worker.json");
    const SERVICES: &[u8] = include_bytes!("containers/samples/docker-service-ls.jsonl");
    const TASKS: &[u8] = include_bytes!("containers/samples/docker-service-ps.jsonl");
    const SWARM_PS: &[u8] = include_bytes!("containers/samples/docker-ps-swarm.jsonl");
    const SERVICE_INSPECT: &str = include_str!("containers/samples/docker-service-inspect.json");

    fn podman(context: &str) -> Place {
        Place { engine: Engine::Podman, ..place(&[], context) }
    }

    fn by_name<'a>(items: &'a [Item], name: &str) -> &'a Item {
        items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("{name} isn't in {:?}", items.iter().map(|i| &i.name).collect::<Vec<_>>()))
    }

    #[test]
    fn podman_list_is_read() {
        let (items, said) = read(Engine::Podman, PODMAN_PS, b"", 0).unwrap();
        assert_eq!(said, "");
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        // the pod's infra container is podman's own and is left out: no name of a person's, no shell to open, and its
        // published ports are shown on the pod's own containers as well
        assert!(!names.iter().any(|n| n.ends_with("-infra")), "{names:?}");
        assert_eq!(items.len(), 7, "{names:?}");
        // the pods are the groups, and the pods the program reports are the same names
        let pods: serde_json::Value = serde_json::from_str(PODMAN_PODS).unwrap();
        let pod = pods[0]["Name"].as_str().unwrap();
        assert_eq!(pod, "shop");
        for n in ["shop-web", "shop-cache"] {
            assert_eq!(by_name(&items, n).group, pod, "{n}");
            assert!(pods[0]["Containers"].as_array().unwrap().iter().any(|c| c["Names"] == n), "{n} is in the pod's own list");
        }
        for n in ["solo", "done", "made", "napper", "worker"] {
            assert_eq!(by_name(&items, n).group, "", "{n} is in no pod");
        }
        assert_eq!(items.iter().map(|i| i.running).collect::<Vec<_>>(), [true, true, true, true, false, false, false], "running first");
        let solo = by_name(&items, "solo");
        assert_eq!((solo.ports.as_str(), solo.image.as_str(), solo.kind), ("18082→80, 5353→53/udp", "docker.io/library/nginx:alpine", ItemKind::Container));
        assert_eq!(by_name(&items, "shop-web").ports, "18081→80");
        assert!(solo.id.len() == 64 && solo.id.chars().all(|c| c.is_ascii_hexdigit()) && solo.here && solo.state.starts_with("Up "), "{solo:?}");
        let worker = by_name(&items, "worker");
        assert!(!worker.running && worker.state.starts_with("Exited (3)"), "{}", worker.state);
        assert_eq!(by_name(&items, "made").state, "Created");
        assert!(items.iter().all(Item::actionable));
        // paused is written by hand here (the sample's nested Podman can't pause: no cgroups): what is not "running" is not running
        let l = r#"[{"Id":"abc123abc123","Names":["nap"],"Image":"alpine","State":"paused","Status":"Up 2 minutes (Paused)","PodName":"","IsInfra":false,"Ports":null}]"#;
        let (nap, _) = read(Engine::Podman, l.as_bytes(), b"", 0).unwrap();
        assert!(!nap[0].running && nap[0].state.contains("Paused"), "{:?}", nap[0]);
        // a name the engines wouldn't take is still listed and kept off; a container with no name isn't one
        let l = r#"[{"Id":"abc123abc123","Names":["web; rm -rf /"],"State":"running"},{"Id":"def","Names":[]},{"Id":"x","Names":["ok"],"State":"running","Ports":[{"host_ip":"","container_port":9000,"host_port":9000,"range":3,"protocol":"tcp"}]}]"#;
        let (odd, said) = read(Engine::Podman, l.as_bytes(), b"", 0).unwrap();
        assert!(!by_name(&odd, "web; rm -rf /").actionable() && odd.len() == 2 && said.contains("1 line"), "{said}");
        assert_eq!(by_name(&odd, "ok").ports, "9000-9002→9000-9002", "a range");
    }

    #[test]
    fn podman_says_what_isnt_a_list() {
        assert_eq!(read(Engine::Podman, b"", b"", 0).unwrap().0.len(), 0);
        assert_eq!(read(Engine::Podman, b"[]\n", b"", 0).unwrap().0.len(), 0);
        let e = read(Engine::Podman, b"NAME  IMAGE\nweb  nginx\n", b"", 0).unwrap_err();
        assert!(e.contains("podman answered with something that isn't a list"), "{e}");
        let e = read(Engine::Podman, b"", b"Error: cannot connect to Podman socket\n", 125).unwrap_err();
        assert!(e.contains("cannot connect to Podman socket"), "{e}");
        let e = read(Engine::Podman, br#"{"Names":["a"]}"#, b"", 0).unwrap_err();
        assert!(e.contains("isn't a list"), "{e}");
        // a list with one thing that isn't a container still gives the others, and says so
        let (items, said) = read(Engine::Podman, br#"[{"Names":["a"],"State":"running","Id":"x"}, 5]"#, b"", 0).unwrap();
        assert_eq!(items.len(), 1);
        assert!(said.contains("1 line of podman's list couldn't be read"), "{said}");
    }

    #[test]
    fn podman_lines() {
        let t = target("web-1");
        let by_id = Target { id: "d133d876033b33f348245024fd31f1737c0397ec7b04c304bf0de2f459de6186".into(), ..target("web-1") };
        for (ctx, head) in [("", v(&["podman"])), ("lab", v(&["podman", "--connection", "lab"]))] {
            let p = podman(ctx);
            let with = |rest: &[&str]| [head.clone(), v(rest)].concat();
            assert_eq!(line(&p, &Action::List, None), with(&["ps", "-a", "--pod", "--format", "json"]));
            assert_eq!(line(&p, &Action::Logs, Some(&t)), with(&["logs", "-f", "--tail", "500", "web-1"]));
            assert_eq!(line(&p, &Action::Shell { shell: "/bin/ash".into() }, Some(&t)), with(&["exec", "-it", "web-1", "/bin/ash"]));
            for (a, w) in [(Action::Start, "start"), (Action::Stop, "stop"), (Action::Restart, "restart")] {
                assert_eq!(line(&p, &a, Some(&t)), with(&[w, "web-1"]));
            }
            assert_eq!(line(&p, &Action::Details, Some(&by_id)).last(), Some(&by_id.id), "by the id, as Docker's");
            assert_eq!(line(&p, &Action::Details, Some(&t)), with(&["inspect", "--type", "container", "web-1"]));
        }
        // which connection is the default is asked of the program, with no connection of its own
        assert_eq!(line(&podman("lab"), &Action::Context, None), v(&["podman", "system", "connection", "list", "--format", "json"]));
        // a connection's name is never an option or a word of a command line
        for bad in ["-H", "--url=ssh://x", "a b", "a\nb", "a;b", "$(id)"] {
            let e = argv(&podman(bad), &Action::List, None).unwrap_err();
            assert!(!e.contains('\n') && e.contains("connection"), "{e:?}");
        }
        // Swarm is Docker's
        for a in [Action::Info, Action::Services, Action::Tasks(v(&["web"]))] {
            assert!(argv(&podman(""), &a, None).is_err());
        }
        let mut svc = target("web");
        svc.kind = ItemKind::Service;
        assert!(argv(&podman(""), &Action::Logs, Some(&svc)).is_err());
    }

    #[test]
    fn podman_connection_is_read() {
        assert_eq!(connection_of(PODMAN_CONNECTIONS, b"", 0).unwrap(), "lab");
        // none defined (rootless, local): none is passed
        assert_eq!(connection_of(b"[]\n", b"", 0).unwrap(), "");
        assert_eq!(connection_of(b"", b"", 0).unwrap(), "");
        let two = br#"[{"Name":"a","Default":false},{"Name":"b","Default":true}]"#;
        assert_eq!(connection_of(two, b"", 0).unwrap(), "b");
        let none = br#"[{"Name":"a","Default":false}]"#;
        assert_eq!(connection_of(none, b"", 0).unwrap(), "");
        for bad in [&b"not json"[..], br#"{"Name":"a"}"#, br#"[{"Name":"-H","Default":true}]"#, br#"[{"Name":"a b","Default":true}]"#] {
            let e = connection_of(bad, b"", 0).unwrap_err();
            assert!(e.contains("couldn't tell which connection podman uses") && !e.contains('\n'), "{e}");
        }
        let e = connection_of(b"", b"Error: no such thing\n", 125).unwrap_err();
        assert!(e.contains("couldn't tell which connection podman uses") && e.contains("no such thing"), "{e}");
    }

    #[test]
    fn podman_details_are_walked() {
        let d = details(PODMAN_INSPECT).unwrap();
        // what the engine itself made stays
        for kept in [
            "\"Name\": \"solo\"", "\"ImageName\": \"docker.io/library/nginx:alpine\"", "\"OCIRuntime\": \"crun\"", "\"Status\": \"running\"", "\"Driver\": \"overlay\"",
            "\"NetworkMode\": \"bridge\"", "\"HostPort\": \"18082\"", "\"IPAddress\": \"10.88.0.5\"", "\"Path\": \"/docker-entrypoint.sh\"", "\"StopSignal\": \"SIGQUIT\"",
            "\"PATH=/usr/local/sbin", "\"Hostname\":",
        ] {
            assert!(d.contains(kept), "{kept} is missing from {d}");
        }
        // what a person typed doesn't: the command line that made it, the labels, the arguments, the image's own variables
        for gone in ["blue", "\"run\"", "daemon off", "PKG_RELEASE=1", "io.container.manager\": \"libpod"] {
            assert!(!d.contains(gone), "{gone} shows in {d}");
        }
        assert!(d.contains("\"CreateCommand\": [\n") && d.contains("\"[left out]\""), "the shape stays");
        let j: serde_json::Value = serde_json::from_str(&d).unwrap();
        assert_eq!(j.as_array().unwrap().len(), 1);
        // a secret in an environment, by name or by shape, is never shown
        let l = r#"[{"Name":"x","Config":{"Env":["SECRET_TOKEN=hunter2","PATH=/bin"],"CreateCommand":["podman","run","-e","SECRET_TOKEN=hunter2"]}}]"#;
        let d = details(l).unwrap();
        assert!(!d.contains("hunter2") && d.contains("PATH=/bin"), "{d}");
    }

    /// The services and tasks of the samples, from a manager named f5997a837c21: it runs web.1, web.2 and api.1; web.3 and cache.1 run on
    /// the node 8e56dd8e3100. (`docker service ps` of a real swarm of two Docker-in-Docker nodes.)
    fn swarm() -> (Vec<Item>, Vec<Item>, Vec<Item>) {
        let mut containers = read(Engine::Docker, SWARM_PS, b"", 0).unwrap().0;
        let services = read_services(SERVICES, b"", 0).unwrap().0;
        let tasks = read_tasks(TASKS, b"", 0, "f5997a837c21", &mut containers).unwrap().0;
        (containers, services, tasks)
    }

    #[test]
    fn swarm_services_and_tasks() {
        assert_eq!(swarm_of(INFO_MANAGER).as_deref(), Some("f5997a837c21"));
        let all = read(Engine::Docker, SWARM_PS, b"", 0).unwrap().0;
        assert_eq!(all.len(), 3, "the three containers of its tasks");
        let (containers, services, tasks) = swarm();
        let (web, api, cache) = (by_name(&services, "web"), by_name(&services, "api"), by_name(&services, "cache"));
        assert_eq!((web.state.as_str(), api.state.as_str()), ("3 of 3 replicas", "1 of 1 replicas"));
        assert!(web.running && web.kind == ItemKind::Service && web.image == "nginx:alpine" && web.id == "gre8zmeb0hse" && web.group.is_empty());
        assert_eq!((api.ports.as_str(), cache.ports.as_str()), ("18080→80", ""));
        assert!(services.iter().all(Item::actionable));
        // a container that is a task is shown once: as the task, with its service, not again among the containers
        assert!(containers.is_empty(), "{:?}", containers.iter().map(|i| &i.name).collect::<Vec<_>>());
        assert_eq!(tasks.len(), 5);
        let t = |n: &str| tasks.iter().find(|t| t.name.starts_with(&format!("{n}."))).unwrap();
        for here in ["web.1", "web.2", "api.1"] {
            let task = t(here);
            let c = all.iter().find(|c| c.name == task.name).unwrap_or_else(|| panic!("{here}: no container of that name"));
            assert!(task.here && task.kind == ItemKind::Task && task.node == "f5997a837c21", "{task:?}");
            assert_eq!((task.id.as_str(), task.group.as_str()), (c.id.as_str(), here.split('.').next().unwrap()), "its container's id, under its service");
            assert!(task.running && task.state.starts_with("Running "), "{}", task.state);
            assert!(task.name.starts_with(&format!("{here}.")) && task.actionable(), "{}: a name that passes the name rule", task.name);
            assert!(!task.image.contains('@'), "the digest is cut: {}", task.image);
        }
        for away in ["web.3", "cache.1"] {
            let task = t(away);
            assert!(!task.here && task.node == "8e56dd8e3100" && task.id.is_empty(), "{task:?}");
        }
        // the words of the refusal, and what a task here goes by
        let p = place(&[], "default");
        let task_of = |task: &Item| Target { kind: ItemKind::Task, name: task.name.clone(), id: task.id.clone(), elsewhere: if task.here { String::new() } else { task.node.clone() }, ..target("") };
        let e = argv(&p, &Action::Shell { shell: String::new() }, Some(&task_of(t("web.3")))).unwrap_err();
        assert_eq!(e, "It runs on 8e56dd8e3100. Open a place on that node for a shell.");
        let e = argv(&p, &Action::Logs, Some(&task_of(t("web.3")))).unwrap_err();
        assert_eq!(e, "It runs on 8e56dd8e3100. Open a place on that node for its logs.");
        let here = task_of(t("web.1"));
        assert_eq!(
            line(&p, &Action::Shell { shell: "sh".into() }, Some(&here)),
            [v(&["docker", "--context", "default", "exec", "-it", &here.id]), v(&["sh"])].concat(),
            "through its container's id on this node"
        );
        assert_eq!(line(&p, &Action::Logs, Some(&here)), v(&["docker", "--context", "default", "logs", "-f", "--tail", "500", &here.id]));
        // a task has nothing else to do here: Swarm starts and stops them
        for a in [Action::Start, Action::Stop, Action::Restart, Action::Details] {
            assert!(argv(&p, &a, Some(&here)).is_err());
        }
        // a task that failed, and one not placed yet: the engine's words in the state, no node for the second
        let l = br#"{"CurrentState":"Failed 3 seconds ago","DesiredState":"Running","Error":"task: non-zero exit (1)","ID":"abcdefghijklmnopqrstuvwxy","Image":"x:1","Name":"x.1","Node":"n1","Ports":""}
{"CurrentState":"Pending 1 second ago","DesiredState":"Running","Error":"","ID":"bbbbbbbbbbbbbbbbbbbbbbbbb","Image":"x:1","Name":"x.2","Node":"","Ports":""}"#;
        let (odd, _) = read_tasks(l, b"", 0, "n1", &mut vec![]).unwrap();
        assert!(!odd[0].running && odd[0].state == "Failed 3 seconds ago: task: non-zero exit (1)" && odd[0].here, "{:?}", odd[0]);
        assert!(!odd[1].here && odd[1].node.is_empty(), "{:?}", odd[1]);
    }

    #[test]
    fn a_service_has_logs_and_details_only() {
        let svc = |name: &str| Target { kind: ItemKind::Service, id: "gre8zmeb0hse".into(), ..target(name) };
        let p = place(&["sudo", "docker"], "prod");
        let head = v(&["sudo", "docker", "--context", "prod"]);
        let with = |rest: &[&str]| [head.clone(), v(rest)].concat();
        assert_eq!(line(&p, &Action::Logs, Some(&svc("web"))), with(&["service", "logs", "-f", "--tail", "500", "gre8zmeb0hse"]));
        assert_eq!(line(&p, &Action::Details, Some(&svc("web"))), with(&["service", "inspect", "gre8zmeb0hse"]));
        assert_eq!(line(&p, &Action::Logs, Some(&Target { id: String::new(), ..svc("web") })).last().map(String::as_str), Some("web"));
        for a in [Action::Shell { shell: String::new() }, Action::Start, Action::Stop, Action::Restart] {
            let e = argv(&p, &a, Some(&svc("web"))).unwrap_err();
            assert!(e.contains("service") && !e.contains('\n'), "{e}");
        }
        for bad in ["web;id", "-x", "a b", "$(id)"] {
            assert!(argv(&p, &Action::Logs, Some(&svc(bad))).is_err(), "{bad}");
        }
        for bad in ["--all", "GRE8ZMEB0HSE", "gre8zmeb0hse; id", "a"] {
            assert!(argv(&p, &Action::Logs, Some(&Target { id: bad.into(), ..svc("web") })).is_err(), "{bad}");
        }
        // the three programs of a place in a Swarm, asked of its manager
        assert_eq!(line(&p, &Action::Info, None), with(&["info", "--format", "json"]));
        assert_eq!(line(&p, &Action::Services, None), with(&["service", "ls", "--format", "json"]));
        assert_eq!(
            line(&p, &Action::Tasks(v(&["api", "web"])), None),
            with(&["service", "ps", "--no-trunc", "--filter", "desired-state=running", "--format", "json", "api", "web"])
        );
        assert!(argv(&p, &Action::Tasks(v(&["web;id"])), None).is_err());
        // a pinned service's logs (the tab a click on its logs opens) run the same words
        let kind = |name: &str| Kind::Containers {
            engine: Engine::Docker,
            on: String::new(),
            context: "prod".into(),
            namespace: String::new(),
            program: Default::default(),
            shell: String::new(),
            pin: Some(crate::config::Pin { name: name.into(), container: String::new(), open: crate::config::PinOpen::Logs }),
            via: None,
        };
        let (words, ..) = pinned(&kind("service/web")).unwrap();
        assert_eq!(words, v(&["docker", "--context", "prod", "service", "logs", "-f", "--tail", "500", "web"]));
        assert!(pinned(&kind("service/web;id")).is_err());
        let (words, ..) = pinned(&kind("web.1.wfvc6r4ijxjs1qn4o8fco4k8p")).unwrap();
        assert_eq!(words.last().map(String::as_str), Some("web.1.wfvc6r4ijxjs1qn4o8fco4k8p"), "a task is a container by its name");
    }

    #[test]
    fn a_services_details_hide_what_they_cannot_vouch_for() {
        let d = details(SERVICE_INSPECT).unwrap();
        // the sample's service holds an environment, a secret, a label and a command: none of it shows
        for gone in ["hunter2", "db_pass", "55xx5z8ne6im80giy7vhrs3uj", "\"tier\": \"back\"", "\"sleep\"", "3600"] {
            assert!(!d.contains(gone), "{gone} shows in {d}");
        }
        for kept in [
            "\"Name\": \"api\"", "\"Image\": \"alpine:latest@sha256:", "\"PublishedPort\": 18080", "\"Replicas\": 1", "\"Mode\": \"vip\"", "\"PublishMode\": \"ingress\"",
            "\"API_KEY=[left out]\"", "\"Condition\": \"any\"",
        ] {
            assert!(d.contains(kept), "{kept} is missing from {d}");
        }
        // a secret's or a config's file name is the name of a secret: hidden whatever the key it sits under
        let l = r#"[{"Spec":{"TaskTemplate":{"ContainerSpec":{"Configs":[{"File":{"Name":"cfg_name","UID":"0"},"ConfigName":"cfg_name"}]}}}}]"#;
        assert!(!details(l).unwrap().contains("cfg_name"));
    }

    #[test]
    fn a_service_is_named_as_the_tools_say_it() {
        let (_, services, tasks) = swarm();
        let mut all = services.clone();
        all.extend(tasks.clone());
        all.push(Item { name: "web".into(), kind: ItemKind::Container, id: "0123456789ab".into(), ..services[0].clone() });
        // `web` is a container, `service/web` the service of the same name; a task is found by its container's name
        assert_eq!(find(&all, "web").unwrap().kind, ItemKind::Container);
        assert_eq!(find(&all, "service/web").unwrap().kind, ItemKind::Service);
        let task = tasks.iter().find(|t| t.here).unwrap();
        assert_eq!(find(&all, &task.name).unwrap().kind, ItemKind::Task);
        assert!(find(&all, "service/nothing").is_none() && find(&all, "web.9").is_none() && find(&all, "service/").is_none());
        // the list a tool reads names a service the way a tool takes it back
        let l = Listed { actionable: all.iter().map(Item::actionable).collect(), items: all, context: "default".into(), namespace: String::new(), said: String::new(), server: String::new() };
        let a = answer(&l, None, 100);
        let names: Vec<&str> = a["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"service/web") && names.contains(&"web") && names.iter().any(|n| n.starts_with("web.1.")), "{names:?}");
        let svc = a["items"].as_array().unwrap().iter().find(|i| i["name"] == "service/api").unwrap();
        assert_eq!((svc["kind"].as_str(), svc["state"].as_str()), (Some("service"), Some("1 of 1 replicas")));
        // what a tool may do to each: a service has logs only, a task elsewhere has the sentence
        let p = place(&[], "default");
        let (web, remote) = (find(&l.items, "service/web").unwrap(), tasks.iter().find(|t| !t.here).unwrap());
        assert!(allowed(&p, web, "shell").is_err() && allowed(&p, web, "stop").is_err() && allowed(&p, web, "restart").is_err() && allowed(&p, web, "start").is_err());
        assert!(allowed(&p, web, "logs").is_ok());
        assert_eq!(allowed(&p, remote, "shell").unwrap_err(), format!("It runs on {}. Open a place on that node for a shell.", remote.node));
        assert!(allowed(&p, task, "shell").is_ok() && allowed(&p, task, "logs").is_ok() && allowed(&p, task, "stop").is_err());
        assert!(allowed(&p, find(&l.items, "web").unwrap(), "stop").is_ok(), "a container takes them all");
    }

    // The programs of a place in a Swarm, each asked for what it is, and how often.
    fn swarm_fake(dir: &Path, info: &[u8]) -> PathBuf {
        for (f, b) in [("info.json", info), ("svc-ls.jsonl", SERVICES), ("svc-ps.jsonl", TASKS), ("ps.jsonl", SWARM_PS)] {
            std::fs::write(dir.join(f), b).unwrap();
        }
        fake(
            dir,
            "echo %*>>\"%~dp0log.txt\"\nif \"%1\"==\"context\" (echo default& exit /b 0)\nif \"%3\"==\"info\" (type \"%~dp0info.json\"& exit /b 0)\nif \"%3\"==\"service\" if exist \"%~dp0down\" (echo This node is not a swarm manager. 1>&2 & exit /b 1)\nif \"%3\"==\"service\" if \"%4\"==\"ls\" (type \"%~dp0svc-ls.jsonl\"& exit /b 0)\nif \"%3\"==\"service\" if \"%4\"==\"ps\" (type \"%~dp0svc-ps.jsonl\"& exit /b 0)\nif \"%3\"==\"ps\" (type \"%~dp0ps.jsonl\"& exit /b 0)\nexit /b 0",
            "d=\"$(dirname \"$0\")\"\necho \"$@\" >> \"$d/log.txt\"\nif [ \"$1\" = context ]; then echo default; exit 0; fi\ncase \"$3\" in\n  info) cat \"$d/info.json\";;\n  service) if [ -e \"$d/down\" ]; then echo 'This node is not a swarm manager.' >&2; exit 1; fi\n    case \"$4\" in ls) cat \"$d/svc-ls.jsonl\";; ps) cat \"$d/svc-ps.jsonl\";; esac;;\n  ps) cat \"$d/ps.jsonl\";;\nesac",
        )
    }

    fn count(dir: &Path, word: &str) -> usize {
        calls(dir).iter().filter(|l| l.split_whitespace().nth(2) == Some(word)).count()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_worker_shows_no_services() {
        assert_eq!(swarm_of(INFO_WORKER), None, "a worker can't list services");
        let mut off: serde_json::Value = serde_json::from_slice(INFO_MANAGER).unwrap();
        off["Swarm"]["LocalNodeState"] = "inactive".into();
        assert_eq!(swarm_of(off.to_string().as_bytes()), None, "no Swarm");
        for odd in [&b""[..], b"not json", b"{}", b"[]"] {
            assert_eq!(swarm_of(odd), None);
        }
        let dir = scratch("worker");
        let f = swarm_fake(&dir, INFO_WORKER);
        let t = tab(at(&dir, &f));
        let l = t.list().await.unwrap();
        assert!(l.items.iter().all(|i| i.kind == ItemKind::Container) && l.items.len() == 3, "the containers as before, the tasks' too: {:?}", l.items.len());
        assert_eq!((count(&dir, "info"), count(&dir, "service")), (1, 0), "{:?}", calls(&dir));
        // the poll doesn't ask again for the many with no Swarm: not for minutes, but at a refresh
        for _ in 0..3 {
            t.list().await.unwrap();
        }
        assert_eq!(count(&dir, "info"), 1, "{:?}", calls(&dir));
        t.list_fresh().await.unwrap();
        assert_eq!(count(&dir, "info"), 2, "a refresh asks again: {:?}", calls(&dir));
        // after the minutes it is asked again by a poll too
        let old = t.swarm.lock().unwrap().take().map(|(c, _, m)| (c, std::time::Instant::now().checked_sub(Duration::from_secs(301)).unwrap_or_else(std::time::Instant::now), m));
        *t.swarm.lock().unwrap() = old;
        t.list().await.unwrap();
        assert_eq!(count(&dir, "info"), 3);
        assert_eq!(count(&dir, "service"), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_manager_lists_services_and_a_failing_list_costs_nothing() {
        let dir = scratch("manager");
        let f = swarm_fake(&dir, INFO_MANAGER);
        let t = tab(at(&dir, &f));
        let l = t.list().await.unwrap();
        assert_eq!(l.items.iter().filter(|i| i.kind == ItemKind::Service).count(), 3);
        assert_eq!(l.items.iter().filter(|i| i.kind == ItemKind::Task).count(), 5);
        assert_eq!(l.items.iter().filter(|i| i.kind == ItemKind::Container).count(), 0, "the containers that are tasks are the tasks");
        assert_eq!(l.items.len(), l.actionable.len());
        assert_eq!(l.said, "");
        // one program for every service's tasks, never one for each
        assert_eq!((count(&dir, "info"), count(&dir, "service")), (1, 2), "{:?}", calls(&dir));
        // (a Windows shim has cmd quote what has an `=`)
        assert!(calls(&dir).iter().any(|c| c.replace('"', "").ends_with("service ps --no-trunc --filter desired-state=running --format json api cache web")), "{:?}", calls(&dir));
        // a manager is a manager: the next polls ask no `info`
        t.list().await.unwrap();
        t.list().await.unwrap();
        assert_eq!((count(&dir, "info"), count(&dir, "service")), (1, 6));
        // it steps down: the services fail to list, the containers still show, and the words are said
        std::fs::write(dir.join("down"), "").unwrap();
        let l = t.list().await.unwrap();
        assert_eq!(l.items.len(), 3, "the containers, as a node with no Swarm lists them");
        assert!(l.items.iter().all(|i| i.kind == ItemKind::Container));
        assert!(l.said.contains("not a swarm manager"), "{}", l.said);
        // and the next list asks what the node is now (a worker, here)
        std::fs::write(dir.join("info.json"), INFO_WORKER).unwrap();
        let l = t.list().await.unwrap();
        assert_eq!(count(&dir, "info"), 2, "{:?}", calls(&dir));
        assert_eq!(l.said, "");
        assert!(l.items.iter().all(|i| i.kind == ItemKind::Container));
        // tasks that fail to read leave the services, and say so
        let dir2 = scratch("manager2");
        let f2 = swarm_fake(&dir2, INFO_MANAGER);
        std::fs::write(dir2.join("svc-ps.jsonl"), "not json\n").unwrap();
        let l = tab(at(&dir2, &f2)).list().await.unwrap();
        assert_eq!(l.items.iter().filter(|i| i.kind == ItemKind::Service).count(), 3);
        assert_eq!(l.items.iter().filter(|i| i.kind == ItemKind::Task).count(), 0);
        assert_eq!(l.items.iter().filter(|i| i.kind == ItemKind::Container).count(), 3, "no task was read: the containers stay");
        assert!(l.said.contains("tasks"), "{}", l.said);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&dir2).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn podman_actions_go_where_the_list_came_from() {
        let dir = scratch("podman");
        // a fake podman: the default connection is "lab" at first and "other" afterwards
        let f = fake(
            &dir,
            "echo %*>>\"%~dp0log.txt\"\nif \"%1\"==\"info\" (echo true& exit /b 0)\nif \"%1\"==\"system\" (\n  if exist \"%~dp0n\" (echo [{\"Name\":\"other\",\"Default\":true}]) else (echo [{\"Name\":\"lab\",\"Default\":true}]& type nul>\"%~dp0n\")\n  exit /b 0\n)\necho []\nexit /b 0",
            "d=\"$(dirname \"$0\")\"\necho \"$@\" >> \"$d/log.txt\"\nif [ \"$1\" = info ]; then echo true; exit 0; fi\nif [ \"$1\" = system ]; then if [ -e \"$d/n\" ]; then echo '[{\"Name\":\"other\",\"Default\":true}]'; else echo '[{\"Name\":\"lab\",\"Default\":true}]'; : > \"$d/n\"; fi; exit 0; fi\necho '[]'",
        );
        let f = {
            let g = dir.join(if cfg!(windows) { "podman.cmd" } else { "podman" });
            std::fs::rename(&f, &g).unwrap();
            g
        };
        let t = tab(Place { engine: Engine::Podman, ..at(&dir, &f) });
        let first = t.list().await.unwrap();
        assert_eq!(first.context, "lab");
        let second = t.list().await.unwrap();
        assert_eq!(second.context, "other", "a new list names the new default");
        // a click on the first list goes to the connection that list came from
        t.act(&target("web"), "stop", &first.context).await.unwrap();
        let log = calls(&dir);
        assert!(log.iter().any(|l| l.ends_with("--connection lab stop web")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("--connection lab ps -a --pod")) && log.iter().any(|l| l.contains("--connection other ps -a --pod")), "{log:?}");
        // one that no list of this tab named is refused
        assert!(t.act(&target("web"), "stop", "elsewhere").await.unwrap_err().contains("refresh"));
        std::fs::remove_dir_all(&dir).unwrap();
    }


    /// A fake `podman` that logs what it was called with, says whether its service is remote (`info`), what its connections are
    /// (`system connection list`) and lists one container; `info` and `ps` fail while `broken` exists in `dir`.
    fn podman_fake(dir: &Path, remote: &str, connections: &str) -> PathBuf {
        std::fs::write(dir.join("conns.json"), connections).unwrap();
        let f = fake(
            dir,
            &format!(
                "echo %*>>\"%~dp0log.txt\"\nif \"%1\"==\"info\" if exist \"%~dp0broken\" (echo Cannot connect to Podman 1>&2 & exit /b 125)\nif \"%1\"==\"info\" (echo {remote}& exit /b 0)\nif \"%1\"==\"system\" (type \"%~dp0conns.json\"& exit /b 0)\necho [{{\"Id\":\"aaaaaaaaaaaa\",\"Names\":[\"web\"],\"State\":\"running\",\"Status\":\"Up 1 hour\",\"Image\":\"nginx\"}}]\nexit /b 0"
            ),
            &format!(
                "d=\"$(dirname \"$0\")\"\necho \"$@\" >> \"$d/log.txt\"\nif [ \"$1\" = info ]; then if [ -e \"$d/broken\" ]; then echo 'Cannot connect to Podman' >&2; exit 125; fi; echo {remote}; exit 0; fi\nif [ \"$1\" = system ]; then cat \"$d/conns.json\"; exit 0; fi\necho '[{{\"Id\":\"aaaaaaaaaaaa\",\"Names\":[\"web\"],\"State\":\"running\",\"Status\":\"Up 1 hour\",\"Image\":\"nginx\"}}]'"
            ),
        );
        let g = dir.join(if cfg!(windows) { "podman.cmd" } else { "podman" });
        std::fs::rename(&f, &g).unwrap();
        g
    }

    #[test]
    fn podman_says_whether_it_is_a_remote_client() {
        assert_eq!(line(&podman(""), &Action::Remote, None), v(&["podman", "info", "--format", "{{.Host.ServiceIsRemote}}"]));
        assert!(argv(&place(&[], ""), &Action::Remote, None).is_err(), "Docker has no such question");
        assert_eq!(remote_of(b"true\n", b"", 0), Ok(true));
        assert_eq!(remote_of(b"false\r\n", b"", 0), Ok(false));
        for bad in [&b""[..], b"maybe", b"[]"] {
            assert!(remote_of(bad, b"", 0).unwrap_err().contains("couldn't tell whether podman"), "{bad:?}");
        }
        assert!(remote_of(b"", b"Cannot connect to Podman", 125).unwrap_err().contains("Cannot connect to Podman"));
    }

    /// The ordinary Podman on this computer: its service is local, and a default connection (which a local Podman ignores:
    /// checked on Podman 6 on Linux) changes nothing. Nothing is asked of connections, nothing is passed, the click goes
    /// the way the list did, and what the program says of itself is asked once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_local_podman_stays_local() {
        let dir = scratch("podman-local");
        let f = podman_fake(&dir, "false", r#"[{"Name":"lab","Default":true}]"#);
        let t = tab(Place { engine: Engine::Podman, ..at(&dir, &f) });
        let first = t.list().await.unwrap();
        assert_eq!((first.context.as_str(), first.items.len()), ("", 1));
        t.act(&target("web"), "stop", &first.context).await.unwrap();
        t.list().await.unwrap();
        let log = calls(&dir);
        assert!(!log.iter().any(|l| l.contains("--connection") || l.starts_with("system")), "{log:?}");
        assert!(log.iter().any(|l| l == "stop web"), "{log:?}");
        assert_eq!(log.iter().filter(|l| l.starts_with("info")).count(), 1, "asked once: {log:?}");
        // a click in a context no list of this tab named is still refused
        assert!(t.act(&target("web"), "stop", "lab").await.unwrap_err().contains("refresh"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A remote client (Windows, macOS: always a machine) with no default connection and nothing to say where: it says so,
    /// instead of sending a click to whatever a default becomes later.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_remote_podman_with_no_connection_goes_where_its_variable_says() {
        let dir = scratch("podman-none");
        let f = podman_fake(&dir, "true", "[]");
        let t = tab(Place { engine: Engine::Podman, ..at(&dir, &f) });
        // a client with no default connection (CONTAINER_HOST alone): the list works, and says no connection
        let l = t.list().await.unwrap();
        assert_eq!((l.context.as_str(), l.items.len()), ("", 1));
        assert!(calls(&dir).iter().all(|c| !c.contains("--connection")), "{:?}", calls(&dir));
        // the click agrees with the list: plain podman again, whatever a default added since would be
        let item = &l.items[0];
        t.act(&target_of(item), "stop", &l.context).await.unwrap();
        assert!(calls(&dir).last().unwrap().starts_with("stop "), "{:?}", calls(&dir).last());
        assert!(calls(&dir).iter().all(|c| !c.contains("--connection")), "{:?}", calls(&dir));
        // a default connection added after the list: plain podman would go there, so the click is refused (the list was made without one)
        std::fs::write(dir.join("conns.json"), "[{\"Name\":\"lab\",\"Default\":true}]").unwrap();
        let n = calls(&dir).len();
        let e = t.act(&target_of(item), "start", &l.context).await.unwrap_err();
        assert!(e.contains("refresh") && e.contains("lab"), "{e}");
        assert!(calls(&dir)[n..].iter().all(|c| !c.starts_with("start ") && !c.contains(" start ")), "nothing ran: {:?}", &calls(&dir)[n..]);
        std::fs::write(dir.join("conns.json"), "[]").unwrap();
        // naming one in the session is used as it is, and nothing is asked
        let mut p = Place { engine: Engine::Podman, ..at(&dir, &f) };
        p.context = "lab".into();
        let n = calls(&dir).len();
        let l = tab(p).list().await.unwrap();
        assert_eq!(l.context, "lab");
        assert!(calls(&dir)[n..].iter().all(|c| c.starts_with("--connection lab ps")), "{:?}", &calls(&dir)[n..]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `docker info` (or Podman's) that fails is remembered as the others' answers are, so a broken one isn't asked at every poll.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failing_info_is_not_asked_at_every_poll() {
        let dir = scratch("info-fails");
        let f = swarm_fake(&dir, INFO_MANAGER);
        // the same fake, with `info` failing
        let script = std::fs::read_to_string(&f).unwrap();
        let script = if cfg!(windows) {
            script.replace("if \"%3\"==\"info\" (type", "if \"%3\"==\"info\" (echo nope 1>&2 & exit /b 1)\r\nif \"%3\"==\"zz\" (type")
        } else {
            script.replace("  info) cat \"$d/info.json\";;", "  info) echo nope >&2; exit 1;;")
        };
        assert!(script.contains("nope"));
        std::fs::write(&f, script).unwrap();
        let t = tab(at(&dir, &f));
        for _ in 0..4 {
            let l = t.list().await.unwrap();
            assert!(l.items.iter().all(|i| i.kind == ItemKind::Container), "no Swarm is known: the containers alone");
        }
        assert_eq!(count(&dir, "info"), 1, "{:?}", calls(&dir));
        t.list_fresh().await.unwrap();
        assert_eq!(count(&dir, "info"), 2, "a refresh asks again");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_global_service_says_its_own_words() {
        let l = br#"{"ID":"abcdefabcdef","Image":"x:1","Mode":"global","Name":"agent","Ports":"","Replicas":"3/3"}
{"ID":"abcdefabcde1","Image":"x:1","Mode":"replicated-job","Name":"job","Ports":"","Replicas":"0/1 (0/1 completed)"}
{"ID":"abcdefabcde2","Image":"x:1","Mode":"replicated","Name":"web","Ports":"","Replicas":"2/3"}"#;
        let (s, _) = read_services(l, b"", 0).unwrap();
        let state = |n: &str| by_name(&s, n).state.clone();
        assert_eq!(state("agent"), "global: 3/3", "those are nodes, not replicas");
        assert_eq!(state("job"), "replicated-job: 0/1 (0/1 completed)");
        assert_eq!(state("web"), "2 of 3 replicas");
        assert!(by_name(&s, "agent").running && !by_name(&s, "web").running);
    }

    #[test]
    fn what_a_person_writes_in_a_path_or_an_address_is_not_shown() {
        let d = details(&serde_json::json!([{
            "Name": "data",
            "Mounts": [
                { "Type": "bind", "Source": "/srv/data", "Destination": "/data" },
                { "Type": "volume", "Source": "//user:pass@host/share", "Destination": "/mnt/cifs" },
                { "Type": "volume", "Source": "cifs://bob:secretone@nas/x", "Destination": "/mnt/x" },
                { "Type": "volume", "Source": "/mnt/pw@host/share", "Destination": "/mnt/y" }
            ],
            "Spec": { "Name": "web", "TaskTemplate": { "ContainerSpec": { "Mounts": [{ "Source": "vol", "Target": "/app" }, { "Source": "nfs://u:p3@h/x", "Target": "/z" }] } } },
            "Options": { "o": "addr=10.0.0.1,username=bob,password=secrettwo" },
            "Driver": "local", "DriverOpts": { "device": "//nas/share", "o": "user=bob,pass=secretthree" }
        }]).to_string())
        .unwrap();
        for gone in ["pass@", "user:pass", "secretone", "bob", "pw@host", "u:p3", "secrettwo", "secretthree", "//nas/share"] {
            assert!(!d.contains(gone), "{gone} shows in {d}");
        }
        for kept in ["\"Name\": \"data\"", "\"Source\": \"/srv/data\"", "\"Destination\": \"/data\"", "\"Name\": \"web\"", "\"Source\": \"vol\"", "\"Target\": \"/app\"", "\"Driver\": \"local\""] {
            assert!(d.contains(kept), "{kept} is missing from {d}");
        }
    }

    // ---- details: secrets stay out

    #[test]
    fn details_hide_what_they_cannot_vouch_for() {
        let hidden = |v: serde_json::Value| details(&v.to_string()).unwrap();
        let out = hidden(serde_json::json!([{
            "Id": "abc123", "Path": "/entry.sh", "RestartCount": 3,
            "Args": ["--password", "hunter2", "--password=abc", "--x"],
            "Config": {
                "Env": ["POSTGRES_PASSWORD=abc", "PATH=/usr/bin", "REDIS_VERSION=7.4.12", "API_KEY=k", "FOO=bar", "NOEQUALS", "A=b=c", "DATABASE_URL=postgres://u:p@h/db", 7],
                "Cmd": ["mysql", "-pSecretone"], "Entrypoint": ["run", "--token", "tokentwo"], "Image": "redis:7.4", "User": "usernamethree",
                "Healthcheck": { "Test": ["CMD-SHELL", "mysql -pSecretfour -e 'select 1'"], "Interval": 30000000000u64 },
                "Labels": { "db_password": "valuefive", "legacy": "admin:$apr1$abc$defghijklmnop", "com.docker.compose.project": "shop", "com.docker.compose.config-hash": "hashsix" }
            },
            "HostConfig": {
                "Binds": ["/srv/data/.secretseven:/run/secrets"],
                "LogConfig": { "Type": "awslogs", "Config": { "awslogs-credentials": "credeight" } },
                "Sysctls": { "net.x": "valuenine" }, "Privileged": false
            },
            "NetworkSettings": { "Networks": { "n": { "Aliases": ["aliasten"], "DriverOpts": { "o": "optioneleven" }, "IPAddress": "1.2.3.4" } } },
            "Mounts": [{ "Type": "volume", "Name": "v", "Source": "/var/lib/x", "Destination": "/data", "Driver": "local", "Mode": "z", "RW": true }],
            "Annotations": { "k": "notetwelve" }
        }]));
        for secret in [
            "hunter2", "=abc", "-pSecret", "tokentwo", "usernamethree", "valuefive", "admin:", "$apr1$", "hashsix", "secretseven", "credeight", "valuenine",
            "aliasten", "optioneleven", "notetwelve", "=k\"", "=bar", "b=c", "u:p@", "\"--x\"", "select 1",
        ] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
        for kept in [
            "\"POSTGRES_PASSWORD=[left out]\"", "\"PATH=/usr/bin\"", "\"REDIS_VERSION=7.4.12\"", "\"NOEQUALS\"", "\"Image\": \"redis:7.4\"", "\"Path\": \"/entry.sh\"",
            "\"db_password\": \"[left out]\"", "\"com.docker.compose.project\": \"shop\"", "\"RestartCount\": 3", "\"Interval\": 30000000000", "\"IPAddress\": \"1.2.3.4\"",
            "\"Source\": \"/var/lib/x\"", "\"RW\": true", "\"awslogs-credentials\"", "\"Privileged\": false",
        ] {
            assert!(out.contains(kept), "{kept} missing from {out}");
        }
        // an element of Env that isn't a string is left out too
        assert!(!out.contains(" 7"), "{out}");
        // what isn't an inspect isn't shown raw
        for bad in ["Error: No such object: web", "{\"Id\":\"x\"}", "[]", "[1,2]", "", "[{\"Id\":\"x\"}"] {
            let e = details(bad).unwrap_err();
            assert!(e.contains("isn't shown") && !e.contains("No such"), "{e}");
        }
        // a secret the filter of the logs knows is hidden where a value is kept
        let key = format!("AKIA{}", "ABCDEFGHIJKLMNOP"); // built here: a key's shape in the source would trip the repository's own scan
        assert!(!hidden(serde_json::json!([{ "Name": format!("/{key}") }])).contains(&key));
        // the sample: its own values stay, what a person typed in goes, the shape is the same
        let d = details(INSPECT).unwrap();
        assert!(d.contains("\"Image\": \"redis:7.4\"") && d.contains("REDIS_VERSION=7.4.12"), "{d}");
        assert!(!d.contains("redis-server"), "{d}");
        assert!(d.contains("\"Path\": \"docker-entrypoint.sh\""), "the program's own path stays");
        let (a, b): (serde_json::Value, serde_json::Value) = (serde_json::from_str(INSPECT).unwrap(), serde_json::from_str(&d).unwrap());
        assert_eq!(a.as_array().unwrap().len(), b.as_array().unwrap().len());
        // control characters are written out, line breaks stay
        assert!(!details("[{\"Name\":\"a\\u001b[31m\"}]").unwrap().contains('\u{1b}'));
    }

    // ---- running it

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xtm-ct3-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A fake `docker` in `dir`: a `.cmd` on Windows, a script elsewhere. Each says what to do
    /// when called; both write what they were called with to `log` in `dir`.
    fn fake(dir: &Path, cmd: &str, sh: &str) -> PathBuf {
        if cfg!(windows) {
            let f = dir.join("docker.cmd");
            std::fs::write(&f, format!("@echo off\r\n{}\r\n", cmd.replace('\n', "\r\n"))).unwrap();
            f
        } else {
            let f = dir.join("docker");
            std::fs::write(&f, format!("#!/bin/sh\n{sh}\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            f
        }
    }

    fn at(dir: &Path, f: &Path) -> Place {
        let _ = dir;
        place(&[&f.to_string_lossy()], "")
    }

    fn ps_line() -> &'static str {
        r#"{"Names":"web","State":"running","Status":"Up 1 hour","Image":"nginx"}"#
    }

    /// Waits for `ok`, for at most five seconds: a test waits for the thing it needs, not for a guess of how long it takes.
    async fn until(mut ok: impl FnMut() -> bool) {
        for _ in 0..200 {
            if ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("log.txt")).unwrap_or_default().lines().map(|l| l.trim().to_string()).collect()
    }

    /// A fake that logs its arguments, answers `context show` with a, then b, and lists one container.
    fn context_fake(dir: &Path, nap: &str) -> PathBuf {
        let (nap_cmd, nap_sh) = match nap {
            "" => (String::new(), String::new()),
            n => (format!("ping -n {n} 127.0.0.1 >nul"), format!("sleep {}", n.parse::<u32>().unwrap() - 1)),
        };
        fake(
            dir,
            &format!(
                "echo %*>>\"%~dp0log.txt\"\n{nap_cmd}\nif \"%1\"==\"context\" (\n  if exist \"%~dp0n\" (echo b) else (echo a& type nul>\"%~dp0n\")\n  exit /b 0\n)\nif \"%~3\"==\"ps\" echo {ps}\nif \"%1\"==\"ps\" echo {ps}\nexit /b 0",
                ps = ps_line()
            ),
            &format!(
                "echo \"$@\" >> \"$(dirname \"$0\")/log.txt\"\n{nap_sh}\nif [ \"$1\" = context ]; then if [ -e \"$(dirname \"$0\")/n\" ]; then echo b; else echo a; : > \"$(dirname \"$0\")/n\"; fi; exit 0; fi\ncase \" $* \" in *\" ps \"*) echo '{ps}';; esac",
                ps = ps_line()
            ),
        )
    }

    fn tab(p: Place) -> PlaceTab {
        PlaceTab::new(p, Runner::here())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_missing_program_is_named() {
        let e = Runner::here().run(v(&["xtm-ct3-nothing-like-this", "ps"])).await.unwrap_err();
        assert!(e.contains("xtm-ct3-nothing-like-this") && e.contains("isn't installed or isn't on the PATH"), "{e}");
        assert!(!e.contains('\n'));
        // on a server the shell's PATH may be the reason, and it says so
        let m = lacks("docker", "web1", 127, "sh: 1: docker: not found\n").unwrap();
        assert!(m.contains("docker") && m.contains("isn't installed or isn't on the PATH of web1") && m.contains("/usr/local/bin"), "{m}");
        assert!(lacks("docker", "web1", 127, "bash: line 1: docker: command not found").is_some());
        assert!(lacks("/opt/bin/docker", "web1", 126, "bash: /opt/bin/docker: Permission denied").unwrap().contains("can't be run"));
        // a failure of the program itself, or of the container, is not a missing program
        assert_eq!(lacks("docker", "web1", 1, "docker: not found"), None);
        assert_eq!(lacks("docker", "web1", 127, "OCI runtime exec failed: exec: \"sh\": executable file not found in $PATH"), None);
        assert_eq!(lacks("docker", "web1", 127, "something else entirely"), None);
        // a shell that isn't POSIX is told apart
        let m = lacks("docker", "winbox", 127, "'docker' is not recognized as an internal or external command").unwrap();
        assert!(m.contains("isn't installed or isn't on the PATH of winbox") && m.contains("POSIX"), "{m}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_that_waits_is_given_up_on() {
        let dir = scratch("waits");
        // It asks, without a line break, and then waits (its own input is closed from the start).
        let f = fake(
            &dir,
            "<nul set /p =Password: 1>&2\nping -n 31 127.0.0.1 >nul",
            "printf 'Password: ' >&2\nsleep 30",
        );
        let t = PlaceTab { runner: Runner::here().with_limit(Duration::from_secs(1)), ..tab(at(&dir, &f)) };
        let started = std::time::Instant::now();
        let e = t.list().await.unwrap_err();
        assert!(e.contains("may have been waiting for input") && e.contains("Password:"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        // The next ask starts again: nothing is stuck behind the first.
        let e = t.list().await.unwrap_err();
        assert!(e.contains("may have been waiting for input"), "{e}");
        // Only that is said as waiting: a slow answer took too long.
        let slow = fake(&dir, "ping -n 31 127.0.0.1 >nul", "sleep 30");
        let t = PlaceTab { runner: Runner::here().with_limit(Duration::from_secs(1)), ..tab(at(&dir, &slow)) };
        let e = t.list().await.unwrap_err();
        assert!(e.contains("took longer than 1 seconds") && !e.contains("waiting for input"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_list_while_one_runs_starts_no_second_program() {
        let dir = scratch("second");
        let f = context_fake(&dir, "3");
        let t = Arc::new(tab(at(&dir, &f)));
        let (a, b) = tokio::join!(t.list(), t.list());
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!((a.context.as_str(), b.context.as_str()), ("a", "a"), "the same answer");
        assert_eq!(a.items.len(), 1);
        let log = calls(&dir);
        assert_eq!(log.iter().filter(|l| l.contains("ps")).count(), 1, "{log:?}");
        assert_eq!(log.iter().filter(|l| l.starts_with("context")).count(), 1, "{log:?}");
        // Once it ended, the next ask is a new one.
        let c = t.list().await.unwrap();
        assert_eq!(c.context, "b");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_action_while_a_list_runs_is_not_lost_and_the_next_list_is_fresh() {
        let dir = scratch("during");
        let f = context_fake(&dir, "3");
        let t = Arc::new(tab(at(&dir, &f)));
        let list = tokio::spawn({
            let t = t.clone();
            async move { t.list().await }
        });
        until(|| !calls(&dir).is_empty()).await;
        // the list is running (a nap in each of its two programs); an action goes through beside it
        t.resolved.lock().unwrap().insert("a".into()); // as an earlier list of this tab would have
        t.act(&target("web"), "start", "a").await.unwrap();
        assert!(calls(&dir).iter().any(|l| l.contains("--context a start web")), "{:?}", calls(&dir));
        // a list asked now does not take the answer of the one that began before the action
        let later = t.list().await.unwrap();
        list.await.unwrap().unwrap();
        let log = calls(&dir);
        assert_eq!(log.iter().filter(|l| l.contains(" ps ")).count(), 2, "two lists ran: {log:?}");
        assert_eq!(later.items.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_click_goes_where_the_list_came_from() {
        let dir = scratch("click");
        let f = context_fake(&dir, "");
        let t = tab(at(&dir, &f));
        let first = t.list().await.unwrap();
        assert_eq!(first.context, "a");
        // the current context moves meanwhile (the fake now says b): the click still goes to a
        t.act(&target("web"), "stop", &first.context).await.unwrap();
        let second = t.list().await.unwrap();
        assert_eq!(second.context, "b", "a new list names the new one");
        // (the fake prints no JSON, so the details are refused, but the program ran in the context of its list)
        assert!(t.act(&target("web"), "details", &first.context).await.unwrap_err().contains("isn't shown"));
        let log = calls(&dir);
        assert!(log.iter().any(|l| l.ends_with("--context a stop web")), "{log:?}");
        assert!(log.iter().any(|l| l.ends_with("--context a inspect --type container web")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("--context a ps -a")) && log.iter().any(|l| l.contains("--context b ps -a")), "{log:?}");
        // a context that isn't a Docker context's name is refused before anything runs; so is an empty one, one
        // no list of this tab resolved, and any action before a list was read
        let n = calls(&dir).len();
        for ctx in ["", "c", "prod"] {
            let e = t.act(&target("web"), "stop", ctx).await.unwrap_err();
            assert!(e.contains("refresh"), "{ctx:?}: {e}");
        }
        let fresh = tab(at(&dir, &f));
        assert!(fresh.act(&target("web"), "stop", "a").await.unwrap_err().contains("refresh"), "before any list");
        assert!(fresh.act(&target("web"), "stop", "").await.unwrap_err().contains("refresh"));
        assert_eq!(calls(&dir).len(), n, "nothing ran");
        // a context of an earlier list is still this tab's: the click goes where its own list came from
        t.act(&target("web"), "start", "a").await.unwrap();
        let n = calls(&dir).len();
        assert!(t.act(&target("web"), "stop", "-H tcp://x").await.is_err());
        assert!(t.act(&target("web;id"), "stop", "a").await.is_err());
        assert!(t.act(&target("web"), "rm", "a").await.is_err(), "only the actions of this version");
        assert_eq!(calls(&dir).len(), n);
        // a session that names its own context keeps it, whatever the page says
        let mut p = at(&dir, &f);
        p.context = "prod".into();
        let t = tab(p);
        t.act(&target("web"), "start", "other").await.unwrap();
        assert!(calls(&dir).iter().any(|l| l.ends_with("--context prod start web")), "{:?}", calls(&dir));
        assert_eq!(t.list().await.unwrap().context, "prod");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_action_gives_the_programs_words_and_a_good_one_its_answer() {
        let dir = scratch("words");
        let f = fake(&dir, "if \"%3\"==\"stop\" (echo Error response from daemon: no such container 1>&2 & exit /b 1)\necho web\nexit /b 0", "if [ \"$3\" = stop ]; then echo 'Error response from daemon: no such container' >&2; exit 1; fi; echo web");
        let mut p = at(&dir, &f);
        p.context = "x".into(); // the session's own context
        let t = tab(p);
        let e = t.act(&target("web"), "stop", "").await.unwrap_err();
        assert_eq!(e, "Error response from daemon: no such container");
        assert_eq!(t.act(&target("web"), "start", "").await.unwrap(), "web");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_the_tab_ends_the_program() {
        let dir = scratch("close");
        let f = fake(&dir, "echo %*>>\"%~dp0log.txt\"\nping -n 31 127.0.0.1 >nul", "echo \"$@\" >> \"$(dirname \"$0\")/log.txt\"\nsleep 30");
        let t = Arc::new(tab(at(&dir, &f)));
        let list = tokio::spawn({
            let t = t.clone();
            async move { t.list().await }
        });
        until(|| !calls(&dir).is_empty()).await;
        let closed = std::time::Instant::now();
        t.close();
        let e = list.await.unwrap().unwrap_err();
        assert!(closed.elapsed() < Duration::from_secs(10), "{:?}", closed.elapsed());
        assert!(e.contains("closed"), "{e}");
        // and nothing starts afterwards
        assert!(t.list().await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The limit ends the program for real, with what it started: the `.cmd`'s own child (ping).
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_limit_ends_what_a_cmd_shim_started() {
        let dir = scratch("tree");
        // a count of pings no one else runs, so the process can be found by its command line
        let f = fake(&dir, "ping -n 41 127.0.0.1 >nul", "");
        let t = PlaceTab { runner: Runner::here().with_limit(Duration::from_secs(1)), ..tab(at(&dir, &f)) };
        assert!(t.list().await.is_err());
        let alive = || {
            let out = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", "@(Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'PING.EXE' -and $_.CommandLine -like '*-n 41 127*' }).Count"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        until(|| alive() == "0").await;
        assert_eq!(alive(), "0", "the shim's child is gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Nothing is run from the folder xtermium itself was started in: cmd.exe is told not to look.
    #[cfg(windows)]
    #[test]
    fn a_cmd_script_is_told_not_to_search_the_working_folder() {
        let dir = std::env::temp_dir().join(format!("xtm-ct-here-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("docker.cmd"), "@echo HERE=%NoDefaultCurrentDirectoryInExePath%\r\n").unwrap();
        let path = std::env::join_paths(
            std::iter::once(dir.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let done = run_here(vec!["docker".into()], Duration::from_secs(10), Some(&path), &Default::default())
            .map_err(|_| "failed")
            .unwrap();
        assert!(String::from_utf8_lossy(&done.out).contains("HERE=1"), "{:?}", String::from_utf8_lossy(&done.out));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A program found as a `.cmd` goes through cmd.exe: the shell line holds `&&` and `>` and must
    /// reach it whole, or be refused with words.
    #[cfg(windows)]
    #[test]
    fn a_cmd_script_gets_the_shell_line_whole() {
        let dir = scratch("cmdline");
        fake(&dir, "echo %*>\"%~dp0args.txt\"", "");
        let path = std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
        let words = argv(&place(&[], ""), &Action::Shell { shell: String::new() }, Some(&target("web"))).unwrap();
        let done = run_here(words, Duration::from_secs(10), Some(&path), &Default::default()).map_err(|_| "failed").unwrap();
        assert_eq!(done.code, 0);
        let got = std::fs::read_to_string(dir.join("args.txt")).unwrap();
        assert_eq!(got.trim(), "exec -it web sh -c \"command -v bash >/dev/null 2>&1 && exec bash || exec sh\"");
        assert!(!dir.join("bash").exists() && !dir.join("null").exists(), "nothing was redirected or run");
        // a word cmd.exe would take as its own is refused, with words, and nothing runs
        for bad in ["a&b", "a|b", "a>b", "50%", "say \"hi\"", "x\ny"] {
            let mut w = v(&["docker", "exec"]);
            w.push(bad.to_string());
            let before = dir.join("args.txt").metadata().unwrap().modified().unwrap();
            let e = match run_here(w, Duration::from_secs(10), Some(&path), &Default::default()) {
                Err(Fail::Start(e)) => e,
                _ => panic!("{bad:?} was not refused"),
            };
            assert!(e.contains(".cmd script") && !e.contains('\n'), "{e:?}");
            assert_eq!(dir.join("args.txt").metadata().unwrap().modified().unwrap(), before);
        }
        // one with a space is quoted whole, `&` inside it harmless
        let w = v(&["docker", "exec", "a & b"]);
        run_here(w, Duration::from_secs(10), Some(&path), &Default::default()).map_err(|_| "failed").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("args.txt")).unwrap().trim(), "exec \"a & b\"");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Output is bounded and a program's output is read whole in between.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_program_prints_is_read_whole() {
        let dir = scratch("whole");
        let f = fake(&dir, "echo out\necho err 1>&2\nexit /b 3", "echo out; echo err >&2; exit 3");
        let d = Runner::here().go(v(&[&f.to_string_lossy()])).await.unwrap();
        assert_eq!((String::from_utf8_lossy(&d.out).trim(), String::from_utf8_lossy(&d.err).trim(), d.code), ("out", "err", 3));
        let e = Runner::here().run(v(&[&f.to_string_lossy()])).await.unwrap_err();
        assert_eq!(e, "err");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// On a server (the in-process one of `ssh::tests`): every word quoted, the program missing there
    /// told with the PATH note, a slow one given up on at the limit, closing ends it all.
    #[tokio::test(flavor = "multi_thread")]
    async fn on_a_server_every_word_is_quoted_and_a_missing_program_is_named() {
        let _home = crate::ssh::tests::test_home();
        let port = crate::ssh::tests::echo_server(russh::Preferred::DEFAULT).await;
        let target = crate::config::Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
        let ssh = Ssh { target, ..Default::default() };
        let runner = Runner::on(ssh.clone(), crate::ssh::tests::yes_prompter()).with_limit(Duration::from_secs(1));
        let (out, err) = runner.run(v(&["docker", "ps", "a b", "it's"])).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&out), r#"ran: exec 'docker' 'ps' 'a b' 'it'\''s'"#);
        assert_eq!(err, b"warn");
        let e = runner.run(v(&["fail"])).await.unwrap_err();
        assert_eq!(e, "warn", "its own words");
        let e = runner.run(v(&["gone", "ps"])).await.unwrap_err();
        assert!(e.contains("gone isn't installed or isn't on the PATH of 127.0.0.1") && e.contains("/usr/local/bin"), "{e}");
        let t = std::time::Instant::now();
        let e = runner.run(v(&["sleep"])).await.unwrap_err();
        assert!(e.contains("took longer than 1 seconds") && t.elapsed() < Duration::from_secs(8), "{e}");
        // a place on a server lists through the same connection: the words reach it quoted
        let tab = PlaceTab::new(place(&[], ""), runner);
        let e = tab.list().await.unwrap_err();
        assert!(e.contains("couldn't tell which context docker uses"), "{e}");
        assert!(crate::ssh::tests::execed().iter().any(|l| l == "exec 'docker' 'context' 'show'"), "{:?}", crate::ssh::tests::execed());
        tab.close();
        assert!(tab.list().await.unwrap_err().contains("closed"));
    }

    /// The "File transfer" tab left its question on the screen after it closed: this one takes it away,
    /// and the connection it was making with it.
    #[tokio::test(flavor = "multi_thread")]
    async fn closing_the_tab_takes_its_question_away() {
        let _home = crate::ssh::tests::test_home();
        let port = crate::ssh::tests::echo_server(russh::Preferred::DEFAULT).await;
        let target = crate::config::Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
        let (prompt, asked) = Prompter::new();
        let runner = Arc::new(Runner::on(Ssh { target, ..Default::default() }, prompt));
        let run = tokio::spawn({
            let runner = runner.clone();
            async move { runner.run(v(&["docker", "ps"])).await }
        });
        // the host key is new: the app asks, and nobody answers
        let question = tokio::task::spawn_blocking(move || {
            let q = asked.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(q.title, "Unknown host key");
            q
        })
        .await
        .unwrap();
        assert!(!question.reply.is_closed(), "still waiting for the person");
        runner.close();
        assert_eq!(run.await.unwrap().unwrap_err(), "the tab was closed");
        for _ in 0..40 {
            if question.reply.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(question.reply.is_closed(), "the question is taken away with the tab");
    }

    #[test]
    fn a_pinned_session_runs_by_its_name() {
        use crate::config::{Pin, PinOpen, Portable};
        let kind = |open, on: &str, via: bool| Kind::Containers {
            engine: Engine::Docker,
            on: on.into(),
            context: "prod".into(),
            namespace: String::new(),
            program: Portable::from("sudo docker"),
            shell: "/bin/ash".into(),
            pin: Some(Pin { name: "web-1".into(), container: String::new(), open }),
            via: via.then(|| Box::new(Ssh::default())),
        };
        let (w, server, looked) = pinned(&kind(PinOpen::Shell, "", false)).unwrap();
        assert_eq!(w, v(&["sudo", "docker", "--context", "prod", "exec", "-it", "web-1", "/bin/ash"]));
        assert!(server.is_none());
        assert_eq!(looked, "sudo");
        let (w, server, _) = pinned(&kind(PinOpen::Logs, "abc", true)).unwrap();
        assert_eq!(w, v(&["sudo", "docker", "--context", "prod", "logs", "-f", "--tail", "500", "web-1"]));
        assert!(server.is_some());
        // a server that isn't there is said
        let e = pinned(&kind(PinOpen::Shell, "abc", false)).err().unwrap();
        assert!(e.contains("isn't in this workspace"), "{e}");
    }

    #[test]
    fn what_the_question_to_the_person_hides_is_written_out_here_too() {
        // A no-break space and a soft hyphen pass for a space or nothing: the shared rule names them.
        assert_eq!(shown("a\u{a0}b\u{ad}c\u{202e}d\n", false), "a\\u{a0}b\\u{ad}c\\u{202e}d\\n");
        assert_eq!(shown("a\r\nb\tc", true), "a\nb\tc");
    }

    fn pin_kind(name: &str, open: crate::config::PinOpen) -> Kind {
        Kind::Containers {
            engine: Engine::Docker,
            on: String::new(),
            context: String::new(),
            namespace: String::new(),
            program: Default::default(),
            shell: String::new(),
            pin: Some(crate::config::Pin { name: name.into(), container: String::new(), open }),
            via: None,
        }
    }

    /// A pinned container that isn't there: the program's own "No such container" becomes one
    /// plain sentence naming the container and where, and nothing retries by itself.
    #[test]
    fn a_container_that_isnt_there_is_said_so() {
        use crate::config::PinOpen;
        let pin = pin_of(&pin_kind("api", PinOpen::Shell)).unwrap();
        assert_eq!(pin.place, "this computer");
        for printed in ["Error response from daemon: No such container: api", "Error: no container with name or ID \"api\" found: no such container"] {
            let e = ending(&pin, true, Some(1), printed);
            assert_eq!(e.said, "There is no container named api on this computer.", "{printed}");
            assert!(e.refused && !e.ended, "a retry on its own wouldn't help");
        }
        // Podman ends with 125 where Docker ends with 1, and says it in its own words (this is its real output)
        let e = ending(&pin, true, Some(125), "Error: no container with name or ID \"api\" found: no such container\r\n");
        assert_eq!(e.said, "There is no container named api on this computer.");
        assert!(ending(&pin, true, Some(125), "Error: something else entirely").said.is_empty());
        // a container that is there but stopped: Docker's own words stay, nothing is added
        let e = ending(&pin, true, Some(1), "Error response from daemon: container 5f2 is not running");
        assert!(e.said.is_empty() && !e.refused && !e.ended);
        // the words alone aren't enough: the shell that ended with 0 printed them in its own session
        assert!(ending(&pin, false, None, "No such container: api").said.is_empty());
        // a program of the session's own that failed for another reason
        assert!(ending(&pin, true, Some(127), "docker: command not found").said.is_empty());
        // a message about another container, the words inside a longer run, or another code: Docker's words stand alone
        for (code, printed) in [
            (Some(1), "Error response from daemon: No such container: other"),
            (Some(1), "Error response from daemon: No such container: api-2"),
            (Some(1), "root@x:/# echo 'No such container: api'\nNo such container: api\nroot@x:/# exit"),
            (Some(1), "Error response from daemon: No such container: api\nmore"),
            (Some(2), "Error response from daemon: No such container: api"),
            (None, "Error response from daemon: No such container: api"),
        ] {
            let e = ending(&pin, true, code, printed);
            assert!(e.said.is_empty() && !e.refused, "{code:?} {printed:?}");
        }
    }

    /// Logs end when the container stops, which is no "exit" of the person's: the tab stays to be read.
    #[test]
    fn logs_that_end_keep_their_tab() {
        use crate::config::PinOpen;
        let logs = pin_of(&pin_kind("api", PinOpen::Logs)).unwrap();
        let e = ending(&logs, false, None, "last line");
        assert_eq!(e.said, "The logs of api on this computer ended.");
        assert!(!e.ended && !e.refused);
        let shell = pin_of(&pin_kind("api", PinOpen::Shell)).unwrap();
        let e = ending(&shell, false, None, "bye");
        assert!(e.said.is_empty() && e.ended, "exit in a shell closes its tab, as a shell's does");
        let mut place = pin_kind("x", PinOpen::Shell);
        if let Kind::Containers { pin, .. } = &mut place {
            *pin = None;
        }
        assert!(pin_of(&place).is_none(), "a place has no such end");
    }

    // ---- Kubernetes (task 8)

    const KUBE_PODS: &[u8] = include_bytes!("containers/samples/kubectl-pods.tsv");
    const KUBE_CONFIG: &[u8] = include_bytes!("containers/samples/kubectl-config-view.json");

    fn kplace(context: &str, namespace: &str) -> Place {
        Place { engine: Engine::Kubernetes, program: v(&["kubectl"]), context: context.into(), namespace: namespace.into() }
    }

    fn kpod(name: &str, ns: &str) -> Target {
        Target { kind: ItemKind::Pod, name: name.into(), container: String::new(), namespace: ns.into(), id: "uid-1".into(), elsewhere: String::new(), owner: String::new() }
    }

    fn pods() -> Vec<Item> {
        read_pods(KUBE_PODS, b"", 0, true).unwrap().0
    }

    fn pod_named<'a>(items: &'a [Item], ns: &str, name: &str) -> &'a Item {
        items.iter().find(|i| i.namespace == ns && i.name == name).unwrap_or_else(|| panic!("no pod {ns}/{name}"))
    }

    /// Every Kubernetes line, exactly: the context first on each that goes to a cluster, the names as words of their own.
    #[test]
    fn kubernetes_lines() {
        let all = kplace("xtm8", "");
        let list = line(&all, &Action::List, None);
        assert_eq!(&list[..4], &v(&["kubectl", "--context", "xtm8", "get"])[..]);
        assert_eq!((list[4].as_str(), list[5].as_str()), ("pods", "-o"));
        assert!(list[6].starts_with("jsonpath={range .items[*]}") && list[6].ends_with("{end}"), "{}", list[6]);
        assert_eq!(&list[7..], &v(&["-A"])[..], "no namespace named: every one");
        let one = line(&kplace("xtm8", "shop"), &Action::List, None);
        assert_eq!(&one[7..], &v(&["-n", "shop"])[..]);
        let mut t = kpod("web-758f6d5979-5sb9l", "shop");
        t.container = "web".into();
        assert_eq!(line(&all, &Action::Shell { shell: String::new() }, Some(&t))[..9], v(&["kubectl", "--context", "xtm8", "exec", "-it", "web-758f6d5979-5sb9l", "-c", "web", "-n"])[..]);
        let sh = line(&all, &Action::Shell { shell: String::new() }, Some(&t));
        assert_eq!(&sh[9..13], &v(&["shop", "--", "sh", "-c"])[..]);
        assert!(sh[13].starts_with("command -v bash"), "{sh:?}");
        assert_eq!(line(&all, &Action::Shell { shell: "/bin/ash -l".into() }, Some(&t))[9..], v(&["shop", "--", "/bin/ash", "-l"])[..]);
        assert_eq!(line(&all, &Action::Logs, Some(&t)), v(&["kubectl", "--context", "xtm8", "logs", "-f", "--tail=500", "web-758f6d5979-5sb9l", "-c", "web", "-n", "shop"]));
        assert_eq!(line(&all, &Action::Details, Some(&t)), v(&["kubectl", "--context", "xtm8", "get", "pod", "web-758f6d5979-5sb9l", "-n", "shop", "-o", "json"]));
        let mut with_uid = t.clone();
        with_uid.id = "b2b007c6-8b19-4168-970a".into();
        assert_eq!(line(&all, &Action::Events, Some(&with_uid)), v(&["kubectl", "--context", "xtm8", "get", "events", "-n", "shop", "--field-selector", "involvedObject.uid=b2b007c6-8b19-4168-970a", "-o", "json"]));
        for bad in ["", "x; rm", "-o json"] {
            with_uid.id = bad.into();
            assert!(argv(&all, &Action::Events, Some(&with_uid)).is_err(), "uid {bad:?}");
        }
        assert_eq!(line(&all, &Action::Uid, Some(&t)), v(&["kubectl", "--context", "xtm8", "get", "pod", "web-758f6d5979-5sb9l", "-n", "shop", "-o", "jsonpath={.metadata.uid}"]));
        t.owner = "deployment/web".into();
        assert_eq!(line(&all, &Action::Restart, Some(&t)), v(&["kubectl", "--context", "xtm8", "rollout", "restart", "deployment/web", "-n", "shop"]));
        for kind in ["statefulset", "daemonset"] {
            t.owner = format!("{kind}/x");
            assert_eq!(line(&all, &Action::Restart, Some(&t))[3..], v(&["rollout", "restart", &format!("{kind}/x"), "-n", "shop"])[..]);
        }
        // a pod with one container named none leaves `-c` to kubectl
        t.container = String::new();
        assert!(!line(&all, &Action::Logs, Some(&t)).contains(&"-c".to_string()));
        // the lines that don't go to a cluster, and the ones that go to a named context
        assert_eq!(line(&all, &Action::Context, None), v(&["kubectl", "config", "current-context"]));
        assert_eq!(line(&all, &Action::Contexts, None), v(&["kubectl", "config", "get-contexts", "-o", "name"]));
        assert_eq!(line(&all, &Action::Namespaces, None), v(&["kubectl", "--context", "xtm8", "get", "namespaces", "-o", "name"]));
        assert_eq!(line(&all, &Action::Cluster, None), v(&["kubectl", "--context", "xtm8", "config", "view", "--minify", "-o", "json"]));
        assert_eq!(line(&kplace("", ""), &Action::Cluster, None), v(&["kubectl", "config", "view", "--minify", "-o", "json"]), "the current one is named by no word");
        // no start or stop; a Docker word is no Kubernetes one
        assert_eq!(argv(&all, &Action::Start, Some(&t)), Err("Kubernetes has no start or stop; use restart".into()));
        assert_eq!(argv(&all, &Action::Stop, Some(&t)), Err("Kubernetes has no start or stop; use restart".into()));
        assert!(argv(&all, &Action::Info, None).is_err() && argv(&kplace("", ""), &Action::Services, None).is_err());
        assert!(argv(&place(&[], "x"), &Action::Uid, Some(&t)).is_err(), "Docker has no uid check");
    }

    /// A restart goes to the three owners kubectl rolls; the others say why not, in words.
    #[test]
    fn only_some_owners_restart() {
        let p = kplace("xtm8", "");
        let mut t = kpod("migrate-v8kxq", "shop");
        for (owner, says) in [("", "no owner"), ("job/migrate", "runs once"), ("replicaset/web-x", "no Deployment owns"), ("cronjob/x", "isn't something kubectl rollout restarts")] {
            t.owner = owner.into();
            let e = argv(&p, &Action::Restart, Some(&t)).unwrap_err();
            assert!(e.contains(says), "{owner:?}: {e}");
        }
        t.owner = "deployment/Web;rm".into();
        assert!(argv(&p, &Action::Restart, Some(&t)).is_err(), "an owner's name is held to the rule too");
    }

    /// A hostile name, or a word that kubectl would read as another thing, reaches no program.
    #[test]
    fn kubernetes_names_are_refused() {
        let p = kplace("xtm8", "");
        for bad in ["web; rm -rf /", "$(id)", "a\nb", "-n", "deploy/web", "Web", "web_1", "", "web-", "a b"] {
            for a in [Action::Logs, Action::Details, Action::Uid, Action::Shell { shell: String::new() }] {
                assert!(argv(&p, &a, Some(&kpod(bad, "shop"))).is_err(), "pod {bad:?}");
                assert!(argv(&p, &a, Some(&kpod("web", bad))).is_err(), "namespace {bad:?}");
            }
            let mut t = kpod("web", "shop");
            t.container = bad.into();
            if !bad.is_empty() {
                assert!(argv(&p, &Action::Logs, Some(&t)).is_err(), "container {bad:?}");
            }
            assert!(argv(&kplace("xtm8", bad), &Action::List, None).is_err() || bad.is_empty(), "list in namespace {bad:?}");
        }
        for bad in ["-x", "a b", "x\ny", "", "a;b"] {
            let e = argv(&kplace(bad, ""), &Action::List, None);
            assert!(bad.is_empty() && e.is_ok() || e.is_err(), "context {bad:?}");
        }
        // what a cloud puts in a context's name is a name
        for ok in ["arn:aws:eks:eu-west-1:123456789012:cluster/prod", "gke_proj_europe-west1_c1", "admin@prod", "kind-kind", "docker-desktop"] {
            assert_eq!(kube_context(ok), Ok(ok));
        }
        assert!(kube_context("--kubeconfig=/x").is_err());
        // the pod's own namespace is needed
        assert!(argv(&p, &Action::Logs, Some(&kpod("web", ""))).is_err());
    }

    #[test]
    fn pods_are_grouped_by_owner() {
        let items = pods();
        assert_eq!(items.len(), 15);
        let web = pod_named(&items, "shop", "web-758f6d5979-5sb9l");
        assert_eq!((web.group.as_str(), web.owner.as_str()), ("Deployment web · shop", "deployment/web"), "a Deployment's ReplicaSet is read as the Deployment");
        assert_eq!(pod_named(&items, "shop", "web-758f6d5979-mbs8n").group, web.group);
        let db = pod_named(&items, "shop", "db-0");
        assert_eq!((db.group.as_str(), db.owner.as_str()), ("StatefulSet db · shop", "statefulset/db"));
        let agent = pod_named(&items, "shop", "agent-547fw");
        assert_eq!((agent.group.as_str(), agent.owner.as_str()), ("DaemonSet agent · shop", "daemonset/agent"));
        let job = pod_named(&items, "shop", "migrate-v8kxq");
        assert_eq!((job.group.as_str(), job.owner.as_str()), ("Job migrate · shop", "job/migrate"));
        for bare in ["pair", "crashy", "stuck", "solo"] {
            let i = pod_named(&items, "shop", bare);
            assert_eq!((i.group.as_str(), i.owner.as_str()), ("", ""), "{bare} has no owner");
        }
        // the same name in two namespaces is two pods, each with its own uid
        let (a, b) = (pod_named(&items, "shop", "solo"), pod_named(&items, "lab", "solo"));
        assert!(a.id != b.id && !a.id.is_empty());
        // a ReplicaSet that no Deployment made is its own owner, and its pods can't be restarted (`no_restart`)
        assert_eq!(owner_of("ReplicaSet", "web-5d4f8", ""), ("ReplicaSet web-5d4f8".into(), "replicaset/web-5d4f8".into()));
        assert_eq!(owner_of("ReplicaSet", "web-5d4f8", "9zzzz"), ("ReplicaSet web-5d4f8".into(), "replicaset/web-5d4f8".into()), "the hash must be the pod's");
        assert_eq!(owner_of("ReplicaSet", "web-5d4f8", "5d4f8"), ("Deployment web".into(), "deployment/web".into()));
        assert_eq!(owner_of("Foo", "x", ""), ("Foo x".into(), "foo/x".into()));
    }

    /// What a cluster says is drawn as text, a pod's state included (it goes into errors written to a terminal), and
    /// sums of what a program printed don't overflow.
    #[test]
    fn what_a_program_prints_is_cleaned_and_its_sums_stay_whole() {
        let line = "shop\tc\tu1\tRunning\t\t\t\t\t\tn\tc img,\t\t\tc=false=7===\x1b]0;owned\x07Boom=,\t\t";
        let i = pod(line).unwrap().unwrap();
        assert!(!i.state.chars().any(char::is_control), "{:?}", i.state);
        let long = line.replace("\x1b]0;owned\x07Boom", &"B".repeat(MAX_FIELD * 2));
        assert!(pod(&long).unwrap().unwrap().state.chars().count() <= MAX_FIELD + 1);
        let init = "shop\tp\tu3\tRunning\t\t\t\t\t\tn\tapp img,side img,\twait\t\tapp=false=2===Error=,side=true=0=2026-01-01T00:00:00Z===\twait=true=0===Completed=\t";
        let i = pod(init).unwrap().unwrap();
        assert_eq!((i.init.clone(), i.logged.clone()), (v(&["wait"]), v(&["wait", "app", "side"])), "only the init container is one");
        let many = "shop\tc\tu2\tRunning\t\t\t\t\t\tn\ta img,b img,\t\t\ta=false=4294967295===Error=,b=false=4294967295===Error=,\t\t";
        assert_eq!(pod(many).unwrap().unwrap().restarts, u32::MAX);
        let ports = podman_ports(&serde_json::json!({ "Ports": [{ "host_ip": "", "host_port": u64::MAX, "container_port": u64::MAX, "range": 9, "protocol": "tcp" }] }));
        assert!(!ports.is_empty(), "{ports}");
    }

    /// A native sidecar (an init container that is always restarted) runs as long as its pod: once started it isn't
    /// what the pod waits for, and it counts and opens like any container, as `kubectl get pods` has it.
    #[test]
    fn a_started_sidecar_is_no_init_in_progress() {
        let up = "shop\tp\tu1\tRunning\t\t\t\t\t\tn\tapp img,\tproxy=Always,\t\tapp=true=1=2026-01-01T00:00:00Z====,\tproxy=true=2=2026-01-01T00:00:00Z====true,\t";
        let i = pod(up).unwrap().unwrap();
        assert_eq!((i.state.as_str(), i.ready.as_str(), i.running, i.restarts), ("Running", "2/2", true, 3));
        assert_eq!((i.containers, i.init), (v(&["app", "proxy"]), v(&["proxy"])));
        let starting = up.replace("====true,", "====false,");
        assert_eq!(pod(&starting).unwrap().unwrap().state, "Init:0/1");
        assert!(PODS.contains("{.restartPolicy}") && PODS.contains("{.started}"));
    }

    /// What the page shows of each state, and what each offers: from the sample's pods (real) and, said as such, a
    /// crash loop's, which the cluster wasn't in at that moment.
    #[test]
    fn pods_say_their_state() {
        let items = pods();
        let at = |ns: &str, n: &str| pod_named(&items, ns, n);
        let web = at("shop", "web-758f6d5979-5sb9l");
        assert_eq!((web.state.as_str(), web.ready.as_str(), web.running, web.restarts), ("Running", "1/1", true, 0));
        assert_eq!((web.containers.clone(), web.logged.clone(), web.image.as_str(), web.node.as_str()), (v(&["web"]), v(&["web"]), "busybox:1.36", "abded850262c"));
        let pair = at("shop", "pair");
        assert_eq!((pair.ready.as_str(), pair.containers.clone(), pair.image.as_str()), ("2/2", v(&["app", "sidecar"]), "busybox:1.36 +1"));
        // Completed: logs, no shell, not ready
        let done = at("shop", "migrate-v8kxq");
        assert_eq!((done.state.as_str(), done.ready.as_str(), done.running, done.containers.is_empty(), done.logged.clone()), ("Completed", "0/1", false, true, v(&["migrate"])));
        // Pending with no node: nothing to open at all
        let stuck = at("shop", "stuck");
        assert_eq!((stuck.state.as_str(), stuck.ready.as_str(), stuck.containers.is_empty(), stuck.logged.is_empty()), ("Pending", "0/1", true, true));
        // an image that can't be pulled
        let nopull = at("shop", "nopull");
        assert_eq!((nopull.state.as_str(), nopull.containers.is_empty(), nopull.logged.is_empty()), ("ImagePullBackOff", true, true));
        // an init container still running: Init:0/1, its logs can be read, the app has none yet
        let initing = at("shop", "initing");
        assert_eq!((initing.state.as_str(), initing.containers.is_empty(), initing.logged.clone()), ("Init:0/1", true, v(&["wait-for-db"])));
        // being deleted: Terminating, logs but no shell
        let leaving = at("lab", "leaving");
        assert_eq!((leaving.state.as_str(), leaving.running, leaving.containers.is_empty(), leaving.logged.clone()), ("Terminating", false, true, v(&["leaving"])));
        // between two runs of a crashing container: its last words are there, a shell isn't; restarts are summed
        let crashy = at("shop", "crashy");
        assert!(crashy.restarts > 0 && crashy.containers.is_empty() && crashy.logged == v(&["crashy"]) && !crashy.running, "{crashy:?}");
        // (written by hand: the name Kubernetes gives a container that waits to be started again)
        let hand = "shop\tc\tu1\tRunning\t\t\t\t\t\tn\tc img,\t\t\tc=false=7===Error=Error,\t\t";
        let waiting = hand.replace("c=false=7===Error=Error,", "c=false=7==CrashLoopBackOff==Error,");
        let i = pod(&waiting).unwrap().unwrap();
        assert_eq!((i.state.as_str(), i.restarts, i.logged.clone(), i.containers.is_empty()), ("CrashLoopBackOff", 7, v(&["c"]), true));
        // a container that completed beside one that still runs (kubectl's own special case) is Running
        let again = "shop\tc\tu2\tRunning\t\t\t\t\t\tn\ta img,b img,\t\t\ta=false=0===Completed=,b=true=0=2026-01-01T00:00:00Z===,\t\t";
        assert_eq!(pod(again).unwrap().unwrap().state, "Running");
        // an Evicted pod says why
        let evicted = "shop\tc\tu3\tFailed\tEvicted\t\t\t\t\tn\tc img,\t\t\t\t\t";
        assert_eq!(pod(evicted).unwrap().unwrap().state, "Evicted");
        // sorted: the ready ones first, kubectl's order within
        assert!(items.iter().take_while(|i| i.running).count() >= 8 && items.iter().skip_while(|i| i.running).all(|i| !i.running));
    }

    #[test]
    fn a_pod_list_is_bounded_and_says_what_isnt_one() {
        let line = |n: usize| format!("big\tbulk-{n:04}\tuid-{n}\tPending\t\t\t\t\t\tghost\tc busybox:1.36,\t\t\t\t\t\n");
        let long: String = (0..2500).map(line).collect();
        let (items, said) = read_pods(long.as_bytes(), b"", 0, true).unwrap();
        assert_eq!(items.len(), MAX_PODS);
        assert!(said.contains("2500 pods") && said.contains("2000") && said.contains("Pick a namespace"), "{said}");
        let (items, said) = read_pods(long.as_bytes(), b"", 0, false).unwrap();
        assert!(items.len() == MAX_PODS && said.contains("2500 pods") && !said.contains("Pick"), "{said}");
        // what is cut is what the page would show last: a ready pod at the end of 2,500 is kept, and one that isn't found says the list was cut
        let ready = "big\tready-pod\tuid-r\tRunning\t\t\t\t\t\tghost\tc busybox:1.36,\t\t\tc=true=0=2026-12-27T04:39:05Z===,\t\t\n";
        let (items, said) = read_pods(format!("{long}{ready}").as_bytes(), b"", 0, true).unwrap();
        assert!(items.iter().any(|i| i.name == "ready-pod") && items.len() == MAX_PODS, "the ready one is kept");
        assert!(find_pod(&items, "bulk-2400", "", &said).unwrap_err().contains("cut"), "a pod that isn't there says the list was cut");
        assert!(!find_pod(&items, "nope", "", "").unwrap_err().contains("cut"));
        assert!(find_pod(&items, "ready-pod", "", &said).is_ok());
        // 2,000 pods of the size a real running pod comes to, read in well under the bound
        let real = String::from_utf8_lossy(KUBE_PODS).lines().nth(9).unwrap().to_string();
        let per = real.len() + 1;
        assert!(per * MAX_PODS < MAX_OUT / 4, "{per} bytes a pod: {} for 2,000", per * MAX_PODS);
        // a program that failed says its own words; one that isn't a list isn't taken for an empty one
        let e = read_pods(b"", b"Error from server (Forbidden): pods is forbidden", 1, true).unwrap_err();
        assert!(e.contains("Forbidden"), "{e}");
        assert!(read_pods(b"<html>nope</html>\n", b"", 0, true).unwrap_err().contains("isn't a list of pods"));
        assert_eq!(read_pods(b"", b"", 0, true).unwrap().0.len(), 0, "no pods is an empty list");
        let (items, said) = read_pods(format!("{}garbage\n", line(1)).as_bytes(), b"", 0, true).unwrap();
        assert!(items.len() == 1 && said.contains("1 line of kubectl's list couldn't be read"), "{said}");
        assert!(read_pods(&vec![b'x'; MAX_OUT + 1], b"", 0, true).unwrap_err().contains("too long"));
        // a name that shows as something else is written out
        let i = pod("ns\tweb\u{202e}x\tu\tRunning\t\t\t\t\t\tn\tc img,\t\t\t\t\t").unwrap().unwrap();
        assert!(!i.name.contains('\u{202e}') && !i.actionable());
        assert!(pod_named(&pods(), "shop", "web-758f6d5979-5sb9l").actionable());
    }

    #[test]
    fn a_cluster_address_is_read_from_the_config_view() {
        assert_eq!(server_of(KUBE_CONFIG, b"", 0), Ok(("127.0.0.1".into(), 16443)));
        let one = |s: &str| server_of(format!("{{\"clusters\":[{{\"cluster\":{{\"server\":\"{s}\"}}}}]}}").as_bytes(), b"", 0);
        assert_eq!(one("https://10.0.0.5:6443"), Ok(("10.0.0.5".into(), 6443)));
        assert_eq!(one("https://k8s.example.com"), Ok(("k8s.example.com".into(), 443)));
        assert_eq!(one("https://[fd00::5]:6443"), Ok(("fd00::5".into(), 6443)));
        assert!(one("not a url").is_err() && one("").is_err());
        assert!(server_of(b"{}", b"", 0).unwrap_err().contains("no cluster"));
        assert!(server_of(b"nope", b"", 0).unwrap_err().contains("wasn't JSON"));
        assert!(server_of(b"", b"error: current-context must exist in order to minify", 1).unwrap_err().contains("current-context"));
        // nothing but the server is read: the sample is the redacted view, and a secret in a stray field goes nowhere
        let leaked = br#"{"clusters":[{"cluster":{"server":"https://h:1","token":"hunter2"}}]}"#;
        assert_eq!(server_of(leaked, b"", 0), Ok(("h".into(), 1)));
    }

    #[test]
    fn names_of_a_list_are_read() {
        assert_eq!(read_names(b"namespace/big\nnamespace/shop\n\nnamespace/shop\n", "namespace/", |n| kube_name(n).is_ok()), v(&["big", "shop"]));
        assert_eq!(read_names(b"a@b\nxtm8\n-x\nbad name\n", "", |n| kube_context(n).is_ok()), v(&["a@b", "xtm8"]));
        assert_eq!(read_names(include_bytes!("containers/samples/kubectl-namespaces.txt"), "namespace/", |n| kube_name(n).is_ok()).len(), 7);
    }

    // ---- Kubernetes: a tab's lists and clicks (task 8). The program is a fake `kubectl` (never the real one): it logs
    // what it was called with and answers from files the test writes.

    /// The real sample's pod `n` of `ns` with `uid`, as a list line.
    fn kline(ns: &str, name: &str, uid: &str, owner: &str, ready: bool) -> String {
        let real = String::from_utf8_lossy(KUBE_PODS).lines().find(|l| l.contains("\tweb-758f6d5979-5sb9l\t")).unwrap().to_string();
        let f: Vec<&str> = real.split('\t').collect();
        let (okind, oname, hash) = match owner.split_once('/') {
            Some(("deployment", n)) => ("ReplicaSet".to_string(), format!("{n}-758f6d5979"), "758f6d5979"),
            Some((k, n)) => (k.to_string(), n.to_string(), ""),
            None => (String::new(), String::new(), ""),
        };
        let st = if ready { "web=true=0=2026-12-27T04:39:05Z===," } else { "web=false=0==CrashLoopBackOff==Error," };
        format!("{ns}\t{name}\t{uid}\tRunning\t\t\t{okind}\t{oname}\t{hash}\t{}\t{}\t\t\t{st}\t\t", f[9], f[10])
    }

    fn kube_fake(dir: &Path) -> PathBuf {
        for (name, text) in [
            ("contexts.txt", "a\nb\nc\n"),
            ("ns.txt", "namespace/shop\nnamespace/lab\n"),
            ("view.json", "{\"clusters\":[{\"name\":\"a\",\"cluster\":{\"server\":\"https://10.0.0.5:6443\"}}]}"),
            ("uid.txt", "uid-1"),
            ("events.json", KUBE_EVENTS),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let mut pod: serde_json::Value = serde_json::from_str(KUBE_POD).unwrap();
        pod["metadata"]["uid"] = "uid-1".into();
        std::fs::write(dir.join("pod.json"), pod.to_string()).unwrap();
        std::fs::write(dir.join("pods-a.tsv"), format!("{}\n{}\n", kline("shop", "web-1", "uid-1", "deployment/web", true), kline("lab", "web-1", "uid-9", "deployment/web", true))).unwrap();
        std::fs::write(dir.join("pods-b.tsv"), format!("{}\n", kline("other", "api-1", "uid-b", "deployment/api", true))).unwrap();
        let f = fake(
            dir,
            "echo %*>>\"%~dp0log.txt\"\nif \"%1\"==\"--context\" goto withctx\nset \"ctx=\"\nset \"verb=%1\"\nset \"sub=%2\"\ngoto run\n:withctx\nset \"ctx=%2\"\nset \"verb=%3\"\nset \"sub=%4\"\n:run\nif \"%verb%\"==\"config\" if \"%sub%\"==\"current-context\" goto current\nif \"%verb%\"==\"config\" if \"%sub%\"==\"get-contexts\" (type \"%~dp0contexts.txt\"& exit /b 0)\nif \"%verb%\"==\"config\" if \"%sub%\"==\"view\" (type \"%~dp0view.json\"& exit /b 0)\nif \"%verb%\"==\"get\" if \"%sub%\"==\"namespaces\" (type \"%~dp0ns.txt\"& exit /b 0)\nif \"%verb%\"==\"get\" if \"%sub%\"==\"events\" (type \"%~dp0events.json\"& exit /b 0)\nif \"%verb%\"==\"get\" if \"%sub%\"==\"pod\" goto pod\nif \"%verb%\"==\"rollout\" (echo deployment.apps/web restarted& exit /b 0)\nif \"%verb%\"==\"get\" if \"%sub%\"==\"pods\" goto pods\nexit /b 0\n:current\nif exist \"%~dp0n\" (echo b) else (echo a& type nul>\"%~dp0n\")\nexit /b 0\n:pods\nif exist \"%~dp0nap\" ping -n 3 127.0.0.1 >nul\nif exist \"%~dp0forbidden\" goto forbid\ntype \"%~dp0pods-%ctx%.tsv\"\nexit /b 0\n:pod\nif \"%~9\"==\"json\" (type \"%~dp0pod.json\"& exit /b 0)\n:uid\nif not exist \"%~dp0uid.txt\" goto notfound\ntype \"%~dp0uid.txt\"\nexit /b 0\n:notfound\necho Error from server ^(NotFound^): pods \"web-1\" not found 1>&2\nexit /b 1\n:forbid\necho Error from server ^(Forbidden^): pods is forbidden: User \"u\" cannot list resource \"pods\" in API group \"\" at the cluster scope 1>&2\nexit /b 1",
            "d=\"$(dirname \"$0\")\"\necho \"$@\" >> \"$d/log.txt\"\nif [ \"$1\" = --context ]; then ctx=$2; shift 2; else ctx=; fi\ncase \"$1 $2\" in\n'config current-context') if [ -e \"$d/n\" ]; then echo b; else echo a; : > \"$d/n\"; fi;;\n'config get-contexts') cat \"$d/contexts.txt\";;\n'config view') cat \"$d/view.json\";;\n'get namespaces') cat \"$d/ns.txt\";;\n'get pod') if [ \"$9\" = json ]; then cat \"$d/pod.json\"; elif [ -e \"$d/uid.txt\" ]; then cat \"$d/uid.txt\"; else echo 'Error from server (NotFound): pods \"web-1\" not found' >&2; exit 1; fi;;\n'get events') cat \"$d/events.json\";;\n'rollout restart') echo deployment.apps/web restarted;;\n'get pods') [ -e \"$d/nap\" ] && sleep 2; if [ -e \"$d/forbidden\" ]; then echo 'Error from server (Forbidden): pods is forbidden: User \"u\" cannot list resource \"pods\" in API group \"\" at the cluster scope' >&2; exit 1; fi; cat \"$d/pods-$ctx.tsv\";;\nesac",
        );
        let g = dir.join(if cfg!(windows) { "kubectl.cmd" } else { "kubectl" });
        std::fs::rename(&f, &g).unwrap();
        g
    }

    fn ktab(f: &Path, context: &str, namespace: &str) -> PlaceTab {
        PlaceTab::new(Place { engine: Engine::Kubernetes, program: v(&[&f.to_string_lossy()]), context: context.into(), namespace: namespace.into() }, Runner::here())
    }

    /// The first list reads the context in use (a), and every click of it carries a, though the current one moves to b.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_kubernetes_click_goes_where_the_list_came_from() {
        let dir = scratch("kube-click");
        let f = kube_fake(&dir);
        let t = ktab(&f, "", "");
        let first = t.list().await.unwrap();
        assert_eq!((first.context.as_str(), first.namespace.as_str(), first.items.len()), ("a", "", 2));
        let (shop, lab) = (pod_named(&first.items, "shop", "web-1"), pod_named(&first.items, "lab", "web-1"));
        assert!(shop.id != lab.id, "the same name in two namespaces is two rows");
        let second = t.list().await.unwrap();
        assert_eq!((second.context.as_str(), second.items.len()), ("b", 1), "a new list names the new current context");
        let mut target = target_of(shop);
        target.name = shop.name.clone();
        // the click of the first list goes to a, with the namespace of its own row
        let said = t.act(&target, "details", &first.context).await.unwrap();
        assert!(said.contains("\"pod\"") && said.contains("[left out]") && !said.contains("abc123") && !said.contains("hunter2"), "{said}");
        let log = calls(&dir);
        assert!(log.iter().any(|l| l.ends_with("--context a get pod web-1 -n shop -o json")) && log.iter().any(|l| l.contains("--context a get events -n shop")), "{log:?}");
        assert!(log.iter().any(|l| l.contains("--context a get pods -o") && l.ends_with("-A")) && log.iter().any(|l| l.contains("--context b get pods -o")), "{log:?}");
        // a context no list of this tab resolved is refused before anything runs, and so is a made-up one
        let n = calls(&dir).len();
        for ctx in ["", "c", "-x"] {
            assert!(t.act(&target, "details", ctx).await.unwrap_err().contains("refresh"), "{ctx:?}");
        }
        assert!(ktab(&f, "", "").act(&target, "details", "a").await.unwrap_err().contains("refresh"), "before any list");
        assert_eq!(calls(&dir).len(), n, "nothing ran");
        // no start or stop
        assert_eq!(t.act(&target, "stop", "a").await.unwrap_err(), "Kubernetes has no start or stop; use restart");
        assert_eq!(t.act(&target, "start", "a").await.unwrap_err(), "Kubernetes has no start or stop; use restart");
        // a session that names its context and namespace lists there, and its lines carry them
        let named = ktab(&f, "b", "other");
        let l = named.list().await.unwrap();
        assert_eq!((l.context.as_str(), l.namespace.as_str()), ("b", "other"));
        assert!(calls(&dir).iter().any(|l| l.contains("--context b get pods") && l.ends_with("-n other")), "{:?}", calls(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A place that names no context is known to the guard (by ""), for as long as its tab lists: each list says again which cluster
    /// it resolved, without a program more than it reads now for the context it resolved. A saved SSH session with a stricter rule
    /// doesn't refuse the place meanwhile (that is `agent_guard`'s test); here the entry itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_places_entry_for_no_context_stays_known_while_its_tab_lists() {
        let dir = scratch("kube-current");
        let f = kube_fake(&dir);
        std::fs::write(dir.join("n"), "").unwrap(); // the context in use stays `b`: the same one at every list
        let t = ktab(&f, "", "").owned_by("s1", "");
        let empty = cluster_key("", &t.place);
        t.list().await.unwrap();
        assert_eq!(cluster_known(&empty), Some(Ok(("10.0.0.5".into(), 6443))));
        // it lapses after 30 seconds as it always did (nothing sleeps: the entry is made that old) …
        cluster_set_aged(&empty, Ok(("10.0.0.5".into(), 6443)), Duration::from_secs(40));
        assert_eq!(cluster_known(&empty), None);
        let views = || calls(&dir).iter().filter(|l| l.contains("config view")).count();
        let before = views();
        // … and the next list of the open tab writes it again; the context it resolved is known already, so no program reads it
        let l = t.list().await.unwrap();
        assert_eq!(cluster_known(&empty), Some(Ok(("10.0.0.5".into(), 6443))), "the tab is listing: it is known again");
        assert!(views() <= before + 1, "at most the read of the context this list resolved ({}), not one more for the entry: {before} then {}", l.context, views());
        let after = views();
        t.list().await.unwrap();
        t.list().await.unwrap();
        assert!(views() <= after + 1, "contexts already known aren't read again");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Only a list that resolved the context in use writes the entry for "": with a context picked in the tab the list is of another
    /// cluster, and a saved place with no context must not be believed to reach it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_picked_context_doesnt_write_the_entry_for_none() {
        let dir = scratch("kube-pick-entry");
        let f = kube_fake(&dir);
        let t = ktab(&f, "", "").owned_by("s1", "");
        let empty = cluster_key("", &t.place);
        t.pick(Some("b"), None).unwrap();
        t.list().await.unwrap();
        assert_eq!(cluster_known(&cluster_key("", &Place { context: "b".into(), ..t.place.clone() })), Some(Ok(("10.0.0.5".into(), 6443))), "b is known for b");
        assert_eq!(cluster_known(&empty), None, "but not for the context in use");
        // following the context in use again writes it
        t.pick(Some(""), None).unwrap();
        t.list().await.unwrap();
        assert!(cluster_known(&empty).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A list made with no default connection on a remote Podman is what a shell, logs or pin opened from it was: if a default exists now,
    /// plain podman would go there, so the page's check refuses with the sentence of the action's.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_podman_tab_from_a_list_with_no_connection_checks_the_default_again() {
        let dir = scratch("podman-check");
        let f = podman_fake(&dir, "true", "[]");
        let t = tab(Place { engine: Engine::Podman, ..at(&dir, &f) });
        let l = t.list().await.unwrap();
        let target = target_of(&l.items[0]);
        t.check(&target, &l.context).await.unwrap();
        std::fs::write(dir.join("conns.json"), "[{\"Name\":\"lab\",\"Default\":true}]").unwrap();
        let e = t.check(&target, &l.context).await.unwrap_err();
        assert!(e.contains("refresh") && e.contains("lab"), "{e}");
        // a place that names its own connection, and a local Podman, are never in doubt
        let mut named = Place { engine: Engine::Podman, ..at(&dir, &f) };
        named.context = "lab".into();
        let n = tab(named);
        n.list().await.unwrap();
        n.check(&target, "lab").await.unwrap();
        let local = podman_fake(&scratch("podman-check-local"), "false", "[{\"Name\":\"lab\",\"Default\":true}]");
        let t2 = tab(Place { engine: Engine::Podman, ..at(&dir, &local) });
        let l2 = t2.list().await.unwrap();
        t2.check(&target_of(&l2.items[0]), &l2.context).await.unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An event's message can carry an image reference with a login (`Pulling image "user:secret@registry/app:1"`): the login goes there
    /// as it does in `image`; a digest isn't one.
    #[test]
    fn an_events_message_loses_a_login_in_an_image() {
        for (said, gone) in [
            ("Pulling image \"user:s3cr3tlogin@registry.example.com/app:1\"", "s3cr3tlogin"),
            ("Failed to pull image \"https://u:p4ss@r.example/x\": rpc error", "p4ss"),
            ("Back-off pulling image \"admin:hunter2@10.0.0.9:5000/team/app@sha256:abcdef0123456789\"", "hunter2"),
            ("Pulling image \"u:pwd9@shared-registry/app:1\"", "pwd9"),
            ("Pulling image \"u:p4@ss9@host.example/app:1\"", "ss9"),
            ("Pulling image \"u:p4@ss9@host.example/app:1\"", "p4@"),
        ] {
            let events = serde_json::json!({ "items": [{ "type": "Warning", "reason": "Failed", "message": said, "lastTimestamp": "2026-12-27T00:00:00Z" }] }).to_string();
            let d = kube_details(KUBE_POD, &probe_uid(), Ok(&events)).unwrap();
            assert!(!d.contains(gone), "{gone} is shown:\n{d}");
            assert!(d.contains("image") && d.contains("[left out]"), "{d}");
        }
        let events = serde_json::json!({ "items": [{ "type": "Normal", "reason": "Pulled", "message": "Container image \"busybox@sha256:73aaf0\" already present", "lastTimestamp": "2026-12-27T00:00:00Z" }] }).to_string();
        assert!(kube_details(KUBE_POD, &probe_uid(), Ok(&events)).unwrap().contains("busybox@sha256:73aaf0"), "a digest stays");
        let events = serde_json::json!({ "items": [{ "type": "Normal", "reason": "Pulled", "message": "image \"app@sha512:0123456789abcdef\" and \"app@sha256:73aaf090f3d85aa3\"", "lastTimestamp": "2026-12-27T00:00:00Z" }] }).to_string();
        let d = kube_details(KUBE_POD, &probe_uid(), Ok(&events)).unwrap();
        assert!(d.contains("app@sha512:0123456789abcdef") && d.contains("app@sha256:73aaf090f3d85aa3"), "real digests stay: {d}");
    }

    /// A pod made again under its name (a StatefulSet's) between the list and the yes is another pod: nothing is done.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pod_made_again_is_another_pod() {
        let dir = scratch("kube-uid");
        let f = kube_fake(&dir);
        let t = ktab(&f, "", "");
        let l = t.list().await.unwrap();
        let mut target = target_of(pod_named(&l.items, "shop", "web-1"));
        assert_eq!(target.owner, "deployment/web");
        // the same pod: the restart goes to its owner, in its namespace, in the list's context
        assert_eq!(t.act(&target, "restart", &l.context).await.unwrap(), "deployment.apps/web restarted");
        let log = calls(&dir);
        assert!(log.iter().any(|x| x.starts_with("--context a get pod web-1 -n shop -o") && x.contains("jsonpath={.metadata.uid}")), "its uid was read first: {log:?}");
        assert!(log.iter().any(|x| x.ends_with("--context a rollout restart deployment/web -n shop")), "{log:?}");
        // made again: the program is asked, says another uid, and nothing is restarted
        std::fs::write(dir.join("uid.txt"), "uid-2").unwrap();
        let n = calls(&dir).len();
        let e = t.act(&target, "restart", &l.context).await.unwrap_err();
        assert!(e.contains("made again") && e.contains("web-1"), "{e}");
        assert!(calls(&dir)[n..].iter().all(|x| !x.contains("rollout")), "{:?}", &calls(&dir)[n..]);
        let mut other = serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(dir.join("pod.json")).unwrap()).unwrap();
        other["metadata"]["uid"] = "uid-2".into();
        std::fs::write(dir.join("pod.json"), other.to_string()).unwrap();
        assert!(t.act(&target, "details", &l.context).await.unwrap_err().contains("made again"), "details of the row clicked, not of another");
        // a pod that is gone says what the program said
        std::fs::remove_file(dir.join("uid.txt")).unwrap();
        let e = t.act(&target, "restart", &l.context).await.unwrap_err();
        assert!(e.contains("is gone") && e.contains("NotFound"), "gone is said when the program said so, in its words: {e}");
        // a pod with no restartable owner refuses before anything runs
        std::fs::write(dir.join("uid.txt"), "uid-1").unwrap();
        target.owner = "job/migrate".into();
        let n = calls(&dir).len();
        assert!(t.act(&target, "restart", &l.context).await.unwrap_err().contains("runs once"));
        assert_eq!(calls(&dir).len(), n);
        // a click on a row opens a shell or logs only after the same check
        target.owner = "deployment/web".into();
        assert!(t.check(&target, &l.context).await.is_ok());
        std::fs::write(dir.join("uid.txt"), "uid-3").unwrap();
        assert!(t.check(&target, &l.context).await.unwrap_err().contains("made again"));
        assert!(t.check(&target, "zz").await.unwrap_err().contains("refresh"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The pickers are for this tab: the saved place isn't changed, a click on the list before still goes where that list
    /// came from, the tab's own place stays what a tool finds, and a list that was running isn't joined by the next.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pick_is_for_the_tab_alone() {
        let dir = scratch("kube-pick");
        let f = kube_fake(&dir);
        let t = ktab(&f, "", "");
        let before = t.list().await.unwrap();
        assert_eq!(before.context, "a");
        let target = target_of(pod_named(&before.items, "shop", "web-1"));
        assert!(!t.serves("s1", "", &t.place, None), "an unowned tab serves nothing");
        let t = t.owned_by("s1", "");
        assert!(t.serves("s1", "", &t.place.clone(), None));
        t.pick(Some("b"), Some("other")).unwrap();
        assert!(!t.serves("s1", "", &t.place.clone(), None), "a tab that was picked elsewhere isn't what a tool means by the saved place");
        let after = t.list().await.unwrap();
        assert_eq!((after.context.as_str(), after.namespace.as_str(), after.items.len()), ("b", "other", 1));
        assert!(calls(&dir).iter().any(|l| l.contains("--context b get pods") && l.ends_with("-n other")), "{:?}", calls(&dir));
        // the click of the list before goes to the cluster of that list
        t.act(&target, "details", &before.context).await.unwrap();
        assert!(calls(&dir).iter().any(|l| l.ends_with("--context a get pod web-1 -n shop -o json")), "{:?}", calls(&dir));
        // a context or namespace that isn't a name is refused, and changes nothing
        assert!(t.pick(Some("-x"), None).is_err() && t.pick(None, Some("Bad Name")).is_err());
        assert_eq!(t.list().await.unwrap().context, "b");
        // "" is the current context and every namespace again
        t.pick(Some(""), Some("")).unwrap();
        assert_eq!(t.list().await.unwrap().namespace, "");
        // a list under way when the pick is made is not what the next list returns
        std::fs::write(dir.join("nap"), "").unwrap();
        t.pick(Some("a"), Some("")).unwrap();
        let running = tokio::spawn({
            let t = Arc::new(t);
            async move {
                let slow = t.clone();
                let first = tokio::spawn(async move { slow.list().await });
                tokio::time::sleep(Duration::from_millis(400)).await;
                t.pick(Some("b"), Some("other")).unwrap();
                (first.await.unwrap().unwrap(), t.list().await.unwrap())
            }
        });
        let (old, new) = running.await.unwrap();
        assert_eq!(old.context, "a");
        assert_eq!((new.context.as_str(), new.namespace.as_str()), ("b", "other"), "the list after the pick is its own");
        // the choices: contexts, the one in use, and namespaces of a context
        let t = ktab(&f, "", "");
        let c = t.choices().await.unwrap();
        assert_eq!(c.contexts, v(&["a", "b", "c"]));
        assert!(c.skipped.is_empty());
        // a context whose name xtermium won't pass to kubectl isn't offered, and is counted so the menu can say so
        std::fs::write(dir.join("contexts.txt"), "a\n--kubeconfig=x\nb c\nc\n").unwrap();
        let c = t.choices().await.unwrap();
        assert_eq!((c.contexts, c.skipped.len()), (v(&["a", "c"]), 2));
        std::fs::write(dir.join("contexts.txt"), "a\nb\nc\n").unwrap();
        assert!(c.current == "a" || c.current == "b");
        assert_eq!(t.namespaces("a").await.unwrap(), v(&["shop", "lab"]));
        assert!(calls(&dir).iter().any(|l| l.ends_with("--context a get namespaces -o name")));
        assert!(t.namespaces("-x").await.is_err());
        // with none named, the context this tab lists in: the session's own, or the one picked
        let named = ktab(&f, "b", "");
        named.namespaces("").await.unwrap();
        assert!(calls(&dir).last().unwrap().starts_with("--context b get namespaces"), "{:?}", calls(&dir).last());
        named.pick(Some("c"), None).unwrap();
        named.namespaces("").await.unwrap();
        assert!(calls(&dir).last().unwrap().starts_with("--context c get namespaces"), "{:?}", calls(&dir).last());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A person who may not list every namespace is told the program's words and how to go on.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_list_says_how_to_go_on() {
        let dir = scratch("kube-forbidden");
        let f = kube_fake(&dir);
        std::fs::write(dir.join("forbidden"), "").unwrap();
        let e = ktab(&f, "", "").list().await.unwrap_err();
        assert!(e.contains("Forbidden") && e.contains("cannot list resource \"pods\"") && e.contains("namespace"), "the program's words, then the way on: {e}");
        assert!(e.contains("Pick a namespace"), "{e}");
        // in a namespace the program's words are all there is to say
        let e = ktab(&f, "", "shop").list().await.unwrap_err();
        assert!(e.contains("Forbidden") && !e.contains("Pick a namespace"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab learns its cluster's address while it lists (the guard reads it): once in five minutes, by the saved session's
    /// own context, not by the one picked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tab_tells_the_guard_its_cluster() {
        let dir = scratch("kube-cluster");
        let f = kube_fake(&dir);
        let t = ktab(&f, "a", "").owned_by("s1", "");
        let key = cluster_key("", &t.place);
        assert_eq!(cluster_known(&key), None);
        t.list().await.unwrap();
        assert_eq!(cluster_known(&key), Some(Ok(("10.0.0.5".into(), 6443))));
        let n = calls(&dir).iter().filter(|l| l.contains("config view")).count();
        assert_eq!(n, 1);
        t.list().await.unwrap();
        t.pick(Some("b"), None).unwrap();
        t.list().await.unwrap();
        // a picked context is another cluster: its own address is read, for that context, once
        let views = |ctx: &str| calls(&dir).iter().filter(|l| l.starts_with(&format!("--context {ctx} config view --minify -o json"))).count();
        assert_eq!((views("a"), views("b")), (1, 1), "read once for each context, not at every poll: {:?}", calls(&dir));
        t.list().await.unwrap();
        assert_eq!((views("a"), views("b")), (1, 1));
        assert!(cluster_known(&cluster_key("", &Place { context: "b".into(), ..t.place.clone() })).is_some());
        // the tool's own read goes round the cache: it is the address now
        std::fs::write(dir.join("view.json"), "{\"clusters\":[{\"cluster\":{\"server\":\"https://10.0.0.6:6443\"}}]}").unwrap();
        assert_eq!(t.address("a").await, Ok(("10.0.0.6".into(), 6443)));
        assert_eq!(cluster_known(&key), Some(Ok(("10.0.0.6".into(), 6443))));
        // what can't be read is kept too, for a short while, and said
        cluster_set(&key, Err("couldn't read the cluster's address: x".into()));
        assert!(matches!(cluster_known(&key), Some(Err(_))));
        // the key tells places apart: another program, server or context is another
        assert!(cluster_key("", &t.place) != cluster_key("srv", &t.place) && cluster_key("", &t.place) != cluster_key("", &Place { context: "b".into(), ..t.place.clone() }));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    const KUBE_POD: &str = include_str!("containers/samples/kubectl-pod.json");
    const KUBE_EVENTS: &str = include_str!("containers/samples/kubectl-events.json");

    fn probe_uid() -> String {
        serde_json::from_str::<serde_json::Value>(KUBE_POD).unwrap()["metadata"]["uid"].as_str().unwrap().to_string()
    }

    /// A pod's Details are built from its JSON by the walker of Docker's and Podman's: names and the shape stay, every value goes
    /// unless the engine made it. The real sample has an environment value of several lines that holds `Node:` and `Events:`
    /// lines, an annotation, a command and a probe whose output reaches an event: none of it is there, and nothing a person
    /// wrote can pass for the engine's own lines.
    #[test]
    fn a_pods_details_hide_what_a_person_typed() {
        let d = kube_details(KUBE_POD, &probe_uid(), Ok(KUBE_EVENTS)).unwrap();
        for secret in ["hunter2-demo", "mypassword", "forged-node", "forged-name", "all fine here", "abc123-demo", "secret-output-xyz", "echo up", "sleep 30", "managedFields"] {
            assert!(!d.contains(secret), "{secret} is shown:\n{d}");
        }
        for kept in ["\"name\": \"probe\"", "\"namespace\": \"shop\"", "\"image\": \"busybox:1.36\"", "\"API_TOKEN\"", "\"phase\": \"Running\"", "\"LANG\"", "\"value\": \"C\"", "\"nodeName\"", "\"Unhealthy\"", "Successfully assigned shop/probe", "Container started"] {
            assert!(d.contains(kept), "{kept} is gone:\n{d}");
        }
        // the multi-line value is one left out value, so a line of it is never a line of Details
        assert!(d.matches("[left out]").count() >= 5);
        assert!(!d.contains("Node:") && !d.contains("Events:"), "{d}");
        // events: a failed probe's message can echo what the probe printed, so it goes; the others are the engine's words
        let v: serde_json::Value = serde_json::from_str(&d).unwrap();
        let unhealthy = v["events"].as_array().unwrap().iter().find(|e| e["reason"] == "Unhealthy").unwrap();
        assert_eq!(unhealthy["message"], "[left out]");
        assert!(v["pod"]["metadata"].get("managedFields").is_none());
        // events refused or missing: said, and the pod still shows
        let no = kube_details(KUBE_POD, &probe_uid(), Err("Error from server (Forbidden): events is forbidden".into())).unwrap();
        let v: serde_json::Value = serde_json::from_str(&no).unwrap();
        assert!(v["events"].as_str().unwrap().contains("couldn't be read") && v["events"].as_str().unwrap().contains("Forbidden"), "{no}");
        assert_eq!(v["pod"]["metadata"]["name"], "probe");
        // another pod than the row's, and what isn't a pod, isn't shown
        assert!(kube_details(KUBE_POD, "some-other-uid", Ok(KUBE_EVENTS)).unwrap_err().contains("made again"));
        for bad in ["Error from server (NotFound): pods \"x\" not found", "", "[]", "{\"kind\":\"Status\"}", "{\"kind\":\"Pod\"}"] {
            let e = kube_details(bad, &probe_uid(), Ok(KUBE_EVENTS)).unwrap_err();
            assert!(e.contains("isn't shown") && !e.contains("NotFound"), "{e}");
        }
        // an event of a kind nobody asked for, a secret the logs' filter knows in a message, control characters
        let key = format!("AKIA{}", "ABCDEFGHIJKLMNOP");
        let events = format!("{{\"items\":[{{\"type\":\"Warning\",\"reason\":\"Failed\",\"message\":\"token {key}\\u001b[31m\",\"count\":2,\"lastTimestamp\":\"2026-12-27T00:00:00Z\"}}]}}");
        let d = kube_details(KUBE_POD, &probe_uid(), Ok(&events)).unwrap();
        assert!(!d.contains(&key) && !d.contains('\u{1b}'), "{d}");
        // a name or an image with a login in it
        let login = KUBE_POD.replace("busybox:1.36", "user:pw@registry.example.com/app:1");
        assert!(!kube_details(&login, &probe_uid(), Ok(KUBE_EVENTS)).unwrap().contains("pw@"));
    }


    // ---- Kubernetes: a pinned owner opens a pod that is ready, now and at every Reconnect (task 8)

    fn kube_pin_kind(f: &Path, context: &str, namespace: &str, pin: &str, container: &str, open: crate::config::PinOpen) -> Kind {
        Kind::Containers {
            engine: Engine::Kubernetes,
            on: String::new(),
            context: context.into(),
            namespace: namespace.into(),
            program: crate::config::Portable::One(f.to_string_lossy().into_owned()),
            shell: String::new(),
            pin: Some(crate::config::Pin { name: pin.into(), container: container.into(), open }),
            via: None,
        }
    }

    /// A pod line of the list: `specs` are `name image,…`, `cs` the container statuses.
    fn raw(ns: &str, name: &str, uid: &str, owner: (&str, &str, &str), specs: &str, cs: &str) -> String {
        format!("{ns}\t{name}\t{uid}\tRunning\t\t\t{}\t{}\t{}\tn\t{specs}\t\t\t{cs}\t\t", owner.0, owner.1, owner.2)
    }

    async fn resolved(f: &Path, kind: &Kind) -> Result<Vec<String>, String> {
        let _ = f;
        let runner = Runner::here();
        resolve(kind, |w| runner.go(w)).await
    }

    const UP: &str = "=true=0=2026-12-27T04:39:05Z===,";
    const DOWN: &str = "=false=0==CrashLoopBackOff==Error,";

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pinned_deployment_takes_a_ready_pod() {
        use crate::config::PinOpen;
        let dir = scratch("kube-pin");
        let f = kube_fake(&dir);
        let web = ("ReplicaSet", "web-758f6d5979", "758f6d5979");
        let pods = |a: &str, b: &str| std::fs::write(dir.join("pods-a.tsv"), format!("{}\n{}\n", raw("shop", "web-758f6d5979-aaaaa", "u1", web, "web busybox:1.36,", &format!("web{a}")), raw("shop", "web-758f6d5979-bbbbb", "u2", web, "web busybox:1.36,", &format!("web{b}")))).unwrap();
        // the first is down: the one that is ready is taken, in the pin's namespace and context, with its container
        pods(DOWN, UP);
        let kind = kube_pin_kind(&f, "a", "shop", "deployment/web", "", PinOpen::Shell);
        let words = resolved(&f, &kind).await.unwrap();
        assert_eq!(&words[1..13], &v(&["--context", "a", "exec", "-it", "web-758f6d5979-bbbbb", "-c", "web", "-n", "shop", "--", "sh", "-c"])[..], "{words:?}");
        // at Reconnect it is looked for again: that pod is gone and the other is ready
        pods(UP, DOWN);
        let words = resolved(&f, &kind).await.unwrap();
        assert!(words.contains(&"web-758f6d5979-aaaaa".to_string()) && !words.contains(&"web-758f6d5979-bbbbb".to_string()), "{words:?}");
        // both ready: the first
        pods(UP, UP);
        assert!(resolved(&f, &kind).await.unwrap().contains(&"web-758f6d5979-aaaaa".to_string()));
        // logs, with the container the pin keeps
        let logs = resolved(&f, &kube_pin_kind(&f, "a", "shop", "deployment/web", "web", PinOpen::Logs)).await.unwrap();
        assert_eq!(&logs[1..], &v(&["--context", "a", "logs", "-f", "--tail=500", "web-758f6d5979-aaaaa", "-c", "web", "-n", "shop"])[..]);
        // another namespace's pods of the same name are not this pin's
        std::fs::write(dir.join("pods-a.tsv"), format!("{}\n", raw("lab", "web-758f6d5979-ccccc", "u3", web, "web busybox:1.36,", &format!("web{UP}")))).unwrap();
        assert!(resolved(&f, &kind).await.is_ok(), "the list is of the pin's namespace only: -n shop");
        assert!(calls(&dir).last().unwrap().ends_with("-n shop"), "{:?}", calls(&dir).last());
        // a container the pin doesn't name, in a pod of two: said, with the names; one it names wrongly: said
        std::fs::write(dir.join("pods-a.tsv"), format!("{}\n", raw("shop", "web-758f6d5979-aaaaa", "u1", web, "web busybox:1.36,side busybox:1.36,", &format!("web{UP}side{UP}")))).unwrap();
        let e = resolved(&f, &kind).await.unwrap_err();
        assert!(e.contains("web, side") && e.contains("name one"), "{e}");
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "shop", "deployment/web", "nope", PinOpen::Shell)).await.unwrap_err().contains("no container named nope"));
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "shop", "deployment/web", "side", PinOpen::Shell)).await.unwrap().contains(&"side".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pin_that_leads_nowhere_says_so() {
        use crate::config::PinOpen;
        let dir = scratch("kube-pin-none");
        let f = kube_fake(&dir);
        let web = ("ReplicaSet", "web-758f6d5979", "758f6d5979");
        let write = |lines: &[String]| std::fs::write(dir.join("pods-a.tsv"), lines.join("\n") + "\n").unwrap();
        let kind = kube_pin_kind(&f, "a", "shop", "deployment/web", "", PinOpen::Shell);
        // none ready: it says how many and what they say, and asks nothing again by itself
        write(&[raw("shop", "web-758f6d5979-aaaaa", "u1", web, "web busybox:1.36,", &format!("web{DOWN}")), raw("shop", "web-758f6d5979-bbbbb", "u2", web, "web busybox:1.36,", &format!("web{DOWN}"))]);
        let n = calls(&dir).len();
        let e = resolved(&f, &kind).await.unwrap_err();
        assert!(e.contains("None of the 2 pods of deployment/web in shop is ready") && e.contains("web-758f6d5979-aaaaa"), "{e}");
        assert_eq!(calls(&dir).len() - n, 1, "one list, no retry");
        // no pod of that owner at all
        write(&[raw("shop", "db-0", "u9", ("StatefulSet", "db", ""), "db busybox:1.36,", &format!("db{UP}"))]);
        assert!(resolved(&f, &kind).await.unwrap_err().contains("no pod of deployment/web in shop"));
        // a job's pod that ended has logs to read, a deployment's that isn't ready has none to open
        let job = kube_pin_kind(&f, "a", "shop", "job/migrate", "", PinOpen::Logs);
        write(&["shop\tmigrate-v8kxq\tuj\tSucceeded\t\t\tJob\tmigrate\t\tn\tmigrate busybox:1.36,\t\t\tmigrate=false=0===Completed=,\t\t".to_string()]);
        assert!(resolved(&f, &job).await.unwrap().contains(&"migrate-v8kxq".to_string()));
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "shop", "job/migrate", "", PinOpen::Shell)).await.unwrap_err().contains("None of the 1 pod"), "a shell needs a ready pod");
        // a pod pinned by its uid is that pod: made again under the name, it is another
        write(&[raw("shop", "db-0", "u9", ("StatefulSet", "db", ""), "db busybox:1.36,", &format!("db{UP}"))]);
        let exact = kube_pin_kind(&f, "a", "shop", "pod/db-0@u9", "", PinOpen::Shell);
        assert!(resolved(&f, &exact).await.unwrap().contains(&"db-0".to_string()));
        let made_again = kube_pin_kind(&f, "a", "shop", "pod/db-0@u8", "", PinOpen::Shell);
        assert!(resolved(&f, &made_again).await.unwrap_err().contains("made again"));
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "shop", "pod/db-9@u9", "", PinOpen::Shell)).await.unwrap_err().contains("There is no pod named db-9 in shop"));
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "shop", "pod/db-0", "", PinOpen::Shell)).await.is_ok(), "by name alone");
        // no namespace in the pin: every namespace is looked at, and two of them having the owner is said
        let web2 = [raw("shop", "web-758f6d5979-a", "u1", web, "web busybox:1.36,", &format!("web{UP}")), raw("lab", "web-758f6d5979-b", "u2", web, "web busybox:1.36,", &format!("web{UP}"))];
        write(&web2);
        let any = kube_pin_kind(&f, "a", "", "deployment/web", "", PinOpen::Shell);
        let e = resolved(&f, &any).await.unwrap_err();
        assert!(e.contains("several namespaces") && e.contains("shop") && e.contains("lab"), "{e}");
        write(&web2[..1]);
        assert!(resolved(&f, &any).await.unwrap().contains(&"shop".to_string()));
        // `pod/solo` with no namespace and no uid, and a pod of that name in two: neither is taken, both are named (as the owner's branch does)
        let twin = [raw("shop", "solo", "u1", ("", "", ""), "solo busybox:1.36,", &format!("solo{UP}")), raw("lab", "solo", "u2", ("", "", ""), "solo busybox:1.36,", &format!("solo{UP}"))];
        write(&twin);
        let e = resolved(&f, &kube_pin_kind(&f, "a", "", "pod/solo", "", PinOpen::Shell)).await.unwrap_err();
        assert!(e.contains("several namespaces") && e.contains("lab") && e.contains("shop"), "{e}");
        write(&twin[..1]);
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "", "pod/solo", "", PinOpen::Shell)).await.unwrap().contains(&"shop".to_string()), "one namespace only: the pod");
        // a pin's name that isn't one, and a program that fails, are said
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "shop", "deployment/web;rm", "", PinOpen::Shell)).await.is_err());
        assert!(resolved(&f, &kube_pin_kind(&f, "a", "shop", "web", "", PinOpen::Shell)).await.is_err());
        std::fs::write(dir.join("forbidden"), "").unwrap();
        assert!(resolved(&f, &kind).await.unwrap_err().contains("Forbidden"));
        assert!(kube_pin(&kind) && !kube_pin(&pin_kind("api", PinOpen::Shell)));
        assert_eq!(pin_of(&exact).unwrap().name, "pod/db-0", "the uid isn't part of what is said of it");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
