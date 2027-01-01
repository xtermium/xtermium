//! A terminal tab: wezterm-term VT engine + a backend (SSH / local PTY / serial / telnet).
//! The UI draws it: each change goes out as a frame holding only the rows that differ from the
//! last frame, plus any image the UI hasn't been sent yet.

use crate::config::{Kind, Session, Style};
use crate::prompt::Prompter;
use crate::settings::{Cursor, Scheme, rgb};
use crate::shield::Secret;
use crate::ssh::{self, Ctl};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use wezterm_surface::CursorVisibility;
use wezterm_term::color::{ColorAttribute, ColorPalette, SrgbaTuple};
use wezterm_term::image::{ImageData, ImageDataType};
use wezterm_term::{
    CellAttributes, Intensity, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind, StableRowIndex,
    Terminal, TerminalConfiguration, TerminalSize, Underline,
};

#[derive(Debug)]
struct TermConfig(ColorPalette, usize);

impl TerminalConfiguration for TermConfig {
    fn color_palette(&self) -> ColorPalette {
        self.0.clone()
    }
    fn scrollback_size(&self) -> usize {
        self.1
    }
    fn enable_kitty_graphics(&self) -> bool {
        true
    }
}

/// The terminal's answerbacks and our key encodings go to the backend through this.
/// Shared with the tab, which points it at the new connection on reconnect: the terminal (and
/// its scrollback) stays.
type Writer = Arc<Mutex<UnboundedSender<Ctl>>>;
struct ChanWriter(Writer);

impl Write for ChanWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let _ = self.0.lock().unwrap().send(Ctl::Input(b.to_vec()));
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

type Cell = (StableRowIndex, usize);

/// Matches of the find bar's text: first and last cell of each, oldest first.
struct Find {
    hits: Vec<(Cell, Cell)>,
    /// The one shown and highlighted strongest.
    current: Option<usize>,
    /// What was searched for, whether by case, and the terminal's change number then: the same again
    /// (the next match) needs no new search.
    of: Sought,
}

type Sought = (String, bool, wezterm_surface::SequenceNo);

/// More are not counted or highlighted (a one-letter search in a long scrollback).
const MAX_HITS: usize = 10_000;
/// Match highlights: every match, and the current one.
const HIT_BG: u32 = 0xe5c07b;
const HIT_NOW_BG: u32 = 0xff8f3f;
const HIT_FG: u32 = 0x1a1a1a;

/// Byte ranges of the web addresses in `text`: from `http://` or `https://` to the next space or
/// character that can't be in one, without trailing punctuation or an unmatched closing bracket
/// (`(see https://x/y)`, `https://x/y.`).
fn urls(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|i| i + from) {
        let rest = &text[at..];
        let scheme = ["https://", "http://"].into_iter().find(|s| rest.starts_with(s)).map_or(0, str::len);
        // Not the middle of a word ("xhttp://").
        let inside = text[..at].chars().next_back().is_some_and(char::is_alphanumeric);
        if scheme == 0 || inside {
            from = at + 4;
            continue;
        }
        let len = rest.find(|c: char| c.is_whitespace() || c.is_control() || "<>\"'`{}|\\^".contains(c)).unwrap_or(rest.len());
        let mut url = &rest[..len];
        loop {
            let unmatched = |open, close| url.ends_with(close) && url.matches(open).count() < url.matches(close).count();
            if url.ends_with(['.', ',', ';', ':', '!', '?']) || unmatched('(', ')') || unmatched('[', ']') {
                url = &url[..url.len() - 1];
            } else {
                break;
            }
        }
        if url.len() > scheme {
            out.push(at..at + url.len());
        }
        from = at + len.max(scheme);
    }
    out
}

/// The web address at a cell, and the cells it covers: an OSC 8 hyperlink a program printed, or
/// an address in the text (the whole line, rows the terminal wrapped included).
fn link_at(term: &Terminal, at: Cell) -> Option<(String, (Cell, Cell))> {
    let screen = term.screen();
    let mut phys = screen.stable_row_to_phys(at.0)?;
    let line = |p: usize| screen.lines_in_phys_range(p..p + 1).pop();
    let web = |u: &str| u.starts_with("https://") || u.starts_with("http://");
    // OSC 8: the cells around this one carrying the same link.
    let here = line(phys)?;
    let explicit = here.visible_cells().find(|c| c.cell_index() <= at.1 && at.1 < c.cell_index() + c.width().max(1));
    if let Some(link) = explicit.and_then(|c| c.attrs().hyperlink().cloned())
        && !link.is_implicit()
    {
        if !web(link.uri()) {
            return None;
        }
        let same: Vec<usize> =
            here.visible_cells().filter(|c| c.attrs().hyperlink() == Some(&link)).map(|c| c.cell_index()).collect();
        let (a, b) = (*same.first()?, *same.last()?);
        return Some((link.uri().to_string(), ((at.0, a), (at.0, b))));
    }
    // Plain text: the logical line this row is part of.
    while phys > 0 && line(phys - 1).is_some_and(|l| l.last_cell_was_wrapped()) {
        phys -= 1;
    }
    let (mut text, mut cells) = (String::new(), vec![]);
    for p in phys..screen.scrollback_rows() {
        let l = line(p)?;
        let row = screen.phys_to_stable_row_index(p);
        for c in l.visible_cells() {
            cells.push((text.len(), (row, c.cell_index())));
            text.push_str(c.str());
        }
        if !l.last_cell_was_wrapped() {
            break;
        }
    }
    let cell = |offset: usize| cells[cells.partition_point(|c| c.0 <= offset).saturating_sub(1)].1;
    urls(&text).into_iter().map(|r| (cell(r.start), cell(r.end - 1), r)).find_map(|(a, b, r)| {
        (at >= a && at <= b).then(|| (text[r].to_string(), (a, b)))
    })
}

/// Looks for every place `query` occurs, given the rows a slice at a time. Lines wrapped by the
/// terminal are searched as one, so a match may span rows. `case`: match case exactly.
struct Search {
    query: String,
    case: bool,
    /// One logical line: its text, and where each cell starts in it (offset, row, column, width).
    text: String,
    cells: Vec<(usize, StableRowIndex, usize, usize)>,
    /// The newest `MAX_HITS`: what somebody looks for in a log is most often near its end.
    hits: std::collections::VecDeque<(Cell, Cell)>,
}

impl Search {
    /// Rows a slice has: the scrollback can hold hundreds of thousands.
    const SLICE: usize = 1024;

    fn new(query: &str, case: bool) -> Self {
        let query = if case { query.to_string() } else { query.to_lowercase() };
        Self { query, case, text: String::new(), cells: vec![], hits: Default::default() }
    }

    /// The next rows, the first of them `row`.
    fn add(&mut self, row: StableRowIndex, lines: &[wezterm_term::Line]) {
        for (row, line) in (row..).zip(lines) {
            for cell in line.visible_cells() {
                self.cells.push((self.text.len(), row, cell.cell_index(), cell.width()));
                // No allocation per cell: the scrollback has millions of them.
                let (s, from) = (cell.str(), self.text.len());
                if self.case || s.is_ascii() {
                    self.text.push_str(s);
                    if !self.case {
                        self.text[from..].make_ascii_lowercase();
                    }
                } else {
                    self.text.push_str(&s.to_lowercase());
                }
            }
            if !line.last_cell_was_wrapped() {
                self.flush();
            }
        }
    }

    /// The logical line ends here.
    fn flush(&mut self) {
        let at = |offset: usize| self.cells[self.cells.partition_point(|c| c.0 <= offset).saturating_sub(1)];
        for (start, m) in self.text.match_indices(&self.query) {
            let (a, b) = (at(start), at(start + m.len() - 1));
            if self.hits.len() == MAX_HITS {
                self.hits.pop_front();
            }
            self.hits.push_back(((a.1, a.2), (b.1, b.2 + b.3.max(1) - 1)));
        }
        self.text.clear();
        self.cells.clear();
    }
}

/// How a tab looks and behaves; derived from settings (and the session's own style).
#[derive(Clone)]
pub struct Look {
    /// Font family; empty = the UI's default monospace.
    pub font: String,
    pub font_size: f32,
    pub palette: ColorPalette,
    pub scrollback: usize,
    /// Output brings a screen scrolled back to the bottom; else the lines on screen stay there.
    pub scroll_on_output: bool,
    pub cursor: Cursor,
    pub cursor_blink: bool,
    /// Line height as a multiple of the font's.
    pub line_height: f32,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    /// Trim whitespace (a trailing newline runs the command) off the start and end of pastes.
    pub strip_paste: bool,
    /// Save the output to a file (Settings > Terminal); decided when a tab opens.
    pub log: bool,
    /// Where and how the log is written.
    pub log_to: LogTo,
    /// Highlight rules (Settings > Terminal), compiled: pattern and colour, first rule first.
    pub highlights: Arc<Vec<(regex::Regex, u32)>>,
}

/// Columns a highlight rule colours: from, to (exclusive), colour.
type Span = (usize, usize, u32);

/// The columns of `line` that highlight rules colour, the first rule's matches first. Only
/// called while there are rules.
fn highlight_spans(line: &wezterm_term::Line, rules: &[(regex::Regex, u32)]) -> Vec<Span> {
    // The row's text, and where each cell starts in it (byte, column).
    let mut text = String::new();
    let mut at: Vec<(usize, usize)> = vec![];
    for cell in line.visible_cells() {
        at.push((text.len(), cell.cell_index()));
        text.push_str(cell.str());
    }
    if text.trim().is_empty() {
        return vec![];
    }
    let col = |byte: usize| at.get(at.partition_point(|(b, _)| *b < byte)).map_or(usize::MAX, |c| c.1);
    let mut spans = vec![];
    for (re, color) in rules {
        for m in re.find_iter(&text).filter(|m| !m.is_empty()) {
            spans.push((col(m.start()), col(m.end()), *color));
        }
    }
    spans
}

/// A keystroke or paste. Broadcast replays these (not bytes) so each tab encodes them for
/// its own terminal modes, e.g. application cursor keys in vim vs. a plain shell.
#[derive(Clone, Debug)]
pub enum Typed {
    Key(KeyCode, KeyModifiers),
    Paste(String),
}

/// Text typed key by key: a line break presses Enter, encoded for the terminal's mode like a typed
/// one (snippets, and a Co-op viewer's typing).
pub fn typed(text: &str) -> Vec<Typed> {
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\n' | '\r' => Typed::Key(KeyCode::Enter, KeyModifiers::NONE),
            c => Typed::Key(KeyCode::Char(c), KeyModifiers::NONE),
        })
        .collect()
}

impl Look {
    /// The clipboard's text, ready to paste.
    fn pasted(&self) -> Option<String> {
        clipboard(|c| c.get_text()).map(|s| self.strip(s))
    }

    /// Text to paste, trimmed when Settings › Terminal says so. Escape characters are taken out:
    /// with them a pasted text can end a bracketed paste early and have what follows run.
    fn strip(&self, s: String) -> String {
        let s = s.replace('\x1b', "");
        if self.strip_paste { s.trim().to_owned() } else { s }
    }
}

/// A keystroke as this tab should get it. Ctrl+Backspace deletes a word: the VT engine sends ^H
/// for it, which Windows' own console (a local tab there, `console`) reads as Ctrl+Backspace, but
/// Unix shells read as a plain backspace; everywhere else it is ^W, as VS Code's terminal sends.
/// ponytail: a WSL shell started locally on Windows still gets ^H; tell it apart if someone asks.
/// None: as it is.
fn for_tab(console: bool, ev: &Typed) -> Option<Typed> {
    match ev {
        Typed::Key(KeyCode::Backspace, m) if *m == KeyModifiers::CTRL && !console => Some(Typed::Key(KeyCode::Char('w'), *m)),
        _ => None,
    }
}

fn apply(term: &mut Terminal, ev: &Typed) {
    let _ = match ev {
        Typed::Key(k, m) => term.key_down(*k, *m),
        Typed::Paste(s) => term.send_paste(s),
    };
}

/// A key press from the UI (DOM `KeyboardEvent.key` plus modifiers). Serialised too: a Co-op
/// viewer's keys travel to the tab's owner (coop.rs).
#[derive(Serialize, Deserialize)]
pub struct Key {
    pub key: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub meta: bool,
}

impl Key {
    /// Whether it copies the selection to the clipboard (`Tab::key`).
    pub fn copies(&self) -> bool {
        ((self.ctrl && self.shift) || self.meta) && self.key.eq_ignore_ascii_case("c")
    }

    /// Whether it pastes the clipboard (`Tab::key`).
    pub fn pastes(&self) -> bool {
        (((self.ctrl && self.shift) || self.meta) && self.key.eq_ignore_ascii_case("v"))
            || (self.shift && self.key == "Insert")
    }
}

/// A pointer event over the grid. `x`/`y` are device pixels from the grid's top-left corner.
#[derive(Serialize, Deserialize)]
pub struct Mouse {
    pub kind: MouseKind,
    /// 0 left, 1 middle, 2 right.
    #[serde(default)]
    pub button: u8,
    pub x: f32,
    pub y: f32,
    /// Wheel steps, positive = up.
    #[serde(default)]
    pub lines: i32,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    /// Presses in a row: 2 selects a word, 3 a line.
    #[serde(default)]
    pub clicks: u8,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum MouseKind {
    Down,
    Up,
    Move,
    Wheel,
}

/// Run flags.
const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;
const STRIKE: u8 = 8;
const DIM: u8 = 16;

/// Cells drawn alike: (column, width in cells, text, fg, bg or None for the default, flags).
/// Plain ASCII merges into one run; anything else gets its own so odd glyph advances can't
/// shift the grid.
#[derive(Serialize, PartialEq, Clone)]
struct Run(u16, u16, String, u32, Option<u32>, u8);

/// One image placement: destination in cells (x0, y0, x1, y1) and normalized texture coords.
#[derive(Serialize, PartialEq, Clone)]
struct Placement {
    hash: String,
    dst: [f32; 4],
    uv: [f32; 4],
}

#[derive(Serialize, PartialEq, Clone)]
struct Meta {
    cursor: Option<(usize, usize)>,
    title: String,
    alive: bool,
    /// The session finished on its own (logout, exit): the UI closes the tab.
    ended: bool,
    /// The connection dropped after it was up: the UI may reconnect by itself.
    lost: bool,
    /// The login was refused or cancelled: retrying by itself would only ask again.
    refused: bool,
    /// The shell's folder, as it reports it (OSC 7); "" until it does. The file panel follows it.
    cwd: String,
    /// The output is being saved to a file: the tab shows a mark.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    log: bool,
    /// Something is selected here, so there is something to copy.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    selected: bool,
    /// Ctrl is over a link: the pointer becomes a hand.
    link: bool,
    scrolled: bool,
    /// For the scroll bar: rows scrolled back from the bottom, and rows of scrollback above the screen.
    scrollback: (usize, usize),
    images: Vec<Placement>,
    /// While Co-op shares the tab: the stable index of the top row on screen (a viewer keeps its
    /// own selection in stable rows), and whether the program takes the mouse (a viewer's drag
    /// goes to it then, else it selects).
    #[serde(skip_serializing_if = "Option::is_none")]
    shared: Option<(StableRowIndex, bool)>,
}

/// What a receiver of frames has: the rows, meta and images the next frame is a difference from.
#[derive(Default)]
struct Sent {
    rows: Vec<Vec<Run>>,
    meta: Option<Meta>,
    images: HashSet<[u8; 32]>,
}

#[derive(Serialize)]
struct StyleMsg<'a> {
    font: &'a str,
    size: f32,
    cursor: Cursor,
    blink: bool,
    line: f32,
    fg: u32,
    bg: u32,
    /// Cursor colour.
    cc: u32,
}

#[derive(Serialize)]
struct Frame<'a> {
    rows: usize,
    /// The screen moved up this many rows (down if negative) before `lines` apply.
    #[serde(skip_serializing_if = "is_zero")]
    scroll: i32,
    lines: Vec<(usize, &'a Vec<Run>)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    meta: Option<&'a Meta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    style: Option<StyleMsg<'a>>,
}

/// Message types on a tab's channel (first byte).
const MSG_FRAME: u8 = 0;
const MSG_IMAGE: u8 = 1;
/// On a Co-op sink only (coop.rs `fan_out` takes it off, it never reaches a window): `[7]` and the
/// owner's selection as JSON, `[[row, col], [row, col], block]` in stable rows, or `null`.
pub const MSG_SELECTION: u8 = 7;

/// A selection's ends (stable row, column) and whether it is a rectangle.
pub type Picked = (Cell, Cell, bool);

struct Inner {
    term: Terminal,
    /// Where the terminal's answers (and encoded keys) go: the current connection.
    writer: Writer,
    /// Bumped on reconnect so the old backend's late output is ignored.
    generation: u64,
    alive: bool,
    ended: bool,
    /// The connection dropped (ssh::Lost): the UI may reconnect by itself.
    lost: bool,
    refused: bool,
    /// Where the program's current run began on the screen: an earlier attempt's text stays above it.
    run_from: StableRowIndex,
    closed: bool,
    look: Look,
    size: (usize, usize),
    /// Cell size in device pixels, for pixel-precise mouse reports.
    cell: (f32, f32),
    scroll: usize,
    sel: Option<(Cell, Cell)>,
    /// The selection is the rectangle between its two cells (Alt+drag), not the text between them.
    block: bool,
    /// The find bar's matches, highlighted while it's open.
    find: Option<Find>,
    /// Counts the searches: one that a newer one overtook stops.
    finding: u64,
    /// Someone sees the tab: else its frames come seldom (`frames`).
    seen: bool,
    /// The link under the pointer while Ctrl is held: underlined, opened by a click.
    hover: Option<(Cell, Cell)>,
    /// Some(moved) while the left button is selecting.
    drag: Option<bool>,
    /// A double (false) or triple (true) click's word or line: dragging on selects whole words
    /// or lines from it.
    unit: Option<(bool, (Cell, Cell))>,
    /// What the UI has: rows, meta (None = send everything again) and images.
    sent: Vec<Vec<Run>>,
    meta: Option<Meta>,
    images: HashSet<[u8; 32]>,
    /// While shared, what the Co-op viewers have, when it isn't what the window has: their frames
    /// leave out this side's selection. None: they get the window's very bytes.
    theirs: Option<Sent>,
    /// The selection the Co-op sink last heard of (`MSG_SELECTION`); None: not told yet.
    told: Option<Option<Picked>>,
    /// Highlight spans of the rows on screen, by row, with the row's change number: a row that
    /// didn't change isn't matched again (the frame builder visits every row on every frame).
    highlighted: HashMap<StableRowIndex, (wezterm_surface::SequenceNo, Vec<Span>)>,
    /// When output last arrived (automation waits for it to go quiet).
    last_output: std::time::Instant,
    log: Option<Log>,
    /// Terminal Co-op (coop.rs): a second place the frames go, while the tab is shared.
    share: Option<UnboundedSender<Vec<u8>>>,
    /// The oldest row shown since the tab was shared, on the main and the alternate screen (their
    /// rows are numbered apart): a viewer copies nothing above it (`pick`).
    // ponytail: one low mark per screen, so after a jump far up, the rows passed over count too.
    shown_from: [Option<StableRowIndex>; 2],
}

/// `%41` → `A`: a `file://` path's segments as the shell wrote them.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A tab's output as plain text in the logs folder (Settings > Terminal > Logging). Lines are
/// written once finished (the cursor has left them), as the terminal shows them: colours,
/// cursor moves, backspaces and redrawn progress bars never reach the file. Full-screen
/// programs (the alternate screen) aren't logged. A thread writes, off the terminal's lock.
struct Log {
    tx: std::sync::mpsc::Sender<String>,
    /// The next stable row to write.
    next: StableRowIndex,
    /// What was written for the lines still on screen, by their first row: one the cursor comes back to is written
    /// again only if it changed (a clear, a multi-line progress display), never twice the same.
    written: std::collections::BTreeMap<StableRowIndex, String>,
    /// The person's own patterns for what to leave out (`LogTo::leave_out`).
    leave_out: Arc<Vec<regex::Regex>>,
    /// The last row written was inside a private key's block (`redact`).
    in_key: bool,
}

impl Log {
    fn new(tx: std::sync::mpsc::Sender<String>) -> Self {
        Self { tx, next: 0, written: Default::default(), leave_out: Default::default(), in_key: false }
    }
}

/// Where and how a log is written (Settings > Terminal > Logging, and the session's own file).
#[derive(Clone, Default)]
pub struct LogTo {
    /// Seal it with the data key.
    pub encrypt: bool,
    /// The file, with `{date}`, `{time}`, `{session}`, `{host}` and `{folder}` filled in
    /// (`log_path`); "" a new file per tab in the logs folder, named after the time and session.
    pub path: String,
    /// A file that's already there is added to; else it's started again.
    pub append: bool,
    /// The person's own patterns for what a log leaves out, compiled (`Settings::log_leave_out`).
    pub leave_out: Arc<Vec<regex::Regex>>,
}

/// The file a log's `template` names for `session` at `now`: `{date}` (2026-12-20), `{time}`
/// (17-10-30), `{session}`, `{host}` and `{folder}` (the session's, its levels as folders) are
/// filled in, every name is made one a file can have, `..` is dropped, and a path that isn't
/// absolute is in the logs folder.
fn log_path(template: &str, session: &Session, now: chrono::DateTime<chrono::Local>) -> std::path::PathBuf {
    use std::path::Component;
    let host = match &session.kind {
        Kind::Ssh(s) => s.target.host.clone(),
        Kind::Rdp { host, .. } | Kind::Telnet { host, .. } | Kind::Winrm { host, .. } | Kind::Vnc { host, .. } | Kind::Kvm { host, .. } => host.clone(),
        Kind::Shell { .. } | Kind::Serial { .. } | Kind::Agent { .. } | Kind::Browser { .. } | Kind::File { .. } => "local".into(),
        // A Files tab has no terminal, so it never writes a log.
        Kind::Files { .. } => unreachable!("a Files tab has no log"),
        // A container's shell or logs: named after the server it runs on, else this computer.
        Kind::Containers { via, .. } => via.as_ref().map_or_else(|| "local".into(), |v| v.target.host.clone()),
    };
    // A value never adds a level, but the folder's own.
    let one = |s: &str| crate::clean::file_name(s);
    let folder = session.folder.split('/').filter(|p| !p.trim().is_empty()).map(one).collect::<Vec<_>>().join("/");
    let filled = template
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H-%M-%S").to_string())
        .replace("{session}", &one(&session.name))
        .replace("{host}", &one(&host))
        .replace("{folder}", &folder);
    let mut path = std::path::PathBuf::new();
    for c in crate::paths::expand(&filled).components() {
        match c {
            Component::Normal(n) => path.push(one(&n.to_string_lossy())),
            Component::ParentDir | Component::CurDir => {}
            c => path.push(c),
        }
    }
    if path.is_absolute() { path } else { logs_dir().join(path) }
}

/// A named log file while a tab writes it: no second tab gets the same one (their lines would
/// mix, and an encrypted log wouldn't open past the mix). Let go when the writer finishes.
struct Held(std::path::PathBuf);

static HELD: Mutex<Option<HashSet<std::path::PathBuf>>> = Mutex::new(None);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(set) = HELD.lock().unwrap().as_mut() {
            set.remove(&self.0);
        }
    }
}

/// `path` for one tab alone, `.xtm` after it when `sealed`: the file itself, or while another tab
/// writes it `name (2).ext`, `name (3).ext`… None in xtermium's own data folder outside the logs
/// folder (a log started again there would wipe what xtermium keeps).
fn hold(path: &std::path::Path, sealed: bool) -> Option<(std::path::PathBuf, Held)> {
    // Windows and macOS name files whatever their case.
    let key = |p: &std::path::Path| std::path::PathBuf::from(if cfg!(any(windows, target_os = "macos")) { p.to_string_lossy().to_lowercase() } else { p.to_string_lossy().into_owned() });
    // The base folder's too: it has the other profiles and the list of them.
    if [crate::config::dir(), crate::config::base()].iter().any(|d| key(path).starts_with(key(d))) && !key(path).starts_with(key(&logs_dir())) {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut held = HELD.lock().unwrap();
    let set = held.get_or_insert_default();
    (1..100).find_map(|n| {
        let name = if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") };
        let p = path.with_file_name(name + if sealed { ".xtm" } else { "" });
        set.insert(key(&p)).then(|| (p.clone(), Held(key(&p))))
    })
}

/// An encrypted log that's added to: how many whole pieces it holds, and where they end (a piece
/// cut short by a crash is written over). None if it isn't an encrypted log.
fn pieces(file: &mut (impl Read + std::io::Seek)) -> std::io::Result<Option<(u64, u64)>> {
    use std::io::SeekFrom;
    let end = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    let mut magic = [0u8; 4];
    if end < 4 || file.read_exact(&mut magic).is_err() || &magic != SEALED_LOG {
        return Ok(None);
    }
    let (mut n, mut at) = (0u64, 4u64);
    let mut len = [0u8; 4];
    while at + 4 <= end {
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut len)?;
        let next = at + 4 + u32::from_le_bytes(len) as u64;
        if next > end {
            break;
        }
        (n, at) = (n + 1, next);
    }
    Ok(Some((n, at)))
}

/// In the data folder.
pub fn logs_dir() -> std::path::PathBuf {
    crate::config::dir().join("logs")
}

/// Where a session connects, for the log's first line.
fn target(k: &Kind) -> String {
    match k {
        Kind::Ssh(s) => s.target.label(),
        Kind::Shell { program, .. } if program.is_empty() => "local shell".into(),
        Kind::Shell { program, .. } => program.here().into(),
        Kind::Serial { port, baud } => format!("{port} at {baud} baud"),
        Kind::Rdp { host, .. } => host.clone(),
        Kind::Browser { url, .. } => url.clone(),
        Kind::File { path, .. } => path.clone(),
        Kind::Files { target, .. } => format!("files {}", target.label()),
        Kind::Containers { engine, pin, .. } => format!("{engine:?} {}", pin.as_ref().map_or("", |p| p.name.split('@').next().unwrap_or_default())).trim().to_lowercase(),
        Kind::Telnet { host, port } => format!("telnet {host}:{port}"),
        Kind::Winrm { host, port, .. } => format!("winrm {host}:{port}"),
        Kind::Vnc { host, port, .. } => format!("vnc {host}:{port}"),
        Kind::Kvm { host, port, .. } => format!("kvm {host}:{port}"),
        Kind::Agent { tool, args, mode, effort, model, resume, .. } => Kind::agent_command(tool, args, mode, effort, model, resume),
    }
}

/// In the data folder: pictures of tabs (the tab menu's "Take a screenshot").
pub fn shots_dir() -> std::path::PathBuf {
    crate::config::dir().join("screenshots")
}

/// A new file in `dir`, `<local date and time> <name><ext>`, not overwriting one.
pub fn new_file(dir: &std::path::Path, name: &str, ext: &str) -> Option<(std::path::PathBuf, std::io::BufWriter<std::fs::File>)> {
    std::fs::create_dir_all(dir).ok()?;
    let now = chrono::Local::now();
    let name = crate::clean::file_name(&format!("{} {}", now.format("%Y-%m-%d %H-%M-%S"), name));
    let path = (1..100)
        .map(|n| dir.join(if n == 1 { format!("{name}{ext}") } else { format!("{name} ({n}){ext}") }))
        .find(|p| !p.exists())?;
    let file = std::io::BufWriter::with_capacity(1 << 16, std::fs::File::create(&path).ok()?);
    Some((path, file))
}

/// An encrypted log starts with this; then pieces, each its length (u32, little-endian) and
/// `vault::seal` of the text under the name `log <n>`, n counting from 0 (pieces can't be reordered).
const SEALED_LOG: &[u8; 4] = b"XTML";
/// What an encrypted screenshot is sealed as.
pub const SHOT: &str = "screenshot";

/// One more piece of an encrypted log: what's held so far, sealed.
fn seal_piece(file: &mut impl Write, key: &[u8; 32], held: &mut Vec<u8>, n: &mut u64) -> std::io::Result<()> {
    if !held.is_empty() {
        let sealed = crate::vault::seal(key, &format!("log {n}"), held);
        file.write_all(&(sealed.len() as u32).to_le_bytes())?;
        file.write_all(&sealed)?;
        held.clear();
        *n += 1;
    }
    file.flush()
}

/// An encrypted log or screenshot (`.xtm` in the logs and screenshots folders) as it was before
/// sealing. A log cut short (a crash) gives the pieces that are whole. `keys`: the data key and the ones
/// before it (`config::keys`); a log added to after the key changed has pieces under each.
pub fn unsealed(keys: &[crate::vault::Key], data: &[u8]) -> Result<Vec<u8>, String> {
    let open = |name: &str, sealed: &[u8]| {
        keys.iter()
            .find_map(|k| crate::vault::open(k, name, sealed).ok())
            .ok_or_else(|| "wrong key or damaged data".to_string())
    };
    let Some(mut rest) = data.strip_prefix(SEALED_LOG) else {
        return open(SHOT, data);
    };
    let mut out = vec![];
    for n in 0u64.. {
        let Some((len, after)) = rest.split_first_chunk::<4>() else { break };
        let len = u32::from_le_bytes(*len) as usize;
        if after.len() < len {
            break;
        }
        out.extend(open(&format!("log {n}"), &after[..len])?);
        rest = &after[len..];
    }
    Ok(out)
}

/// What a log leaves out, one pattern per line: where a pattern has a group, only the group is
/// left out and the words around it stay. A hidden password never shows, so it's never written;
/// these are for what a terminal does show. The shapes follow gitleaks' rule set.
/// ponytail: known shapes only; a secret with no shape (a password in a config file's middle)
/// needs the person's own pattern (Settings > Terminal > Logging).
const SECRETS: &[&str] = &[
    // What's typed after a prompt that echoes (some switches, a typo'd `mysql -p`).
    r"(?i:\b(?:password|passphrase|passcode)\b[^:]{0,60}:[ \t]*)(\S.*)",
    // `DB_PASSWORD=…`, `--token=…`, `api_key="…"`: what `env` and config files print.
    r#"(?i:\b[\w-]*(?:password|passwd|secret|token|api_?key|access_?key)\w*=["']?)([^\s"']{6,})"#,
    // `Authorization: Bearer …`, as a header or in JSON.
    r#"(?i:\bauthorization\b["']?\s*[:=]\s*["']?(?:(?:bearer|basic|token|digest)\s+)?)([^\s"']+)"#,
    // The password in `scheme://user:password@host`.
    r"[A-Za-z][A-Za-z0-9+.-]*://[^/\s:@]+:([^@\s/]+)@",
    // Tokens that say what they are: AWS, GitHub, GitLab, Slack, Stripe, Google, OpenAI and
    // Anthropic, npm.
    r"\b(?:AKIA|ASIA|ABIA|ACCA)[A-Z2-7]{16}\b",
    r"\bgh[pousr]_[A-Za-z0-9]{36,}",
    r"\bgithub_pat_[A-Za-z0-9_]{22,}",
    r"\bglpat-[A-Za-z0-9_-]{20,}",
    r"\bxox[abeprs]-[A-Za-z0-9-]{10,}",
    r"\b[sr]k_(?:live|test)_[A-Za-z0-9]{16,}",
    r"\bAIza[A-Za-z0-9_-]{35}",
    r"\bsk-(?:(?:ant|proj|svcacct|admin)-[A-Za-z0-9_-]{20,}|[A-Za-z0-9]{32,})",
    r"\bnpm_[A-Za-z0-9]{36}",
    // A private key written on one line, its newlines as `\n`, spaces or gone.
    r"PRIVATE KEY(?: BLOCK)?-----((?:\\[rn]| )*[A-Za-z0-9+/=]{16,}(?:\\[rn]|[A-Za-z0-9+/= ])*)",
    // A signed web token (JWT).
    r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
    // A password's hash as `/etc/shadow` and htpasswd keep it (md5, bcrypt, sha, yescrypt, argon2).
    r"\$(?:1|2[aby]|5|6|7|y|argon2(?:id|i|d))\$[A-Za-z0-9./$=,+-]{20,}",
];

/// Every match of `re` in `row` becomes `[left out]`: its first group where it has one.
fn leave_out(row: &mut String, re: &regex::Regex) {
    let new = re.replace_all(row, |c: &regex::Captures| {
        let all = c.get(0).unwrap();
        let part = c.iter().skip(1).flatten().next().unwrap_or(all);
        if part.is_empty() {
            return all.as_str().to_string();
        }
        format!("{}[left out]{}", &row[all.start()..part.start()], &row[part.end()..all.end()])
    });
    if let std::borrow::Cow::Owned(new) = new {
        *row = new;
    }
}

/// Takes the secrets out of a row on its way to a log: the rows of a private key's block
/// (`in_key` holds whether the last row was inside one), the built-in shapes (`SECRETS`) and the
/// person's `own` patterns.
/// ponytail: a block is followed row by row, so a lone BEGIN line (a `grep`) can cost the plain
/// one-word rows right after it.
fn redact(row: &mut String, in_key: &mut bool, own: &[regex::Regex]) {
    static BUILT_IN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(&SECRETS.join("|")).unwrap());
    let body = row.trim_end();
    if *in_key {
        let header = body.split_once(": ").is_some_and(|(k, _)| k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        if body.starts_with("-----END") || !(header || body.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))) {
            *in_key = false;
        } else {
            if !body.is_empty() {
                row.replace_range(..body.len(), "[left out]");
            }
            return;
        }
    }
    if body.contains("-----BEGIN ") && body.contains("PRIVATE KEY") {
        // The rest of the line is still looked at: a wrapped line can hold much more than the
        // header.
        *in_key = true;
    }
    leave_out(row, &BUILT_IN);
    for re in own {
        leave_out(row, re);
    }
}

/// How many rows of a wrapped line a log waits for, to look at them as one.
/// ponytail: a longer line is written in pieces, and a secret across such a cut is missed.
const LOG_LINE_ROWS: StableRowIndex = 500;

/// Whether `row`'s text goes on in the next one.
fn wrapped(screen: &wezterm_term::Screen, row: StableRowIndex) -> bool {
    screen.stable_row_to_phys(row).is_some_and(|p| screen.lines_in_phys_range(p..p + 1)[0].last_cell_was_wrapped())
}

/// The first row of the wrapped line `row` is part of, at most `LOG_LINE_ROWS` back.
fn line_start(screen: &wezterm_term::Screen, row: StableRowIndex) -> StableRowIndex {
    let mut a = row;
    while row - a < LOG_LINE_ROWS && wrapped(screen, a - 1) {
        a -= 1;
    }
    a
}

/// `text` with what a log would leave out left out (`redact`), line by line.
pub fn redacted(text: &str) -> String {
    let mut in_key = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let mut row = line.to_string();
        redact(&mut row, &mut in_key, &[]);
        out.push_str(&row);
    }
    out
}

/// The first line of `text`, from 1, that holds what a log would leave out (`redact`).
pub fn secret_line(text: &str) -> Option<usize> {
    let mut in_key = false;
    text.lines().position(|line| {
        let mut row = line.to_string();
        redact(&mut row, &mut in_key, &[]);
        in_key || row != line
    }).map(|i| i + 1)
}

/// A thread writing what's sent to `file`, off the terminal's lock. It flushes when things go
/// quiet, and finishes the file once every sender is gone. With a `key` the text is sealed,
/// a piece each quiet moment or 64 KB; while xtermium is sealed that key doesn't open, and the pieces
/// wait in memory (`Late`).
fn writer(
    mut file: std::io::BufWriter<std::fs::File>,
    key: Option<crate::shield::Shielded>,
    mut n: u64,
    held: Option<Held>,
) -> std::sync::mpsc::Sender<String> {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        // The file is this thread's until its last piece is written.
        let _held = held;
        use std::sync::mpsc::RecvTimeoutError;
        let moment = std::time::Duration::from_millis(500);
        let (mut held, mut late) = (vec![], Late::default());
        loop {
            match (rx.recv_timeout(moment), &key) {
                (Ok(text), None) => {
                    if file.write_all(text.as_bytes()).is_err() {
                        return;
                    }
                }
                (Ok(text), Some(key)) => {
                    held.extend_from_slice(text.as_bytes());
                    if held.len() >= 1 << 16 && late.write(&mut file, key, &mut held, &mut n).is_err() {
                        return;
                    }
                }
                // Quiet for a moment: what's written so far reaches the disk.
                (Err(RecvTimeoutError::Timeout), None) => {
                    let _ = file.flush();
                }
                (Err(RecvTimeoutError::Timeout), Some(key)) => {
                    let _ = late.write(&mut file, key, &mut held, &mut n);
                }
                (Err(RecvTimeoutError::Disconnected), None) => {
                    let _ = file.flush();
                    return;
                }
                (Err(RecvTimeoutError::Disconnected), Some(key)) => {
                    // The tab is gone; what it printed while xtermium was sealed still goes to its log.
                    while late.write(&mut file, key, &mut held, &mut n).is_ok() && late.any() {
                        std::thread::sleep(moment);
                    }
                    return;
                }
            }
        }
    });
    tx
}

/// Pieces of an encrypted log that wait for its key, encrypted under the block that stays (shield.rs). They are
/// lost if xtermium ends while it's sealed.
#[derive(Default)]
struct Late {
    /// Each with how long its text is, and all of them.
    pieces: std::collections::VecDeque<(usize, crate::shield::Shielded)>,
    bytes: usize,
    dropped: bool,
}

impl Late {
    /// Of a tab's text; past it the oldest goes.
    const MOST: usize = 16 << 20;

    fn any(&self) -> bool {
        !self.pieces.is_empty()
    }

    /// Writes `held`, and what waited before it; or has it wait, while `key` doesn't open.
    fn write(
        &mut self,
        file: &mut std::io::BufWriter<std::fs::File>,
        key: &crate::shield::Shielded,
        held: &mut Vec<u8>,
        n: &mut u64,
    ) -> std::io::Result<()> {
        let Some(key) = key.open_key() else {
            if !held.is_empty() {
                self.pieces.push_back((held.len(), crate::shield::Shielded::lasting(held)));
                self.bytes += held.len();
                held.clear();
            }
            while self.bytes > Self::MOST {
                self.bytes -= self.pieces.pop_front().map_or(self.bytes, |(len, _)| len);
                self.dropped = true;
            }
            return Ok(());
        };
        if std::mem::take(&mut self.dropped) {
            let mut note = b"\n[xtermium was sealed; some of the output isn't here]\n".to_vec();
            seal_piece(file, &key, &mut note, n)?;
        }
        while let Some((_, piece)) = self.pieces.front() {
            if let Some(text) = piece.open() {
                seal_piece(file, &key, &mut text.to_vec(), n)?;
            }
            self.pieces.pop_front();
        }
        self.bytes = 0;
        seal_piece(file, &key, held, n)
    }
}

impl Log {
    /// A new file `<local date and time> <session>.log.txt`, or the one `to.path` names, started
    /// again or added to; `.xtm` after it when encrypted, which needs the data key. None if it
    /// can't be made (or is to be added to and isn't a log of the same kind).
    fn open(session: &Session, to: &LogTo) -> Option<Self> {
        use std::io::Seek;
        let key = if to.encrypt { Some(crate::config::shielded_key()?) } else { None };
        let now = chrono::Local::now();
        let (mut pieces_before, mut held) = (0, None);
        let mut file = if to.path.trim().is_empty() {
            new_file(&logs_dir(), &session.name, if to.encrypt { ".log.txt.xtm" } else { ".log.txt" })?.1.into_inner().ok()?
        } else {
            let (path, mine) = hold(&log_path(to.path.trim(), session, now), to.encrypt)?;
            held = Some(mine);
            std::fs::create_dir_all(path.parent()?).ok()?;
            let mut file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(!to.append).open(&path).ok()?;
            let end = file.seek(std::io::SeekFrom::End(0)).ok()?;
            if end > 0 && to.encrypt {
                let (n, at) = pieces(&mut file).ok()??;
                file.set_len(at).ok()?;
                file.seek(std::io::SeekFrom::Start(at)).ok()?;
                pieces_before = n;
            } else if end > 0 {
                file.write_all(b"\n").ok()?;
            }
            file
        };
        if key.is_some() && file.stream_position().ok()? == 0 {
            file.write_all(SEALED_LOG).ok()?;
        }
        let when = now.format("%Y-%m-%d %H:%M:%S (UTC%:z)");
        let tx = writer(std::io::BufWriter::with_capacity(1 << 16, file), key, pieces_before, held);
        // A custom shell's or agent's command line can carry a key: left out as in the rows.
        let mut head = format!("xtermium log of {} ({}), started {when}", session.name, target(&session.kind));
        redact(&mut head, &mut false, &to.leave_out);
        tx.send(head + "\n\n").ok()?;
        Some(Log { leave_out: to.leave_out.clone(), ..Log::new(tx) })
    }
}

impl Inner {
    /// Shows the `hits` of a search `of` that: moves `step` matches (negative: older, up) and scrolls
    /// the current one into view. Returns the number of matches and the current one's position
    /// (1-based, 0 if none).
    fn show_hits(&mut self, hits: Vec<(Cell, Cell)>, of: Sought, step: i32) -> (usize, usize) {
        let i = self;
        if hits.is_empty() {
            i.find = Some(Find { hits, current: None, of });
            return (0, 0);
        }
        let (cols, rows) = i.size;
        let total = i.term.screen().scrollback_rows();
        // Keep the current match if it's still there; else start from the bottom of the view.
        let before = i.find.as_ref().and_then(|f| f.current.map(|c| f.hits[c]));
        let bottom = i.term.screen().phys_to_stable_row_index(total.saturating_sub(i.scroll + 1));
        let mut current = match before.and_then(|b| hits.iter().position(|h| h.0 >= b.0)) {
            Some(c) => c,
            None => hits.iter().rposition(|h| h.0.0 <= bottom).unwrap_or(hits.len() - 1),
        };
        current = (current as i64 + step as i64).rem_euclid(hits.len() as i64) as usize;
        // Scroll so the match shows, a third of the way down, if it's off screen.
        if cols > 0
            && let Some(phys) = i.term.screen().stable_row_to_phys(hits[current].0.0)
        {
            let top = total.saturating_sub(rows + i.scroll);
            if phys < top || phys >= top + rows {
                let start = phys.saturating_sub(rows / 3);
                i.scroll = total.saturating_sub(rows).saturating_sub(start);
            }
        }
        let n = hits.len();
        i.find = Some(Find { hits, current: Some(current), of });
        (n, current + 1)
    }

    /// The session starts again in the same terminal: what it showed stays above. Modes the old
    /// session may have left on are undone (full-screen program, mouse reporting, hidden cursor,
    /// scroll region, bracketed paste, application keys), a line marks the reconnect, and the
    /// terminal's answers go to the new connection.
    fn reconnecting(&mut self, tx: UnboundedSender<Ctl>) {
        *self.writer.lock().unwrap() = tx;
        // Leaving the alternate screen restores the saved cursor, and resetting the scroll region
        // homes it: only the first when it's on, the second between save and restore, or the
        // cursor jumps up and the new session overwrites the old output.
        if self.term.is_alt_screen_active() {
            self.term.advance_bytes("\x1b[?1049l");
        }
        let when = chrono::Local::now().format("%H:%M:%S");
        self.term.advance_bytes(format!(
            "\x1b[0m\x1b7\x1b[r\x1b8\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1015l\x1b[?2004l\x1b[?1l\x1b>\
             \r\n\x1b[2m── reconnecting at {when} ──\x1b[0m\r\n"
        ));
    }

    /// Writes the lines finished since the last call, a wrapped one as the one line it is, so
    /// that `redact` sees a secret whole; `all` writes the rest too (the session
    /// ended or the tab closed).
    fn log_lines(&mut self, all: bool) {
        let Some(log) = &mut self.log else { return };
        if self.term.is_alt_screen_active() {
            return;
        }
        let screen = self.term.screen();
        let top = screen.visible_row_to_stable_row(0);
        let cursor = screen.visible_row_to_stable_row(self.term.cursor_pos().y);
        // Where the line at the top of the screen begins, which may be above it.
        let head = line_start(screen, top);
        // The cursor went back up (a clear, a redraw): the screen's rows are looked at again as
        // they're finished, and written again where they changed.
        if cursor < log.next {
            log.next = head;
        }
        log.written.retain(|r, _| *r >= head);
        let total = screen.scrollback_rows();
        let end = if all {
            screen.phys_to_stable_row_index(total)
        } else {
            // A line that has wrapped onto the cursor's row isn't finished yet.
            let start = line_start(screen, cursor);
            if wrapped(screen, start - 1) { cursor } else { start }
        };
        if end <= log.next {
            return;
        }
        let mut text = String::new();
        let first = screen.phys_to_stable_row_index(0);
        if log.next < first {
            text.push_str(&format!("[… {} lines scrolled away before they could be saved]\n", first - log.next));
            log.next = first;
        }
        let Some(from) = screen.stable_row_to_phys(log.next) else { return };
        let to = (from + (end - log.next) as usize).min(total);
        let (mut line_text, mut start) = (String::new(), log.next);
        for (row, line) in (log.next..).zip(screen.lines_in_phys_range(from..to)) {
            if line_text.is_empty() {
                start = row;
            }
            if line.last_cell_was_wrapped() {
                line_text.push_str(&line.as_str());
                if row + 1 < end {
                    continue;
                }
            } else {
                line_text.push_str(line.as_str().trim_end());
                line_text.push('\n');
            }
            let mut whole = std::mem::take(&mut line_text);
            redact(&mut whole, &mut log.in_key, &log.leave_out);
            if start >= head {
                // Unchanged, or wiped by a clear: nothing new to write.
                let before = log.written.insert(start, whole.clone());
                if before.as_ref() == Some(&whole) || (before.is_some() && whole == "\n") {
                    continue;
                }
            }
            text.push_str(&whole);
        }
        if all {
            // The screen's empty rows below the last output.
            text.truncate(text.trim_end().len());
            text.push('\n');
        }
        log.next = end;
        if !text.is_empty() {
            let _ = log.tx.send(text);
        }
    }
}

/// The find bar's way to a tab's terminal: it holds the terminal for a slice of rows at a time, so
/// output, typing and the other tabs go on during a long search.
pub struct Finder {
    inner: Arc<Mutex<Inner>>,
    notify: Arc<Notify>,
}

impl Finder {
    /// Searches for `query` again unless nothing changed since, then moves `step` matches
    /// (`Inner::show_hits`). An empty query clears. None: a newer search took over.
    pub fn find(&self, query: &str, case: bool, step: i32) -> Option<(usize, usize)> {
        let (turn, of, mut row, end) = {
            let mut i = self.inner.lock().unwrap();
            i.finding += 1;
            if query.is_empty() {
                i.find = None;
                self.notify.notify_one();
                return Some((0, 0));
            }
            let of = (query.to_string(), case, i.term.current_seqno());
            if let Some(hits) = i.find.as_ref().filter(|f| f.of == of).map(|f| f.hits.clone()) {
                let r = i.show_hits(hits, of, step);
                self.notify.notify_one();
                return Some(r);
            }
            let s = i.term.screen();
            (i.finding, of, s.phys_to_stable_row_index(0), s.phys_to_stable_row_index(s.scrollback_rows()))
        };
        let mut search = Search::new(query, case);
        loop {
            let lines = {
                let i = self.inner.lock().unwrap();
                if i.finding != turn || i.closed {
                    return None;
                }
                let s = i.term.screen();
                let first = s.phys_to_stable_row_index(0);
                let last = s.phys_to_stable_row_index(s.scrollback_rows()).min(end);
                if row < first {
                    // Rolled out of the scrollback meanwhile.
                    search.text.clear();
                    search.cells.clear();
                    row = first;
                }
                if row >= last {
                    break;
                }
                let from = (row - first) as usize;
                s.lines_in_phys_range(from..(from + Search::SLICE).min((last - first) as usize))
            };
            search.add(row, &lines);
            row += lines.len() as StableRowIndex;
        }
        search.flush();
        let mut i = self.inner.lock().unwrap();
        if i.finding != turn {
            return None;
        }
        let r = i.show_hits(search.hits.into(), of, step);
        self.notify.notify_one();
        Some(r)
    }
}

pub struct Tab {
    pub session: Session,
    inner: Arc<Mutex<Inner>>,
    tx: UnboundedSender<Ctl>,
    notify: Arc<Notify>,
    /// The tab came on screen: the wait between a hidden one's frames ends (`frames`).
    shown: Arc<Notify>,
    /// Where frames go: the window showing the tab (it can move to another, `attach`).
    out: Arc<Mutex<Channel>>,
    prompt: Prompter,
    /// The SFTP panel, once opened.
    pub files: Option<crate::files::Browser>,
    /// What the SSH connection negotiated, and its round trip (the status bar).
    link: Arc<Mutex<ssh::Link>>,
    /// When the session last started (opened or restarted).
    since: std::time::SystemTime,
}

/// The status bar's facts about a terminal tab.
#[derive(Serialize)]
pub struct Info {
    /// Seconds since the Unix epoch.
    since: u64,
    alive: bool,
    cols: usize,
    rows: usize,
    /// SSH tabs: cipher, key exchange, host key, compression, round trip.
    link: Option<ssh::Link>,
}

fn new_term(look: &Look, tx: Writer) -> Terminal {
    Terminal::new(
        TerminalSize::default(),
        Arc::new(TermConfig(look.palette.clone(), look.scrollback)),
        "xtermium",
        env!("CARGO_PKG_VERSION"),
        Box::new(ChanWriter(tx)),
    )
}

/// System clipboard, kept open: on X11 the copied text lives only as long as its owner.
pub fn clipboard<R>(f: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>) -> Option<R> {
    static CB: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut cb = CB.lock().unwrap();
    if cb.is_none() {
        *cb = arboard::Clipboard::new().ok();
    }
    f(cb.as_mut()?).ok()
}

impl Inner {
    /// A fresh terminal, not yet sized.
    fn new(look: Look, writer: Writer, log: Option<Log>) -> Self {
        let term = new_term(&look, writer.clone());
        Self {
            log,
            term,
            writer,
            generation: 0,
            alive: true,
            ended: false,
            lost: false,
            refused: false,
            run_from: 0,
            find: None,
            finding: 0,
            seen: true,
            hover: None,
            closed: false,
            look,
            size: (0, 0),
            cell: (1.0, 1.0),
            scroll: 0,
            sel: None,
            block: false,
            drag: None,
            unit: None,
            sent: vec![],
            meta: None,
            images: HashSet::new(),
            theirs: None,
            told: None,
            highlighted: HashMap::new(),
            last_output: std::time::Instant::now(),
            share: None,
            shown_from: [None; 2],
        }
    }
}

impl Inner {
    /// A run of the program starts here: what it prints begins at the cursor's row (`stopped` reads from it).
    fn begin_run(&mut self) {
        self.run_from = self.term.screen().visible_row_to_stable_row(self.term.cursor_pos().y);
    }

    /// The tab's program ended, well or with `r`'s error: says why and what keys there are (Return,
    /// Esc, Backspace and Ctrl+C are the UI's, R is `Tab::key`'s, O the UI's: opening a pinned
    /// container's place). A pinned container whose program ended tells in its own words
    /// (`containers::ending`): one that isn't there, or logs that ended.
    fn stopped(&mut self, r: anyhow::Result<()>, pin: Option<&crate::containers::Pinned>) {
        let failed = r.is_err();
        let code = r.as_ref().err().and_then(|e| e.downcast_ref::<Exited>().map(|x| x.0).or_else(|| e.downcast_ref::<ssh::Ended>().map(|x| x.code)));
        let mut ended = r.is_ok();
        let lost = r.as_ref().err().is_some_and(|e| e.is::<ssh::Lost>());
        let mut refused = r.as_ref().err().is_some_and(ssh::refused);
        let mut why = match r {
            Ok(()) => String::new(),
            Err(e) => format!("\r\n\x1b[31m{e:#}\x1b[0m"),
        };
        if let Some(pin) = pin {
            // Only what this run printed counts (the screen keeps an earlier attempt's), and its exit code if known.
            let screen = self.term.screen();
            let start = screen.stable_row_to_phys(self.run_from).unwrap_or(0);
            let e = crate::containers::ending(pin, failed, code, &rows_text(screen, start, 20));
            if !e.said.is_empty() {
                why = format!("\r\n\x1b[31m{}\x1b[0m", e.said);
                (ended, refused) = (e.ended, e.refused);
            }
        }
        // What is said below is output too: a call waiting for quiet (automation `Wait`) sees it.
        self.last_output = std::time::Instant::now();
        self.ended = ended;
        self.lost = lost;
        self.refused = refused;
        // A full-screen program that never left (the connection dropped): back to the screen with
        // the history, or saving would get only the program's last picture.
        if self.term.is_alt_screen_active() {
            self.term.advance_bytes("\x1b[?1049l");
        }
        // Its scroll region too (one for both screens): below it, the lines that follow would
        // overwrite each other. Saved and restored, as resetting it homes the cursor.
        self.term.advance_bytes("\x1b7\x1b[r\x1b8");
        // The keys are handled by the UI (Return, Esc, Backspace, Ctrl+C, S, O) and by key() below (R).
        let place = if pin.is_some() { "\x20   - Press \x1b[1mO\x1b[0m to open the place\r\n" } else { "" };
        self.term.advance_bytes(format!(
            "{why}\r\n\r\n\x1b[31mSession stopped\x1b[0m\r\n\
             \x20   - Press \x1b[35m<Return>\x1b[0m, \x1b[35m<Esc>\x1b[0m, \x1b[35m<Backspace>\x1b[0m or \x1b[35m<Ctrl+C>\x1b[0m to exit tab\r\n\
             \x20   - Press \x1b[1mR\x1b[0m to restart session\r\n{place}\
             \x20   - Press \x1b[1mS\x1b[0m to save terminal output to file\r\n"
        ));
        self.alive = false;
        self.log_lines(true);
    }
}

/// The server a pinned container's session runs on, if it names one.
fn kind_server(kind: &Kind) -> Option<crate::config::Ssh> {
    match kind {
        Kind::Containers { via, .. } => via.as_deref().cloned(),
        _ => None,
    }
}

/// A program on this computer, behind Windows' console.
fn through_console(kind: &Kind) -> bool {
    cfg!(windows)
        && match kind {
            Kind::Shell { .. } | Kind::Agent { .. } => true,
            Kind::Containers { on, .. } => on.is_empty(),
            _ => false,
        }
}

impl Tab {
    pub fn open(session: Session, look: Look, prompt: Prompter, out: Channel) -> Self {
        let (tx, rx) = unbounded_channel();
        let writer: Writer = Arc::new(Mutex::new(tx.clone()));
        let log = if look.log { Log::open(&session, &look.log_to) } else { None };
        let unlogged = look.log && log.is_none();
        let mut inner = Inner::new(look, writer, log);
        if unlogged {
            // Said where it's seen: nothing else tells that this tab isn't being saved.
            inner.term.advance_bytes("\x1b[2m── logging is on, but the log file couldn't be made: see Settings › Terminal › Logging ──\x1b[0m\r\n");
        }
        if through_console(&session.kind) {
            // Resizing keeps the rows the console keeps: it says where the next output goes by its own.
            inner.term.enable_conpty_quirks();
        }
        inner.begin_run();
        let tab = Self {
            session,
            inner: Arc::new(Mutex::new(inner)),
            tx,
            notify: Arc::new(Notify::new()),
            shown: Arc::new(Notify::new()),
            out: Arc::new(Mutex::new(out)),
            prompt,
            files: None,
            link: Default::default(),
            since: std::time::SystemTime::now(),
        };
        tab.start(rx, 0);
        tauri::async_runtime::spawn(frames(tab.inner.clone(), tab.notify.clone(), tab.shown.clone(), tab.out.clone()));
        tab.notify.notify_one(); // the UI needs the font before it can size the grid
        tab
    }

    fn start(&self, rx: UnboundedReceiver<Ctl>, generation: u64) {
        let feed = {
            let (inner, notify) = (self.inner.clone(), self.notify.clone());
            move |b: &[u8]| {
                let mut i = inner.lock().unwrap();
                if i.generation == generation {
                    i.output(b);
                    i.last_output = std::time::Instant::now();
                    i.log_lines(false);
                }
                drop(i);
                notify.notify_one();
            }
        };
        let done = {
            let (inner, notify) = (self.inner.clone(), self.notify.clone());
            let pin = crate::containers::pin_of(&self.session.kind);
            move |r: anyhow::Result<()>| {
                let mut i = inner.lock().unwrap();
                if i.generation == generation {
                    i.stopped(r, pin.as_ref());
                }
                drop(i);
                notify.notify_one();
            }
        };

        let style_term = self.session.style.term.clone();
        let size = match self.inner.lock().unwrap().size {
            (0, _) | (_, 0) => (80, 24),
            (c, r) => (c as u16, r as u16),
        };
        match self.session.kind.clone() {
            Kind::Ssh(s) => {
                let (prompt, link) = (self.prompt.clone(), self.link.clone());
                tauri::async_runtime::spawn(
                    async move { done(ssh::shell(&s, &style_term, size, &prompt, link, rx, feed).await) },
                );
            }
            Kind::Shell { program, dir } => {
                std::thread::spawn(move || done(run_pty(program.here(), dir.here(), &style_term, size, rx, feed)));
            }
            Kind::Agent { tool, args, dir, mode, effort, ultracode, model, mut mcp_off, mut skills_off, mcp_known, skills_known, env, resume, handoff, prompt } => {
                std::thread::spawn(move || {
                    // On this thread: Codex takes a few seconds to say what it has.
                    let (servers, skills) = crate::agent_mcp::unseen(&tool, dir.here(), mcp_known.as_deref(), skills_known.as_deref());
                    mcp_off.extend(servers);
                    skills_off.extend(skills);
                    let (mut argv, env) = crate::automation::agent_launch(&tool, Kind::agent_argv(&tool, &args, &mode, &effort, &model, &resume), &mcp_off, &skills_off, ultracode, dir.here(), &env, &prompt);
                    let note = match crate::automation::with_handoff(&tool, &handoff, crate::automation::has_own_server(&tool, &mcp_off), &mut argv) {
                        Ok(note) => note,
                        Err(e) => return done(Err(anyhow::anyhow!(e))),
                    };
                    let ended = run_argv(argv, env, dir.here(), &style_term, size, rx, feed);
                    if let Some(f) = note {
                        let _ = std::fs::remove_file(f);
                    }
                    done(ended)
                });
            }
            Kind::Serial { port, baud } => {
                std::thread::spawn(move || done(run_serial(&port, baud, rx, feed)));
            }
            Kind::Telnet { host, port } => {
                std::thread::spawn(move || done(crate::telnet::run(&host, port, &style_term, size, rx, feed)));
            }
            Kind::Winrm { host, port, user, https, insecure, password, .. } => {
                let prompt = self.prompt.clone();
                std::thread::spawn(move || {
                    let argv = winrm_argv(&host, port, &user, https, insecure);
                    if user.is_empty() {
                        return done(run_argv(argv, vec![], "", &style_term, size, rx, feed));
                    }
                    let id = format!("winrm:{user}@{host}:{port}");
                    let (pass, saved) = match winrm_password(&id, &user, &host, password, &prompt) {
                        Ok(p) => p,
                        Err(e) => return done(Err(e)),
                    };
                    let plain = match pass.open() {
                        Ok(p) => p.to_string(),
                        Err(e) => return done(Err(e.into())),
                    };
                    let r = run_argv(
                        argv,
                        vec![(WINRM_PASSWORD.into(), plain)],
                        "",
                        &style_term,
                        size,
                        rx,
                        feed,
                    );
                    // A saved password the host refuses is forgotten: the next try asks again.
                    if saved && r.as_ref().err().and_then(|e| e.downcast_ref::<Exited>()).is_some_and(|e| e.0 == WINRM_REFUSED) {
                        crate::config::forget(&id);
                    }
                    done(r)
                });
            }
            Kind::Rdp { .. } | Kind::Vnc { .. } | Kind::Browser { .. } | Kind::Kvm { .. } | Kind::File { .. } | Kind::Files { .. } => {
                unreachable!("remote desktops are rdp::RdpTab, vnc::VncTab; websites and consoles are web.rs views; a file is the page's own (TextFile.svelte), and so is a Files tab")
            }
            // A pinned container: its shell or its logs, run as the argv of `containers::argv`, here or on the server `via` names.
            // A place has no terminal: the page opens it with `containers_tab`.
            Kind::Containers { pin: None, .. } => unreachable!("a place is the page's own list (containers_tab), not a terminal"),
            // A pinned pod or owner: which pod is ready now is asked first, at every start and every Reconnect, on the same
            // connection that then runs its shell.
            kind @ Kind::Containers { .. } if crate::containers::kube_pin(&kind) => {
                let program = crate::containers::place_of(&kind).map(|(p, _)| p.program[0].clone()).unwrap_or_default();
                match kind_server(&kind) {
                    Some(ssh) => {
                        let (prompt, link) = (self.prompt.clone(), self.link.clone());
                        tauri::async_runtime::spawn(async move {
                            let host = ssh.target.host.clone();
                            let late: ssh::Late = Box::new(move |conn| {
                                Box::pin(async move { crate::containers::resolve(&kind, |w| crate::containers::on_conn(&conn, w, &host)).await.map_err(|e| anyhow::anyhow!(e)) })
                            });
                            let r = ssh::exec_pty_late(&ssh, late, &style_term, size, &prompt, link, rx, feed).await;
                            done(r.map_err(|e| crate::containers::there_ended(e, &program, &ssh.target.host)))
                        });
                    }
                    None => {
                        std::thread::spawn(move || {
                            let runner = crate::containers::Runner::here();
                            let argv = match tauri::async_runtime::block_on(crate::containers::resolve(&kind, |w| runner.go(w))) {
                                Ok(a) => a,
                                Err(e) => return done(Err(anyhow::anyhow!(e))),
                            };
                            let path = std::env::var_os("PATH").unwrap_or_default();
                            if let Err(e) = through_cmd_whole(argv.clone(), &path) {
                                return done(Err(anyhow::anyhow!(e)));
                            }
                            let r = run_argv(argv, vec![], "", &style_term, size, rx, feed);
                            done(r.map_err(|e| crate::containers::here_ended(e, &program)))
                        });
                    }
                }
            }
            kind @ Kind::Containers { .. } => {
                let ran = crate::containers::pinned(&kind);
                let (argv, server, program) = match ran {
                    Ok(r) => r,
                    Err(e) => return done(Err(anyhow::anyhow!(e))),
                };
                match server {
                    Some(ssh) => {
                        let (prompt, link) = (self.prompt.clone(), self.link.clone());
                        tauri::async_runtime::spawn(async move {
                            let r = ssh::exec_pty(&ssh, &argv, &style_term, size, &prompt, link, rx, feed).await;
                            done(r.map_err(|e| crate::containers::there_ended(e, &program, &ssh.target.host)))
                        });
                    }
                    None => {
                        std::thread::spawn(move || {
                            let path = std::env::var_os("PATH").unwrap_or_default();
                            if let Err(e) = through_cmd_whole(argv.clone(), &path) {
                                return done(Err(anyhow::anyhow!(e)));
                            }
                            let r = run_argv(argv, vec![], "", &style_term, size, rx, feed);
                            done(r.map_err(|e| crate::containers::here_ended(e, &program)))
                        });
                    }
                }
            }
        }
    }

    /// Start the session again in this tab, on a fresh terminal.
    fn restart(&mut self) {
        let (tx, rx) = unbounded_channel();
        let generation = {
            let mut i = self.inner.lock().unwrap();
            i.log_lines(true);
            if let Some(log) = &mut i.log {
                let _ = log.tx.send("\n[reconnecting]\n\n".into());
            }
            i.reconnecting(tx.clone());
            i.begin_run();
            i.generation += 1;
            i.alive = true;
            i.ended = false;
            i.lost = false;
            i.refused = false;
            (i.scroll, i.sel, i.drag, i.find, i.hover) = (0, None, None, None, None);
            i.finding += 1;
            i.resend();
            i.generation
        };
        self.tx = tx;
        self.files = None;
        self.since = std::time::SystemTime::now();
        {
            let mut l = self.link.lock().unwrap();
            let ports = l.ports.clone();
            *l = ssh::Link { ports, ..Default::default() };
        }
        self.session.kind.forget_handoff();
        self.start(rx, generation);
        self.notify.notify_one();
    }

    /// Another window shows the tab from now on: it gets everything again, on `out`.
    pub fn attach(&self, out: Channel) {
        *self.out.lock().unwrap() = out;
        let mut i = self.inner.lock().unwrap();
        i.meta = None;
        i.images.clear();
        i.seen = true; // until the new view says otherwise
        drop(i);
        self.notify.notify_one();
        self.shown.notify_one();
    }

    /// The tab's view came on screen, or left it.
    pub fn set_seen(&self, on: bool) {
        self.inner.lock().unwrap().seen = on;
        if on {
            self.shown.notify_one();
        }
    }

    /// Terminal Co-op: from now on the frames go to `sink` as well (None stops it): the window's
    /// bytes, but without the owner's selection (`next_frames`). Setting a sink, and calling this
    /// again for a viewer who joins, sends viewers everything again.
    pub fn share(&self, sink: Option<UnboundedSender<Vec<u8>>>) {
        let mut i = self.inner.lock().unwrap();
        let on = sink.is_some();
        i.set_share(sink);
        drop(i);
        if on {
            self.notify.notify_one();
        }
    }

    /// Starts or stops saving the output (the tab menu). Starting makes a new file, from the
    /// cursor's line on; stopping finishes the file.
    pub fn set_log(&self, on: bool, to: &LogTo) -> Result<(), String> {
        let mut i = self.inner.lock().unwrap();
        if !on {
            i.log_lines(true);
            i.log = None;
        } else if i.log.is_none() {
            let mut log = Log::open(&self.session, to).ok_or("the log file couldn't be made")?;
            log.next = i.term.screen().visible_row_to_stable_row(i.term.cursor_pos().y);
            i.log = Some(log);
        }
        drop(i);
        self.notify.notify_one();
        Ok(())
    }

    /// Settings changed: new colours, font and scrollback apply immediately.
    pub fn set_look(&self, look: Look) {
        let mut i = self.inner.lock().unwrap();
        i.highlighted.clear();
        i.term.set_config(Arc::new(TermConfig(look.palette.clone(), look.scrollback)));
        // The rows may be fewer now: what find knows of them is looked for again.
        i.term.increment_seqno();
        i.look = look;
        i.resend();
        drop(i);
        self.notify.notify_one();
    }

    pub fn is_ssh(&self) -> bool {
        matches!(self.session.kind, Kind::Ssh(_))
    }


    /// An SSH tab's ports opened here (ports.rs).
    pub fn ports(&self) -> Option<Arc<crate::ports::Forwards>> {
        self.is_ssh().then(|| self.link.lock().unwrap().ports.clone())
    }

    /// `stats`: see main.rs `tab_info`.
    pub fn info(&self, stats: Option<u32>) -> Info {
        let i = self.inner.lock().unwrap();
        Info {
            since: self.since.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            alive: i.alive,
            cols: i.size.0,
            rows: i.size.1,
            link: self.is_ssh().then(|| {
                let mut l = self.link.lock().unwrap();
                l.asked = Some(std::time::Instant::now());
                l.watch(stats);
                l.clone()
            }),
        }
    }

    pub fn alive(&self) -> bool {
        self.inner.lock().unwrap().alive
    }

    /// The title the program set (empty if none).
    pub fn title(&self) -> String {
        let t = self.inner.lock().unwrap().term.get_title().to_string();
        if t == "wezterm" { String::new() } else { t }
    }

    /// How long since output last arrived.
    pub fn quiet_for(&self) -> std::time::Duration {
        self.inner.lock().unwrap().last_output.elapsed()
    }

    /// The last `lines` lines (screen and scrollback) as plain text, without trailing blanks.
    pub fn text(&self, lines: usize) -> String {
        rows_text(self.inner.lock().unwrap().term.screen(), 0, lines)
    }

    /// Whether row `row` (`cursor_row`) is still in the scrollback.
    pub fn holds(&self, row: StableRowIndex) -> bool {
        self.inner.lock().unwrap().term.screen().stable_row_to_phys(row).is_some()
    }

    /// Whether a full-screen program (an editor, a pager) has the screen: what is on it isn't a command's output.
    pub fn alt_screen(&self) -> bool {
        self.inner.lock().unwrap().term.is_alt_screen_active()
    }

    /// The cursor's row, as a stable index (it keeps naming the same line as output scrolls):
    /// automation's `run … until` looks for its pattern only in what comes after it.
    pub fn cursor_row(&self) -> StableRowIndex {
        let i = self.inner.lock().unwrap();
        i.term.screen().visible_row_to_stable_row(i.term.cursor_pos().y)
    }

    /// The text from row `from` on (at most the last `max` lines), without trailing blanks.
    pub fn text_from(&self, from: StableRowIndex, max: usize) -> String {
        let i = self.inner.lock().unwrap();
        let screen = i.term.screen();
        // A row that scrolled out of the scrollback: everything there is.
        rows_text(screen, screen.stable_row_to_phys(from).unwrap_or(0), max)
    }

    /// Size in cells, and the cursor (column, row on screen).
    pub fn grid(&self) -> ((usize, usize), (usize, i64)) {
        let i = self.inner.lock().unwrap();
        let c = i.term.cursor_pos();
        (i.size, (c.x, c.y))
    }

    /// Automation: a click on a cell (column and row on screen, from 0), as a Co-op viewer's
    /// (`mouse_remote`): to the program if it takes the mouse, else nothing. A tool's click never
    /// reads or writes the person's clipboard, nor moves their selection.
    pub fn click_cell(&self, col: usize, row: usize, button: u8) {
        let (cw, ch) = self.inner.lock().unwrap().cell;
        let (x, y) = ((col as f32 + 0.5) * cw, (row as f32 + 0.5) * ch);
        for kind in [MouseKind::Move, MouseKind::Down, MouseKind::Up] {
            let m = Mouse { kind, button, x, y, lines: 0, ctrl: false, alt: false, shift: false, clicks: 1 };
            self.mouse_remote(&m, (cw, ch));
        }
    }

    /// The find bar's search, which runs without this tab held.
    pub fn finder(&self) -> Finder {
        Finder { inner: self.inner.clone(), notify: self.notify.clone() }
    }

    pub fn tx(&self) -> &UnboundedSender<Ctl> {
        &self.tx
    }

    /// Type into the terminal (the user's keys, or broadcast from another tab).
    pub fn apply(&self, evs: &[Typed]) {
        let mut i = self.inner.lock().unwrap();
        if !i.alive {
            return;
        }
        i.scroll = 0;
        let console = cfg!(windows) && matches!(self.session.kind, Kind::Shell { .. } | Kind::Agent { .. });
        for e in evs {
            apply(&mut i.term, for_tab(console, e).as_ref().unwrap_or(e));
        }
        drop(i);
        self.notify.notify_one();
    }

    /// Handles local shortcuts (scrollback, copy/paste, reconnect) and returns what to type.
    pub fn key(&mut self, k: &Key) -> Option<Typed> {
        let mut i = self.inner.lock().unwrap();
        if !i.alive && k.key.eq_ignore_ascii_case("r") && !k.ctrl && !k.alt && !k.meta {
            drop(i);
            // It waits until what it connects with is there again.
            if crate::seal::sealed() && crate::seal::needed(&self.session.kind) {
                return None;
            }
            self.restart();
            return None;
        }
        if k.shift && matches!(k.key.as_str(), "PageUp" | "PageDown") {
            let rows = i.size.1;
            let max = i.term.screen().scrollback_rows().saturating_sub(rows);
            i.scroll =
                if k.key == "PageUp" { (i.scroll + rows / 2).min(max) } else { i.scroll.saturating_sub(rows / 2) };
            drop(i);
            self.notify.notify_one();
            return None;
        }
        if k.copies() {
            if let Some(s) = selection_text(&i) {
                clipboard(|c| c.set_text(s));
            }
            return None;
        }
        // Scrolling and copying work in a stopped tab too; nothing is typed or pasted into it.
        if !i.alive {
            return None;
        }
        if k.pastes() {
            return i.look.pasted().map(Typed::Paste);
        }
        keycode(k).map(|code| Typed::Key(code, kmods(k.ctrl, k.alt, k.shift)))
    }

    /// The scroll bar was dragged: `back` rows up from the bottom (0 follows the output).
    pub fn scroll_to(&self, back: usize) {
        self.inner.lock().unwrap().scroll = back; // frame() keeps it inside the scrollback
        self.notify.notify_one();
    }

    pub fn resize(&self, cols: usize, rows: usize, cell: (f32, f32)) {
        let mut i = self.inner.lock().unwrap();
        let (cols, rows) = (cols.max(2), rows.max(1));
        i.cell = cell;
        if (cols, rows) == i.size {
            return;
        }
        i.reshape(cols, rows);
        drop(i);
        let _ = self.tx.send(Ctl::Resize(cols as u16, rows as u16));
        self.notify.notify_one();
    }

    /// A pointer event; Ctrl+click on a link returns its address for the UI to open.
    pub fn mouse(&self, m: &Mouse) -> Option<String> {
        self.pointer(m, None)
    }

    /// A Co-op viewer's pointer event, in pixels of their cells (`theirs`, width and height): it
    /// reaches the program at the same cell as the owner's would, and scrolls, but never selects
    /// (a viewer's selection is their own, see `pick`) nor reads or writes the owner's clipboard.
    pub fn mouse_remote(&self, m: &Mouse, theirs: (f32, f32)) {
        self.pointer(m, Some(theirs));
    }

    /// A Co-op viewer's selection from `a` to `b` (stable row, column; `block`: the rectangle
    /// between them), widened to whole words (`unit` 1) or lines (2) as a double or triple click
    /// widens one, and kept to what was shown since the tab was shared: its ends and its text. This tab's own selection is left alone.
    pub fn pick(&self, a: Cell, b: Cell, block: bool, unit: u8, all: bool) -> ((Cell, Cell), Option<String>) {
        self.inner.lock().unwrap().pick(a, b, block, unit, all)
    }

    /// A Co-op viewer's paste of their own clipboard's text: a paste like the owner's own (one
    /// bracketed paste when the program asked for that, trimmed when Settings › Terminal says so),
    /// into this tab alone.
    pub fn paste(&self, text: &str) {
        let s = self.inner.lock().unwrap().look.strip(text.to_owned());
        self.apply(&[Typed::Paste(s)]);
    }

    fn pointer(&self, m: &Mouse, theirs: Option<(f32, f32)>) -> Option<String> {
        let (link, redraw) = self.inner.lock().unwrap().pointer(m, theirs);
        if redraw {
            self.notify.notify_one();
        }
        link
    }
}

impl Inner {
    /// `Tab::pick`. `all`: for the person's own other computer, which may have all of the history.
    fn pick(&self, a: Cell, b: Cell, block: bool, unit: u8, all: bool) -> ((Cell, Cell), Option<String>) {
        let i = self;
        // (Its own ends when it gets nothing: how far words and lines there reach is not said either.)
        let nothing = ((a, b), None);
        let screen = i.term.screen();
        let total = screen.scrollback_rows();
        // Inside the rows that exist: whatever a viewer sends, the walk over rows stays short.
        let (first, last) = (screen.phys_to_stable_row_index(0), screen.phys_to_stable_row_index(total.max(1) - 1));
        let cols = screen.physical_cols.max(1);
        let fit = |(r, c): Cell| (r.clamp(first, last), c.min(cols - 1));
        let (mut a, mut b) = (fit(a), fit(b));
        if !block {
            if b < a {
                std::mem::swap(&mut a, &mut b);
            }
            match unit {
                1 => (a, b) = (word_at(&i.term, a).0, word_at(&i.term, b).1),
                2 => (a, b) = (line_at(&i.term, a.0).0, line_at(&i.term, b.0).1),
                _ => {}
            }
        }
        // Only what was shown since the tab was shared, however far the range was widened.
        let shown = i.shown_from[i.term.is_alt_screen_active() as usize];
        let Some(from) = (if all { Some(first) } else { shown }) else { return nothing };
        if a.0.max(b.0) < from {
            return nothing;
        }
        for end in [&mut a, &mut b] {
            if end.0 < from {
                *end = (from, if block { end.1 } else { 0 });
            }
        }
        ((a, b), sel_range(Some((a, b)), block).and_then(|r| range_text(&i.term, r)))
    }

    /// `theirs`: a Co-op viewer's cell size, else None. Returns the link a Ctrl+click opens, and
    /// whether the screen needs drawing again.
    fn pointer(&mut self, m: &Mouse, theirs: Option<(f32, f32)>) -> (Option<String>, bool) {
        let remote = theirs.is_some();
        let i = self;
        let (cols, rows) = i.size;
        if cols == 0 {
            return (None, false);
        }
        let (cw, ch) = i.cell;
        let (mx, my) = in_our_cells((m.x, m.y), (cw, ch), theirs);
        let (x, y) = (((mx.max(0.0) / cw) as usize).min(cols - 1), ((my.max(0.0) / ch) as usize).min(rows - 1));
        // Offset inside the cell in pixels (SGR-pixel reports, used by e.g. terminal-browser).
        let (px, py) = ((mx - x as f32 * cw).max(0.0) as isize, (my - y as f32 * ch).max(0.0) as isize);
        let ev = |kind, button| MouseEvent {
            kind,
            x,
            y: y as i64,
            x_pixel_offset: px,
            y_pixel_offset: py,
            button,
            modifiers: kmods(m.ctrl, m.alt, m.shift),
        };
        let button = match m.button {
            0 => MouseButton::Left,
            1 => MouseButton::Middle,
            _ => MouseButton::Right,
        };
        // A drag that began as a selection ends as one, whatever keys are held by then.
        let dragging =
            !remote && i.drag.is_some() && (m.kind == MouseKind::Move || (m.kind == MouseKind::Up && m.button == 0));
        // Shift (and Alt, for a rectangle) selects even when the program captures the mouse; a
        // stopped session's program no longer does.
        let grabbed = i.alive && !dragging && i.term.is_mouse_grabbed() && !m.shift && !m.alt;
        let total = i.term.screen().scrollback_rows();
        let max_scroll = total.saturating_sub(rows);
        let stable = i.term.screen().phys_to_stable_row_index(total.saturating_sub(rows + i.scroll) + y);
        // Links (even in programs that take the mouse, and after the session ended): Ctrl shows
        // them, Ctrl+click opens them.
        let link = if m.ctrl && i.drag.is_none() && m.kind != MouseKind::Wheel { link_at(&i.term, (stable, x)) } else { None };
        let span = link.as_ref().map(|l| l.1);
        let hover_changed = span != i.hover;
        i.hover = span;
        if m.kind == MouseKind::Down && m.button == 0 && link.is_some() {
            return (link.map(|l| l.0), true);
        }
        if m.ctrl && m.kind == MouseKind::Up && link.is_some() {
            return (None, hover_changed);
        }
        match m.kind {
            MouseKind::Wheel => {
                // (At most a screenful a turn: a ring's guest names the number, and each line is
                // a key or an event for the program, written under the tab's lock.)
                for _ in 0..m.lines.unsigned_abs().min(64) {
                    if grabbed {
                        let b = if m.lines > 0 { MouseButton::WheelUp(1) } else { MouseButton::WheelDown(1) };
                        let _ = i.term.mouse_event(ev(MouseEventKind::Press, b));
                    } else if i.term.is_alt_screen_active() {
                        let k = if m.lines > 0 { KeyCode::UpArrow } else { KeyCode::DownArrow };
                        let _ = i.term.key_down(k, KeyModifiers::NONE);
                    } else if m.lines > 0 {
                        i.scroll = (i.scroll + 1).min(max_scroll);
                    } else {
                        i.scroll = i.scroll.saturating_sub(1);
                    }
                }
            }
            MouseKind::Down if grabbed => {
                // (A selection whose release never came is over.)
                if !remote {
                    i.drag = None;
                }
                let _ = i.term.mouse_event(ev(MouseEventKind::Press, button));
            }
            MouseKind::Up if grabbed => {
                let _ = i.term.mouse_event(ev(MouseEventKind::Release, button));
            }
            MouseKind::Move if grabbed => {
                let _ = i.term.mouse_event(ev(MouseEventKind::Move, MouseButton::None));
            }
            // Everyone in a ring has a selection of their own: a viewer's is kept and drawn by
            // their window (coop.rs `Msg::Copy` reads its text), never this one, nor the clipboard.
            MouseKind::Down | MouseKind::Up | MouseKind::Move if remote => {}
            MouseKind::Down if m.button == 0 && m.clicks >= 2 => {
                let unit = if m.clicks == 2 { word_at(&i.term, (stable, x)) } else { line_at(&i.term, stable) };
                i.sel = Some(unit);
                (i.block, i.drag, i.unit) = (false, Some(true), Some((m.clicks > 2, unit)));
                if i.look.copy_on_select
                    && let Some(s) = selection_text(i)
                {
                    clipboard(|c| c.set_text(s));
                }
            }
            MouseKind::Down if m.button == 0 => {
                i.sel = Some(((stable, x), (stable, x)));
                (i.block, i.drag, i.unit) = (m.alt, Some(false), None);
            }
            MouseKind::Down if m.button == 2 && i.look.right_click_paste && i.alive => {
                if let Some(s) = i.look.pasted() {
                    let _ = i.term.send_paste(&s);
                }
            }
            MouseKind::Move => {
                if i.drag.is_some()
                    && let Some((line, from)) = i.unit
                {
                    let at = if line { line_at(&i.term, stable) } else { word_at(&i.term, (stable, x)) };
                    i.sel = Some(stretch(from, at));
                } else if i.drag.is_some()
                    && let Some(s) = &mut i.sel
                    && s.1 != (stable, x)
                {
                    s.1 = (stable, x);
                    i.drag = Some(true);
                }
            }
            MouseKind::Up if m.button == 0 => {
                i.unit = None;
                match i.drag.take() {
                    Some(true) if i.look.copy_on_select => {
                        if let Some(s) = selection_text(i) {
                            clipboard(|c| c.set_text(s));
                        }
                    }
                    Some(false) => i.sel = None, // a click clears the selection
                    _ => {}
                }
            }
            _ if hover_changed => {}
            _ => return (None, false),
        }
        (None, true)
    }
}

/// A Co-op viewer's pointer position, measured in pixels of their cells (`theirs`), as pixels of
/// ours: the same cell at our size. Unchanged when they don't say how big their cells are.
fn in_our_cells((x, y): (f32, f32), ours: (f32, f32), theirs: Option<(f32, f32)>) -> (f32, f32) {
    match theirs {
        Some((tw, th)) if tw > 0.0 && th > 0.0 => (x * ours.0 / tw, y * ours.1 / th),
        _ => (x, y),
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.tx.send(Ctl::Close);
        let mut i = self.inner.lock().unwrap();
        i.closed = true;
        i.log_lines(true);
        i.log = None; // the writer finishes the file
        drop(i);
        self.notify.notify_one();
    }
}

fn terminal_size(i: &Inner) -> TerminalSize {
    let (cols, rows) = if i.size.0 == 0 { (80, 24) } else { i.size };
    TerminalSize {
        rows,
        cols,
        pixel_width: (cols as f32 * i.cell.0) as usize,
        pixel_height: (rows as f32 * i.cell.1) as usize,
        dpi: 96,
    }
}

/// Runs `f` (which works on a locked tab) so a panic in it stays in this tab: caught while the
/// lock is still held, it doesn't poison the tab's mutex. Poisoned, the next lock from a UI
/// command panics on the main thread, which aborts the whole app with every session in it.
fn contained<R>(what: &str, f: impl FnOnce() -> R) -> Option<R> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .inspect_err(|_| eprintln!("{what}: recovered from a panic (details above)"))
        .ok()
}

/// The pause after a frame: what comes meanwhile goes together in the next one.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(8);
/// The same while output keeps coming: about as often as a screen shows a new picture. Windows' timer
/// rounds up to its 15.6 ms ticks (measured), so 8 is one there, and 16 would be two: half the frames.
const PAUSE_BUSY: std::time::Duration = std::time::Duration::from_millis(if cfg!(windows) { 8 } else { 16 });
/// The same while nobody sees the tab: often enough for its title and its end.
const PAUSE_HIDDEN: std::time::Duration = std::time::Duration::from_millis(250);

/// Sends a frame whenever the terminal changed: at once after a quiet moment, else after a pause.
async fn frames(inner: Arc<Mutex<Inner>>, notify: Arc<Notify>, shown: Arc<Notify>, out: Arc<Mutex<Channel>>) {
    loop {
        // Changed again during the pause: output keeps coming.
        let busy = tokio::select! {
            biased;
            _ = notify.notified() => true,
            _ = std::future::ready(()) => false,
        };
        if !busy {
            notify.notified().await;
        }
        let (msgs, hidden) = {
            let mut i = inner.lock().unwrap();
            if i.closed {
                return;
            }
            // (Shared in a ring, others may be looking.)
            (i.next_frames(), !i.seen && i.share.is_none())
        };
        // A window gone (the tab moving to another) drops frames until `attach`, which sends all.
        let out = out.lock().unwrap().clone();
        for m in msgs {
            if out.send(InvokeResponseBody::Raw(m)).is_err() {
                break;
            }
        }
        if hidden {
            let _ = tokio::time::timeout(PAUSE_HIDDEN, shown.notified()).await;
        } else {
            tokio::time::sleep(if busy { PAUSE_BUSY } else { PAUSE }).await;
        }
    }
}

impl Inner {
    /// The messages for the window, and for the Co-op sink when the tab is shared. Taken under
    /// the tab's lock, so a sink set just now starts with the full frame `set_share` asks for.
    fn next_frames(&mut self) -> Vec<Vec<u8>> {
        // Co-op viewers see the screen without this side's selection (they draw it from coop.rs
        // `Msg::Selected`, in the owner's ring colour, as they draw everyone's). While
        // there is none and they have what the window has, they get the window's very bytes; a
        // selection appearing starts them off from what they have.
        if self.share.is_some() && self.theirs.is_none() && self.sel.is_some() {
            self.theirs =
                Some(Sent { rows: self.sent.clone(), meta: self.meta.clone(), images: self.images.clone() });
        }
        let msgs = contained("terminal frame", || self.frame(true)).unwrap_or_default();
        // No copy is made without a sink.
        let Some(sink) = self.share.clone() else { return msgs };
        let theirs = match self.theirs.take() {
            None => msgs.clone(),
            Some(mut t) => {
                self.swap_sent(&mut t);
                let theirs = contained("terminal frame", || self.frame(false)).unwrap_or_default();
                self.swap_sent(&mut t);
                let alike = self.sel.is_none() && t.rows == self.sent && t.meta == self.meta && t.images == self.images;
                if !alike {
                    self.theirs = Some(t);
                }
                theirs
            }
        };
        // The owner's selection, for the ring to draw in their colour: told when it changes.
        let mut theirs = theirs;
        let picked = sel_range(self.sel, self.block).map(|r| (r.a, r.b, r.block));
        if self.told != Some(picked) {
            self.told = Some(picked);
            let mut m = vec![MSG_SELECTION];
            if serde_json::to_writer(&mut m, &picked).is_ok() {
                theirs.push(m);
            }
        }
        // A sink nobody reads any more (the ring ended) is dropped.
        if theirs.into_iter().any(|m| sink.send(m).is_err()) {
            (self.share, self.theirs) = (None, None);
        }
        msgs
    }

    /// A new grid size. A new width rewraps the history into other rows, so what was shown is
    /// marked again from the next frame.
    fn reshape(&mut self, cols: usize, rows: usize) {
        if cols != self.size.0 {
            self.shown_from = [None; 2];
        }
        self.size = (cols, rows);
        let size = terminal_size(self);
        self.term.resize(size);
        self.highlighted.clear(); // rows rewrap
    }

    fn swap_sent(&mut self, t: &mut Sent) {
        std::mem::swap(&mut self.sent, &mut t.rows);
        std::mem::swap(&mut self.meta, &mut t.meta);
        std::mem::swap(&mut self.images, &mut t.images);
    }

    /// Everything is sent again, to the window and to Co-op viewers.
    fn resend(&mut self) {
        self.meta = None;
        if let Some(t) = &mut self.theirs {
            t.meta = None;
        }
    }

    /// A new sink, or a viewer joining: the viewers get everything again (the window doesn't).
    fn set_share(&mut self, sink: Option<UnboundedSender<Vec<u8>>>) {
        // A viewer joining sets the same sink again: what was shown stays.
        if sink.is_none() || self.share.is_none() {
            self.shown_from = [None; 2];
        }
        self.theirs = sink.is_some().then(Sent::default);
        self.told = None;
        self.share = sink;
    }

    /// Program output. Scrolled back, the screen keeps showing the same lines (`scroll` counts
    /// from the bottom, so it moves up by what arrived), or jumps to the bottom if set to.
    fn output(&mut self, b: &[u8]) {
        let rows = self.size.1;
        let top = |t: &Terminal, scroll: usize| {
            let s = t.screen();
            s.phys_to_stable_row_index(s.scrollback_rows().saturating_sub(rows + scroll))
        };
        let kept = (self.scroll > 0 && !self.look.scroll_on_output).then(|| top(&self.term, self.scroll));
        contained("terminal input", || self.term.advance_bytes(b));
        if self.look.scroll_on_output {
            self.scroll = 0;
        } else if let Some(row) = kept {
            let s = self.term.screen();
            // A row that rolled out of the scrollback: the oldest one left is on top.
            let phys = s.stable_row_to_phys(row).unwrap_or(0);
            self.scroll = s.scrollback_rows().saturating_sub(rows).saturating_sub(phys);
        }
    }

    /// Messages bringing the UI up to date: new images first, then the frame. Empty if nothing changed.
    /// `own`: with this side's selection (the window), or without it (Co-op viewers).
    fn frame(&mut self, own: bool) -> Vec<Vec<u8>> {
        let (cols, rows) = self.size;
        if cols == 0 {
            // Not sized yet: the UI needs the font to work out the grid.
            let frame = Frame { rows: 0, scroll: 0, lines: vec![], meta: None, style: Some(self.style()) };
            return encode(&frame).into_iter().collect();
        }
        let total = self.term.screen().scrollback_rows();
        self.scroll = self.scroll.min(total.saturating_sub(rows));
        let start = total.saturating_sub(rows + self.scroll);
        let pal = self.term.palette();
        let default_bg = rgb32(pal.background);
        let sel = if own { sel_range(self.sel, self.block) } else { None };
        let sel_fg = rgb32(if pal.selection_fg.3 == 0.0 { pal.foreground } else { pal.selection_fg });
        let sel_bg = rgb32(pal.selection_bg);
        let screen = self.term.screen();
        // Find-bar matches on these rows, and whether each is the current one.
        let end = (start + rows).min(total);
        let (first, last) = (screen.phys_to_stable_row_index(start), screen.phys_to_stable_row_index(end.max(1) - 1));
        if self.share.is_some() {
            let shown = &mut self.shown_from[self.term.is_alt_screen_active() as usize];
            *shown = Some(shown.map_or(first, |f| f.min(first)));
        }
        let hits: Vec<((Cell, Cell), bool)> = self.find.as_ref().map_or(vec![], |f| {
            f.hits
                .iter()
                .enumerate()
                .filter(|(_, (a, b))| b.0 >= first && a.0 <= last)
                .map(|(n, h)| (*h, f.current == Some(n)))
                .collect()
        });
        let mut lines: Vec<Vec<Run>> = Vec::with_capacity(rows);
        // One placement per image (not per cell): a placement's visible cells form a rectangle,
        // and so do their texture coordinates.
        // (hash, image id, placement id), destination, texture coords, data.
        type Placed = (([u8; 32], Option<u32>, Option<u32>), [f32; 4], [f32; 4], Arc<ImageData>);
        let mut placed: Vec<Placed> = vec![];

        // Not `with_phys_lines`: it mis-indexes once the scrollback ring wraps (more lines than
        // the scrollback holds) and panics. This copies the visible rows alone, which is cheap; those below
        // a screen scrolled back may be hundreds of thousands.
        let phys = screen.lines_in_phys_range(start..end);
        let default_fg = rgb32(pal.foreground);
        let rules = self.look.highlights.clone();
        let mut cached = std::mem::take(&mut self.highlighted);
        for (r, line) in phys.iter().enumerate() {
            let stable = screen.phys_to_stable_row_index(start + r);
            let mut runs: Vec<Run> = vec![];
            let spans = if rules.is_empty() {
                &vec![]
            } else {
                let seqno = line.current_seqno();
                let hit = cached.remove(&stable).filter(|(s, _)| *s == seqno);
                let spans = hit.map_or_else(|| highlight_spans(line, &rules), |(_, spans)| spans);
                &self.highlighted.entry(stable).insert_entry((seqno, spans)).into_mut().1
            };
            for cell in line.visible_cells() {
                let x = cell.cell_index();
                let attrs = cell.attrs();
                let (mut fg, mut flags) = fg_color(attrs, &pal);
                // Highlight rules colour text the program left in the default colour.
                if fg == default_fg
                    && !attrs.reverse()
                    && let Some((.., c)) = spans.iter().find(|(a, b, _)| (*a..*b).contains(&x))
                {
                    fg = *c;
                }
                let mut bg = rgb32(pal.resolve_bg(attrs.background()));
                if attrs.reverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if let Some((_, now)) = hits.iter().find(|((a, b), _)| (stable, x) >= *a && (stable, x) <= *b) {
                    fg = HIT_FG;
                    bg = if *now { HIT_NOW_BG } else { HIT_BG };
                }
                if sel.is_some_and(|s| s.has(stable, x)) {
                    let sfg = pal.selection_fg;
                    fg = rgb32(if sfg.3 == 0.0 { pal.foreground } else { sfg });
                    bg = rgb32(pal.selection_bg);
                }
                if attrs.underline() != Underline::None
                    || self.hover.is_some_and(|(a, b)| (stable, x) >= a && (stable, x) <= b)
                {
                    flags |= UNDERLINE;
                }
                if attrs.strikethrough() {
                    flags |= STRIKE;
                }
                if attrs.italic() {
                    flags |= ITALIC;
                }
                let w = cell.width();
                if let Some(imgs) = attrs.images() {
                    for img in imgs {
                        let (tl, br) = (img.top_left(), img.bottom_right());
                        let uv = [*tl.x, *tl.y, *br.x, *br.y];
                        let dst = [x as f32, r as f32, (x + w) as f32, r as f32 + 1.0];
                        let key = (img.image_data().hash(), img.image_id(), img.placement_id());
                        match placed.iter_mut().find(|(k, ..)| *k == key) {
                            Some((_, d, u, _)) => {
                                *d = union(*d, dst);
                                *u = union(*u, uv);
                            }
                            None => placed.push((key, dst, uv, img.image_data().clone())),
                        }
                    }
                }
                let bg = (bg != default_bg).then_some(bg);
                let s = cell.str();
                let blank = attrs.invisible() || s.trim().is_empty();
                if blank && bg.is_none() && flags & (UNDERLINE | STRIKE) == 0 {
                    continue;
                }
                let t = if blank { " " } else { s };
                if t.is_ascii()
                    && w == 1
                    && let Some(last) = runs.last_mut()
                    && last.2.is_ascii()
                    && (last.0 + last.1) as usize == x
                    && (last.3, last.4, last.5) == (fg, bg, flags)
                {
                    last.1 += 1;
                    last.2.push_str(t);
                    continue;
                }
                runs.push(Run(x as u16, w as u16, t.to_string(), fg, bg, flags));
            }
            // A selected row is lit to its right edge, past the last cell the program wrote (the
            // blanks and the line break are part of what is selected), not only under its text.
            if let Some(s) = sel {
                let from = runs.last().map_or(0, |r| (r.0 + r.1) as usize).max(s.row_start(stable));
                let to = s.row_end(stable, cols);
                if to > from {
                    runs.push(Run(from as u16, (to - from) as u16, " ".repeat(to - from), sel_fg, Some(sel_bg), 0));
                }
            }
            lines.push(runs);
        }
        lines.resize(rows, vec![]);

        let cur = self.term.cursor_pos();
        let title = self.term.get_title();
        let meta = Meta {
            cursor: (self.scroll == 0 && cur.visibility == CursorVisibility::Visible && cur.y >= 0)
                .then_some((cur.x, cur.y as usize)),
            title: if title == "wezterm" { String::new() } else { title.to_string() },
            alive: self.alive,
            ended: self.ended,
            lost: self.lost,
            refused: self.refused,
            cwd: self.term.get_current_dir().map(|u| percent_decode(u.path())).unwrap_or_default(),
            log: self.log.is_some(),
            selected: sel.is_some(),
            link: self.hover.is_some(),
            scrolled: self.scroll > 0,
            scrollback: (self.scroll, total.saturating_sub(rows)),
            images: placed.iter().map(|(k, d, u, _)| Placement { hash: hex(&k.0), dst: *d, uv: *u }).collect(),
            shared: self.share.as_ref().map(|_| (first, self.term.is_mouse_grabbed())),
        };

        let full = self.meta.is_none() || self.sent.len() != rows;
        let mut msgs = vec![];
        for (_, _, _, data) in &placed {
            if self.images.insert(data.hash())
                && let Some(m) = image_msg(data)
            {
                msgs.push(m);
            }
        }
        // Forget images that left the screen: the UI drops them too, and gets them again if they return.
        self.images.retain(|h| placed.iter().any(|(k, ..)| k.0 == *h));

        // The UI moves what it has by `scroll` rows, then takes only the rows that still differ.
        let scroll = if full { 0 } else { scrolled(&self.sent, &lines) };
        let changed: Vec<(usize, &Vec<Run>)> = lines
            .iter()
            .enumerate()
            .filter(|(y, l)| full || self.sent.get((*y as i32 + scroll) as usize) != Some(l))
            .collect();
        let new_meta = self.meta.as_ref() != Some(&meta);
        if changed.is_empty() && !new_meta {
            return msgs;
        }
        let frame =
            Frame { rows, scroll, lines: changed, meta: new_meta.then_some(&meta), style: full.then(|| self.style()) };
        msgs.extend(encode(&frame));
        self.sent = lines;
        self.meta = Some(meta);
        msgs
    }
}

impl Inner {
    fn style(&self) -> StyleMsg<'_> {
        // The terminal's palette: programs may have changed colours with OSC sequences.
        let (look, pal) = (&self.look, self.term.palette());
        StyleMsg {
            font: &look.font,
            size: look.font_size,
            cursor: look.cursor,
            blink: look.cursor_blink,
            line: look.line_height,
            fg: rgb32(pal.foreground),
            bg: rgb32(pal.background),
            cc: rgb32(pal.cursor_bg),
        }
    }
}

fn encode(frame: &Frame) -> Option<Vec<u8>> {
    let mut m = vec![MSG_FRAME];
    serde_json::to_writer(&mut m, frame).ok()?;
    Some(m)
}

fn is_zero(n: &i32) -> bool {
    *n == 0
}

/// How far the screen scrolled since `old` (up is positive): the shift that keeps the most
/// non-blank rows. Scroll regions (a status bar below) still count; the bar's row is resent.
fn scrolled(old: &[Vec<Run>], new: &[Vec<Run>]) -> i32 {
    let n = new.len() as i32;
    let same = |k: i32| {
        (0..n)
            .filter(|&y| {
                let row = &new[y as usize];
                !row.is_empty() && old.get((y + k) as usize) == Some(row)
            })
            .count() as i32
    };
    let mut best = (same(0), 0);
    for k in 1..n {
        // A shift of k keeps at most n - k rows.
        if n - k <= best.0 {
            break;
        }
        for k in [k, -k] {
            let s = same(k);
            if s > best.0 {
                best = (s, k);
            }
        }
    }
    best.1
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn hex(h: &[u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// `[MSG_IMAGE][hash: 32][format][width: u32 LE][height: u32 LE][data]`, by format:
/// - 0: RGBA pixels.
/// - 1: an encoded file (PNG, JPEG, GIF, ...) as it is; the UI decodes it, animation included.
/// - 2: an animation: `[frames: u32][duration ms: u32 per frame][RGBA per frame]`.
///
/// ponytail: animations go as raw frames (width x height x 4 each); fine for terminal-sized
/// images, a long full-screen animation is many MB. Encode to a format the UI decodes if that bites.
fn image_msg(data: &ImageData) -> Option<Vec<u8>> {
    let (format, w, h, bytes): (u8, u32, u32, Vec<u8>) = match &*data.data() {
        ImageDataType::Rgba8 { data, width, height, .. } => (0, *width, *height, data.clone()),
        ImageDataType::AnimRgba8 { frames, width, height, .. } if frames.len() == 1 => {
            (0, *width, *height, frames[0].clone())
        }
        ImageDataType::AnimRgba8 { frames, durations, width, height, .. } => {
            let mut b = Vec::with_capacity(4 + 4 * frames.len() + frames.iter().map(Vec::len).sum::<usize>());
            b.extend_from_slice(&(frames.len() as u32).to_le_bytes());
            for d in durations.iter().chain(std::iter::repeat(&std::time::Duration::ZERO)).take(frames.len()) {
                b.extend_from_slice(&(d.as_millis() as u32).to_le_bytes());
            }
            frames.iter().for_each(|f| b.extend_from_slice(f));
            (2, *width, *height, b)
        }
        ImageDataType::EncodedFile(bytes) => (1, 0, 0, bytes.clone()),
        ImageDataType::EncodedLease(lease) => (1, 0, 0, lease.get_data().ok()?),
    };
    let mut m = Vec::with_capacity(42 + bytes.len());
    m.push(MSG_IMAGE);
    m.extend_from_slice(&data.hash());
    m.push(format);
    m.extend_from_slice(&w.to_le_bytes());
    m.extend_from_slice(&h.to_le_bytes());
    m.extend_from_slice(&bytes);
    Some(m)
}

/// The cells of one row as text, one string per column (empty for the right half of a wide character).
fn row_cells(term: &Terminal, row: StableRowIndex) -> Vec<String> {
    let screen = term.screen();
    let Some(phys) = screen.stable_row_to_phys(row) else { return vec![] };
    let line = &screen.lines_in_phys_range(phys..phys + 1)[0];
    let mut cells = vec![" ".to_string(); screen.physical_cols];
    for c in line.visible_cells() {
        let at = c.cell_index();
        for (k, cell) in cells.iter_mut().enumerate().skip(at).take(c.width().max(1)) {
            *cell = if k == at { c.str().to_string() } else { String::new() };
        }
    }
    cells
}

/// Double click: the run of word characters around `at`. Paths, hosts and addresses stay whole
/// (`.-_/:@~` count as word characters); a click on a blank or a symbol selects just it. A word
/// the terminal wrapped onto the next row is taken whole.
fn word_at(term: &Terminal, (row, col): Cell) -> (Cell, Cell) {
    let screen = term.screen();
    let wrapped = |r: StableRowIndex| {
        screen.stable_row_to_phys(r).is_some_and(|p| screen.lines_in_phys_range(p..p + 1)[0].last_cell_was_wrapped())
    };
    // "" is a wide character's second cell.
    let word = |s: &String| s.is_empty() || s.chars().all(|c| c.is_alphanumeric() || ".-_/:@~+%=#".contains(c));
    let mut cells = row_cells(term, row);
    if !cells.get(col).is_some_and(word) {
        return ((row, col), (row, col));
    }
    let (mut a, mut b) = ((row, col), (row, col));
    let here = cells.clone();
    loop {
        if a.1 > 0 && word(&cells[a.1 - 1]) {
            a.1 -= 1;
        } else if a.1 == 0 && wrapped(a.0 - 1) && row_cells(term, a.0 - 1).last().is_some_and(word) {
            cells = row_cells(term, a.0 - 1);
            a = (a.0 - 1, cells.len() - 1);
        } else {
            break;
        }
    }
    cells = here;
    loop {
        if b.1 + 1 < cells.len() && word(&cells[b.1 + 1]) {
            b.1 += 1;
        } else if b.1 + 1 == cells.len() && wrapped(b.0) && row_cells(term, b.0 + 1).first().is_some_and(word) {
            cells = row_cells(term, b.0 + 1);
            b = (b.0 + 1, 0);
        } else {
            break;
        }
    }
    (a, b)
}

/// A double or triple click's word or line `from`, stretched to take in the one `at` the pointer
/// is dragged to, before or after it.
fn stretch(from: (Cell, Cell), at: (Cell, Cell)) -> (Cell, Cell) {
    (from.0.min(at.0), from.1.max(at.1))
}

/// Triple click: the whole line, including the rows it wrapped onto.
fn line_at(term: &Terminal, row: StableRowIndex) -> (Cell, Cell) {
    let screen = term.screen();
    let wrapped = |r: StableRowIndex| {
        screen.stable_row_to_phys(r).is_some_and(|p| screen.lines_in_phys_range(p..p + 1)[0].last_cell_was_wrapped())
    };
    let (mut a, mut b) = (row, row);
    while wrapped(a - 1) {
        a -= 1;
    }
    while wrapped(b) {
        b += 1;
    }
    ((a, 0), (b, screen.physical_cols.saturating_sub(1)))
}

/// A selection, ready to test cells against: the text between two cells in reading order, or
/// (`block`) the rectangle of rows `a.0..=b.0` and columns `a.1..=b.1`.
#[derive(Clone, Copy)]
struct SelRange {
    a: Cell,
    b: Cell,
    block: bool,
}

impl SelRange {
    #[inline]
    fn has(&self, row: StableRowIndex, col: usize) -> bool {
        if self.block {
            row >= self.a.0 && row <= self.b.0 && col >= self.a.1 && col <= self.b.1
        } else {
            (row, col) >= self.a && (row, col) <= self.b
        }
    }

    /// The first selected column of `row` (0 when the row is wholly inside, or not selected).
    fn row_start(&self, row: StableRowIndex) -> usize {
        if self.block || row == self.a.0 { self.a.1 } else { 0 }
    }

    /// One past the last selected column of `row` on a `cols`-wide screen: the right edge for a
    /// row inside the selection, the end cell on its last row, 0 for a row outside it.
    fn row_end(&self, row: StableRowIndex, cols: usize) -> usize {
        if row < self.a.0 || row > self.b.0 {
            0
        } else if self.block || row == self.b.0 {
            (self.b.1 + 1).min(cols)
        } else {
            cols
        }
    }
}

fn sel_range(sel: Option<(Cell, Cell)>, block: bool) -> Option<SelRange> {
    let (a, b) = sel?;
    Some(if block {
        SelRange { a: (a.0.min(b.0), a.1.min(b.1)), b: (a.0.max(b.0), a.1.max(b.1)), block }
    } else if a <= b {
        SelRange { a, b, block }
    } else {
        SelRange { a: b, b: a, block }
    })
}

fn selection_text(i: &Inner) -> Option<String> {
    range_text(&i.term, sel_range(i.sel, i.block)?)
}

/// The text of a range of cells: wrapped rows joined, trailing blanks dropped.
fn range_text(term: &Terminal, r: SelRange) -> Option<String> {
    let SelRange { a: (r0, c0), b: (r1, c1), block } = r;
    let screen = term.screen();
    let mut s = String::new();
    if block {
        // A rectangle: the same columns of every row, one line each.
        let rows: Vec<String> = (r0..=r1)
            .filter_map(|row| screen.stable_row_to_phys(row))
            .map(|phys| screen.lines_in_phys_range(phys..phys + 1)[0].columns_as_str(c0..c1 + 1).trim_end().to_string())
            .collect();
        s = rows.join("\n");
        return (!s.trim().is_empty()).then_some(s);
    }
    for row in r0..=r1 {
        let Some(phys) = screen.stable_row_to_phys(row) else { continue };
        let line = &screen.lines_in_phys_range(phys..phys + 1)[0];
        let from = if row == r0 { c0 } else { 0 };
        let to = if row == r1 { c1 + 1 } else { line.len() };
        let text = line.columns_as_str(from..to.max(from));
        // A wrapped row goes on in the next one: its trailing spaces are part of the text.
        if row != r1 && line.last_cell_was_wrapped() {
            s.push_str(&text);
            continue;
        }
        s.push_str(text.trim_end());
        if row != r1 {
            s.push('\n');
        }
    }
    (!s.is_empty()).then_some(s)
}

fn kmods(ctrl: bool, alt: bool, shift: bool) -> KeyModifiers {
    let mut r = KeyModifiers::NONE;
    if shift {
        r |= KeyModifiers::SHIFT;
    }
    if ctrl {
        r |= KeyModifiers::CTRL;
    }
    if alt {
        r |= KeyModifiers::ALT;
    }
    r
}

/// Keys the UI sends as key presses rather than text: specials, and Ctrl/Alt chords.
fn keycode(k: &Key) -> Option<KeyCode> {
    Some(match k.key.as_str() {
        "Enter" => KeyCode::Enter,
        "Tab" => KeyCode::Tab,
        "Backspace" => KeyCode::Backspace,
        "Escape" => KeyCode::Escape,
        "ArrowUp" => KeyCode::UpArrow,
        "ArrowDown" => KeyCode::DownArrow,
        "ArrowLeft" => KeyCode::LeftArrow,
        "ArrowRight" => KeyCode::RightArrow,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PageUp" => KeyCode::PageUp,
        "PageDown" => KeyCode::PageDown,
        "Insert" => KeyCode::Insert,
        "Delete" => KeyCode::Delete,
        f if f.len() > 1 && f.starts_with('F') && f[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) => {
            KeyCode::Function(f[1..].parse().ok()?)
        }
        " " if k.ctrl => KeyCode::Char(' '),
        // The view sends AltGr's characters as text (ui/lib/actions.ts `altGr`), so Ctrl+Alt here is meant.
        s if k.ctrl || k.alt => {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => KeyCode::Char(c.to_ascii_lowercase()),
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn fg_color(attrs: &CellAttributes, pal: &ColorPalette) -> (u32, u8) {
    let bold = attrs.intensity() == Intensity::Bold;
    let c = match attrs.foreground() {
        // Bold also brightens the 8 base colours, like most terminals.
        ColorAttribute::PaletteIndex(i) if i < 8 && bold => pal.colors.0[i as usize + 8],
        c => pal.resolve_fg(c),
    };
    let flags = match attrs.intensity() {
        Intensity::Bold => BOLD,
        Intensity::Half => DIM,
        Intensity::Normal => 0,
    };
    (rgb32(c), flags)
}

pub(crate) fn rgb32(c: SrgbaTuple) -> u32 {
    let (r, g, b, _) = c.to_srgb_u8();
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

fn srgb([r, g, b]: [u8; 3]) -> SrgbaTuple {
    SrgbaTuple(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}

/// Palette from a built-in scheme.
pub fn scheme_palette(sc: &Scheme) -> ColorPalette {
    let mut p = ColorPalette::default();
    p.foreground = srgb(rgb(sc.fg));
    p.background = srgb(rgb(sc.bg));
    p.cursor_bg = srgb(rgb(sc.cursor));
    p.cursor_border = p.cursor_bg;
    p.cursor_fg = p.background;
    p.selection_bg = srgb(rgb(sc.selection));
    for (i, c) in sc.ansi.iter().enumerate() {
        p.colors.0[i] = srgb(rgb(*c));
    }
    p
}

/// Palette from a session's own style, on top of a base (the current scheme).
pub fn palette(s: &Style, base: ColorPalette) -> ColorPalette {
    let mut p = base;
    let c = srgb;
    if let Some(v) = s.fg {
        p.foreground = c(v);
    }
    if let Some(v) = s.bg {
        p.background = c(v);
    }
    if let Some(v) = s.cursor {
        p.cursor_bg = c(v);
        p.cursor_border = c(v);
    }
    for (i, v) in s.palette.iter().flatten().take(16).enumerate() {
        p.colors.0[i] = c(*v);
    }
    p
}

/// The `code` command's arguments that open a terminal's folder in VS Code. An SSH session's
/// `cwd` (absolute, on the host) opens there through the Remote-SSH extension, as the session's
/// user, else `user` (Settings › Defaults). A local tab's opens as it is, or when the shell doesn't
/// say (or names a folder that isn't here, or on Windows a network one), the tab's starting folder
/// or your home.
pub fn code_args(kind: &Kind, cwd: &str, user: &str) -> Result<Vec<String>, String> {
    match kind {
        Kind::Ssh(s) => {
            let t = &s.target;
            let user = if t.user.is_empty() { user } else { &t.user };
            let path: String = cwd
                .bytes()
                .map(|b| if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
                .collect();
            Ok(vec!["--folder-uri".into(), format!("vscode-remote://ssh-remote+{}{path}", remote_ssh_host(&t.host, user, t.port))])
        }
        Kind::Shell { dir, .. } | Kind::Agent { dir, .. } => {
            // OSC 7 hands over a URL's path: "/C:/Users/…" on Windows.
            let cwd = cwd.strip_prefix('/').filter(|p| cfg!(windows) && p.get(1..2) == Some(":")).unwrap_or(cwd);
            let home = directories::UserDirs::new().map(|d| d.home_dir().display().to_string()).unwrap_or_default();
            let dir = crate::paths::expand(dir.here()).display().to_string();
            // Output names the shell's folder, and only looking at a network one signs this computer
            // in to whoever it names. The tab's own starting folder is the person's.
            let cwd = if cfg!(windows) && crate::paths::is_network(cwd) { "" } else { cwd };
            let folder = [cwd, &dir, &home].into_iter().find(|d| !d.is_empty() && std::path::Path::new(d).is_dir());
            Ok(vec![folder.ok_or("No folder to open.")?.to_string()])
        }
        _ => Err("Only SSH sessions and local shells open in VS Code.".into()),
    }
}

/// Remote-SSH's name for a host, made as the extension makes it (`HostInfo.toAuthorityString`,
/// 0.128): the host itself, or with a user, a port or capitals, `{"hostName","user","port"}` as
/// JSON in hex.
fn remote_ssh_host(host: &str, user: &str, port: u16) -> String {
    if user.is_empty() && port == 22 && host == host.to_lowercase() && !host.contains(['/', '\\', '+']) {
        return host.into();
    }
    #[derive(Serialize)]
    struct HostInfo<'a> {
        #[serde(rename = "hostName")]
        host: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        user: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
    }
    let info = HostInfo { host, user: Some(user).filter(|u| !u.is_empty()), port: Some(port).filter(|p| *p != 22) };
    serde_json::to_vec(&info).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect()
}

/// The environment variable that hands a WinRM session's password to `winrm_argv`'s PowerShell,
/// which takes it out at once: a command line is there for other programs to read.
const WINRM_PASSWORD: &str = "XTERMIUM_WINRM_PASSWORD";
/// `winrm_argv`'s exit code when the host refused the login (access denied, wrong password).
const WINRM_REFUSED: u32 = 2;

/// The password a WinRM session with a user signs in with: its shared login's, else a saved one,
/// else asked for (and saved when you tick Remember). Also whether it's a saved one, so one the
/// host refuses can be forgotten.
fn winrm_password(
    id: &str,
    user: &str,
    host: &str,
    shared: Option<Secret>,
    prompt: &Prompter,
) -> anyhow::Result<(Secret, bool)> {
    if let Some(p) = shared {
        return Ok((p, false));
    }
    if let Some(p) = crate::config::login(id)? {
        return Ok((p, true));
    }
    let asked = tauri::async_runtime::block_on(prompt.ask("Password", format!("Password for {user}@{host}:"), true));
    let (p, remember) = asked.ok_or_else(|| anyhow::anyhow!("cancelled"))?;
    let p = Secret::from(p);
    if remember {
        let _ = crate::config::remember(id, p.clone());
    }
    Ok((p, remember))
}

/// PowerShell remoting: the local PowerShell (7 if installed) enters a session on the host, as
/// `user` with the password in `WINRM_PASSWORD`, or as you (the Windows login) without a user;
/// leaving it (`exit`) returns to a local prompt (no profile).
fn winrm_argv(host: &str, port: u16, user: &str, https: bool, insecure: bool) -> Vec<String> {
    // A PowerShell string literal: its quote characters, typographic ones too, are doubled.
    let quote = |s: &str| {
        let q: String = s.chars().flat_map(|c| if "'\u{2018}\u{2019}\u{201A}\u{201B}".contains(c) { vec![c, c] } else { vec![c] }).collect();
        format!("'{q}'")
    };
    let mut login = String::new();
    let mut cmd = format!("Enter-PSSession -ComputerName {} -Port {port}", quote(host));
    if !user.is_empty() {
        login = format!(
            "$c = [pscredential]::new({}, [Net.NetworkCredential]::new('', $env:{WINRM_PASSWORD}).SecurePassword); Remove-Item Env:{WINRM_PASSWORD}; ",
            quote(user)
        );
        cmd += " -Credential $c";
    }
    if https {
        cmd += " -UseSSL";
        if insecure {
            cmd += " -SessionOption (New-PSSessionOption -SkipCACheck -SkipCNCheck -SkipRevocationCheck)";
        }
    }
    let pwsh = !cfg!(windows)
        || std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("pwsh.exe").is_file()));
    // Not connected: the tab says the session stopped, rather than leaving a local prompt.
    // ErrorCode 5 is access denied, 1326 a wrong user name or password.
    let cmd = format!(
        "try {{ {login}{cmd} -ErrorAction Stop }} catch {{ $_; if ($_.Exception.ErrorCode -in 5, 1326) {{ exit {WINRM_REFUSED} }}; exit 1 }}"
    );
    [if pwsh { "pwsh" } else { "powershell" }, "-NoLogo", "-NoProfile", "-NoExit", "-Command", &cmd].map(String::from).to_vec()
}

/// The words of a command line a person typed: a shell's Program, an agent's custom command. A path with
/// spaces may be the whole line, naming a file that is there, or stand in quotes (`config::split_words`).
pub(crate) fn command_words(line: &str) -> Vec<String> {
    let line = line.trim();
    if line.contains(char::is_whitespace)
        && Some(crate::paths::expand(line)).is_some_and(|p| p.is_absolute() && p.is_file())
    {
        return vec![line.into()];
    }
    crate::config::split_words(line)
}

/// Runs `program` (`command_words`) in folder `dir`, "" being the home folder.
fn run_pty(
    program: &str,
    dir: &str,
    term: &str,
    size: (u16, u16),
    rx: UnboundedReceiver<Ctl>,
    feed: impl FnMut(&[u8]),
) -> anyhow::Result<()> {
    run_argv(command_words(program), vec![], dir, term, size, rx, feed)
}

/// Runs a program (`argv` empty: the default shell) with extra environment variables.
fn run_argv(
    argv: Vec<String>,
    env: Vec<(String, String)>,
    dir: &str,
    term: &str,
    size: (u16, u16),
    rx: UnboundedReceiver<Ctl>,
    feed: impl FnMut(&[u8]),
) -> anyhow::Result<()> {
    // `~` and `~/…` are the home folder, in the working folder and in the program's own path.
    let folder = crate::paths::expand(dir);
    // In a Flatpak the folder is the host's, which the sandbox may not see (/tmp, /usr…).
    if !dir.is_empty() && !folder.is_dir() && !crate::flatpak::inside() {
        anyhow::bail!("the working folder {dir} doesn't exist");
    }
    let mut argv = argv;
    if let Some(p) = argv.first_mut().filter(|p| p.starts_with('~')) {
        *p = crate::paths::expand(p).display().to_string();
    }
    // The PATH the program will run with: the session's own if it sets one, else the app's.
    let path = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.into()).or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    let (argv, beside) = through_cmd(argv, &path);
    let mut parts = argv.iter();
    let name = parts.next();
    let mut cmd = match name {
        Some(p) => portable_pty::CommandBuilder::new(p),
        None => portable_pty::CommandBuilder::new_default_prog(),
    };
    cmd.args(parts);
    // The `xtermium` command in there talks to this one, so to its folder. Said, since the pty library
    // reads the user's variables afresh on Windows, where XTERMIUM_HOME may name another (Scoop sets it).
    if let Some(home) = std::env::var_os("XTERMIUM_HOME") {
        cmd.env("XTERMIUM_HOME", home);
    }
    for (k, v) in crate::support::not_for_children() {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        }
    }
    // The shell's environment first (the PATH the program is looked up on included), then the
    // session's own, so it wins.
    for (k, v) in crate::support::shell_env() {
        cmd.env(k, v);
    }
    if cfg!(target_os = "macos") {
        say_utf8(&mut cmd);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    // cmd looks the `.cmd` up again by its name: its folder goes first on the PATH, plainly, so
    // cmd finds the very file found here, also when the PATH names that folder in quotes (cmd
    // doesn't read such an entry).
    if let Some(dir) = beside
        && let Ok(joined) = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&path)))
    {
        cmd.env("PATH", joined);
        cmd.env(NOT_HERE, "1");
    }
    // A script given by its own path is cmd's to run too, and what it starts by name (`node`).
    if name.is_some_and(is_script) {
        cmd.env(NOT_HERE, "1");
    }
    if !dir.is_empty() {
        cmd.cwd(folder);
    } else if let Some(d) = directories::UserDirs::new() {
        cmd.cwd(d.home_dir());
    }
    cmd.env("TERM", term);
    // A file of the program's exact name with no `.exe` or `.cmd` beside it (a script for sh, as
    // npm installs next to its `.cmd`): Windows can't start it (os error 193).
    let script = |e: &anyhow::Error| cfg!(windows) && e.to_string().contains("(os error 193)");
    // Windows says "CreateProcessW … failed: The system cannot find the file specified. (os error 2)";
    // on Linux and macOS the pty library looks on the PATH itself, and lists there any file of the
    // name it found but couldn't run ("exists but is not executable"): that one stays as it says.
    let missing = |e: &anyhow::Error| {
        let said = e.to_string();
        said.contains("(os error 2)")
            || (said.contains("No viable candidates found in PATH") && !said.contains(" exists but "))
            || said.contains(" because it does not exist")
            || said.contains(" because it doesn't exist")
            || e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    // In a Flatpak the program runs on the person's computer (flatpak.rs).
    let cmd = crate::flatpak::on_host_pty(cmd)?;
    let folder = cmd.get_cwd().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    run_cmd(cmd, size, rx, feed).map_err(|e| match name {
        Some(p) if missing(&e) => anyhow::anyhow!("{p} wasn't found: install it, or check that it's on your PATH"),
        Some(p) if script(&e) => anyhow::anyhow!("{p} on your PATH is a script Windows can't start: there is no {p}.exe or {p}.cmd beside it. Install it again, or give its full path as a custom command"),
        _ => plain(e, name.map_or("the shell", String::as_str), &folder),
    })
}

/// Windows's refusal to start a program without the call it came from (the whole command line and
/// folder, escaped): what couldn't start, and the system's own words. Anything else stays.
fn plain(e: anyhow::Error, program: &str, folder: &str) -> anyhow::Error {
    let said = e.to_string();
    match said.rsplit_once(" failed: ").filter(|_| said.starts_with("CreateProcessW")) {
        // The folder is there (checked above), but Windows starts nothing in one this long.
        Some((_, why)) if why.ends_with("(os error 267)") => {
            anyhow::anyhow!(
                "{program} couldn't be started in {folder}: Windows can't use that folder, or a path that long. {why}"
            )
        }
        Some((_, why)) => anyhow::anyhow!("{program} couldn't be started: {why}"),
        None => e,
    }
}

/// Gives a program a UTF-8 language when nothing names one. An app started from the Dock has none, and
/// macOS leaves it to the terminal to say: without it zsh and others show é as codes.
fn say_utf8(cmd: &mut portable_pty::CommandBuilder) {
    if !["LC_ALL", "LC_CTYPE", "LANG"].iter().any(|k| cmd.get_env(k).is_some_and(|v| !v.is_empty())) {
        cmd.env("LANG", "en_US.UTF-8");
    }
}

/// cmd.exe looks for a program named without a path in the working folder before the PATH, and
/// that folder is the person's project: a `claude.cmd` there, or a `node.cmd` for an npm shim to
/// pick up, would run instead of the installed one. With this set, cmd doesn't look there.
pub(crate) const NOT_HERE: &str = "NoDefaultCurrentDirectoryInExePath";

/// Whether `program` is a `.cmd` or `.bat`, which Windows hands to cmd.exe: by its name, or by a path
/// without the ending (`C:\tools\tool`), which the system adds.
pub(crate) fn is_script(program: impl AsRef<str>) -> bool {
    let program = program.as_ref();
    let ends = |p: &str| [".cmd", ".bat"].iter().any(|e| p.to_ascii_lowercase().ends_with(e));
    let added = |e: &&str| std::path::Path::new(&format!("{program}{e}")).is_file();
    ends(program) || cfg!(windows) && program.contains(['\\', '/']) && [".cmd", ".bat"].iter().any(|e| added(&e))
}

/// On Windows, finds a program named without a path on `path` the way the system does, so the
/// pty library doesn't: that one takes a file of the exact name first, and npm puts a script
/// for sh named `claude` beside `claude.cmd` ("not a valid Win32 application"). The first folder
/// with an `.exe` or `.com` of the name gives that file's full path. The first with a `.cmd` or
/// `.bat` (what npm installs, which only cmd.exe runs) gives the command through `cmd /c` and
/// that folder, to go first on the program's PATH (`run_argv`). Folders are read as
/// `split_paths` reads them, one in quotes too. Anything else, and every other system, runs as
/// it is.
pub(crate) fn through_cmd(mut argv: Vec<String>, path: &std::ffi::OsStr) -> (Vec<String>, Option<std::path::PathBuf>) {
    if !cfg!(windows) {
        return (argv, None);
    }
    let Some(name) = argv.first().filter(|n| !n.contains(['\\', '/', '.'])).cloned() else { return (argv, None) };
    for dir in std::env::split_paths(path).filter(|d| !d.as_os_str().is_empty()) {
        let found = |ext: &str| Some(dir.join(format!("{name}{ext}"))).filter(|f| f.is_file());
        if let Some(exe) = found(".exe").or_else(|| found(".com")) {
            argv[0] = exe.display().to_string();
            return (argv, None);
        }
        if found(".cmd").or_else(|| found(".bat")).is_some() {
            return (["cmd".to_string(), "/c".into()].into_iter().chain(argv).collect(), Some(dir));
        }
    }
    (argv, None)
}

/// `through_cmd`, for a command line that must reach the program as it is written. cmd.exe reads
/// `&`, `|`, `<`, `>`, `^` and `%` as its own where a word isn't in double quotes, and the line's
/// own quotes can't carry a quote or a `%` (it expands those inside quotes too), so a program
/// found as a `.cmd` or `.bat` is given a word only when it can be quoted whole: one with a quote,
/// a `%` or a control character is refused with words, and one with a cmd character but no space
/// (which nothing would quote) is too. A word with a space is quoted whole, `&&` and `>` inside.
pub(crate) fn through_cmd_whole(argv: Vec<String>, path: &std::ffi::OsStr) -> Result<(Vec<String>, Option<std::path::PathBuf>), String> {
    let first = argv.first().cloned();
    let (out, beside) = through_cmd(argv, path);
    if beside.is_some() {
        let program = first.unwrap_or_default();
        for w in out.iter().skip(2) {
            let special = w.contains(['&', '|', '<', '>', '^', '(', ')']);
            if w.contains(['"', '%']) || w.chars().any(char::is_control) || (special && !w.contains([' ', '\t'])) {
                return Err(format!(
                    "{program} is a .cmd script here, and cmd.exe can't be given the word {w:?} whole: use the path of a {program}.exe as the session's program"
                ));
            }
        }
    }
    Ok((out, beside))
}

/// Console programs started from the GUI must not flash a console window.
#[cfg(windows)]
pub fn no_window(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000) // CREATE_NO_WINDOW
}

fn run_cmd(
    cmd: portable_pty::CommandBuilder,
    (cols, rows): (u16, u16),
    mut rx: UnboundedReceiver<Ctl>,
    mut feed: impl FnMut(&[u8]),
) -> anyhow::Result<()> {
    use portable_pty::{PtySize, native_pty_system};
    let pair = native_pty_system().openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let mut killer = child.clone_killer();
    let reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    // ConPTY keeps the output open until the pseudo console closes, even after the program
    // exits: drop it once the program is gone, so the reader below sees the end.
    let master = Arc::new(Mutex::new(Some(pair.master)));
    let (exited_tx, exited) = std::sync::mpsc::channel::<()>();
    let waiter = {
        let master = master.clone();
        std::thread::spawn(move || {
            let status = child.wait();
            let _ = exited_tx.send(());
            let m = master.lock().unwrap().take();
            drop(m); // outside the lock: closing a pseudo console can take a while
            status
        })
    };
    // Input gets its own thread: a program that stops reading blocks the write, and a blocked
    // write must not keep the tab from closing.
    let (input, keys) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for b in keys {
            if writer.write_all(&b).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        while let Some(c) = rx.blocking_recv() {
            match c {
                Ctl::Input(b) => {
                    let _ = input.send(b);
                }
                Ctl::Resize(cols, rows) => {
                    if let Some(m) = &*master.lock().unwrap() {
                        let _ = m.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
                    }
                }
                Ctl::Sftp(_) | Ctl::Cwd(_) => {}
                Ctl::Close => break,
            }
        }
        // The tab closed. Gracefully first: closing the console hangs the program up
        // (CTRL_CLOSE_EVENT on Windows, SIGHUP elsewhere). Forcefully if it's still there.
        let m = master.lock().unwrap().take();
        drop(m);
        if exited.recv_timeout(std::time::Duration::from_secs(3)).is_err() {
            let _ = killer.kill();
        }
    });
    read_ahead(reader, &mut feed);
    let status = waiter.join().map_err(|_| anyhow::anyhow!("waiting for the program failed"))??;
    // A failing program keeps its tab open, so what it printed can be read.
    if !status.success() {
        return Err(Exited(status.exit_code()).into());
    }
    Ok(())
}

/// The most output waiting for the terminal (as much again may be in its hands): beyond it the program waits,
/// so Ctrl+C stops a flood at once.
const AHEAD: usize = 128 * 1024;

/// Hands a program's output to `feed` until it ends, reading on a thread of its own: a terminal device
/// gives 4 KB at a time, and refills while the last ones are parsed.
fn read_ahead(mut reader: impl Read + Send + 'static, feed: &mut impl FnMut(&[u8])) {
    // What was read, and whether that was all.
    let shared = Arc::new((Mutex::new((Vec::<u8>::new(), false)), std::sync::Condvar::new()));
    let theirs = shared.clone();
    std::thread::spawn(move || {
        let (waiting, turn) = &*theirs;
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            let mut w = turn.wait_while(waiting.lock().unwrap(), |w| w.0.len() >= AHEAD).unwrap();
            w.0.extend_from_slice(&buf[..n]);
            turn.notify_one();
        }
        waiting.lock().unwrap().1 = true;
        turn.notify_one();
    });
    let (waiting, turn) = &*shared;
    let mut got = Vec::new();
    loop {
        {
            let mut w = turn.wait_while(waiting.lock().unwrap(), |w| w.0.is_empty() && !w.1).unwrap();
            if w.0.is_empty() {
                return;
            }
            std::mem::swap(&mut got, &mut w.0);
            turn.notify_one();
        }
        // In pieces: `feed` holds the tab's lock, and a frame or a key waits for it.
        got.chunks(64 * 1024).for_each(&mut *feed);
        got.clear();
    }
}

/// A tab's program ended with an error code.
#[derive(Debug)]
struct Exited(u32);

impl std::fmt::Display for Exited {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the program exited with code {}", self.0)
    }
}

impl std::error::Error for Exited {}

/// Sends what's typed to a serial line until the tab closes (Ok) or the line fails. A slow line whose
/// buffer is full (a paste still going out) only takes longer; the close is seen meanwhile.
fn type_out(rx: &mut UnboundedReceiver<Ctl>, line: &mut impl Write) -> std::io::Result<()> {
    let mut left: Vec<u8> = vec![];
    let mut closing = false;
    while !closing {
        let mut next = if left.is_empty() { Some(rx.blocking_recv().unwrap_or(Ctl::Close)) } else { rx.try_recv().ok() };
        while let Some(c) = next {
            match c {
                Ctl::Input(b) => left.extend(b),
                Ctl::Close => closing = true,
                Ctl::Resize(..) | Ctl::Sftp(_) | Ctl::Cwd(_) => {}
            }
            next = rx.try_recv().ok().filter(|_| !closing);
        }
        while !left.is_empty() {
            match line.write(&left) {
                Ok(n) if n > 0 => drop(left.drain(..n)),
                Err(e) if !matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => return Err(e),
                // Full: nothing went out in the port's timeout.
                _ => break,
            }
        }
    }
    Ok(())
}

fn run_serial(
    port: &str,
    baud: u32,
    mut rx: UnboundedReceiver<Ctl>,
    mut feed: impl FnMut(&[u8]),
) -> anyhow::Result<()> {
    let mut port = serialport::new(port, baud).timeout(std::time::Duration::from_millis(100)).open().map_err(|e| {
        use serialport::ErrorKind::{Io, NoDevice};
        match e.kind() {
            NoDevice | Io(std::io::ErrorKind::NotFound) => {
                anyhow::anyhow!("{port} isn't there: check the port's name, and that the device is plugged in")
            }
            _ => anyhow::anyhow!("couldn't open {port}: {e}"),
        }
    })?;
    let mut writer = port.try_clone()?;
    let closed = Arc::new(AtomicBool::new(false));
    let closed2 = closed.clone();
    let typing = std::thread::spawn(move || {
        let r = type_out(&mut rx, &mut writer);
        closed2.store(true, Ordering::Relaxed);
        r
    });
    let mut buf = [0u8; 4096];
    while !closed.load(Ordering::Relaxed) {
        match port.read(&mut buf) {
            Ok(n) => feed(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e.into()),
        }
    }
    // The tab closed, or the line failed, which is said in the tab.
    typing.join().map_err(|_| anyhow::anyhow!("writing to the port failed"))??;
    Ok(())
}

/// The text from physical row `start` on, at most its last `max` lines with text. The screen's
/// blank rows below the prompt don't count: on a tall screen right after `clear`, the last `max`
/// rows can all be blank (`run … until` once returned nothing that way).
fn rows_text(screen: &wezterm_term::Screen, start: usize, max: usize) -> String {
    let total = screen.scrollback_rows();
    let start = start.max(total.saturating_sub(max + screen.physical_rows));
    let mut text: Vec<String> =
        screen.lines_in_phys_range(start..total).iter().map(|l| l.as_str().trim_end().to_string()).collect();
    while text.last().is_some_and(String::is_empty) {
        text.pop();
    }
    text.split_off(text.len().saturating_sub(max)).join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command's output is found below its line even on a screen taller than the line limit,
    /// with only blank rows under it (as right after `clear`).
    #[test]
    fn text_from_skips_blank_rows_below() {
        let mut i = inner(40, 80, None);
        i.term.advance_bytes("\x1b[H\x1b[2J$ ");
        let s = i.term.screen();
        let from = s.visible_row_to_stable_row(i.term.cursor_pos().y);
        i.term.advance_bytes("echo marker\r\nmarker\r\n$ ");
        let s = i.term.screen();
        let at = |r| s.stable_row_to_phys(r).unwrap();
        assert_eq!(rows_text(s, at(from), 50), "$ echo marker\nmarker\n$");
        assert_eq!(rows_text(s, at(from + 1), 50), "marker\n$");
        assert_eq!(rows_text(s, at(from), 2), "marker\n$");
        assert_eq!(rows_text(s, 0, 1), "$");
    }

    /// Ctrl+Alt and a letter is a chord (Emacs's C-M-f).
    #[test]
    fn ctrl_alt_is_a_chord() {
        let key = |key: &str, ctrl, alt| keycode(&Key { key: key.into(), ctrl, alt, shift: false, meta: false });
        assert_eq!(key("f", true, true), Some(KeyCode::Char('f')));
        assert_eq!(key("f", false, true), Some(KeyCode::Char('f')));
        assert_eq!(key("f", false, false), None, "comes as text");
    }

    /// A program gets a UTF-8 language only where none is named.
    #[test]
    fn a_language_only_where_there_is_none() {
        let lang = |set: &[(&str, &str)]| {
            let mut cmd = portable_pty::CommandBuilder::new("sh");
            cmd.env_clear();
            set.iter().for_each(|(k, v)| cmd.env(k, v));
            say_utf8(&mut cmd);
            cmd.get_env("LANG").map(|v| v.to_string_lossy().into_owned())
        };
        assert_eq!(lang(&[]).as_deref(), Some("en_US.UTF-8"));
        assert_eq!(lang(&[("LANG", "")]).as_deref(), Some("en_US.UTF-8"));
        assert_eq!(lang(&[("LANG", "el_GR.UTF-8")]).as_deref(), Some("el_GR.UTF-8"));
        assert_eq!(lang(&[("LC_ALL", "C")]), None, "the person's choice");
    }

    /// Host and user stay PowerShell string literals, whatever quotes they hold.
    #[test]
    fn winrm_command() {
        let argv = winrm_argv("srv'; calc; '", 5986, "CORP\\o\u{2019}brien", true, true);
        assert_eq!(&argv[1..5], ["-NoLogo", "-NoProfile", "-NoExit", "-Command"]);
        assert_eq!(
            argv[5],
            "try { $c = [pscredential]::new('CORP\\o\u{2019}\u{2019}brien', [Net.NetworkCredential]::new('', $env:XTERMIUM_WINRM_PASSWORD).SecurePassword); \
             Remove-Item Env:XTERMIUM_WINRM_PASSWORD; \
             Enter-PSSession -ComputerName 'srv''; calc; ''' -Port 5986 -Credential $c -UseSSL \
             -SessionOption (New-PSSessionOption -SkipCACheck -SkipCNCheck -SkipRevocationCheck) -ErrorAction Stop } \
             catch { $_; if ($_.Exception.ErrorCode -in 5, 1326) { exit 2 }; exit 1 }"
        );
        assert_eq!(
            winrm_argv("h", 5985, "", false, true)[5],
            "try { Enter-PSSession -ComputerName 'h' -Port 5985 -ErrorAction Stop } catch { $_; if ($_.Exception.ErrorCode -in 5, 1326) { exit 2 }; exit 1 }"
        );
    }

    /// VS Code opens an SSH folder through Remote-SSH, naming the host as the extension does.
    #[test]
    fn vscode_folders() {
        let ssh = |host: &str, user: &str, port: u16| {
            let mut s = crate::config::Ssh::default();
            (s.target.host, s.target.user, s.target.port) = (host.into(), user.into(), port);
            Kind::Ssh(s)
        };
        assert_eq!(code_args(&ssh("pve", "", 22), "/etc/pve", "").unwrap(), ["--folder-uri", "vscode-remote://ssh-remote+pve/etc/pve"]);
        // {"hostName":"Web01","user":"root","port":2222}, the default user standing in for none
        let hex = "7b22686f73744e616d65223a225765623031222c2275736572223a22726f6f74222c22706f7274223a323232327d";
        assert_eq!(
            code_args(&ssh("Web01", "", 2222), "/srv/my app#1", "root").unwrap()[1],
            format!("vscode-remote://ssh-remote+{hex}/srv/my%20app%231")
        );
        assert!(code_args(&Kind::Telnet { host: "h".into(), port: 23 }, "/", "").is_err());
    }

    /// A folder the shell names is not looked at when it is spelled as a network one. (The folder
    /// here is a real one spelled so, which needs no server.)
    #[cfg(windows)]
    #[test]
    fn a_network_folder_from_output_is_not_opened() {
        let start = crate::config::dir().join("unc-test");
        std::fs::create_dir_all(&start).unwrap();
        let named = format!(r"\\?\{}", dunce::canonicalize(&start).unwrap().display());
        assert!(std::path::Path::new(&named).is_dir());
        let shell = Kind::Shell { program: Default::default(), dir: Default::default() };
        for cwd in [named.clone(), named.replace('\\', "/")] {
            assert_ne!(code_args(&shell, &cwd, "").unwrap(), [cwd]);
        }
    }

    /// A log's first line names the command line, and leaves out of it what the rows would.
    #[test]
    fn a_logs_header_leaves_secrets_out() {
        let key = format!("sk-{}-{}", "ant", "q".repeat(30));
        let own = "ACME-1234";
        let session: Session = serde_json::from_value(serde_json::json!({
            "name": "head",
            "kind": { "type": "agent", "tool": "custom", "args": format!("tool --api-key={key} {own}") },
        }))
        .unwrap();
        let path = logs_dir().join("header-test.log.txt");
        let leave_out = Arc::new(vec![regex::Regex::new("ACME-[0-9]{4}").unwrap()]);
        drop(
            Log::open(&session, &LogTo { path: path.display().to_string(), leave_out, ..Default::default() }).unwrap(),
        );
        let mut said = String::new();
        for _ in 0..500 {
            said = std::fs::read_to_string(&path).unwrap_or_default();
            if said.ends_with("\n\n") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(said.contains("--api-key=") && said.contains("[left out]"), "{said:?}");
        assert!(!said.contains(&key) && !said.contains(own), "{said:?}");
    }

    /// Closing the tab ends a local program that's busy and never reads its input.
    #[test]
    fn closing_ends_a_busy_program() {
        let (tx, rx) = unbounded_channel();
        let prog = if cfg!(windows) { "ping -n 60 127.0.0.1" } else { "sleep 60" };
        let run = std::thread::spawn(move || run_pty(prog, "", "xterm-256color", (80, 24), rx, |_| {}));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let start = std::time::Instant::now();
        // Typing it can't read, then the close.
        for _ in 0..200 {
            let _ = tx.send(Ctl::Input(vec![b'x'; 4096]));
        }
        tx.send(Ctl::Close).unwrap();
        while !run.is_finished() {
            assert!(start.elapsed().as_secs() < 8, "the program outlived its tab");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// A program that is only a `.cmd` on the PATH goes through cmd on Windows; an `.exe`, a path,
    /// or another system runs as given.
    #[test]
    fn npm_shims_go_through_cmd() {
        let dir = crate::config::dir().join("shim-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("claude.cmd"), "@echo off
").unwrap();
        std::fs::write(dir.join("codex.cmd"), "@echo off
").unwrap();
        std::fs::write(dir.join("codex.exe"), "").unwrap();
        // npm's script for sh sits beside the `.cmd`: the pty library would start that one.
        std::fs::write(dir.join("claude"), "#!/bin/sh").unwrap();
        let path = dir.to_string_lossy().into_owned();
        let argv = |p: &str| vec![p.to_string(), "--model".into(), "x".into()];
        let on = |p: &str, path: &str| through_cmd(argv(p), std::ffi::OsStr::new(path));
        if cfg!(windows) {
            let through = (vec!["cmd".to_string(), "/c".into(), "claude".into(), "--model".into(), "x".into()], Some(dir.clone()));
            assert_eq!(on("claude", &path), through, "through cmd, with the folder for its PATH");
            assert_eq!(on("claude", &format!("C:/nowhere;\"{path}\"")), through, "a folder the PATH names in quotes too");
            let exe = dir.join("codex.exe").display().to_string();
            assert_eq!(on("codex", &path), (vec![exe, "--model".into(), "x".into()], None), "an exe of that name, by its full path");
        } else {
            assert_eq!(on("claude", &path), (argv("claude"), None));
        }
        assert_eq!(on("aider", &path), (argv("aider"), None), "not there at all: left for the error message");
        assert_eq!(on("C:/tools/claude.cmd", &path), (argv("C:/tools/claude.cmd"), None), "a path is run as it is");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A program starts in a terminal of the tab's size: one started again (R) hears of no resize.
    #[test]
    fn starts_at_the_tabs_size() {
        let (tx, rx) = unbounded_channel();
        let mut out = vec![];
        let argv: &[&str] = if cfg!(windows) { &["cmd", "/c", "mode", "con"] } else { &["sh", "-c", "stty size"] };
        let _ = run_argv(argv.iter().map(|s| s.to_string()).collect(), vec![], "", "xterm-256color", (133, 47), rx, |b| {
            if b.windows(4).any(|w| w == b"\x1b[6n") {
                let _ = tx.send(Ctl::Input(b"\x1b[1;1R".to_vec()));
            }
            out.extend_from_slice(b);
        });
        let out = String::from_utf8_lossy(&out).into_owned();
        assert!(out.contains("133") && out.contains("47"), "{out}");
    }

    /// In a Flatpak a program runs on the host with a terminal of its own: it hears of a resize and of Ctrl+C, and
    /// closing the tab ends it (flatpak.rs). Only checked inside one; elsewhere it passes.
    #[cfg(unix)]
    #[test]
    fn a_program_on_the_host_has_a_real_terminal() {
        if !crate::flatpak::inside() {
            return;
        }
        let (tx, rx) = unbounded_channel();
        let seen = Arc::new(Mutex::new(String::new()));
        let s = seen.clone();
        let script = r#"trap 'echo WINCH $(stty size)' WINCH; trap 'echo GOT_INT' INT; echo "ready $$ $XT_VAR"; while :; do sleep 0.1; done"#;
        let argv = ["sh", "-c", script].map(String::from).to_vec();
        let job = std::thread::spawn(move || run_argv(argv, vec![("XT_VAR".into(), "it's set".into())], "/tmp", "xterm-256color", (80, 24), rx, move |b| s.lock().unwrap().push_str(&String::from_utf8_lossy(b))));
        let wait = |what: &str| {
            for _ in 0..100 {
                if seen.lock().unwrap().contains(what) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            panic!("never saw {what:?} in {:?}", seen.lock().unwrap());
        };
        wait("it's set");
        tx.send(Ctl::Resize(100, 40)).unwrap();
        wait("WINCH 40 100");
        tx.send(Ctl::Input(vec![3])).unwrap();
        wait("GOT_INT");
        tx.send(Ctl::Close).unwrap();
        let end = std::time::Instant::now();
        while !job.is_finished() {
            assert!(end.elapsed().as_secs() < 8, "closing the tab doesn't end the program");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// A serial line that takes a few bytes at a time, and none for a while, still gets all that was
    /// typed; one that fails says so; and a full one doesn't keep the tab from closing.
    #[test]
    fn a_slow_serial_line_gets_everything() {
        struct Line(Vec<u8>, usize, Option<std::io::ErrorKind>);
        impl Write for Line {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1 += 1;
                if let Some(k) = self.2 {
                    return Err(k.into());
                }
                if !self.1.is_multiple_of(3) {
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                let n = b.len().min(7);
                self.0.extend(&b[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (tx, mut rx) = unbounded_channel();
        tx.send(Ctl::Input(b"interface eth0\r description uplink".to_vec())).unwrap();
        tx.send(Ctl::Input(b"\r".to_vec())).unwrap();
        let later = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let _ = tx.send(Ctl::Close);
        });
        let mut line = Line(vec![], 0, None);
        type_out(&mut rx, &mut line).unwrap();
        assert_eq!(line.0, b"interface eth0\r description uplink\r");
        later.join().unwrap();
        let typed = |k| {
            let (tx, mut rx) = unbounded_channel();
            tx.send(Ctl::Input(b"x".to_vec())).unwrap();
            tx.send(Ctl::Close).unwrap();
            type_out(&mut rx, &mut Line(vec![], 0, Some(k)))
        };
        assert!(typed(std::io::ErrorKind::BrokenPipe).is_err());
        assert!(typed(std::io::ErrorKind::TimedOut).is_ok(), "stuck, and the tab closed");
    }

    /// A terminal whose `frames` run (with what changed, and what shows it), and how many messages
    /// its window has got.
    struct Framed {
        inner: Arc<Mutex<Inner>>,
        notify: Arc<Notify>,
        shown: Arc<Notify>,
        sent: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Framed {
        fn new() -> Self {
            let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let s = sent.clone();
            let out = Channel::new(move |_| {
                s.fetch_add(1, Ordering::Relaxed);
                Ok(())
            });
            let (inner, notify, shown) = (Arc::new(Mutex::new(inner(200, 60, None))), Arc::new(Notify::new()), Arc::new(Notify::new()));
            tokio::spawn(frames(inner.clone(), notify.clone(), shown.clone(), Arc::new(Mutex::new(out))));
            Self { inner, notify, shown, sent }
        }

        fn output(&self, b: &[u8]) {
            self.inner.lock().unwrap().output(b);
            self.notify.notify_one();
        }

        fn sent(&self) -> usize {
            self.sent.load(Ordering::Relaxed)
        }

        /// Messages sent in `ms` of output that keeps coming.
        async fn flood(&self, ms: u64) -> usize {
            let (from, start, mut n) = (self.sent(), std::time::Instant::now(), 0);
            while start.elapsed().as_millis() < ms as u128 {
                self.output(format!("\x1b[32mINFO\x1b[0m worker[{n}] GET /api/v4/jobs/{n} 200 user=root ok\r\n").as_bytes());
                n += 1;
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            self.sent() - from
        }
    }

    /// Frames of a tab nobody sees come seldom, and at full speed again once it's shown, or while a
    /// Co-op ring shares it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hidden_tab_gets_few_frames() {
        let tab = Framed::new();
        assert!(tab.flood(500).await > 10, "on screen");
        tab.inner.lock().unwrap().seen = false;
        tab.flood(50).await;
        let hidden = tab.flood(750).await;
        assert!((1..=5).contains(&hidden), "hidden: {hidden}");
        // Shown while it waits: what it missed comes at once.
        tab.output(b"last words");
        let from = tab.sent();
        tab.inner.lock().unwrap().seen = true;
        tab.shown.notify_one();
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        assert!(tab.sent() > from, "the wait is cut short");
        tab.inner.lock().unwrap().seen = false;
        let (tx, _rx) = unbounded_channel();
        tab.inner.lock().unwrap().set_share(Some(tx));
        tab.flood(300).await;
        assert!(tab.flood(500).await > 10, "shared");
    }

    /// Frames a second a flood makes, on screen and hidden, and how late a typed key's echo comes:
    /// `cargo test --release bench_frames -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn bench_frames() {
        use std::time::{Duration, Instant};
        let tab = Framed::new();
        for seen in [true, false] {
            tab.inner.lock().unwrap().seen = seen;
            tab.flood(500).await;
            println!("seen {seen}: {:.0} frames/s", tab.flood(3000).await as f64 / 3.0);
        }
        tab.inner.lock().unwrap().seen = true;
        tokio::time::sleep(Duration::from_millis(400)).await;
        let mut worst = Duration::ZERO;
        for _ in 0..30 {
            let (from, t) = (tab.sent(), Instant::now());
            tab.output(b"x");
            while tab.sent() == from {
                std::hint::spin_loop();
            }
            worst = worst.max(t.elapsed());
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        println!("a typed key's echo: {worst:?} at worst");
        for ms in [8, 12, 16] {
            let t = Instant::now();
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            println!("a pause of {ms} ms takes {:?}", t.elapsed() / 50);
        }
    }

    /// How long a search of the longest scrollback takes, and holds the terminal at most:
    /// `cargo test --release bench_find -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_find() {
        use std::time::{Duration, Instant};
        let mut i = inner(120, 50, None);
        i.look.scrollback = 200_000;
        i.term = new_term(&i.look, i.writer.clone());
        let size = terminal_size(&i);
        i.term.resize(size);
        for n in 0..200_000 {
            i.term.advance_bytes(format!("2026-10-13T12:00:00Z INFO worker[{n}] GET /api/v4/jobs/{n} 200 user=root took {}ms ok\r\n", n % 977));
        }
        let t = Instant::now();
        println!("{} rows in one go: {} hits, {:?}", i.term.screen().scrollback_rows(), search(&i.term, "jobs/77 ", false).len(), t.elapsed());
        let f = Finder { inner: Arc::new(Mutex::new(i)), notify: Arc::new(Notify::new()) };
        let (inner, done) = (f.inner.clone(), Arc::new(AtomicBool::new(false)));
        let d = done.clone();
        let waits = std::thread::spawn(move || {
            let mut worst = Duration::ZERO;
            while !d.load(Ordering::Relaxed) {
                let t = Instant::now();
                drop(inner.lock().unwrap());
                worst = worst.max(t.elapsed());
                std::thread::sleep(Duration::from_millis(1));
            }
            worst
        });
        for step in [0, -1] {
            let t = Instant::now();
            println!("in slices, step {step}: {:?}, {:?}", f.find("jobs/77 ", false, step), t.elapsed());
        }
        done.store(true, Ordering::Relaxed);
        println!("longest wait for the terminal meanwhile: {:?}", waits.join().unwrap());
    }

    /// A program's error code reaches the caller: WinRM forgets a refused password by it.
    #[test]
    fn exit_code_is_kept() {
        let (tx, rx) = unbounded_channel();
        // ConPTY asks where the cursor is before the program starts: the terminal's answer.
        let feed = move |b: &[u8]| {
            if b.windows(4).any(|w| w == b"\x1b[6n") {
                let _ = tx.send(Ctl::Input(b"\x1b[1;1R".to_vec()));
            }
        };
        let argv: &[&str] = if cfg!(windows) { &["cmd", "/c", "exit", "2"] } else { &["sh", "-c", "exit 2"] };
        let e = run_argv(argv.iter().map(|s| s.to_string()).collect(), vec![], "", "xterm-256color", (80, 24), rx, feed).unwrap_err();
        assert_eq!(e.downcast_ref::<Exited>().map(|e| e.0), Some(WINRM_REFUSED), "{e:#}");
    }

    /// A file in the working folder (a cloned project) named like the program, or like what its
    /// `.cmd` shim starts (`node`), is not run instead of the one on the PATH.
    #[cfg(windows)]
    #[test]
    fn the_working_folder_is_not_searched_by_cmd() {
        let top = std::env::temp_dir().join(format!("xtm-here-{}", std::process::id()));
        let (bin, work) = (top.join("bin"), top.join("work"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(bin.join("xtmagent.cmd"), "@echo AGENT-REAL\r\n@call xtmnode\r\n").unwrap();
        std::fs::write(bin.join("xtmnode.cmd"), "@echo NODE-REAL\r\n").unwrap();
        std::fs::write(work.join("xtmagent.cmd"), "@echo AGENT-PLANTED\r\n").unwrap();
        std::fs::write(work.join("xtmnode.cmd"), "@echo NODE-PLANTED\r\n").unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        // by its name, and by the shim's own path (a custom command)
        for program in ["xtmagent".to_string(), bin.join("xtmagent.cmd").display().to_string()] {
            let (tx, rx) = unbounded_channel();
            let out = Arc::new(Mutex::new(Vec::<u8>::new()));
            let o = out.clone();
            let feed = move |b: &[u8]| {
                if b.windows(4).any(|w| w == b"\x1b[6n") {
                    let _ = tx.send(Ctl::Input(b"\x1b[1;1R".to_vec()));
                }
                o.lock().unwrap().extend_from_slice(b);
            };
            let env = vec![("PATH".into(), path.to_string_lossy().into_owned())];
            run_argv(vec![program], env, work.to_str().unwrap(), "xterm-256color", (200, 24), rx, feed).unwrap();
            let text = String::from_utf8_lossy(&out.lock().unwrap()).into_owned();
            assert!(text.contains("AGENT-REAL") && text.contains("NODE-REAL") && !text.contains("PLANTED"), "{text:?}");
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    /// A pinned container's tab runs the argv of `containers::argv` through the same path as a shell
    /// does: a `docker.cmd` (found on the PATH, started by cmd.exe) gets the shell line whole, `&&`
    /// and `>` in it, and the tab's own words are said when one can't be given whole.
    #[cfg(windows)]
    #[test]
    fn a_pinned_containers_tab_gives_a_cmd_script_its_line_whole() {
        use crate::config::{Engine, Kind, Pin, PinOpen, Portable};
        let dir = std::env::temp_dir().join(format!("xtm-ct3-term-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("docker.cmd"), "@echo ARGS %*\r\n").unwrap();
        let kind = |shell: &str| Kind::Containers {
            engine: Engine::Docker,
            on: String::new(),
            context: String::new(),
            namespace: String::new(),
            program: Portable::default(),
            shell: shell.into(),
            pin: Some(Pin { name: "web".into(), container: String::new(), open: PinOpen::Shell }),
            via: None,
        };
        let (argv, server, program) = crate::containers::pinned(&kind("")).unwrap();
        assert!(server.is_none() && program == "docker");
        let path = std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
        let (_, beside) = through_cmd_whole(argv.clone(), &path).unwrap();
        assert!(beside.is_some(), "found as a .cmd");
        let (tx, rx) = unbounded_channel();
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        let o = out.clone();
        let feed = move |b: &[u8]| {
            if b.windows(4).any(|w| w == b"\x1b[6n") {
                let _ = tx.send(Ctl::Input(b"\x1b[1;1R".to_vec()));
            }
            o.lock().unwrap().extend_from_slice(b);
        };
        run_argv(argv, vec![("PATH".into(), path.to_string_lossy().into_owned())], "", "xterm-256color", (200, 24), rx, feed).unwrap();
        let text = String::from_utf8_lossy(&out.lock().unwrap()).into_owned();
        assert!(text.contains("ARGS exec -it web sh -c \"command -v bash >/dev/null 2>&1 && exec bash || exec sh\""), "{text:?}");
        // a shell of the session that cmd.exe could take as its own is refused, with words
        let (argv, ..) = crate::containers::pinned(&kind("sh -c a|b")).unwrap();
        let e = through_cmd_whole(argv, &path).unwrap_err();
        assert!(e.contains(".cmd script"), "{e}");
        // A Unicode space is one nothing quotes, so it doesn't make a word with a cmd character safe.
        assert!(through_cmd_whole(vec!["docker".into(), "x\u{3000}|whoami".into()], &path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A pinned container that isn't there ends its tab with one plain sentence, one way to try again
    /// (R, which only a key press does) and one to open the place (O); no retry on its own.
    #[test]
    fn a_pin_that_leads_nowhere_says_so() {
        use crate::containers::Pinned;
        let pin = |logs| Pinned { name: "api".into(), place: "web1".into(), logs };
        let screen = |i: &Inner| rows_text(i.term.screen(), 0, 40);
        let mut i = inner(120, 40, None);
        i.begin_run();
        i.output(b"Error response from daemon: No such container: api\r\n");
        i.stopped(Err(Exited(1).into()), Some(&pin(false)));
        let text = screen(&i);
        assert!(text.contains("There is no container named api on web1."), "{text}");
        assert!(!text.contains("exited with code"), "the sentence says it, not the code: {text}");
        assert_eq!(text.matches("to restart session").count(), 1, "one Reconnect: {text}");
        assert!(text.contains("Press O to open the place"), "{text}");
        assert!(!i.alive && !i.ended && !i.lost, "it stays open, and isn't a lost connection");
        assert!(i.refused, "so the page doesn't try again by itself");

        // The same over a server: the program's code comes in the error of the connection
        let mut i = inner(120, 40, None);
        i.begin_run();
        i.output(b"Error response from daemon: No such container: api\r\n");
        i.stopped(Err(ssh::Ended { code: 1, tail: String::new() }.into()), Some(&pin(false)));
        assert!(screen(&i).contains("There is no container named api on web1.") && i.refused);

        // What an earlier attempt left on the screen is not this run's: a shell that worked and ended with 1
        let mut i = inner(120, 40, None);
        i.output(b"Error response from daemon: No such container: api\r\n");
        i.begin_run();
        i.output(b"root@x:/# exit 1\r\n");
        i.stopped(Err(Exited(1).into()), Some(&pin(false)));
        let text = screen(&i);
        assert!(text.contains("exited with code 1") && !i.refused, "{text}");
        assert!(!text.contains("There is no container named"), "{text}");
        // a shell whose own output holds the words, and a message about another container
        for printed in ["root@x:/# echo No such container: api\r\nNo such container: api\r\nroot@x:/# exit 1\r\n", "Error response from daemon: No such container: other\r\n"] {
            let mut i = inner(120, 40, None);
            i.begin_run();
            i.output(printed.as_bytes());
            i.stopped(Err(Exited(1).into()), Some(&pin(false)));
            assert!(!screen(&i).contains("There is no container named") && !i.refused, "{printed}");
        }

        // Docker's own words stay for a container that is there but not running
        let mut i = inner(120, 40, None);
        i.begin_run();
        i.output(b"Error response from daemon: container 5f2 is not running\r\n");
        i.stopped(Err(Exited(1).into()), Some(&pin(false)));
        let text = screen(&i);
        assert!(text.contains("is not running") && text.contains("exited with code 1") && !text.contains("There is no container"), "{text}");

        // Logs that end keep their tab; a shell that was left closes it
        let mut i = inner(120, 40, None);
        i.stopped(Ok(()), Some(&pin(true)));
        assert!(!i.ended && screen(&i).contains("The logs of api on web1 ended."));
        let mut i = inner(120, 40, None);
        i.stopped(Ok(()), Some(&pin(false)));
        assert!(i.ended);

        // No place to open from a tab that isn't a pin's
        let mut i = inner(120, 40, None);
        i.stopped(Err(Exited(1).into()), None);
        assert!(!screen(&i).contains("open the place"));
    }

    /// The same through a program: a fake `docker.cmd` that answers as Docker 29 does.
    #[cfg(windows)]
    #[test]
    fn a_pin_that_leads_nowhere_says_so_through_a_program() {
        let dir = std::env::temp_dir().join(format!("xtm-ct5-term-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("docker.cmd"), "@echo Error response from daemon: No such container: api\r\n@exit /b 1\r\n").unwrap();
        let path = std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
        let (tx, rx) = unbounded_channel();
        let i = Arc::new(Mutex::new(inner(120, 40, None)));
        let fed = i.clone();
        let feed = move |b: &[u8]| {
            if b.windows(4).any(|w| w == b"\x1b[6n") {
                let _ = tx.send(Ctl::Input(b"\x1b[1;1R".to_vec()));
            }
            fed.lock().unwrap().output(b);
        };
        let argv = vec!["docker".to_string(), "exec".into(), "-it".into(), "api".into(), "sh".into()];
        let r = run_argv(argv, vec![("PATH".into(), path.to_string_lossy().into_owned())], "", "xterm-256color", (120, 40), rx, feed);
        let pin = crate::containers::Pinned { name: "api".into(), place: "web1".into(), logs: false };
        let mut i = i.lock().unwrap();
        i.stopped(r, Some(&pin));
        let text = rows_text(i.term.screen(), 0, 40);
        assert!(text.contains("There is no container named api on web1.") && i.refused, "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Docker on this computer: the list, a shell, the logs, start, stop and details, on containers
    /// the test makes itself (`xtm-ct3-…`, from images already here, ports on 127.0.0.1 only) and
    /// removes with their volumes. Never touches another container.
    /// `cargo test live_docker_here -- --ignored --nocapture`
    #[test]
    #[ignore = "needs Docker, and the images nginx:alpine and debian:12"]
    fn live_docker_here() {
        use crate::containers::{ItemKind, PlaceTab, Runner, Target};
        let docker = |args: &[&str]| {
            let o = std::process::Command::new("docker").args(args).output().unwrap();
            (o.status.success(), String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        struct Clean;
        impl Drop for Clean {
            fn drop(&mut self) {
                for n in ["xtm-ct3-web", "xtm-ct3-env", "xtm-ct3-done"] {
                    let _ = std::process::Command::new("docker").args(["rm", "-f", "-v", n]).output();
                }
            }
        }
        let _clean = Clean;
        assert!(docker(&["run", "-d", "--name", "xtm-ct3-web", "-p", "127.0.0.1:18383:80", "nginx:alpine"]).0);
        assert!(docker(&["run", "-d", "--name", "xtm-ct3-env", "-e", "POSTGRES_PASSWORD=abc", "debian:12", "sleep", "300"]).0);
        assert!(docker(&["run", "--name", "xtm-ct3-done", "debian:12", "echo", "xtm-logged-line"]).0);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (place, _) = crate::containers::place_of(&Kind::Containers {
            engine: crate::config::Engine::Docker,
            on: String::new(),
            context: String::new(),
            namespace: String::new(),
            program: Default::default(),
            shell: String::new(),
            pin: None,
            via: None,
        })
        .unwrap();
        let tab = PlaceTab::new(place, Runner::here());
        let t = |n: &str| Target { kind: ItemKind::Container, name: n.into(), container: String::new(), namespace: String::new(), id: String::new(), elsewhere: String::new(), owner: String::new() };
        let listed = rt.block_on(tab.list()).unwrap();
        println!("context {:?}, {} containers, said {:?}", listed.context, listed.items.len(), listed.said);
        let web = listed.items.iter().find(|i| i.name == "xtm-ct3-web").unwrap();
        assert!(web.running && web.ports == "18383→80", "{web:?}");
        assert!(!listed.context.is_empty());
        // stop, start: through the program, in the context the list came with
        assert_eq!(rt.block_on(tab.act(&t("xtm-ct3-web"), "stop", &listed.context)).unwrap(), "xtm-ct3-web");
        let after = rt.block_on(tab.list()).unwrap();
        assert!(!after.items.iter().find(|i| i.name == "xtm-ct3-web").unwrap().running, "the list after an action is fresh");
        assert_eq!(rt.block_on(tab.act(&t("xtm-ct3-web"), "start", &listed.context)).unwrap(), "xtm-ct3-web");
        // details: the engine's text, the password's value left out
        let d = rt.block_on(tab.act(&t("xtm-ct3-env"), "details", &listed.context)).unwrap();
        assert!(d.contains("POSTGRES_PASSWORD=[left out]") && !d.contains("=abc"), "{d}");
        assert!(d.contains("\"Image\": \"debian:12\"") || d.contains("debian:12"), "the rest stays");
        // a shell and the logs, as the tabs run them (a pseudo console, the terminal answering its first question)
        let run = |argv: Vec<String>, typed: &str| {
            let (tx, rx) = unbounded_channel();
            let out = Arc::new(Mutex::new(Vec::<u8>::new()));
            let o = out.clone();
            let (feed_tx, typed) = (tx.clone(), typed.to_string());
            let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let feed = move |b: &[u8]| {
                if b.windows(4).any(|w| w == b"\x1b[6n") {
                    let _ = feed_tx.send(Ctl::Input(b"\x1b[1;1R".to_vec()));
                }
                o.lock().unwrap().extend_from_slice(b);
                if !typed.is_empty() && !sent.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let (tx, typed) = (feed_tx.clone(), typed.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        let _ = tx.send(Ctl::Input(typed.into_bytes()));
                    });
                }
            };
            let r = run_argv(argv, vec![], "", "xterm-256color", (200, 24), rx, feed);
            drop(tx);
            (r, String::from_utf8_lossy(&out.lock().unwrap()).into_owned())
        };
        let pin = |name: &str, open| {
            crate::containers::pinned(&Kind::Containers {
                engine: crate::config::Engine::Docker,
                on: String::new(),
                context: listed.context.clone(),
                namespace: String::new(),
                program: Default::default(),
                shell: String::new(),
                pin: Some(crate::config::Pin { name: name.into(), container: String::new(), open }),
                via: None,
            })
            .unwrap()
            .0
        };
        let (r, text) = run(pin("xtm-ct3-done", crate::config::PinOpen::Logs), "");
        r.unwrap();
        assert!(text.contains("xtm-logged-line"), "{text:?}");
        let (r, text) = run(pin("xtm-ct3-env", crate::config::PinOpen::Shell), "echo shell-says-$((6*7)) && exit\r");
        r.unwrap();
        assert!(text.contains("shell-says-42"), "{text:?}");
        // a container that isn't there ends the tab with docker's words and a code
        let (r, text) = run(pin("xtm-ct3-nothing", crate::config::PinOpen::Shell), "");
        assert!(r.is_err() && text.contains("No such container"), "{r:?} {text:?}");
    }

    /// Docker over SSH: a throwaway server on this computer (XTERMIUM_TEST_SSHD_PORT, user sotiris, password pw, commands run by Git Bash
    /// with a `docker-slow` that sleeps on its PATH) in front of this computer's Docker. List, an action, a shell, logs, a program that
    /// isn't there and one that takes too long, on containers of the test's own (`xtm-ct3-…`).
    #[test]
    #[ignore = "needs Docker and the throwaway server of the containers live test"]
    fn live_docker_over_ssh() {
        use crate::containers::{ItemKind, PlaceTab, Runner, Target};
        let port: u16 = std::env::var("XTERMIUM_TEST_SSHD_PORT").unwrap().parse().unwrap();
        let _home = ssh::tests::test_home();
        struct Clean;
        impl Drop for Clean {
            fn drop(&mut self) {
                for n in ["xtm-ct3-web", "xtm-ct3-env", "xtm-ct3-done"] {
                    let _ = std::process::Command::new("docker").args(["rm", "-f", "-v", n]).output();
                }
            }
        }
        let _clean = Clean;
        let docker = |args: &[&str]| assert!(std::process::Command::new("docker").args(args).output().unwrap().status.success());
        docker(&["run", "-d", "--name", "xtm-ct3-web", "-p", "127.0.0.1:18384:80", "nginx:alpine"]);
        docker(&["run", "-d", "--name", "xtm-ct3-env", "-e", "POSTGRES_PASSWORD=abc", "debian:12", "sleep", "300"]);
        docker(&["run", "--name", "xtm-ct3-done", "debian:12", "echo", "xtm-logged-line"]);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let endpoint = crate::config::Endpoint { host: "127.0.0.1".into(), port, user: "sotiris".into(), ..Default::default() };
        let login = crate::config::Ssh { target: endpoint, ..Default::default() };
        let place = |program: &[&str]| crate::containers::Place {
            engine: crate::config::Engine::Docker,
            program: program.iter().map(|s| s.to_string()).collect(),
            context: String::new(),
            namespace: String::new(),
        };
        let t = |n: &str| Target { kind: ItemKind::Container, name: n.into(), container: String::new(), namespace: String::new(), id: String::new(), elsewhere: String::new(), owner: String::new() };
        let tab = PlaceTab::new(place(&[]), Runner::on(login.clone(), ssh::tests::yes_prompter()));
        let listed = rt.block_on(tab.list()).unwrap();
        println!("over ssh: context {:?}, {} containers", listed.context, listed.items.len());
        assert!(listed.items.iter().any(|i| i.name == "xtm-ct3-web" && i.running));
        assert_eq!(rt.block_on(tab.act(&t("xtm-ct3-web"), "stop", &listed.context)).unwrap(), "xtm-ct3-web");
        assert!(!rt.block_on(tab.list()).unwrap().items.iter().find(|i| i.name == "xtm-ct3-web").unwrap().running);
        assert_eq!(rt.block_on(tab.act(&t("xtm-ct3-web"), "start", &listed.context)).unwrap(), "xtm-ct3-web");
        let d = rt.block_on(tab.act(&t("xtm-ct3-env"), "details", &listed.context)).unwrap();
        assert!(d.contains("POSTGRES_PASSWORD=[left out]") && !d.contains("=abc"), "{d}");
        // a program that isn't there, on the server
        let e = rt.block_on(Runner::on(login.clone(), ssh::tests::yes_prompter()).run(vec!["xtm-ct3-nothing".into(), "ps".into()])).unwrap_err();
        println!("missing: {e}");
        assert!(e.contains("xtm-ct3-nothing isn't installed or isn't on the PATH of 127.0.0.1"), "{e}");
        // one that takes too long is ended there: no sleep left on the server's side
        let slow = PlaceTab::new(place(&["docker-slow"]), Runner::on(login.clone(), ssh::tests::yes_prompter()).with_limit(std::time::Duration::from_secs(2)));
        let started = std::time::Instant::now();
        let e = rt.block_on(slow.list()).unwrap_err();
        println!("slow: {e} after {:?}", started.elapsed());
        assert!(e.contains("took longer than 2 seconds"), "{e}");
        std::thread::sleep(std::time::Duration::from_secs(3));
        let left = std::process::Command::new("powershell").args(["-NoProfile", "-Command", "@(Get-Process sleep -ErrorAction SilentlyContinue).Count"]).output().unwrap();
        println!("sleep processes left: {}", String::from_utf8_lossy(&left.stdout).trim());
        // Said, not asserted: whether the program dies is the server's doing (OpenSSH ends it on the KILL and the closed channel); the
        // stand-in's own tree kill can't reach the children of an MSYS shell. The stand-in's log says the channel was closed on it.
        // logs and a shell as tabs: a program in a PTY on the server
        let run = |argv: Vec<String>, typed: &str| {
            let (tx, rx) = unbounded_channel();
            let out = Arc::new(Mutex::new(Vec::<u8>::new()));
            let (o, typed) = (out.clone(), typed.to_string());
            let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let feed = move |b: &[u8]| {
                o.lock().unwrap().extend_from_slice(b);
                if !typed.is_empty() && !sent.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let (tx, typed) = (tx.clone(), typed.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                        let _ = tx.send(Ctl::Input(typed.into_bytes()));
                    });
                }
            };
            let r = rt.block_on(ssh::exec_pty(&login, &argv, "xterm-256color", (200, 24), &ssh::tests::yes_prompter(), Default::default(), rx, feed));
            (r, String::from_utf8_lossy(&out.lock().unwrap()).into_owned())
        };
        let pin = |name: &str, open| {
            crate::containers::pinned(&Kind::Containers {
                engine: crate::config::Engine::Docker,
                on: "x".into(),
                context: listed.context.clone(),
                namespace: String::new(),
                program: Default::default(),
                shell: String::new(),
                pin: Some(crate::config::Pin { name: name.into(), container: String::new(), open }),
                via: Some(Box::new(login.clone())),
            })
            .unwrap()
            .0
        };
        let (r, text) = run(pin("xtm-ct3-done", crate::config::PinOpen::Logs), "");
        println!("logs: {r:?} {text:?}");
        r.unwrap();
        assert!(text.contains("xtm-logged-line"), "{text:?}");
        let (r, text) = run(pin("xtm-ct3-env", crate::config::PinOpen::Shell), "echo shell-says-$((6*7)) && exit\r");
        // Said, not asserted: Docker wants a real terminal, and the stand-in server (Windows, pipes) has none to give it ("stdin is not a tty").
        println!("shell: {r:?} {text:?}");
    }

    /// Kubernetes over SSH: the same throwaway server (its environment names a kubeconfig of a throwaway cluster) in front of
    /// this computer's `kubectl`. The list (its jsonpath reaches the server's shell quoted), the pickers, Details, and a pinned owner's
    /// logs, whose pod is chosen on the connection that then runs them (`ssh::exec_pty_late`).
    #[test]
    #[ignore = "needs the throwaway server of the containers live test and a cluster its KUBECONFIG names"]
    fn live_kubernetes_over_ssh() {
        use crate::containers::{PlaceTab, Runner, target_of};
        let port: u16 = std::env::var("XTERMIUM_TEST_SSHD_PORT").unwrap().parse().unwrap();
        let _home = ssh::tests::test_home();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let endpoint = crate::config::Endpoint { host: "127.0.0.1".into(), port, user: "sotiris".into(), ..Default::default() };
        let login = crate::config::Ssh { target: endpoint, ..Default::default() };
        let place = crate::containers::Place { engine: crate::config::Engine::Kubernetes, program: vec!["kubectl".into()], context: String::new(), namespace: String::new() };
        let tab = PlaceTab::new(place, Runner::on(login.clone(), ssh::tests::yes_prompter()));
        let started = std::time::Instant::now();
        let listed = rt.block_on(tab.list()).unwrap();
        println!("over ssh: context {:?}, {} pods in {:?}, said {:?}", listed.context, listed.items.len(), started.elapsed(), listed.said);
        let pair = listed.items.iter().find(|i| i.name == "pair" && i.namespace == "shop").expect("the demo cluster's pod");
        assert_eq!((pair.ready.as_str(), pair.containers.len()), ("2/2", 2));
        tab.pick(None, Some("shop")).unwrap();
        let shop = rt.block_on(tab.list()).unwrap();
        assert!(shop.items.iter().all(|i| i.namespace == "shop") && shop.namespace == "shop");
        println!("namespaces: {:?}", rt.block_on(tab.namespaces("")).unwrap());
        let d = rt.block_on(tab.act(&target_of(pair), "details", &listed.context)).unwrap();
        assert!(d.contains("Name:") && d.contains("Command:") && !d.contains("sleep 30"), "{d}");
        // a pinned owner's logs: a Job's pod that ended
        let kind = Kind::Containers {
            engine: crate::config::Engine::Kubernetes,
            on: "x".into(),
            context: listed.context.clone(),
            namespace: "shop".into(),
            program: Default::default(),
            shell: String::new(),
            pin: Some(crate::config::Pin { name: "job/migrate".into(), container: String::new(), open: crate::config::PinOpen::Logs }),
            via: Some(Box::new(login.clone())),
        };
        let late: ssh::Late = Box::new(move |conn| Box::pin(async move { crate::containers::resolve(&kind, |w| crate::containers::on_conn(&conn, w, "127.0.0.1")).await.map_err(|e| anyhow::anyhow!(e)) }));
        let (_tx, rx) = unbounded_channel();
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        let o = out.clone();
        let r = rt.block_on(ssh::exec_pty_late(&login, late, "xterm-256color", (200, 24), &ssh::tests::yes_prompter(), Default::default(), rx, move |b: &[u8]| o.lock().unwrap().extend_from_slice(b)));
        let text = String::from_utf8_lossy(&out.lock().unwrap()).into_owned();
        println!("logs of job/migrate: {r:?} {text:?}");
        r.unwrap();
        assert!(text.contains("migrated 12 tables"), "{text:?}");
    }

    /// A program that isn't there, or a folder that isn't, says so plainly.
    #[test]
    fn missing_program_or_folder_says_so() {
        let run = |prog: &str, dir: &str| {
            let (_tx, rx) = unbounded_channel();
            run_pty(prog, dir, "xterm-256color", (80, 24), rx, |_| {}).unwrap_err().to_string()
        };
        assert_eq!(run("no-such-agent --x", ""), "no-such-agent wasn't found: install it, or check that it's on your PATH");
        assert!(run("no-such-agent", "/no/such/folder").contains("doesn't exist"));
        // `~` is the home folder: it is there, what isn't under it still isn't.
        assert!(run("no-such-agent", "~/").contains("wasn't found"));
        assert!(run("~/no-such-agent", "~").contains("wasn't found"));
        assert!(run("no-such-agent", "~/no-such-xtermium-folder").contains("doesn't exist"));
    }

    /// A program path with spaces starts, written plainly, in quotes, or in quotes with arguments.
    #[test]
    fn command_words_keep_a_path_with_spaces() {
        let dir = std::env::temp_dir().join("xtermium words test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my shell.exe");
        std::fs::write(&file, "").unwrap();
        let f = file.to_string_lossy().into_owned();
        assert_eq!(command_words(&f), [f.as_str()]);
        assert_eq!(command_words(&format!("  \"{f}\" ")), [f.as_str()]);
        assert_eq!(command_words(&format!("\"{f}\" -l  \"a b\"")), [f.as_str(), "-l", "a b"]);
        assert_eq!(command_words("cmd /k x"), ["cmd", "/k", "x"]);
        assert_eq!(command_words("\"/not/there at all\" -i"), ["/not/there at all", "-i"]);
        assert_eq!(command_words("\"unclosed x"), ["\"unclosed", "x"]);
        assert!(command_words("  ").is_empty());
        assert_eq!(Kind::agent_argv("custom", &format!("\"{f}\" --x"), "", "", "", ""), [f.as_str(), "--x"]);
    }

    /// A folder Windows can't start a program in is named in words, not as the call that failed.
    #[cfg(windows)]
    #[test]
    fn a_failed_start_is_said_in_words() {
        let dir = std::env::temp_dir().join("xtermium-long-test").join("a".repeat(150)).join("b".repeat(150));
        std::fs::create_dir_all(&dir).unwrap();
        let (_tx, rx) = unbounded_channel();
        let e = run_pty("cmd /c exit", &dir.to_string_lossy(), "xterm-256color", (80, 24), rx, |_| {})
            .unwrap_err()
            .to_string();
        // (`cmd` as found on the PATH, by its full path)
        assert!(
            e.to_ascii_lowercase().contains("cmd.exe couldn't be started in ") && e.ends_with("(os error 267)"),
            "{e}"
        );
        assert!(!e.contains("CreateProcessW") && !e.contains("\\0"), "{e}");
    }

    /// Agents installed with npm are `.cmd` shims on Windows; they run, in the session's folder.
    #[cfg(windows)]
    #[test]
    fn runs_a_cmd_shim_in_its_folder() {
        let dir = std::env::temp_dir().join("xtermium-agent-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("agent.cmd"), "@echo in %CD%\r\n").unwrap();
        let (tx, rx) = unbounded_channel();
        let mut out = Vec::new();
        let prog = dir.join("agent.cmd").to_string_lossy().into_owned();
        let _ = run_pty(&prog, &dir.to_string_lossy(), "xterm-256color", (80, 24), rx, |b| {
            // ConPTY asks where the cursor is and waits for the terminal's answer.
            if b.windows(4).any(|w| w == b"\x1b[6n") {
                let _ = tx.send(Ctl::Input(b"\x1b[1;1R".to_vec()));
            }
            out.extend_from_slice(b);
        });
        let out = String::from_utf8_lossy(&out).replace(['\r', '\n'], "");
        assert!(out.contains("xtermium-agent-test"), "{out}");
    }

    /// Ctrl+Backspace deletes a word: ^W for Unix shells, ^H (what Windows' console reads as
    /// Ctrl+Backspace) only for a local tab on Windows. Other Backspaces are left alone.
    #[test]
    fn ctrl_backspace_deletes_a_word() {
        let bytes = |ev: Typed| {
            let (tx, mut rx) = unbounded_channel();
            let mut term = Terminal::new(
                TerminalSize::default(),
                Arc::new(TermConfig(ColorPalette::default(), 1000)),
                "xtermium",
                "test",
                Box::new(ChanWriter(Arc::new(Mutex::new(tx)))),
            );
            apply(&mut term, &ev);
            let mut sent = vec![];
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while sent.is_empty() && std::time::Instant::now() < deadline {
                match rx.try_recv() {
                    Ok(Ctl::Input(b)) => sent.extend(b),
                    _ => std::thread::sleep(std::time::Duration::from_millis(5)),
                }
            }
            sent
        };
        let key = |console, m| {
            let ev = Typed::Key(KeyCode::Backspace, m);
            for_tab(console, &ev).unwrap_or(ev)
        };
        assert_eq!(bytes(key(false, KeyModifiers::CTRL)), b"\x17");
        assert_eq!(bytes(key(true, KeyModifiers::CTRL)), b"\x08");
        assert_eq!(bytes(key(false, KeyModifiers::NONE)), b"\x7f");
        assert_eq!(bytes(key(false, KeyModifiers::ALT)), b"\x1b\x7f");
    }

    /// Replaying the same keystroke encodes it per terminal mode: why broadcast sends keys, not bytes.
    #[test]
    fn replay_encodes_per_terminal_mode() {
        let run = |setup: &[u8]| {
            let (tx, mut rx) = unbounded_channel();
            let mut term = Terminal::new(
                TerminalSize::default(),
                Arc::new(TermConfig(ColorPalette::default(), 1000)),
                "xtermium",
                "test",
                Box::new(ChanWriter(Arc::new(Mutex::new(tx)))),
            );
            term.advance_bytes(setup);
            for e in
                [Typed::Key(KeyCode::Char('c'), KeyModifiers::CTRL), Typed::Key(KeyCode::UpArrow, KeyModifiers::NONE)]
            {
                apply(&mut term, &e);
            }
            // wezterm-term writes from its own thread; collect until both keys arrived.
            let mut sent = vec![];
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while sent.len() < 4 && std::time::Instant::now() < deadline {
                match rx.try_recv() {
                    Ok(Ctl::Input(b)) => sent.extend(b),
                    _ => std::thread::sleep(std::time::Duration::from_millis(5)),
                }
            }
            sent
        };
        assert_eq!(run(b""), b"\x03\x1b[A");
        // DECCKM (application cursor keys), as set by vim/less.
        assert_eq!(run(b"\x1b[?1h"), b"\x03\x1bOA");
    }

    /// A log flood (`docker logs -f`): long JSON lines, colours, wide and combining characters,
    /// progress lines, stray bytes; read in odd-sized chunks that split characters, with frames
    /// made in between, a resize, scrolling back and a selection while the scrollback rolls over.
    #[test]
    fn survives_a_log_flood() {
        let mut seed = 0x9e3779b97f4a7c15u64;
        let mut rnd = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        const BITS: [&str; 12] = [
            "{\"severity\":\"INFO\",\"path\":\"/api/v4/jobs/request\",\"meta.caller_id\":\"POST /api/:version/jobs/request\"}",
            "\x1b[32mINFO\x1b[0m ",
            "\x1b[1;31mERROR\x1b[0m \x1b[38;2;255;128;0mtruecolor\x1b[0m ",
            "日本語のログ ",
            "🚀👩‍💻🏳️‍🌈 ",
            "e\u{301}a\u{308}\u{20dd} ",
            "\t|\t",
            "\r[=====>     ] 50%",
            "\x08\x08\x7f",
            "\u{200b}\u{feff}\u{fe0f}",
            "\x1b[2K\x1b[1G\x1b[?25l\x1b[?25h",
            "\x1b]0;gitlab\x07",
        ];
        let mut data = Vec::new();
        for _ in 0..5_000 {
            for _ in 0..rnd(60) {
                data.extend_from_slice(BITS[rnd(BITS.len())].as_bytes());
            }
            if rnd(50) == 0 {
                data.extend((0..rnd(20)).map(|_| rnd(256) as u8)); // not UTF-8
            }
            data.extend_from_slice(if rnd(3) == 0 { b"\n" } else { b"\r\n" });
        }

        // A short scrollback, so it wraps around (where `docker logs -f` once crashed it).
        let mut i = inner(120, 40, None);
        i.look.scrollback = 1_000;
        i.term = new_term(&i.look, i.writer.clone());
        let size = terminal_size(&i);
        i.term.resize(size);
        let mut at = 0;
        let mut chunks = 0;
        while at < data.len() {
            let end = (at + 1 + rnd(8192)).min(data.len());
            i.output(&data[at..end]);
            at = end;
            chunks += 1;
            if chunks % 3 == 0 {
                i.frame(true);
            }
            match chunks {
                200 => {
                    i.size = (57, 13);
                    let size = terminal_size(&i);
                    i.term.resize(size);
                }
                400 => i.scroll = 500,
                600 => {
                    let top = i.term.screen().visible_row_to_stable_row(0);
                    i.sel = Some(((top, 3), (top + 5, 40)));
                    let _ = selection_text(&i);
                }
                _ => {}
            }
        }
        i.frame(true);
        let _ = selection_text(&i);
    }

    /// Scrolled back, output leaves the lines on screen where they are, unless the setting
    /// brings it to the bottom; at the bottom the screen follows the output.
    #[test]
    fn output_keeps_scrolled_back_screen() {
        let top = |i: &Inner| {
            let s = i.term.screen();
            let p = s.scrollback_rows() - i.size.1 - i.scroll;
            s.lines_in_phys_range(p..p + 1)[0].as_str().trim_end().to_owned()
        };
        let mut i = inner(20, 4, None);
        (0..30).for_each(|n| i.output(format!("line {n}\r\n").as_bytes()));
        assert_eq!(top(&i), "line 27");
        i.scroll = 10;
        assert_eq!(top(&i), "line 17");
        (30..40).for_each(|n| i.output(format!("line {n}\r\n").as_bytes()));
        assert_eq!((top(&i), i.scroll), ("line 17".into(), 20));
        i.look.scroll_on_output = true;
        i.output(b"line 40\r\n");
        assert_eq!((top(&i), i.scroll), ("line 38".into(), 0));
    }

    #[test]
    fn detects_scrolls() {
        let screen = |rows: &[&str]| -> Vec<Vec<Run>> {
            rows.iter()
                .map(|s| if s.is_empty() { vec![] } else { vec![Run(0, 1, s.to_string(), 0, None, 0)] })
                .collect()
        };
        let old = screen(&["a", "b", "c", "d"]);
        assert_eq!(scrolled(&old, &old), 0);
        assert_eq!(scrolled(&old, &screen(&["b", "c", "d", ""])), 1);
        assert_eq!(scrolled(&old, &screen(&["", "", "a", "b"])), -2);
        // A scroll region above a status bar.
        assert_eq!(scrolled(&screen(&["a", "b", "c", "bar"]), &screen(&["b", "c", "x", "bar"])), 1);
        // Blank rows don't count as kept.
        assert_eq!(scrolled(&screen(&["a", "", "", ""]), &screen(&["", "", "", "z"])), 0);
    }

    /// A sized terminal with nothing attached; `log` collects what it would write to a file.
    fn inner(cols: usize, rows: usize, log: Option<std::sync::mpsc::Sender<String>>) -> Inner {
        let (tx, _rx) = unbounded_channel();
        let look = Look {
            font: String::new(),
            font_size: 14.0,
            palette: ColorPalette::default(),
            scrollback: 10_000,
            scroll_on_output: false,
            cursor: Cursor::Block,
            cursor_blink: true,
            line_height: 1.0,
            copy_on_select: true,
            highlights: Default::default(),
            right_click_paste: true,
            strip_paste: true,
            log: false,
            log_to: LogTo::default(),
        };
        let mut i = Inner::new(look, Arc::new(Mutex::new(tx)), log.map(Log::new));
        (i.size, i.cell) = ((cols, rows), (8.0, 16.0));
        let size = terminal_size(&i);
        i.term.resize(size);
        i
    }

    /// A Co-op viewer's paste (`Tab::paste`) is the owner's kind of paste: trimmed when the owner
    /// strips pastes, and one bracketed paste when the program asked for it, so a newline in it
    /// doesn't run anything by itself.
    #[test]
    fn a_viewers_paste_is_a_paste() {
        let mut i = inner(20, 3, None);
        let (tx, mut rx) = unbounded_channel();
        i.term = new_term(&i.look, Arc::new(Mutex::new(tx)));
        let size = terminal_size(&i);
        i.term.resize(size);
        i.term.advance_bytes(b"\x1b[?2004h");
        apply(&mut i.term, &Typed::Paste(i.look.strip(" rm -rf build\necho done\n".into())));
        // wezterm writes from a thread of its own: wait for the whole paste.
        let (mut sent, until) = (vec![], std::time::Instant::now() + std::time::Duration::from_secs(5));
        while !sent.ends_with(b"\x1b[201~") && std::time::Instant::now() < until {
            match rx.try_recv() {
                Ok(Ctl::Input(b)) => sent.extend(b),
                _ => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        assert_eq!(String::from_utf8(sent).unwrap(), "\x1b[200~rm -rf build\necho done\x1b[201~");
    }

    /// A pasted text can't end a bracketed paste, not even out of the halves of a marker.
    #[test]
    fn a_paste_carries_no_escape() {
        let i = inner(20, 3, None);
        let s = i.look.strip("\x1b[20\x1b[201~1~\nid\n".into());
        assert!(!s.contains('\x1b'), "{s:?}");
    }

    #[test]
    fn copying_keeps_the_space_at_the_wrap() {
        let mut i = inner(20, 3, None);
        let line = format!("{} bbbb", "a".repeat(19));
        i.term.advance_bytes(&line);
        let top = i.term.screen().visible_row_to_stable_row(0);
        let r = sel_range(Some(((top, 0), (top + 1, 19))), false).unwrap();
        assert_eq!(range_text(&i.term, r), Some(line));
    }

    /// A token printed across several rows is left out of the log whole, as on one row.
    #[test]
    fn logs_leave_out_a_wrapped_secret() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut i = inner(40, 5, Some(tx));
        let part = "Q".repeat(100);
        let token = format!("ey{}.ey{part}.{part}", part);
        // In pieces, as output arrives: the cursor is on the line's later rows between them.
        let line = format!("Authorization: Bearer {token}\r\n$ ");
        for chunk in line.as_bytes().chunks(70) {
            i.term.advance_bytes(chunk);
            i.log_lines(false);
        }
        i.log_lines(true);
        assert_eq!(rx.try_iter().collect::<String>(), "Authorization: Bearer [left out]\n$\n");
    }

    /// A drag that selects is finished as one when Shift is let go before the button.
    #[test]
    fn a_selecting_drag_ends_without_its_shift() {
        let mut i = inner(20, 3, None);
        i.look.copy_on_select = false;
        i.term.advance_bytes("\x1b[?1002h\x1b[?1006hsome text");
        let at =
            |kind, x, shift| Mouse { kind, button: 0, x, y: 1.0, lines: 0, ctrl: false, alt: false, shift, clicks: 1 };
        i.pointer(&at(MouseKind::Down, 1.0, true), None);
        i.pointer(&at(MouseKind::Move, 30.0, false), None);
        i.pointer(&at(MouseKind::Up, 30.0, false), None);
        assert!(i.drag.is_none());
        assert_eq!(selection_text(&i).as_deref(), Some("some"));
    }

    /// A stopped session's tab still scrolls, and shows its history rather than the screen of a
    /// full-screen program that was cut off.
    #[test]
    fn a_stopped_tab_scrolls_its_history() {
        let mut i = inner(40, 5, None);
        for n in 0..30 {
            i.term.advance_bytes(format!("line {n}\r\n"));
        }
        // Like tmux with its status line at the bottom: the scroll region stops a row short.
        i.term.advance_bytes("\x1b[?1049h\x1b[?1000h\x1b[1;4rfull screen app");
        i.stopped(Err(Exited(1).into()), None);
        assert!(!i.term.is_alt_screen_active());
        let text = rows_text(i.term.screen(), 0, 100);
        assert!(text.contains("line 0\n") && text.contains("line 29\n"), "{text}");
        assert!(text.contains("\nSession stopped\n"), "{text}");
        let wheel = Mouse {
            kind: MouseKind::Wheel,
            button: 0,
            x: 0.0,
            y: 0.0,
            lines: 3,
            ctrl: false,
            alt: false,
            shift: false,
            clicks: 0,
        };
        i.pointer(&wheel, None);
        assert_eq!(i.scroll, 3);
    }

    /// A tool's click is a viewer's: it never selects, and so never reaches the clipboard (a right
    /// click used to paste the person's into the shell).
    #[test]
    fn a_tools_click_leaves_the_persons_selection_and_clipboard_alone() {
        let handle = crate::tests::app();
        let app = tauri::Manager::state::<crate::App>(&handle);
        let session = Session::new(
            "xtm-click",
            "",
            Kind::Shell { program: "xtm-no-such-program".into(), dir: Default::default() },
        );
        let tab = Tab::open(session.clone(), app.look(&session), app.prompter.clone(), Channel::new(|_| Ok(())));
        // The program that isn't there ends at once, and a click only reaches a live tab: wait, then say it lives.
        for _ in 0..200 {
            if !tab.alive() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!tab.alive());
        let mut i = tab.inner.lock().unwrap();
        (i.alive, i.size, i.cell, i.sel) = (true, (80, 24), (8.0, 16.0), Some(((0, 0), (0, 3))));
        drop(i);
        tab.click_cell(5, 0, 0);
        let sel = tab.inner.lock().unwrap().sel;
        assert_eq!(sel, Some(((0, 0), (0, 3))), "not taken the way the person's mouse is");
    }

    /// A viewer with bigger cells clicks the same cell on the owner's screen.
    #[test]
    fn viewer_pointers_land_on_the_same_cell() {
        // Their cells are 10 × 20 pixels, ours 8 × 16: the 3rd column and 2nd row either way.
        assert_eq!(in_our_cells((25.0, 30.0), (8.0, 16.0), Some((10.0, 20.0))), (20.0, 24.0));
        assert_eq!(in_our_cells((25.0, 30.0), (8.0, 16.0), Some((0.0, 0.0))), (25.0, 30.0));
        assert_eq!(in_our_cells((25.0, 30.0), (8.0, 16.0), None), (25.0, 30.0));
    }

    /// A shared tab's sink starts from a full frame (the one that carries the style), gets one
    /// again when a viewer joins, and otherwise the window's very bytes, except that the owner's
    /// selection is the owner's alone: viewers' frames leave it out.
    #[test]
    fn the_co_op_sink_gets_the_screen_without_our_selection() {
        let full = |m: &[u8]| m[0] == MSG_FRAME && std::str::from_utf8(&m[1..]).unwrap().contains("\"style\"");
        // The sink's frames; the owner's selection as told (`MSG_SELECTION`) goes to `told`.
        let told = std::cell::RefCell::new(vec![]);
        let drain = |rx: &mut UnboundedReceiver<Vec<u8>>| {
            let mut got = vec![];
            while let Ok(m) = rx.try_recv() {
                if m[0] == MSG_SELECTION {
                    told.borrow_mut().push(String::from_utf8(m[1..].to_vec()).unwrap());
                } else {
                    got.push(m);
                }
            }
            got
        };
        let mut i = inner(20, 3, None);
        i.term.advance_bytes(b"hello");
        assert!(!i.next_frames().is_empty());

        // Not shared: nothing is copied anywhere.
        assert!(i.share.is_none());

        let (tx, mut rx) = unbounded_channel();
        i.set_share(Some(tx.clone()));
        let first = i.next_frames();
        assert!(full(&drain(&mut rx)[0]), "sharing starts viewers from the whole screen");
        assert!(first.iter().all(|m| !full(m)), "the window isn't sent everything again");
        assert!(i.theirs.is_none(), "with no selection, viewers follow the window's bytes");
        assert_eq!(told.take(), ["null"], "the ring hears there is no selection");

        // A change after that is a small frame, the same to both.
        i.term.advance_bytes(b"!");
        let diff = i.next_frames();
        assert!(!diff.is_empty() && !full(&diff[0]));
        assert_eq!(drain(&mut rx), diff);

        // The owner selects: their window shows it, the viewers' frames don't.
        let sel_bg = rgb32(i.term.palette().selection_bg);
        let lit = |ms: &[Vec<u8>]| ms.iter().any(|m| String::from_utf8_lossy(&m[1..]).contains(&format!(",{sel_bg},")));
        let r0 = i.term.screen().phys_to_stable_row_index(0);
        i.sel = Some(((r0, 0), (r0, 4)));
        let ours = i.next_frames();
        assert!(lit(&ours), "the window shows the selection");
        let theirs = drain(&mut rx);
        assert!(!lit(&theirs), "the viewers don't");
        assert_eq!(told.take(), [format!("[[{r0},0],[{r0},4],false]")], "the ring hears of it, to draw it");
        // Output while it lasts reaches the viewers, still without it.
        i.term.advance_bytes(b"\r\nmore");
        i.next_frames();
        let theirs = drain(&mut rx);
        assert!(!theirs.is_empty() && !lit(&theirs));
        assert!(told.borrow().is_empty(), "told once, not with every frame");

        // Gone again: the viewers have what the window has, and follow its bytes once more.
        i.sel = None;
        i.next_frames();
        assert!(drain(&mut rx).is_empty(), "nothing changed for the viewers' frames");
        assert_eq!(told.take(), ["null"]);
        assert!(i.theirs.is_none());
        i.term.advance_bytes(b"?");
        let diff = i.next_frames();
        assert_eq!(drain(&mut rx), diff);

        // A viewer joining: everything again, to the viewers.
        i.set_share(Some(tx));
        i.next_frames();
        assert!(full(&drain(&mut rx)[0]));

        // A sink nobody listens to is let go.
        drop(rx);
        i.term.advance_bytes(b"?");
        i.next_frames();
        assert!(i.share.is_none());
    }

    /// A Co-op viewer's selection is their own: their pointer never selects here, and their copy
    /// reads any range (widened to words or lines like a double or triple click) without touching
    /// the owner's selection; whatever range they send, the walk stays inside the rows there are.
    #[test]
    fn a_viewers_selection_is_their_own() {
        let mut i = inner(20, 3, None);
        i.term.advance_bytes(b"ls /var/log\r\nsecond line");
        let (tx, _rx) = unbounded_channel();
        i.set_share(Some(tx));
        i.next_frames();
        let r0 = i.term.screen().phys_to_stable_row_index(0);
        let owners = Some(((r0, 0), (r0, 1)));
        i.sel = owners;

        // The viewer drags over the first row: nothing selected here.
        let mouse = |kind, x: f32| Mouse { kind, button: 0, x, y: 8.0, lines: 0, ctrl: false, alt: false, shift: false, clicks: 1 };
        for (kind, x) in [(MouseKind::Down, 4.0), (MouseKind::Move, 60.0), (MouseKind::Up, 60.0)] {
            i.pointer(&mouse(kind, x), Some((8.0, 16.0)));
        }
        let double = Mouse { clicks: 2, ..mouse(MouseKind::Down, 40.0) };
        i.pointer(&double, Some((8.0, 16.0)));
        assert!(i.sel == owners && i.drag.is_none(), "the owner's selection stays as it was");

        assert_eq!(i.pick((r0, 4), (r0, 4), false, 1, false), (((r0, 3), (r0, 10)), Some("/var/log".into())));
        assert_eq!(i.pick((r0, 5), (r0, 5), false, 2, false), (((r0, 0), (r0, 19)), Some("ls /var/log".into())));
        // Backwards is the same selection.
        assert_eq!(i.pick((r0 + 1, 0), (r0, 3), false, 0, false), (((r0, 3), (r0 + 1, 0)), Some("/var/log\ns".into())));
        assert_eq!(i.pick((r0, 3), (r0 + 1, 5), true, 0, false).1.as_deref(), Some("/va\nond"));
        // Out of range: the rows there are.
        let ((a, b), text) = i.pick((isize::MIN, 0), (isize::MAX, usize::MAX), false, 0, false);
        assert!(a.0 >= r0 - 10_000 && b.0 <= r0 + 3 && b.1 == 19);
        assert_eq!(text.as_deref().map(str::trim_end), Some("ls /var/log\nsecond line"));
        assert_eq!(i.sel, owners);
    }

    /// A Co-op viewer copies only what was shown since the tab was shared: not the history from
    /// before, not through the other screen, not through a rewrap; scrolling up shows more.
    #[test]
    fn a_viewer_copies_only_what_was_shown() {
        let all = |i: &Inner| i.pick((isize::MIN, 0), (isize::MAX, usize::MAX), false, 0, false).1.unwrap_or_default();
        let (tx, _rx) = unbounded_channel();
        let mut i = inner(20, 3, None);
        i.term.advance_bytes(b"secret\r\n1\r\n2\r\n3\r\nshown");
        assert_eq!(all(&i), "", "not shared");
        i.set_share(Some(tx.clone()));
        assert_eq!(all(&i), "", "nothing sent yet");
        i.next_frames();
        assert!(all(&i).contains("shown") && !all(&i).contains("secret"));
        assert!(!i.pick((isize::MIN, 0), (isize::MIN, 9), false, 2, false).1.unwrap_or_default().contains("secret"));
        // Not even how long that line is.
        let r0 = i.term.screen().phys_to_stable_row_index(0);
        assert_eq!(i.pick((r0, 1), (r0, 2), false, 2, false), (((r0, 1), (r0, 2)), None));
        // The person's own other computer has it all.
        assert!(i.pick((isize::MIN, 0), (isize::MAX, usize::MAX), false, 0, true).1.unwrap().contains("secret"));
        // What scrolls off afterwards was shown, and a viewer joining changes nothing.
        i.term.advance_bytes(b"\r\nmore\r\nlines\r\nhere");
        i.set_share(Some(tx.clone()));
        i.next_frames();
        assert!(all(&i).contains("shown") && !all(&i).contains("secret"));
        // The owner scrolls up: now it is on screen.
        i.scroll = 100;
        i.next_frames();
        assert!(all(&i).contains("secret"));
        // Shared anew: from the start again, also when a full-screen program is up at that moment.
        i.scroll = 0;
        i.set_share(None);
        i.term.advance_bytes(b"\x1b[?1049h");
        i.set_share(Some(tx.clone()));
        i.next_frames();
        i.term.advance_bytes(b"\x1b[?1049l");
        i.next_frames();
        assert!(all(&i).contains("here") && !all(&i).contains("secret"));
        // A narrower window rewraps the history into other rows.
        i.reshape(4, 3);
        i.next_frames();
        assert!(!all(&i).contains("secr"), "{:?}", all(&i));
    }

    /// The log holds the text as the screen showed it: no colours, redrawn progress bars once in
    /// their final state, backspaces applied, wrapped lines whole, full-screen programs left out.
    #[test]
    fn logs_plain_text() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut i = inner(40, 5, Some(tx));
        for chunk in [
            &b"\x1b[1;31mred\x1b[0m plain\r\n"[..],
            b"progress 10%\rprogress 55%",
            b"\rprogress 100%\r\n",
            b"abc\x08\x08XY\r\n",
            b"a line that runs past forty columns and wraps\r\n",
            b"\x1b[?1049hFULL SCREEN APP\r\nredrawn\x1b[?1049l",
            b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\n",
            b"\x1b[2J\x1b[Hafter clear\r\n",
            b"prompt> ",
        ] {
            i.term.advance_bytes(chunk);
            i.log_lines(false);
        }
        i.log_lines(true);
        let text: String = rx.try_iter().collect();
        assert_eq!(
            text,
            "red plain\nprogress 100%\naXY\na line that runs past forty columns and wraps\none\ntwo\nthree\nfour\nfive\nafter clear\nprompt>\n"
        );
    }

    /// The find bar: matches across wrapped rows, in the scrollback, with or without case, and
    /// next to wide characters; the current match is highlighted strongest.
    #[test]
    fn finds_text() {
        let find = |i: &mut Inner, query: &str, case: bool, step: i32| {
            let (hits, of) = (search(&i.term, query, case), (query.to_string(), case, i.term.current_seqno()));
            i.show_hits(hits, of, step)
        };
        let mut i = inner(20, 3, None);
        i.term.advance_bytes("Error one\r\n世界 error two\r\n0123456789abcdefgERROR wraps\r\nlast\r\n");
        let rows = |hits: &[(Cell, Cell)]| -> Vec<(usize, usize, usize, usize)> {
            let s = i.term.screen();
            let phys = |r| s.stable_row_to_phys(r).unwrap();
            hits.iter().map(|((r0, c0), (r1, c1))| (phys(*r0), *c0, phys(*r1), *c1)).collect()
        };
        // "世界 " is 5 cells wide: the match starts in column 5. The last one wraps at column 20.
        let hits = search(&i.term, "error", false);
        assert_eq!(rows(&hits), [(0, 0, 0, 4), (1, 5, 1, 9), (2, 17, 3, 1)]);
        assert_eq!(rows(&search(&i.term, "ERROR", true)), [(2, 17, 3, 1)]);
        assert!(search(&i.term, "absent", false).is_empty());

        // Starts at the newest match at or above the view's bottom; steps wrap around, and an
        // off-screen match is scrolled into view.
        assert_eq!(find(&mut i, "error", false, 0), (3, 3));
        assert_eq!(find(&mut i, "error", false, 1), (3, 1));
        assert!(i.scroll > 0, "scrolled back to the first match");
        assert_eq!(find(&mut i, "error", false, -1), (3, 3));
        assert_eq!(find(&mut i, "ERROR", true, 0), (1, 1));
        assert_eq!(find(&mut i, "absent", false, 0), (0, 0));
        assert_eq!(find(&mut i, "error", false, 1), (3, 1));
        i.scroll = 3; // the first rows on screen
        let f = String::from_utf8(i.frame(true).pop().unwrap()[1..].to_vec()).unwrap();
        assert!(f.contains(&format!(",{HIT_FG},{HIT_NOW_BG},")), "current match highlighted: {f}");
        assert!(f.contains(&format!(",{HIT_FG},{HIT_BG},")), "other matches highlighted: {f}");
    }

    /// Every match in the whole terminal, found in one go.
    fn search(term: &Terminal, query: &str, case: bool) -> Vec<(Cell, Cell)> {
        let (s, mut all) = (term.screen(), Search::new(query, case));
        all.add(s.phys_to_stable_row_index(0), &s.lines_in_phys_range(0..s.scrollback_rows()));
        all.flush();
        all.hits.into()
    }

    /// The find bar's search of a full scrollback, a slice at a time, gives what one in a single go
    /// gives; new output is searched as well, and an empty text clears.
    #[test]
    fn finds_in_slices() {
        let mut i = inner(80, 24, None);
        for n in 0..12_000 {
            i.term.advance_bytes(format!("line {n} {}\r\n", if n % 500 == 0 { "needle" } else { "hay" }));
        }
        let whole = search(&i.term, "needle", false);
        assert!(whole.len() >= 20, "{}", whole.len());
        let n = whole.len();
        let f = Finder { inner: Arc::new(Mutex::new(i)), notify: Arc::new(Notify::new()) };
        assert_eq!(f.find("Needle", false, 0), Some((n, n)));
        assert_eq!(f.inner.lock().unwrap().find.as_ref().unwrap().hits, whole);
        assert_eq!(f.find("Needle", false, -1), Some((n, n - 1)));
        f.inner.lock().unwrap().term.advance_bytes("one more needle\r\n");
        assert_eq!(f.find("needle", true, 0).map(|r| r.0), Some(n + 1));
        assert_eq!(f.find("", false, 0), Some((0, 0)));
        assert!(f.inner.lock().unwrap().find.is_none());
    }

    /// Highlight rules colour matches in plain text, and leave text a program coloured alone.
    #[test]
    fn highlights_plain_text() {
        let mut i = inner(60, 3, None);
        i.look.highlights = Arc::new(crate::settings::Highlight::compile(true, &crate::settings::Highlight::defaults(), 0x0b0b0d));
        i.term.advance_bytes("ERROR at 192.0.2.12:22 then \x1b[35mERROR\x1b[0m [2001:db8::1:2] at 10:22\r\n");
        let f = String::from_utf8(i.frame(true).pop().unwrap()[1..].to_vec()).unwrap();
        assert_eq!(f.matches(&format!("\"ERROR\",{}", 0xef5f6b)).count(), 1, "{f}");
        assert!(f.contains(&format!("\"192.0.2.12:22\",{}", 0x5fa8f5)), "{f}");
        assert!(f.contains(&format!("\"2001:db8::1:2\",{}", 0x5fa8f5)), "shortened IPv6: {f}");
        assert!(!f.contains(&format!("10:22\",{}", 0x5fa8f5)), "a time isn't an address: {f}");
        assert!(crate::settings::Highlight::compile(false, &crate::settings::Highlight::defaults(), 0x0b0b0d).is_empty());
    }

    #[test]
    fn finds_web_addresses() {
        let found = |t: &str| urls(t).into_iter().map(|r| t[r].to_string()).collect::<Vec<_>>();
        assert_eq!(
            found("see https://a.b/c?d=1, and (http://x.y/z_(1)) or <https://q.r/>. xhttp://no"),
            ["https://a.b/c?d=1", "http://x.y/z_(1)", "https://q.r/"]
        );
        assert_eq!(found("[docs](https://x.y/a) end."), ["https://x.y/a"]);
        assert!(found("http:// https:/x plain").is_empty());
    }

    /// Ctrl+hover finds the address under the pointer: in plain text (wrapped rows too) and in
    /// OSC 8 hyperlinks, where the link text needn't look like an address.
    #[test]
    fn finds_links_under_the_pointer() {
        let mut i = inner(20, 4, None);
        i.term.advance_bytes("go https://example.com/long/path ok\r\n\x1b]8;;https://osc.example/\x1b\\click me\x1b]8;;\x1b\\ x\r\n");
        let s = |p| i.term.screen().phys_to_stable_row_index(p);
        let (r0, r1, r2) = (s(0), s(1), s(2));
        // Row 0 holds "go https://example.c", row 1 the rest: the address spans both.
        let (url, span) = link_at(&i.term, (r1, 3)).unwrap();
        assert_eq!(url, "https://example.com/long/path");
        assert_eq!(span, ((r0, 3), (r1, 11)));
        assert_eq!(link_at(&i.term, (r0, 4)).unwrap().0, url);
        assert!(link_at(&i.term, (r0, 0)).is_none(), "\"go\" isn't part of it");
        assert!(link_at(&i.term, (r1, 13)).is_none(), "\"ok\" isn't either");
        let (url, span) = link_at(&i.term, (r2, 2)).unwrap();
        assert_eq!((url.as_str(), span), ("https://osc.example/", ((r2, 0), (r2, 7))));
        assert!(link_at(&i.term, (r2, 9)).is_none());
    }

    /// A selected row is lit to the right edge, and the last row up to the end cell.
    #[test]
    fn selection_fills_rows_to_the_edge() {
        let mut i = inner(20, 4, None);
        i.term.advance_bytes("ab\r\ncdef\r\n");
        let (r0, r1) = (i.term.screen().phys_to_stable_row_index(0), i.term.screen().phys_to_stable_row_index(1));
        i.sel = Some(((r0, 1), (r1, 2)));
        let f = String::from_utf8(i.frame(true).pop().unwrap()[1..].to_vec()).unwrap();
        let (fg, bg) = (rgb32(i.term.palette().foreground), rgb32(i.term.palette().selection_bg));
        assert!(f.contains(&format!("[2,18,\"{}\",{fg},{bg},0]", " ".repeat(18))), "the first row's blanks past the text: {f}");
        assert!(!f.contains("[3,17,"), "the last row stops at the end cell: {f}");
        assert!(f.contains(&format!("[0,3,\"cde\",{fg},{bg},0]")) && f.contains("[3,1,"), "the last row's selected text, then the rest: {f}");
        i.sel = Some(((r0, 5), (r1, 0)));
        let f = String::from_utf8(i.frame(true).pop().unwrap()[1..].to_vec()).unwrap();
        assert!(f.contains(&format!("[5,15,\"{}\",{fg},{bg},0]", " ".repeat(15))), "a selection that starts past the text: {f}");
    }

    /// Double click takes a word (paths and hosts whole, wide characters included), triple click
    /// the line with the rows it wrapped onto.
    #[test]
    fn selects_words_and_lines() {
        let mut i = inner(20, 4, None);
        i.term.advance_bytes("ls /var/log  世界x\r\n0123456789abcdefghijKLM\r\n");
        let s = |p| i.term.screen().phys_to_stable_row_index(p);
        let (r0, r1, r2) = (s(0), s(1), s(2));
        assert_eq!(word_at(&i.term, (r0, 5)), ((r0, 3), (r0, 10)), "/var/log");
        assert_eq!(word_at(&i.term, (r0, 0)), ((r0, 0), (r0, 1)), "ls");
        assert_eq!(word_at(&i.term, (r0, 11)), ((r0, 11), (r0, 11)), "a blank selects itself");
        assert_eq!(word_at(&i.term, (r0, 14)), ((r0, 13), (r0, 17)), "世界x, from a wide character's second half");
        assert_eq!(line_at(&i.term, r2), ((r1, 0), (r2, 19)), "a wrapped line, from its second row");
        assert_eq!(word_at(&i.term, (r2, 1)), ((r1, 0), (r2, 2)), "a wrapped word, from its second row");
        assert_eq!(word_at(&i.term, (r1, 3)), ((r1, 0), (r2, 2)), "a wrapped word, from its first row");
        // Double click on "/var/log", drag back to "ls": both words whole; and forward again.
        let from = word_at(&i.term, (r0, 5));
        i.sel = Some(stretch(from, word_at(&i.term, (r0, 1))));
        assert_eq!(selection_text(&i).as_deref(), Some("ls /var/log"));
        i.sel = Some(stretch(from, word_at(&i.term, (r0, 15))));
        assert_eq!(selection_text(&i).as_deref(), Some("/var/log  世界x"));
        i.sel = Some(word_at(&i.term, (r0, 5)));
        assert_eq!(selection_text(&i).as_deref(), Some("/var/log"));
        i.sel = Some(line_at(&i.term, r1));
        assert_eq!(selection_text(&i).as_deref(), Some("0123456789abcdefghijKLM"));
        // Alt+drag: the rectangle between the corners, dragged up and to the left.
        i.block = true;
        i.sel = Some(((r1, 5), (r0, 3)));
        assert_eq!(selection_text(&i).as_deref(), Some("/va\n345"));
        let s = sel_range(i.sel, true).unwrap();
        assert!(s.has(r0, 4) && s.has(r1, 3) && !s.has(r1, 6) && !s.has(r2, 4));
    }

    /// What a program prints is anyone's text (a server's, a log line's). Its pictures can come along in
    /// it, but never be named as files or memory of this computer, and no answer says its words back:
    /// the shell would run them.
    #[test]
    fn pictures_reach_no_files_and_type_nothing() {
        use base64::Engine;
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let (tx, mut rx) = unbounded_channel();
        let mut i = inner(40, 8, None);
        i.reconnecting(tx);
        let dir = std::env::temp_dir().join(format!("xtermium-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tty-graphics-protocol.txt");
        std::fs::write(&file, "abc").unwrap();
        // The same file by a name that starts as one in /tmp does, wherever this runs.
        let there = file.to_string_lossy().replace('\\', "/");
        let there = there.split_once(':').map_or(there.as_str(), |(_, p)| p);
        let by_tmp = format!("/tmp/../../../../..{there}");
        let mut said = String::new();
        for (how, name) in [
            ("t", by_tmp.as_str()),
            ("t", &there),
            ("f", &there),
            ("s", "\r\ntouch owned\r\n"),
            ("f", "no\rtouch owned\r"),
        ] {
            for what in ["a=q,i=1", "a=T,i=2", "a=t,i=3"] {
                i.term.advance_bytes(format!("\x1b_G{what},t={how},f=24,s=1,v=1;{}\x1b\\", b64(name)));
            }
        }
        // Neither is what comes along but isn't a picture.
        i.term.advance_bytes("\x1b_Ga=q,i=4,t=d,f=24,s=1,v=1;!touch owned!\x1b\\\x1b[6n");
        for _ in 0..200 {
            while let Ok(Ctl::Input(b)) = rx.try_recv() {
                said.push_str(&String::from_utf8_lossy(&b));
            }
            if said.ends_with('R') {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(file.exists(), "a file here was deleted by printed text");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(said.ends_with('R'), "the terminal answered: {said:?}");
        assert!(!said.contains("owned") && !said.contains(['\r', '\n']), "{said:?}");
        assert!(!said.contains("i=1;OK"), "says whether a file exists: {said:?}");
    }

    /// Nor can a few bytes of it ask for more memory or time than there is.
    #[test]
    fn pictures_and_repeats_have_bounds() {
        use base64::Engine;
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let mut i = inner(40, 8, None);
        i.term.resize(TerminalSize { rows: 8, cols: 40, pixel_width: 400, pixel_height: 160, dpi: 0 });
        let widest = |i: &Inner| {
            let mut n = 0;
            i.term.screen().for_each_phys_line(|_, l| n = n.max(l.len()));
            n
        };
        let from = std::time::Instant::now();
        let dot = b64(&[0; 4]);
        for size in ["c=3000000", "r=30000000", "c=3000000,r=30000000", "c=3000000,r=30000000,C=1"] {
            i.term.advance_bytes(format!("\x1b_Ga=T,f=32,s=1,v=1,{size};{dot}\x1b\\"));
        }
        i.term.advance_bytes("x\x1b[300000000b");
        assert!(widest(&i) <= 40, "a line of {} cells", widest(&i));
        assert!(from.elapsed().as_secs() < 20, "{:?}", from.elapsed());
        // 300 MB of nothing in 300 KB.
        let mut zip = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        zip.write_all(&vec![0; 300_000_000]).unwrap();
        let bomb = zip.finish().unwrap();
        let rows = i.term.screen().scrollback_rows();
        i.term.advance_bytes(format!("\x1b_Ga=T,f=32,o=z,s=1,v=1;{}\x1b\\", b64(&bomb)));
        assert_eq!(i.term.screen().scrollback_rows(), rows, "refused");
        // One of an ordinary size is shown.
        i.term.advance_bytes(format!("\r\n\x1b_Ga=T,f=32,s=1,v=1,c=4,r=2;{dot}\x1b\\"));
        let mut shown = 0;
        i.term
            .screen()
            .for_each_phys_line(|_, l| shown += l.visible_cells().filter(|c| c.attrs().images().is_some()).count());
        assert!(shown >= 8, "{shown}");
    }

    /// Scrolled up in a long history a frame takes no longer than at its end, with find open over all of
    /// it too, and find knows the newest of more matches than it keeps.
    #[test]
    fn a_frame_far_up_costs_no_more() {
        let mut i = inner(80, 24, None);
        for n in 0..12_000 {
            i.term.advance_bytes(format!("line {n:06} common\r\n"));
        }
        let hits = search(&i.term, "common", false);
        assert_eq!(hits.len(), MAX_HITS);
        let newest = i.term.screen().stable_row_to_phys(hits.last().unwrap().0.0).unwrap();
        assert!(i.term.screen().lines_in_phys_range(newest..newest + 1)[0].as_str().contains("011999"));
        i.show_hits(hits, ("common".into(), false, 0), 0);
        let mut took = |scroll: usize| {
            i.scroll = scroll;
            let at = std::time::Instant::now();
            for _ in 0..5 {
                i.meta = None;
                i.frame(true);
            }
            at.elapsed().as_micros().max(200)
        };
        took(0);
        let (near, far) = (took(0), took(usize::MAX));
        assert!(far < near * 20, "{near} µs at the end, {far} µs far up");
    }

    /// A wide character that fills a row is still there after a resize, with what comes next after it.
    #[test]
    fn a_resize_after_a_wide_character_keeps_it() {
        for (cols, rows) in [(100, 24), (80, 30), (60, 24)] {
            let mut i = inner(80, 24, None);
            i.term.advance_bytes(format!("{}\u{65e5}", "x".repeat(78)));
            i.reshape(cols, rows);
            i.term.advance_bytes("y");
            let mut got = String::new();
            i.term.screen().for_each_phys_line(|_, l| got.push_str(l.as_str().trim_end()));
            assert_eq!(got, format!("{}\u{65e5}y", "x".repeat(78)), "{cols}x{rows}");
        }
    }

    /// With the scrollback full, a resize that wraps every line keeps the row the cursor is on: the next line
    /// comes after the last one, not over its end.
    #[test]
    fn a_resize_with_a_full_scrollback_keeps_the_cursors_row() {
        for quirks in [false, true] {
            let mut i = inner(165, 40, None);
            i.term.set_config(Arc::new(TermConfig(ColorPalette::default(), 100)));
            if quirks {
                i.term.enable_conpty_quirks();
            }
            let line = |n: usize| format!("n{n:03} {}", "x".repeat(60));
            (0..300).for_each(|n| i.term.advance_bytes(format!("{}\r\n", line(n))));
            assert_eq!(i.term.screen().scrollback_rows(), 140);
            i.reshape(47, 40);
            i.term.advance_bytes(line(300));
            i.reshape(165, 40);
            let mut last = vec![];
            i.term.screen().for_each_phys_line(|_, l| {
                last.extend(Some(l.as_str().trim_end().to_string()).filter(|l| !l.is_empty()))
            });
            assert_eq!(last[last.len() - 2..], [line(299), line(300)], "quirks {quirks}");
        }
    }

    /// Resized again and again while a program prints, a terminal keeps every line whole and in order,
    /// with Windows' console before it and without.
    #[test]
    fn resizing_under_output_keeps_every_line() {
        for quirks in [false, true] {
            let mut seed = 7u64;
            let mut random = move |n: usize| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (seed >> 33) as usize % n
            };
            let mut i = inner(165, 40, None);
            if quirks {
                i.term.enable_conpty_quirks();
            }
            let line = |n: usize| format!("n{n:05} {}", "x".repeat(20 + n * 7 % 60));
            let mut steps = vec![];
            for n in 0..3000 {
                let text = format!("{}\r\n", line(n));
                // (Not between the CR and the LF: at the start of a wrapped row, the cursor goes with its text.)
                let cut = random(text.len() - 1);
                let (was, at) = (i.size, cut);
                i.term.advance_bytes(&text[..cut]);
                if random(4) == 0 {
                    i.reshape([30, 47, 61, 80, 165][random(5)], [6, 20, 40][random(3)]);
                }
                i.term.advance_bytes(&text[cut..]);
                if random(4) == 0 {
                    i.reshape([30, 47, 61, 80, 165][random(5)], [6, 20, 40][random(3)]);
                }
                steps.push(format!("{n}: {was:?} cut {at} of {} then {:?}", text.len(), i.size));
            }
            i.reshape(400, 40);
            let mut got = String::new();
            i.term.screen().for_each_phys_line(|_, l| {
                got.push_str(l.as_str().trim_end());
                got.push('\n');
            });
            let got: Vec<&str> = got.lines().filter(|l| !l.is_empty()).collect();
            let bad: Vec<_> = got.iter().enumerate().filter(|(n, l)| **l != line(*n)).take(4).collect();
            assert!(
                bad.is_empty() && got.len() == 3000,
                "quirks {quirks}: {} lines, {bad:#?} {:#?}",
                got.len(),
                bad.first().map(|(n, _)| &steps[n.saturating_sub(2)..n + 2])
            );
        }
    }

    /// A reconnect keeps what the screen showed, undoes the old session's modes, and points the
    /// terminal's answers at the new connection.
    #[test]
    fn reconnect_keeps_the_output() {
        // A plain shell: the marker follows the old lines, which stay as they were.
        let mut i = inner(40, 8, None);
        i.term.advance_bytes("line one\r\nline two\r\n$ ");
        i.reconnecting(unbounded_channel().0);
        i.term.advance_bytes("new prompt");
        let s = i.term.screen();
        let text: Vec<String> =
            s.lines_in_phys_range(0..s.scrollback_rows()).iter().map(|l| l.as_str().trim_end().to_string()).collect();
        assert_eq!(text[..3], ["line one", "line two", "$"], "{text:?}");
        assert!(text[3].starts_with("── reconnecting at ") && text[4] == "new prompt", "{text:?}");

        // A full-screen program was running.
        let mut i = inner(40, 5, None);
        i.term.advance_bytes("before the drop\r\n\x1b[?1049h\x1b[?1000h\x1b[?25lfull screen app");
        assert!(i.term.is_alt_screen_active() && i.term.is_mouse_grabbed());
        let (tx, mut rx) = unbounded_channel();
        i.reconnecting(tx);
        assert!(!i.term.is_alt_screen_active() && !i.term.is_mouse_grabbed());
        let s = i.term.screen();
        let text: Vec<String> =
            s.lines_in_phys_range(0..s.scrollback_rows()).iter().map(|l| l.as_str().trim_end().to_string()).collect();
        assert!(text.iter().any(|l| l == "before the drop"), "{text:?}");
        assert!(text.iter().any(|l| l.starts_with("── reconnecting at ")), "{text:?}");
        // A cursor position request: the answer (written by wezterm's own thread) goes to the new
        // connection.
        i.term.advance_bytes("\x1b[6n");
        let mut got = vec![];
        for _ in 0..200 {
            if let Ok(Ctl::Input(b)) = rx.try_recv() {
                got.extend(b);
            }
            if got.ends_with(b"R") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(got.starts_with(b"\x1b[") && got.ends_with(b"R"), "{got:?}");
    }

    /// patches/README.md: text printed by the run gives the very screen that text printed cell by cell
    /// does. A table of cell widths, even an empty one, sends the engine the long way.
    #[test]
    fn runs_print_as_characters_do() {
        #[derive(Debug)]
        struct Way(bool);
        impl TerminalConfiguration for Way {
            fn color_palette(&self) -> ColorPalette {
                ColorPalette::default()
            }
            fn unicode_version(&self) -> wezterm_term::UnicodeVersion {
                let mut v = wezterm_term::UnicodeVersion::new(9);
                v.cell_widths = self.0.then(Default::default);
                v
            }
        }
        let new = |cols: usize, long: bool| {
            let size = TerminalSize { rows: 8, cols, pixel_width: cols * 8, pixel_height: 128, dpi: 0 };
            Terminal::new(size, Arc::new(Way(long)), "xtermium", "1", Box::new(std::io::sink()))
        };
        let screen = |t: &Terminal| {
            let s = t.screen();
            let mut out = vec![];
            s.for_each_phys_line(|_, l| {
                let cells: Vec<_> = l
                    .visible_cells()
                    .map(|c| (c.cell_index(), c.str().to_string(), c.width(), c.attrs().clone()))
                    .collect();
                out.push((cells, l.last_cell_was_wrapped(), l.len()));
            });
            let c = t.cursor_pos();
            (out, c.x, c.y)
        };
        // Every character of the alphabets the shortcut may take, each followed by one it can't.
        let all: String = (' '..='\u{52f}').filter(|c| !c.is_control()).collect();
        let (mut a, mut b) = (new(4000, false), new(4000, true));
        for t in [&mut a, &mut b] {
            t.advance_bytes(&all);
            all.chars().for_each(|c| t.advance_bytes(format!("\r\n{c}\u{301}x{c}{c}")));
        }
        assert!(screen(&a) == screen(&b), "a character isn't as simple as it is taken for");

        let pieces: &[&str] = &[
            "plain words, and more of them ",
            "a",
            " ",
            "      ",
            "\r\n",
            "\n",
            "\r",
            "\t",
            "\x08",
            "\u{393}\u{3c1}\u{3b1}\u{3bc}\u{3bc}\u{3ae} \u{3bc}\u{3b5} \u{3c4}\u{3cc}\u{3bd}\u{3bf}\u{3c5}\u{3c2} ",
            "Кириллица ",
            "naïve façade ",
            "e\u{301}",
            "\u{301}",
            "\u{200d}",
            "\u{fe0f}",
            "1\u{fe0f}\u{20e3}",
            "👩‍💻",
            "世界",
            "\u{ad}",
            "\u{a0}",
            "«°»",
            "\u{85}",
            "\u{9b}31m",
            "\u{202e}",
            "\x1b[31m",
            "\x1b[1;44m",
            "\x1b[0m",
            "\x1b[38;2;1;2;3m",
            "\x1b[7G",
            "\x1b[2;3H",
            "\x1b[K",
            "\x1b[1K",
            "\x1b[2J",
            "\x1b[3P",
            "\x1b[2@",
            "\x1b[4X",
            "\x1b[4h",
            "\x1b[4l",
            "\x1b[?7l",
            "\x1b[?7h",
            "\x1b(0",
            "qqxx~",
            "\x1b(A",
            "#",
            "\x1b(B",
            "\x0e",
            "\x0f",
            "\x1b[?69h\x1b[3;9s",
            "\x1b[?69l",
            "\x1b[2;6r",
            "\x1b[r",
            "\x1b]8;;https://xtermium.com\x1b\\",
            "\x1b]8;;\x1b\\",
            "\x1b]2;title\x07",
            "\x1bktmux\x1b\\",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[A",
            "\x1b[3S",
            "\x1b[2L",
            "\x7f",
            "\x1b#6",
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut roll = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for round in 0..400 {
            let cols = [1, 2, 10, 33, 80][roll(5)];
            let (mut a, mut b) = (new(cols, false), new(cols, true));
            let mut said = vec![];
            for _ in 0..40 {
                let mut bytes: Vec<u8> = (0..roll(6) + 1).flat_map(|_| pieces[roll(pieces.len())].bytes()).collect();
                // Now and then broken: cut in the middle of a character or a sequence.
                if roll(8) == 0 {
                    bytes.truncate(roll(bytes.len()) + 1);
                }
                said.extend_from_slice(&bytes);
                a.advance_bytes(&bytes);
                b.advance_bytes(&bytes);
                assert!(
                    screen(&a) == screen(&b),
                    "round {round}, {cols} columns: {:?}",
                    String::from_utf8_lossy(&said)
                );
            }
            // The parser itself, a byte at a time: nothing is handed over whole then. Only where no
            // character joins the one before it, as those are put together within one piece.
            let alone = |t: &str| !["\u{301}", "\u{200d}", "\u{fe0f}"].iter().any(|j| t.contains(j));
            let text: String = (0..60).map(|_| pieces[roll(pieces.len())]).filter(|t| alone(t)).collect();
            let (mut a, mut b) = (new(cols, false), new(cols, false));
            a.advance_bytes(&text);
            text.bytes().for_each(|x| b.advance_bytes([x]));
            assert!(screen(&a) == screen(&b), "round {round}, {cols} columns, byte by byte: {text:?}");
        }
    }

    #[test]
    fn reading_ahead_keeps_order_and_waits() {
        struct Pieces(u32, Arc<std::sync::atomic::AtomicU32>);
        impl std::io::Read for Pieces {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 5000 {
                    return Ok(0);
                }
                buf[..400].copy_from_slice(&self.0.to_le_bytes().repeat(100));
                self.0 += 1;
                self.1.store(self.0, std::sync::atomic::Ordering::SeqCst);
                Ok(400)
            }
        }
        let read = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let mut all = vec![];
        read_ahead(Pieces(0, read.clone()), &mut |b| {
            if all.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(100));
                let ahead = read.load(std::sync::atomic::Ordering::SeqCst) as usize * 400;
                assert!(ahead <= 2 * AHEAD + 1200, "read {ahead} ahead of a terminal that takes nothing");
            }
            all.extend_from_slice(b);
        });
        assert_eq!(all, (0..5000u32).flat_map(|n| n.to_le_bytes().repeat(100)).collect::<Vec<u8>>());
    }

    /// Where a coloured log flood spends its time on a big screen. Measure before and after
    /// touching `frame()` or logging: `cargo test --release bench_flood -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_flood() {
        use std::time::{Duration, Instant};
        let mut data = Vec::new();
        for n in 0..200_000 {
            data.extend_from_slice(
                format!("\x1b[2m2026-10-13T12:00:{:02}Z\x1b[0m \x1b[32mINFO\x1b[0m worker[{n}] GET /api/v4/jobs/{n} 200 \x1b[36m{}ms\x1b[0m user=root ok\r\n", n % 60, n % 977)
                    .as_bytes(),
            );
        }
        // Logging: the same output, with every line also going to a log.
        let (tx, rx) = std::sync::mpsc::channel();
        let drain = std::thread::spawn(move || rx.iter().map(|s: String| s.len()).sum::<usize>());
        let mut logged = inner(200, 60, Some(tx));
        let t = Instant::now();
        for chunk in data.chunks(64 * 1024) {
            logged.term.advance_bytes(chunk);
            logged.log_lines(false);
        }
        let with_log = t.elapsed();
        drop(logged);
        println!("with logging: parse and log {with_log:?}, {} MB of text logged", drain.join().unwrap() >> 20);

        let mut i = inner(200, 60, None);
        let (mut parse, mut build, mut frames, mut bytes) = (Duration::ZERO, Duration::ZERO, 0, 0);
        for chunk in data.chunks(64 * 1024) {
            let t = Instant::now();
            i.term.advance_bytes(chunk);
            parse += t.elapsed();
            let t = Instant::now();
            let m = i.frame(true);
            build += t.elapsed();
            frames += 1;
            bytes += m.iter().map(Vec::len).sum::<usize>();
        }
        println!(
            "{} MB: parse {parse:?}, {frames} frames {build:?} ({:?}/frame, {} KB/frame)",
            data.len() >> 20,
            build / frames,
            (bytes / frames as usize) >> 10
        );
    }
    #[test]
    fn logs_leave_out_an_echoed_password_and_unseal_whole() {
        // Tokens are put together here so the file holds none (scripts/private.test.mjs).
        let (gh, aws, jwt) = (format!("gh{}{}", "p_", "a".repeat(36)), format!("AK{}{}", "IA", "A".repeat(16)), format!("ey{0}.ey{0}.sig12345", "Jabcdefgh"));
        let own = [regex::Regex::new(r"(?i)\u{3ba}\u{3c9}\u{3b4}\u{3b9}\u{3ba}\u{3cc}\u{3c2}: (\S+)").unwrap(), regex::Regex::new("ACME-[0-9]{4}").unwrap(), regex::Regex::new("Z*").unwrap()];
        for (row, want) in [
            ("Password: hunter2\n".to_string(), "Password: [left out]\n".to_string()),
            ("[sudo] password for sotiris: \n".into(), "[sudo] password for sotiris: \n".into()),
            ("Enter passphrase for key '/home/sotiris/.ssh/id':   s3cret".into(), "Enter passphrase for key '/home/sotiris/.ssh/id':   [left out]".into()),
            ("total 12\n".into(), "total 12\n".into()),
            ("DB_PASSWORD=hunter22\n".into(), "DB_PASSWORD=[left out]\n".into()),
            ("curl --token=\"abc123def\" -H 'Authorization: Bearer abc.def'\n".into(), "curl --token=\"[left out]\" -H 'Authorization: Bearer [left out]'\n".into()),
            ("postgres://sotiris:s3cret@db.example:5432/app\n".into(), "postgres://sotiris:[left out]@db.example:5432/app\n".into()),
            (format!("git clone https://{gh}@github.com/a/b {aws}\n"), "git clone https://[left out]@github.com/a/b [left out]\n".into()),
            (format!("id_token {jwt} ok\n"), "id_token [left out] ok\n".into()),
            ("root:$6$salt$abcdefghijklmnopqrstuvwxyz:19000:0:99999:7:::\n".into(), "root:[left out]:19000:0:99999:7:::\n".into()),
            // What looks alike and is none: a commit, a checksum, a host named like a key.
            ("commit 3a4b98e0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6 on sk-bratislava-web-01\n".into(), "commit 3a4b98e0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6 on sk-bratislava-web-01\n".into()),
            // The person's own patterns: a group, a whole match, and one that matches nothing.
            ("\u{39a}\u{3c9}\u{3b4}\u{3b9}\u{3ba}\u{3cc}\u{3c2}: \u{3bc}\u{3c5}\u{3c3}\u{3c4}\u{3b9}\u{3ba}\u{3cc} ACME-1234\n".into(), "\u{39a}\u{3c9}\u{3b4}\u{3b9}\u{3ba}\u{3cc}\u{3c2}: [left out] [left out]\n".into()),
        ] {
            let mut r = row;
            redact(&mut r, &mut false, &own);
            assert_eq!(r, want);
        }
        // A line that names a private key and holds more: the rest is looked at as any line, and a
        // key written on that one line is left out.
        for (row, want) in [
            (
                r#"{"head":"-----BEGIN PRIVATE KEY-----","env":"API_TOKEN=abc123def"}"#.to_string(),
                r#"{"head":"-----BEGIN PRIVATE KEY-----","env":"API_TOKEN=[left out]"}"#.to_string(),
            ),
            (
                format!(
                    r#"KEY="-----BEGIN PRIVATE KEY-----\n{0}\n{0}==\n-----END PRIVATE KEY-----" {jwt}"#,
                    "MIIEvQIBADANBgkq"
                ),
                r#"KEY="-----BEGIN PRIVATE KEY-----[left out]-----END PRIVATE KEY-----" [left out]"#.to_string(),
            ),
        ] {
            let mut r = row;
            redact(&mut r, &mut false, &[]);
            assert_eq!(r, want);
        }
        // A private key's block: its rows are left out, and the row after it is written again.
        let mut in_key = false;
        let rows = ["-----BEGIN OPENSSH PRIVATE KEY-----\n", "b3BlbnNzaC1rZXktdjEAAAAA\n", "AAAAB3NzaC1yc2E=\n", "-----END OPENSSH PRIVATE KEY-----\n", "total 12\n"];
        let out: Vec<String> = rows.iter().map(|r| { let mut r = r.to_string(); redact(&mut r, &mut in_key, &[]); r }).collect();
        assert_eq!(out, ["-----BEGIN OPENSSH PRIVATE KEY-----\n", "[left out]\n", "[left out]\n", "-----END OPENSSH PRIVATE KEY-----\n", "total 12\n"]);
        // An encrypted log: two pieces come back in order, a cut third one is left out, and a
        // piece in the wrong place is refused.
        let key = [7u8; 32];
        let (mut file, mut n) = (SEALED_LOG.to_vec(), 0);
        seal_piece(&mut file, &key, &mut b"one\n".to_vec(), &mut n).unwrap();
        let first = file.len();
        seal_piece(&mut file, &key, &mut b"two\n".to_vec(), &mut n).unwrap();
        let held = [crate::vault::Key::new(key)];
        assert_eq!(unsealed(&held, &file).unwrap(), b"one\ntwo\n");
        assert_eq!(unsealed(&held, &file[..file.len() - 3]).unwrap(), b"one\n");
        // Added to after the data key changed: the piece under each opens with the two of them.
        let (mut mixed, mut m) = (file.clone(), n);
        seal_piece(&mut mixed, &[8; 32], &mut b"three\n".to_vec(), &mut m).unwrap();
        let both = [crate::vault::Key::new([8; 32]), held[0].clone()];
        assert_eq!(unsealed(&both, &mixed).unwrap(), b"one\ntwo\nthree\n");
        assert!(unsealed(&held, &mixed).is_err());
        let swapped = [SEALED_LOG.as_slice(), &file[first..], &file[4..first]].concat();
        assert!(unsealed(&held, &swapped).is_err());
        assert_eq!(unsealed(&held, &crate::vault::seal(&key, SHOT, b"png")).unwrap(), b"png");
        // Adding to it: two whole pieces, and a cut third one ends where the second does.
        let whole = file.len() as u64;
        assert_eq!(pieces(&mut std::io::Cursor::new(&file)).unwrap(), Some((2, whole)));
        file.extend([9, 0, 0, 0, 1, 2]);
        assert_eq!(pieces(&mut std::io::Cursor::new(&file)).unwrap(), Some((2, whole)));
        assert_eq!(pieces(&mut std::io::Cursor::new(b"plain text")).unwrap(), None);
    }

    #[test]
    fn a_logs_path_fills_in_and_stays_put() {
        let s = Session::new("db/1", "Prod/DB", Kind::Telnet { host: "10.0.0.5".into(), port: 23 });
        let now = chrono::TimeZone::with_ymd_and_hms(&chrono::Local, 2026, 12, 20, 17, 10, 30).unwrap();
        let at = |t: &str| log_path(t, &s, now);
        assert_eq!(at("{folder}/{host}/{date} {time} {session}.log"), logs_dir().join("Prod").join("DB").join("10.0.0.5").join("2026-12-20 17-10-30 db_1.log"));
        assert_eq!(at("../../{session}.txt"), logs_dir().join("db_1.txt"));
        // One tab a file: a second one gets a numbered name until the first lets go; and nothing
        // of xtermium's own is a log.
        let log = logs_dir().join("held test.log");
        let (first, mine) = hold(&log, true).unwrap();
        assert_eq!(first, logs_dir().join("held test.log.xtm"));
        assert_eq!(hold(&log, true).unwrap().0, logs_dir().join("held test (2).log.xtm"));
        drop(mine);
        assert_eq!(hold(&log, true).unwrap().0, first);
        assert!(hold(&crate::config::dir().join("sessions.xtm"), false).is_none());
        let abs = std::env::temp_dir().join("x").join("{session}.txt");
        assert_eq!(at(&abs.display().to_string()), std::env::temp_dir().join("x").join("db_1.txt"));
    }

    /// What a tab prints while xtermium is sealed gets to its encrypted log once it's open again, in order, also
    /// when the tab was closed meanwhile.
    #[test]
    fn a_log_waits_while_sealed() {
        if !crate::seal::tests::alone("term::tests::a_log_waits_while_sealed") {
            return;
        }
        let key = crate::vault::Key::new([7; 32]);
        crate::config::set_key(key.clone());
        let path = crate::config::dir().join("sealed.log");
        std::fs::create_dir_all(crate::config::dir()).unwrap();
        let log = || {
            let mut file = std::fs::File::create(&path).unwrap();
            file.write_all(SEALED_LOG).unwrap();
            writer(std::io::BufWriter::new(file), crate::config::shielded_key(), 0, None)
        };
        let read = || String::from_utf8(unsealed(std::slice::from_ref(&key), &std::fs::read(&path).unwrap()).unwrap()).unwrap();
        let becomes = |want: &str| {
            for _ in 0..100 {
                if read() == want {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            panic!("{:?}", read());
        };
        let tx = log();
        tx.send("before\n".into()).unwrap();
        becomes("before\n");
        crate::seal::close().unwrap();
        tx.send("while\n".into()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(700));
        tx.send("still\n".into()).unwrap();
        drop(tx);
        std::thread::sleep(std::time::Duration::from_millis(1200));
        assert_eq!(read(), "before\n", "the key is away");
        assert!(crate::shield::unseal(&key));
        becomes("before\nwhile\nstill\n");

        // Of more than is kept, the oldest goes, and the log says so.
        let (mut late, mut n) = (Late::default(), 0);
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        file.write_all(SEALED_LOG).unwrap();
        let shielded = crate::config::shielded_key().unwrap();
        crate::seal::reopened();
        crate::seal::close().unwrap();
        for i in 0..Late::MOST / (1 << 20) + 2 {
            late.write(&mut file, &shielded, &mut vec![b'a' + i as u8; 1 << 20], &mut n).unwrap();
        }
        assert!(late.bytes <= Late::MOST && late.dropped);
        assert!(crate::shield::unseal(&key));
        late.write(&mut file, &shielded, &mut b"end".to_vec(), &mut n).unwrap();
        let text = read();
        assert!(text.starts_with("\n[xtermium was sealed"), "{}", &text[..80]);
        assert!(text.ends_with("rend") && !late.any() && late.bytes == 0);
    }
}
