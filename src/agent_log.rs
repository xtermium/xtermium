//! What AI assistants and scripts did (Settings › Agent activity): one row for every tool call,
//! the refused and denied ones too. Kept sealed in `agent-log.xtm`, as commands may hold secrets, on
//! this device only: it isn't synced, exported or backed up, and no tool shows it.
//!
//! What may be a password is never written down: for text, keys, scripts and filled-in fields only how
//! long it was. Answers and error messages aren't either (they may quote it).

use crate::agent_guard::{Target, visible};
use crate::shield::Waiting;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Rows kept, the newest. With `LONGEST` the file stays in the hundreds of kilobytes.
const ROWS: usize = 2000;
/// Characters kept of a command, path or address.
const LONGEST: usize = 500;
/// How long new rows wait to be written together: a busy assistant makes many a second.
const BATCH: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Row {
    /// When it started, and for repeated calls the last one, in milliseconds since 1970.
    at: u64,
    last: u64,
    /// What the caller calls itself.
    who: String,
    tool: String,
    /// The session and where it is: "Prod/db1 (root@192.0.2.15:22)"; "" for xtermium's own data.
    place: String,
    /// The command, path, address or name.
    what: String,
    /// How long the text was that isn't written down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chars: Option<usize>,
    /// done, failed, refused (a rule), denied (the person), unanswered, cancelled, locked.
    outcome: String,
    /// Calls alike, one after the other.
    count: u32,
}

#[derive(Default)]
struct Log {
    /// Oldest first.
    rows: VecDeque<Row>,
    dirty: bool,
}

/// Read from its file when first needed.
static LOG: Mutex<Option<Log>> = Mutex::new(None);
/// What came while the log couldn't be read (xtermium is sealed), for when it can.
static LATER: Waiting = Waiting::new();

/// None while the file can't be read, with nothing kept: the next write would lose what is in it.
fn with<R>(f: impl FnOnce(&mut Log) -> R) -> Option<R> {
    let mut log = LOG.lock().unwrap();
    if log.is_none() {
        let text = crate::config::read_to_change("agent-log").ok()?;
        let unwritten = LATER.whole();
        let rows = serde_json::from_str(unwritten.as_ref().map_or(&text, |t| t)).unwrap_or_default();
        let mut read = Log { rows, dirty: unwritten.is_some() };
        LATER.take().into_iter().for_each(|r| read.add(r));
        *log = Some(read);
    }
    log.as_mut().map(f)
}

fn add(row: Row) {
    // (`with` takes the row only once it has the log.)
    if with(|l| l.add(row.clone())).is_none() {
        LATER.push(&row, ROWS);
    }
}

/// xtermium is sealed: nothing of the log stays readable in memory. One that couldn't be written waits whole.
pub fn sealed() {
    if let Some(log) = LOG.lock().unwrap().take().filter(|l| l.dirty) {
        LATER.keep(&serde_json::to_string(&log.rows).unwrap_or_default());
    }
}

/// It's open again: what waited is written.
pub fn unsealed() {
    if with(|_| ()).is_some() {
        flush();
    }
}

fn cut(s: &str, n: usize) -> String {
    let s = visible(s, false);
    if s.chars().count() > n { s.chars().take(n - 1).chain(['…']).collect() } else { s }
}

/// An address without what may be secret in it (a login, the query, the fragment), and whether
/// a query or fragment was left out; empty when it isn't an address.
pub(crate) fn stripped(url: &str) -> (String, bool) {
    let Ok(mut u) = url.trim().parse::<tauri::Url>() else { return (String::new(), false) };
    let more = u.query().is_some() || u.fragment().is_some();
    let _ = (u.set_username(""), u.set_password(None));
    u.set_query(None);
    u.set_fragment(None);
    (u.to_string(), more)
}

/// `stripped`, with "?…" where something was left out, for a log row.
fn bare(url: &str) -> String {
    let (u, more) = stripped(url);
    format!("{u}{}", if more { "?…" } else { "" })
}

/// What the log says a call was for, and the length of what it leaves out.
fn summary(tool: &str, args: &Value) -> (String, Option<usize>) {
    let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
    let long = |k: &str| Some(text(k).chars().count());
    let list = |k: &str| args.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    let at = |x: &str, y: &str| format!("{}, {}", args.get(x).unwrap_or(&Value::Null), args.get(y).unwrap_or(&Value::Null));
    let element = || args.get("ref").and_then(Value::as_u64).map_or_else(|| [text("selector"), text("text")].into_iter().find(|s| !s.is_empty()).unwrap_or_default().to_string(), |n| format!("#{n}"));
    // Its folder and name, and what it becomes.
    let named = |v: &Value| {
        let part = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
        let (folder, name) = (part("folder"), part("name"));
        if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") }
    };
    let what = match tool {
        "run" => text("command").to_string(),
        "type" => return (String::new(), long("text")),
        "key" => return (String::new(), long("keys")),
        "web_eval" => return (String::new(), long("script")),
        "web_fill" => return (element(), long("value")),
        "web_click" => element(),
        "web_go" if matches!(text("to").trim(), "back" | "forward" | "reload") => text("to").trim().into(),
        "web_go" => bare(text("to")),
        // `sessions` wins over `session`, as `automation::fan` has it.
        "open" if args.get("sessions").is_some_and(Value::is_array) => list("sessions"),
        "open" if args.get("session").is_some() => text("session").into(),
        "open" if args.get("shell").is_some() => text("shell").into(),
        "open" if args.get("url").is_some() => bare(text("url")),
        "open" => crate::automation::address_for_log(text("address")),
        "files" => text("path").into(),
        "file_read" => text("remote").into(),
        "file_write" if args["replace"].is_object() => return (text("remote").into(), Some(args["replace"]["new"].as_str().unwrap_or_default().chars().count())),
        "file_write" => return (text("remote").into(), long("text")),
        "file_manage" if text("to").is_empty() => format!("{} {}", text("do"), text("remote")),
        "file_manage" => format!("{} → {}", text("remote"), text("to")),
        "tab_edit" => text("name").into(),
        "panes" => text("arrangement").into(),
        "note" => text("text").into(),
        "upload" => format!("{} → {}", text("local"), text("remote")),
        "download" => format!("{} → {}", text("remote"), text("local")),
        "screenshot" => text("save").into(),
        "click" | "move" => at("x", "y"),
        "drag" => format!("{} → {}", at("x", "y"), at("to_x", "to_y")),
        "session_save" => named(&args["session"]),
        "session_delete" => text("session").into(),
        "folder_save" => text("folder").into(),
        "move_to_workspace" => format!("{} → {}", [list("sessions"), list("folders")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "), text("to")),
        "workspace_sync" => format!("{} → {}", text("from"), text("to")),
        "tunnel_save" => named(&args["tunnel"]),
        // (A title that looks like a secret is refused, after this.)
        "handoff_save" if crate::term::secret_line(text("title")).is_some() => return (String::new(), long("text")),
        "handoff_save" => return (text("title").into(), long("text")),
        "handoffs" if !text("id").is_empty() => text("id").into(),
        "handoffs" if !text("query").is_empty() => return (String::new(), long("query")),
        "handoffs" => text("dir").into(),
        // The place, the container and what was done to it: never what the program printed.
        "containers" => text("session").into(),
        // A command is kept as `run`'s is.
        "container" if text("action") == "exec" => format!("{} exec: {}", text("name"), text("command")),
        "container" => format!("{} {}", text("name"), text("action")),
        "workspace_switch" | "workspace_clone" | "layout_open" | "snippet_save" | "snippet_delete" | "tunnel_start" | "tunnel_stop" | "tunnel_delete" => text("name").into(),
        _ => String::new(),
    };
    (what, None)
}

/// What a call was for, as the log has it: without what may be a password, only how long that was.
pub fn summed_up(tool: &str, args: &Value) -> String {
    match summary(tool, args) {
        (what, None) => cut(&what, LONGEST),
        (what, Some(n)) => cut(format!("{what} ({n} characters)").trim(), LONGEST),
    }
}

/// A call on its way into the log: it's added as this is dropped, so one that's cut off (the server
/// stopped while the person was being asked) is there too.
pub struct Entry(Option<Row>);

impl Entry {
    /// `keep`: the log is on (Settings › Agent activity).
    pub fn new(keep: bool, who: &str, tool: &str, args: &Value) -> Self {
        Self(keep.then(|| {
            let (what, chars) = summary(tool, args);
            let now = crate::config::now_ms();
            Row { at: now, last: now, who: who.into(), tool: cut(tool, 40), place: String::new(), what: cut(&what, LONGEST), chars, outcome: "cancelled".into(), count: 1 }
        }))
    }

    /// What it works on, once that's known.
    pub fn place(&mut self, on: &[Target]) {
        let one = |t: &Target| match (t.name.as_str(), t.host.as_str()) {
            (name, host) if host.is_empty() || name == host => name.to_string(),
            ("", host) => host.to_string(),
            (name, host) => format!("{name} ({host})"),
        };
        if let Some(r) = &mut self.0 {
            r.place = cut(&on.iter().map(one).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", "), LONGEST);
        }
    }

    pub fn outcome(&mut self, outcome: &str) {
        if let Some(r) = &mut self.0 {
            r.outcome = outcome.into();
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(r) = self.0.take() {
            add(r);
            flush_soon();
        }
    }
}

impl Log {
    /// Adds a row, or counts it with one just like it. A reading tool is also counted with one
    /// further back, as long as only reading has gone on since: assistants poll several tabs in turn.
    fn add(&mut self, r: Row) {
        self.dirty = true;
        let reads = |r: &Row| crate::automation::READ_ONLY.contains(&r.tool.as_str()) || r.tool == "screenshot";
        let alike = |a: &Row| (&a.who, &a.tool, &a.place, &a.what, a.chars, &a.outcome) == (&r.who, &r.tool, &r.place, &r.what, r.chars, &r.outcome);
        let back = if reads(&r) { self.rows.iter().rev().take_while(|a| reads(a)).count().max(1) } else { 1 };
        if let Some(a) = self.rows.iter_mut().rev().take(back).find(|a| alike(a)) {
            (a.count, a.last) = (a.count.saturating_add(1), r.last.max(a.last));
            return;
        }
        self.rows.push_back(r);
        while self.rows.len() > ROWS {
            self.rows.pop_front();
        }
    }
}

/// Writes what's new in a while, with whatever else comes until then.
fn flush_soon() {
    static WAITING: AtomicBool = AtomicBool::new(false);
    if cfg!(test) || WAITING.swap(true, Relaxed) {
        return;
    }
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(BATCH).await;
        WAITING.store(false, Relaxed);
        let _ = tauri::async_runtime::spawn_blocking(flush).await;
    });
}

/// Writes the log if it changed: after a while (`flush_soon`), as xtermium locks, and as it quits.
pub fn flush() {
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap();
    // The log isn't held while it's sealed and written: calls go on.
    let text =
        with(|l| std::mem::take(&mut l.dirty).then(|| serde_json::to_string(&l.rows).unwrap_or_default())).flatten();
    if let Some(text) = text
        && crate::config::write("agent-log", &text).is_err()
        && with(|l| l.dirty = true).is_none()
    {
        LATER.keep(&text); // sealed meanwhile (else the next one tries again)
    }
}

/// The activity log, newest first.
#[tauri::command]
pub fn agent_log() -> Vec<Row> {
    with(|l| l.rows.iter().rev().cloned().collect()).unwrap_or_default()
}

#[tauri::command]
pub fn agent_log_clear() {
    with(|l| *l = Log { rows: VecDeque::new(), dirty: true });
    flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(tool: &str, what: &str, at: u64) -> Row {
        Row { at, last: at, who: "codex".into(), tool: tool.into(), place: "db1".into(), what: what.into(), chars: None, outcome: "done".into(), count: 1 }
    }

    /// Text that may be a password leaves its length alone, whatever field it came in; a command
    /// is written down, cut to size.
    #[test]
    fn secrets_are_not_recorded() {
        let secret = "hunter2 Enter";
        for (tool, args) in [
            ("type", json!({ "tab": 1, "text": secret })),
            ("key", json!({ "tab": 1, "keys": secret })),
            ("web_eval", json!({ "tab": 1, "script": secret })),
            ("web_fill", json!({ "tab": 1, "selector": "#pass", "value": secret })),
        ] {
            let (what, chars) = summary(tool, &args);
            assert!(!what.contains("hunter2"), "{tool}: {what}");
            assert_eq!(chars, Some(secret.len()), "{tool}");
        }
        // A changed part of a file is counted as a whole one is; a command in a container is kept as `run`'s is.
        assert_eq!(summary("file_write", &json!({ "remote": "/a", "replace": { "old": "x", "new": secret } })), ("/a".into(), Some(secret.len())));
        assert_eq!(summary("container", &json!({ "name": "web", "action": "exec", "command": "uname" })).0, "web exec: uname");
        assert_eq!(summary("web_fill", &json!({ "ref": 12, "value": "x" })).0, "#12");
        for address in ["ftp://me:hunter2@files.lan", "sftp://me:hunter2@web1/x", "s3://key:hunter2@backups", "ftp://me:hu/nter2@files.lan", "ftp://me:hu@nter2@files.lan", "ssh://me:hunter2@web1", "ftp://me:hunter2@[::1]"] {
            assert!(!summary("open", &json!({ "address": address })).0.contains("hunter2"), "{address}");
        }
        assert_eq!(summary("open", &json!({ "address": "ftp://me@files.lan" })).0, "ftp://me@files.lan");
        assert_eq!(summary("open", &json!({ "session": "dev", "sessions": ["a", "Prod/b"] })).0, "a, Prod/b");
        assert_eq!(stripped(" https://me:pw@h.lan/a?q=1#f "), ("https://h.lan/a".into(), true));
        let url = "https://me:hunter2@pve.lan:8006/ui?token=hunter2#hunter2";
        for (tool, args) in [("web_go", json!({ "to": url })), ("open", json!({ "url": url }))] {
            assert_eq!(summary(tool, &args), ("https://pve.lan:8006/ui?…".into(), None));
        }
        // Any other argument, of every tool there is.
        let every = json!({ "session": { "name": "db1", "notes": "hunter2" }, "tunnel": { "name": "t", "ssh": { "user": "hunter2" } }, "grep": "hunter2", "until": "hunter2", "pattern": "hunter2", "query": "hunter2", "value": "hunter2", "script": "hunter2", "keys": "hunter2", "password": "hunter2" });
        for t in crate::automation::tools().as_array().unwrap() {
            let (what, _) = summary(t["name"].as_str().unwrap(), &every);
            assert!(!what.contains("hunter2"), "{}: {what}", t["name"]);
        }
        assert!(!summary("snippet_save", &json!({ "name": "n", "text": "hunter2" })).0.contains("hunter2"));
        // A handoff: its title, unless that looks like a secret; never its text, or what was searched.
        assert_eq!(summary("handoff_save", &json!({ "title": "Review", "text": "hunter2" })), ("Review".into(), Some(7)));
        assert_eq!(summary("handoff_save", &json!({ "title": "API_TOKEN=hunter2hunter2", "text": "x" })), (String::new(), Some(1)));
        assert_eq!(summary("handoffs", &json!({ "dir": "/w", "query": "hunter2" })), (String::new(), Some(7)));
        assert_eq!(summary("handoffs", &json!({ "id": "abc" })), ("abc".into(), None));
        assert_eq!(summary("handoffs", &json!({ "dir": "/w" })), ("/w".into(), None));
        let long = Entry::new(true, "x", "run", &json!({ "command": "x".repeat(9000) })).0.take().unwrap();
        assert_eq!((long.what.chars().count(), long.what.ends_with('…')), (LONGEST, true));
        assert!(Entry::new(false, "x", "run", &json!({})).0.is_none(), "turned off");
    }

    /// A container's call is logged with its place, its name and the action; no output, no context, no
    /// list is in it, whatever else the call had, and a name that doesn't show is written out.
    #[test]
    fn the_log_keeps_the_place_the_name_and_the_action() {
        let mut place = Target::default();
        (place.name, place.host) = ("Prod/web".into(), "root@web1:22".into());
        let args = json!({ "session": "Prod/web", "name": "api", "action": "stop", "context": "hunter2", "grep": "hunter2", "said": "hunter2" });
        let mut e = Entry::new(true, "claude", "container", &args);
        e.place(&[place.clone()]);
        let r = e.0.take().unwrap();
        assert_eq!((r.place.as_str(), r.what.as_str(), r.chars), ("Prod/web (root@web1:22)", "api stop", None));
        let r = Entry::new(true, "claude", "containers", &args).0.take().unwrap();
        assert_eq!((r.what.as_str(), r.chars), ("Prod/web", None), "the list: the place, and nothing of what was asked for in it");
        let r = Entry::new(true, "claude", "container", &json!({ "name": "a\nb\u{202e}", "action": "logs" })).0.take().unwrap();
        assert_eq!(r.what, "a\nb\\u{202e} logs", "what doesn't show is written out");
    }

    /// The newest rows are kept; calls alike in a row are one with a count, and reading several
    /// tabs in turn doesn't push the rest out.
    #[test]
    fn rows_merge_and_stay_few() {
        let mut l = Log::default();
        l.add(row("run", "ls", 1));
        l.add(row("run", "ls", 2));
        assert_eq!((l.rows.len(), l.rows[0].count, l.rows[0].at, l.rows[0].last), (1, 2, 1, 2));
        l.add(Row { outcome: "denied".into(), ..row("run", "ls", 3) });
        assert_eq!(l.rows.len(), 2, "another outcome is another row");
        for i in 0..100 {
            l.add(row("read", "a", i));
            l.add(row("read", "b", i));
        }
        assert_eq!((l.rows.len(), l.rows[2].count, l.rows[3].count), (4, 100, 100));
        l.add(row("run", "ls", 4));
        l.add(row("read", "a", 5));
        assert_eq!(l.rows.len(), 6, "what was read after it acted is told apart");
        for i in 0..ROWS + 50 {
            l.add(row("run", &i.to_string(), i as u64));
        }
        assert_eq!((l.rows.len(), l.rows[0].what.as_str()), (ROWS, "50"));
    }

    /// The file is sealed, comes back as it was, and Clear empties it.
    #[test]
    fn kept_sealed() {
        crate::config::set_key([7; 32]);
        drop(Entry::new(true, "codex", "run", &json!({ "command": "echo plaintext-marker" })));
        flush();
        let raw = std::fs::read(crate::config::dir().join("agent-log.xtm")).unwrap();
        assert!(!raw.windows(16).any(|w| w == b"plaintext-marker"));
        *LOG.lock().unwrap() = None;
        assert!(agent_log().iter().any(|r| r.what == "echo plaintext-marker" && r.outcome == "cancelled"), "a call cut off is there too");
        agent_log_clear();
        *LOG.lock().unwrap() = None;
        assert!(agent_log().is_empty());
    }
}
