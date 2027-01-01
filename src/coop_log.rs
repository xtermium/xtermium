//! The log of the rings you started (Terminal Co-op, coop.rs): who asked and was let in, what was
//! shared, who had control of what, and when people typed, pasted or clicked. Never what they typed
//! or pasted, what a terminal printed, a picture, a passcode, a key or a person's address. Kept sealed
//! in `coop-log.xtm` on the computer that started the ring, and nowhere else: it isn't synced,
//! backed up, sent to guests or the server, or shown by a tool. coop.rs says what happens; this
//! gathers, keeps and writes it out.

use crate::shield::Waiting;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Rings kept, the newest, and for how long after their last row.
const RINGS: usize = 50;
const KEPT_MS: u64 = 90 * 24 * 60 * 60 * 1000;
/// Rows kept of one ring; past it the oldest after the first go, and are counted.
/// ponytail: the whole file is sealed again at each write, ten megabytes when every ring is full;
/// a file per ring if that is ever felt.
const ROWS: usize = 1000;
/// How long a new row waits to be written, with whatever comes meanwhile.
const SOON: std::time::Duration = std::time::Duration::from_secs(2);

const NONE_KEPT: &str = "This computer doesn't keep that ring's log. Only the computer that started a ring has it.";
const LOCKED: &str = "Unlock xtermium to read the ring log.";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Event {
    Started,
    /// `note`: why ("" the owner ended it; "quit", "idle", "pro", "signed-out", "ended" the server).
    Ended,
    /// Keeping the log was turned on, or off, while the ring ran.
    LogOn,
    LogOff,
    Asked,
    Approved,
    ApprovedToWatch,
    Declined,
    MayType,
    MayWatch,
    /// `name` is the old one, `note` the new one.
    Renamed,
    Removed,
    Left,
    Connected,
    /// Connected again.
    Back,
    /// The connection dropped.
    Lost,
    /// `note`: "direct" or "relay".
    Route,
    Shared,
    Unshared,
    ControlAsked,
    ControlDeclined,
    ControlGiven,
    ControlBack,
    /// `count` times within the minute of `at`, never what.
    Typed,
    Pasted,
    Clicked,
}

/// A shared tab, as the log names it: its session's name, kind and host. Never the title a program
/// set, which may quote a command.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Tab {
    /// The ring's number for it: two tabs may have one name.
    pub id: u32,
    pub name: String,
    pub kind: String,
    pub host: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Row {
    /// Milliseconds since 1970.
    pub at: u64,
    pub event: Event,
    /// Who it is about, as the ring names them, and their account's id.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub tab: Option<Tab>,
    #[serde(default)]
    pub note: String,
    pub count: u32,
}

impl Row {
    pub fn new(event: Event) -> Self {
        Self { at: crate::config::now_ms(), event, name: String::new(), account: String::new(), tab: None, note: String::new(), count: 1 }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Ring {
    pub id: String,
    pub started: u64,
    /// Oldest first.
    pub rows: Vec<Row>,
    /// Rows let go past `ROWS`.
    #[serde(default)]
    pub trimmed: u32,
}

impl Ring {
    /// Adds `row`: typing, pasting, clicking and asking for control are counted with the same person,
    /// tab and minute, a person who was here before is back, and nobody leaves twice.
    fn add(&mut self, mut row: Row) {
        use Event::*;
        let same = |a: &Row| a.account == row.account;
        match row.event {
            Typed | Pasted | Clicked | ControlAsked => {
                let minute = row.at / 60_000;
                let alike = |a: &&mut Row| same(a) && a.event == row.event && a.tab.as_ref().map(|t| t.id) == row.tab.as_ref().map(|t| t.id);
                if let Some(a) = self.rows.iter_mut().rev().take_while(|a| a.at / 60_000 == minute).find(alike) {
                    a.count = a.count.saturating_add(row.count);
                    return;
                }
            }
            Connected if self.rows.iter().any(|a| same(a) && matches!(a.event, Connected | Back)) => row.event = Back,
            Left => {
                let last = self.rows.iter().rev().find(|a| same(a) && matches!(a.event, Asked | Approved | ApprovedToWatch | Declined | Removed | Left | Connected | Back));
                if last.is_some_and(|a| matches!(a.event, Left | Removed | Declined)) {
                    return;
                }
            }
            _ => {}
        }
        self.rows.push(row);
        if self.rows.len() > ROWS {
            // What a guest can repeat at will goes first, so that asking for control or reconnecting
            // over and over never pushes out who was let in, or what was shared and typed.
            let chatter = self.rows.iter().position(|a| matches!(a.event, ControlAsked | Lost | Back | Left | Route));
            self.rows.remove(chatter.unwrap_or(1)); // the first says when it started
            self.trimmed += 1;
        }
    }
}

#[derive(Default)]
struct Log {
    /// Oldest first.
    rings: Vec<Ring>,
    dirty: bool,
}

impl Log {
    fn add(&mut self, ring: &str, mut row: Row) {
        // Names are other people's: a control or direction mark in one would reorder the line it is in.
        let plain = |s: &mut String| *s = crate::clean::shown(s);
        plain(&mut row.name);
        plain(&mut row.note);
        if let Some(t) = &mut row.tab {
            plain(&mut t.name);
            plain(&mut t.host);
        }
        let at = row.at;
        let i = self.rings.iter().position(|r| r.id == ring).unwrap_or_else(|| {
            self.rings.push(Ring { id: ring.into(), started: at, rows: vec![], trimmed: 0 });
            self.rings.len() - 1
        });
        self.rings[i].add(row);
        self.dirty = true;
        self.bound(at);
    }

    /// The newest `RINGS`, none whose last row is older than `KEPT_MS`.
    fn bound(&mut self, now: u64) {
        let had = self.rings.len();
        self.rings.retain(|r| r.rows.last().is_some_and(|x| now.saturating_sub(x.at) <= KEPT_MS));
        let over = self.rings.len().saturating_sub(RINGS);
        self.rings.drain(..over);
        self.dirty |= self.rings.len() != had;
    }
}

/// Read from its file when first needed.
static LOG: Mutex<Option<Log>> = Mutex::new(None);
/// What came while the log couldn't be read (xtermium is sealed), for when it can: a ring and its row.
static LATER: Waiting = Waiting::new();

/// Runs `f` on the log; None when its file is there and can't be read, so it is never written over.
fn with<R>(f: impl FnOnce(&mut Log) -> R) -> Option<R> {
    let mut log = LOG.lock().unwrap();
    if log.is_none() {
        crate::config::key().ok()?;
        let text = if crate::config::missing("coop-log") { String::new() } else { crate::config::read("coop-log").ok()? };
        let rings = if text.is_empty() { vec![] } else { serde_json::from_str(&text).ok()? };
        let unwritten = LATER.whole().and_then(|t| serde_json::from_str(&t).ok());
        let mut read = Log { dirty: unwritten.is_some(), rings: unwritten.unwrap_or(rings) };
        for (ring, row) in LATER.take::<(String, Row)>() {
            read.add(&ring, row);
        }
        read.bound(crate::config::now_ms());
        *log = Some(read);
    }
    log.as_mut().map(f)
}

/// Adds a row to ring `ring`'s log, to be written soon.
pub fn add(ring: &str, row: Row) {
    if with(|l| l.add(ring, row.clone())).is_none() && crate::seal::sealed() {
        LATER.push(&(ring, &row), ROWS);
    }
    flush_soon();
}

/// xtermium is sealed: nothing of the log stays readable in memory. One that couldn't be written waits whole.
pub fn sealed() {
    if let Some(log) = LOG.lock().unwrap().take().filter(|l| l.dirty) {
        LATER.keep(&serde_json::to_string(&log.rings).unwrap_or_default());
    }
}

/// It's open again: what waited is written.
pub fn unsealed() {
    if with(|_| ()).is_some() {
        flush();
    }
}

fn flush_soon() {
    static WAITING: AtomicBool = AtomicBool::new(false);
    if cfg!(test) || WAITING.swap(true, Relaxed) {
        return;
    }
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(SOON).await;
        WAITING.store(false, Relaxed);
        let _ = tauri::async_runtime::spawn_blocking(flush).await;
    });
}

/// Writes the log if it changed: soon after a row, as xtermium locks, and as it quits. A write that
/// fails is tried again with the next one; the ring never hears of it.
pub fn flush() {
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap();
    // Not held while it is sealed and written: the ring goes on.
    let text = LOG.lock().unwrap().as_mut().and_then(|l| std::mem::take(&mut l.dirty).then(|| serde_json::to_string(&l.rings).unwrap_or_default()));
    if let Some(text) = text
        && crate::config::write("coop-log", &text).is_err()
        && with(|l| l.dirty = true).is_none()
    {
        LATER.keep(&text); // sealed meanwhile
    }
}

fn iso(at: u64) -> String {
    chrono::DateTime::from_timestamp_millis(at as i64)
        .map(|t| t.with_timezone(&chrono::Local).to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
        .unwrap_or_default()
}

/// One CSV cell. A spreadsheet runs a cell that starts like a formula, and names are other people's.
/// Where the list separator is a semicolon or a tab, one inside a name would start a cell of its own
/// there, so both become commas.
fn cell(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    let s = s.replace([';', '\t'], ",");
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

fn event_name(e: Event) -> String {
    serde_json::to_value(e).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// The rings asked for (`which`, or all) as `csv` or `json`; refused when there is none here.
fn written(rings: &[Ring], which: Option<&str>, format: &str) -> Result<String, String> {
    let picked: Vec<&Ring> = rings.iter().filter(|r| which.is_none_or(|id| r.id == id)).rev().collect();
    if picked.is_empty() {
        return Err(NONE_KEPT.into());
    }
    let none = Tab::default();
    match format {
        "csv" => {
            // The mark in front tells a spreadsheet the names are UTF-8.
            let mut out = String::from("\u{feff}time,ring_started,event,name,account,tab,tab_number,kind,host,note,count\r\n");
            for r in picked {
                for x in &r.rows {
                    let t = x.tab.as_ref().unwrap_or(&none);
                    // Two tabs may have one name: the ring's number for each tells them apart.
                    let number = x.tab.as_ref().map(|t| t.id.to_string()).unwrap_or_default();
                    let row = [&iso(x.at), &iso(r.started), &event_name(x.event), &x.name, &x.account, &t.name, &number, &t.kind, &t.host, &x.note, &x.count.to_string()];
                    out.push_str(&row.map(|s| cell(s)).join(","));
                    out.push_str("\r\n");
                }
            }
            Ok(out)
        }
        "json" => {
            let rings: Vec<_> = picked
                .iter()
                .map(|r| {
                    let rows: Vec<_> = r
                        .rows
                        .iter()
                        .map(|x| {
                            let t = x.tab.as_ref().map(|t| serde_json::json!({ "number": t.id, "name": t.name, "kind": t.kind, "host": t.host }));
                            serde_json::json!({ "time": iso(x.at), "event": x.event, "name": x.name, "account": x.account, "tab": t, "note": x.note, "count": x.count })
                        })
                        .collect();
                    serde_json::json!({ "ring_started": iso(r.started), "rows_left_out": r.trimmed, "rows": rows })
                })
                .collect();
            serde_json::to_string_pretty(&rings).map_err(|e| e.to_string())
        }
        _ => Err("The log can be saved as CSV or JSON.".into()),
    }
}

fn readable<R>(f: impl FnOnce(&mut Log) -> R) -> Result<R, String> {
    if crate::lock::is_locked() {
        return Err(LOCKED.into());
    }
    with(f).ok_or_else(|| "The ring log couldn't be read.".to_string())
}

/// A ring's log as the window shows it.
#[derive(Serialize)]
pub struct Shown {
    #[serde(flatten)]
    ring: Ring,
    /// The ring that is on now.
    live: bool,
}

/// The rings you started, newest first.
#[tauri::command]
pub fn coop_log() -> Result<Vec<Shown>, String> {
    let live = crate::coop::hosting();
    readable(|l| l.rings.iter().rev().map(|r| Shown { live: live.as_deref() == Some(&r.id), ring: r.clone() }).collect())
}

/// Saves ring `ring`'s log (None: every one kept) where the person picks, as `format` ("csv" or
/// "json"). The new file's path; None if they cancelled.
#[tauri::command]
pub async fn coop_log_export(window: tauri::Window, ring: Option<String>, format: String) -> Result<Option<String>, String> {
    let text = readable(|l| written(&l.rings, ring.as_deref(), &format))??;
    let file = format!("xtermium ring log {}.{format}", chrono::Local::now().format("%Y-%m-%d"));
    let dialog = crate::file_dialog(&window).set_file_name(file).add_filter(&format, &[format.as_str()]);
    let Some(path) = dialog.blocking_save_file().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

/// Deletes ring `ring`'s log, or every one (None).
#[tauri::command]
pub fn coop_log_delete(ring: Option<String>) -> Result<(), String> {
    readable(|l| {
        l.rings.retain(|r| ring.as_ref().is_some_and(|id| r.id != *id));
        l.dirty = true;
    })?;
    flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(event: Event, account: &str, at: u64) -> Row {
        Row { at, account: account.into(), name: account.into(), ..Row::new(event) }
    }

    fn on(tab: u32, r: Row) -> Row {
        Row { tab: Some(Tab { id: tab, name: "web1".into(), kind: "ssh".into(), host: "web1.lan".into() }), ..r }
    }

    #[test]
    fn typing_is_gathered_by_person_tab_and_minute() {
        let mut l = Log::default();
        let t0 = 60_000 * 1000;
        for i in 0..5 {
            l.add("r", on(1, row(Event::Typed, "maria", t0 + i)));
            l.add("r", on(1, row(Event::Typed, "sam", t0 + i)));
        }
        l.add("r", on(2, row(Event::Typed, "maria", t0 + 10)));
        l.add("r", on(1, row(Event::Pasted, "maria", t0 + 11)));
        l.add("r", on(1, row(Event::Typed, "maria", t0 + 60_000)));
        let got: Vec<_> = l.rings[0].rows.iter().map(|x| (x.account.as_str(), x.tab.as_ref().unwrap().id, x.event, x.count)).collect();
        use Event::*;
        assert_eq!(got, [("maria", 1, Typed, 5), ("sam", 1, Typed, 5), ("maria", 2, Typed, 1), ("maria", 1, Pasted, 1), ("maria", 1, Typed, 1)]);
    }

    #[test]
    fn a_return_is_back_and_nobody_leaves_twice() {
        let mut l = Log::default();
        for e in [Event::Connected, Event::Lost, Event::Connected, Event::Left, Event::Left, Event::Removed, Event::Left] {
            l.add("r", row(e, "maria", 1));
        }
        use Event::*;
        assert_eq!(l.rings[0].rows.iter().map(|x| x.event).collect::<Vec<_>>(), [Connected, Lost, Back, Left, Removed]);
    }

    #[test]
    fn rows_rings_and_days_are_bounded() {
        let mut l = Log::default();
        l.add("r", row(Event::Started, "o", 1));
        for i in 0..ROWS as u64 + 9 {
            l.add("r", row(Event::Asked, &i.to_string(), 2));
        }
        let r = &l.rings[0];
        assert_eq!((r.rows.len(), r.rows[0].event, r.rows[1].account.as_str(), r.trimmed), (ROWS, Event::Started, "10", 10));
        for i in 0..RINGS + 3 {
            l.add(&i.to_string(), row(Event::Started, "o", 100 + i as u64));
        }
        assert_eq!((l.rings.len(), l.rings[0].id.as_str()), (RINGS, "3"));
        l.add("late", row(Event::Started, "o", 200 + KEPT_MS));
        assert_eq!(l.rings.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["late"], "ninety days on");
    }

    #[test]
    fn cells_that_look_like_formulas_are_text() {
        for s in ["=1+1", "+1", "-1", "@SUM(A1)", "\tx", "\rx"] {
            assert!(cell(s).trim_start_matches('"').starts_with('\''), "{s:?}: {}", cell(s));
        }
        assert_eq!(cell("=HYPERLINK(\"x\",\"y\")"), "\"'=HYPERLINK(\"\"x\"\",\"\"y\"\")\"");
        assert_eq!(cell("Maria, ops"), "\"Maria, ops\"");
        assert_eq!(cell("Maria"), "Maria");
        // Split on semicolons or tabs, a name must not begin a cell of its own.
        assert_eq!(cell("x;=1+1"), "\"x,=1+1\"");
        assert_eq!(cell("x\t=1+1"), "\"x,=1+1\"");
    }

    #[test]
    fn a_flood_pushes_out_only_itself() {
        let mut l = Log::default();
        l.add("r", row(Event::Started, "o", 0));
        l.add("r", row(Event::Approved, "maria", 1));
        l.add("r", on(1, row(Event::Pasted, "maria", 2)));
        for i in 0..50 {
            l.add("r", on(1, row(Event::ControlAsked, "maria", 3 + i)));
        }
        assert_eq!((l.rings[0].rows.len(), l.rings[0].rows[3].count), (4, 50), "gathered by the minute");
        for i in 0..2 * ROWS as u64 {
            l.add("r", on(1, row(Event::ControlAsked, "maria", 60_000 * (i + 1))));
            l.add("r", row(Event::Lost, "maria", 60_000 * (i + 1)));
        }
        let kept: Vec<_> = l.rings[0].rows.iter().take(3).map(|x| x.event).collect();
        assert_eq!(kept, [Event::Started, Event::Approved, Event::Pasted]);
    }

    #[test]
    fn direction_marks_in_names_are_left_out() {
        let mut l = Log::default();
        l.add("r", row(Event::Asked, "\u{202e}airaM\u{2067}", 1));
        assert_eq!(l.rings[0].rows[0].name, "airaM");
    }

    /// Export is for the computer that holds the log: a guest's holds nothing of the ring it is in.
    #[test]
    fn export_needs_the_log_here() {
        assert_eq!(written(&[], None, "csv"), Err(NONE_KEPT.to_string()));
        let mut l = Log::default();
        l.add("mine", on(1, row(Event::Shared, "=cmd", 1_790_000_000_000)));
        assert_eq!(written(&l.rings, Some("theirs"), "json"), Err(NONE_KEPT.to_string()));
        assert!(written(&l.rings, None, "xml").is_err());
        let csv = written(&l.rings, Some("mine"), "csv").unwrap();
        assert!(csv.contains(",shared,'=cmd,'=cmd,web1,1,ssh,web1.lan,,1\r\n"), "{csv}");
        let json: serde_json::Value = serde_json::from_str(&written(&l.rings, None, "json").unwrap()).unwrap();
        let time = json[0]["rows"][0]["time"].as_str().unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(time).is_ok() && !time.ends_with('Z'), "{time}");
        assert_eq!(json[0]["rows"][0]["tab"]["host"], "web1.lan");
    }

    /// The file is sealed, comes back as it was, deletes, and a file that can't be opened stays.
    #[test]
    fn kept_sealed() {
        crate::config::set_key([7; 32]);
        add("sealed", on(1, row(Event::Shared, "marker-person", crate::config::now_ms())));
        flush();
        let path = crate::config::dir().join("coop-log.xtm");
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(13).any(|w| w == b"marker-person"));
        *LOG.lock().unwrap() = None;
        assert!(coop_log().unwrap().iter().any(|r| r.ring.id == "sealed"));
        coop_log_delete(Some("sealed".into())).unwrap();
        *LOG.lock().unwrap() = None;
        assert!(coop_log().unwrap().iter().all(|r| r.ring.id != "sealed"));
        std::fs::write(&path, b"not ours").unwrap();
        *LOG.lock().unwrap() = None;
        add("lost", row(Event::Started, "o", 1));
        flush();
        assert_eq!(std::fs::read(&path).unwrap(), b"not ours");
        std::fs::remove_file(&path).unwrap();
    }
}
