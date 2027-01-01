//! User settings (settings.toml) and terminal colour schemes. The Settings window is in the UI.

use crate::config::Portable;
use crate::shield::Secret;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Theme {
    System,
    Dark,
    Light,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Effect {
    /// Opaque window.
    None,
    /// See-through, no blur (works wherever the compositor supports transparency).
    Transparent,
}

/// How Browser sessions show websites.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Web {
    /// The system's default browser.
    External,
    /// Inside a tab, with the system's browser engine (web.rs).
    Embedded,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Cursor {
    Block,
    Bar,
    Underline,
}

/// What `coop_idle` can be, in minutes: 1, 2 and 8 hours, 1 and 3 days, a week, and never (a ring
/// lasts a week at most: the server keeps it no longer).
pub const COOP_IDLE: [u32; 7] = [60, 120, 480, 1440, 4320, 10080, 0];

/// What an SSH tab's status bar shows of its server's CPU, memory and disk (stats.rs).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ServerStats {
    Off,
    /// The default: beside the numbers, graphs push the cipher and the round trip out of a bar of usual width.
    #[default]
    Text,
    Graphs,
    Both,
}

/// How finely, and how often, a shared website or BMC console's picture goes to a Terminal Co-op
/// ring (coop.rs `shoot`): the owner's choice for every viewer.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Low,
    #[default]
    Average,
    High,
}

impl Quality {
    /// The time between two pictures, and the JPEG quality (0 to 100).
    pub fn stream(self) -> (std::time::Duration, u8) {
        let ms = |n| std::time::Duration::from_millis(n);
        match self {
            Quality::Low => (ms(500), 45),
            Quality::Average => (ms(250), 70),
            Quality::High => (ms(125), 85),
        }
    }
}

/// Reads the editor's tab size: 2, 4 or 8, and for any other number (a hand-edited or synced file
/// can hold 300 or -1) 4, so such a value never makes the whole settings file unreadable.
fn tab_size<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Int(i128),
        Float(f64),
    }
    Ok(match Number::deserialize(d)? {
        Number::Int(n @ (2 | 4 | 8)) => n as u8,
        Number::Float(n) if [2.0, 4.0, 8.0].contains(&n) => n as u8,
        _ => 4,
    })
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub ui_scale: f32,
    pub effect: Effect,
    /// How solid the window is when the effect is on, the same everywhere: sidebar, bars and
    /// terminals.
    pub opacity: f32,
    /// Colour scheme name; "Auto" (xtermium's) or "<family> Auto" follows the light/dark theme
    /// (`PAIRS`).
    pub scheme: String,
    pub font: String,
    pub font_size: f32,
    /// Use the scheme and font above for every session, ignoring per-session styles.
    pub override_sessions: bool,
    pub cursor: Cursor,
    pub cursor_blink: bool,
    /// Terminal line height as a multiple of the font's.
    pub line_height: f32,
    /// Room between a terminal's text and its pane's edges, in pixels.
    pub pane_padding: u32,
    /// A scroll bar on terminals, showing where in the scrollback the screen is.
    pub scrollbar: bool,
    /// Highlight rules: text in the terminal's default colour that matches one is coloured.
    pub highlight: bool,
    pub highlights: Vec<Highlight>,
    /// A picture or shader behind the whole window, its title bar included (Settings >
    /// Appearance): the one every workspace shows unless it has its own.
    pub background: Background,
    /// A workspace's own, by the workspace's id: shown instead while that workspace is in use.
    /// This device only, as each file is (`background-<id>.xtm`).
    pub workspace_backgrounds: BTreeMap<String, Background>,
    /// Shaders, in every workspace, move with what this computer plays (sound.rs).
    pub background_sound: BackgroundSound,
    pub scrollback: usize,
    /// New output brings a terminal scrolled back to the bottom; off, the screen stays put.
    pub scroll_on_output: bool,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    /// Trim whitespace off the start and end of what's pasted into a terminal.
    pub strip_paste: bool,
    /// The file editor's own: a long line goes on in the next row.
    pub editor_wrap: bool,
    /// How wide a tab is drawn there: 2, 4 or 8 (`clean.rs` makes anything else 4).
    #[serde(deserialize_with = "tab_size")]
    pub editor_tab: u8,
    /// Thin lines at each tab stop inside a line's indentation.
    pub editor_guides: bool,
    /// Faint marks over spaces and tabs.
    pub editor_marks: bool,
    /// The last line can be scrolled up to the top.
    pub editor_past_end: bool,
    /// An HTML or Markdown file opens as its preview, not its text.
    pub editor_preview: bool,
    /// Save each terminal tab's output to a text file in the logs folder. Off: big outputs cost.
    pub log_to_file: bool,
    /// Seal logs with the data key. Off: a log is a text file any program reads.
    pub log_encrypt: bool,
    /// The log's file, with `{date}`, `{time}`, `{session}`, `{host}` and `{folder}` (term.rs
    /// `log_path`); "" a new file per tab, named after the time and the session.
    pub log_path: String,
    /// With `log_path`: add to a file that's already there, rather than start it again.
    pub log_append: bool,
    /// The person's own patterns (regular expressions) for what logs leave out, next to the
    /// built-in ones (term.rs `SECRETS`): a pattern's first group where it has one, else its match.
    pub log_leave_out: Vec<String>,
    /// Seal screenshots of tabs with the data key. Off: plain PNG files.
    pub shot_encrypt: bool,
    pub web: Web,
    /// Program for "Local shell", for each system; empty = the system default.
    pub shell: Portable,
    /// Used when a session leaves them empty.
    pub ssh_user: String,
    pub ssh_key: String,
    /// The folder of SSH key pairs (Settings › SSH keys, `sshkeys::dir`); "" = `~/.ssh`. A path
    /// on this computer, so it doesn't travel with synced settings.
    pub ssh_keys_dir: String,
    /// Tried after keys and before asking. Stored encrypted, like everything here.
    pub ssh_password: Secret,
    /// SSH ciphers to offer, best first (ssh.rs `CIPHERS`).
    pub ssh_ciphers: Vec<String>,
    /// Seconds between SSH keepalives; 0 for none.
    pub ssh_keepalive: u32,
    pub ssh_compression: bool,
    /// RDP picture quality against speed: 0 quality, 1 balanced, 2 speed. Sessions can have their own.
    pub rdp_quality: u8,
    /// Threads that decode RDP pictures (RemoteFX tiles), on this device; 0 for one per core.
    pub rdp_threads: u16,
    /// What crosses the shared clipboard of RDP tabs: 1 this computer's to the desktop, 2 the
    /// desktop's to here, 3 both, 0 nothing (rdp.rs `TO_DESKTOP`, `FROM_DESKTOP`).
    pub rdp_clipboard: u8,
    /// Where RDP desktops' sound plays: 0 on this computer, 1 on the remote computer, 2 nowhere
    /// (`ToHelper::Connect`'s `sound`; taken at each connection).
    pub rdp_sound: u8,
    /// A remote desktop with the keyboard takes the Windows keys and the system's shortcuts
    /// (Alt+Tab, Win+E…) from this computer (rdp.rs `grab`).
    pub rdp_keyboard: bool,
    /// An RDP desktop draws at the scaling of the screen it is shown on (150% on a dense one):
    /// off, it draws at 100% and everything on it is as small as the pixels are.
    pub rdp_scale: bool,
    /// An RDP tab's file panel logs in to the host's shares as the desktop's login (sessions
    /// can say otherwise).
    pub smb_auto_login: bool,
    /// Local automation (MCP server and the `xtermium` command line): off unless turned on.
    pub automation: bool,
    /// Its port on 127.0.0.1.
    pub automation_port: u16,
    /// Listen on every network interface (0.0.0.0), for assistants on other machines; off, only
    /// on this computer (127.0.0.1).
    pub automation_network: bool,
    /// Every request must carry this (`Authorization: Bearer …`). Made by the UI when turned on.
    pub automation_token: Secret,
    /// What assistants and scripts may do where a session doesn't say: sessions left on Default,
    /// local shells, typed addresses, and xtermium's own data (agent_guard.rs).
    pub agent_rule: crate::config::AgentRule,
    /// What they may always do without asking (agent_guard.rs `Grant`). Changed by the answer to a
    /// question and by `agent_grants_remove` alone: `save_settings` keeps the ones there are.
    pub agent_grants: Vec<crate::agent_guard::Grant>,
    /// Keep a record of what they did (agent_log.rs).
    pub agent_log: bool,
    /// Cloud sync (docs/sync.md) of sessions and trusted keys, with xtermium's server: on while
    /// signed in; the signed-in account's token and email.
    pub sync: bool,
    pub sync_token: Secret,
    pub sync_email: String,
    /// Whether the account had Pro the last time the server answered, so what depends on Pro
    /// (the Co-op button staying in the sidebar) holds at start-up and offline.
    pub sync_pro: bool,
    /// What else syncs, each only when ticked (Settings › Account and sync): this file's own copy
    /// (look and defaults, `for_cloud`), the three background files, the saved logins, and the
    /// key pairs in `~/.ssh` (`sync_ssh_keys`, `sshkeys::bundle`).
    pub sync_settings: bool,
    pub sync_backgrounds: bool,
    pub sync_logins: bool,
    pub sync_ssh_keys: bool,
    /// The account button at the bottom of the sidebar; always shown while signed in.
    pub account_button: bool,
    /// The Terminal Co-op button at the bottom of the sidebar; always shown with Pro or while a ring is on.
    pub coop_button: bool,
    /// The pictures of websites and BMC consoles you share in a ring.
    pub coop_quality: Quality,
    /// A ring you started ends once you haven't touched the mouse or keyboard for this many
    /// minutes (`COOP_IDLE` has the choices); 0: never.
    pub coop_idle: u32,
    /// A log is kept of each ring you start: who joined, what was shared, when people typed, never
    /// what (coop_log.rs). Its viewers are told.
    pub coop_log: bool,
    /// This computer's tabs can be opened from the account's other computers (coop.rs `reach`).
    /// Off unless turned on here: it never arrives with synced settings.
    pub reach: bool,
    /// Ask before closing a tab whose connection is still up.
    pub confirm_close: bool,
    /// Reconnect SSH tabs whose connection dropped, a few times with growing waits.
    pub auto_reconnect: bool,
    /// Reopen the tabs that were open when xtermium last closed.
    pub restore_tabs: bool,
    /// Starting xtermium while it runs opens another window, rather than showing the one there is.
    pub start_new_window: bool,
    /// The tab strip shows only the tabs opened in the workspace in use; the others keep running.
    pub tabs_by_workspace: bool,
    /// The bar under the panes: the focused tab's connection, uptime, cipher, round trip.
    pub status_bar: bool,
    /// The server's CPU, memory and disk in an SSH tab's status bar, and the seconds between samples (1 to 60).
    pub server_stats: ServerStats,
    pub server_stats_secs: u32,
    /// Open sessions in the sidebar with one click instead of two.
    pub single_click_open: bool,
    /// With no tabs open, what is typed on the start screen shows at its prompt, and Enter runs it
    /// in a shell.
    pub quick_shell: bool,
    /// The program that shell runs (arguments allowed), for each system; empty = `shell`, Local shell's.
    pub start_shell: Portable,
    /// How long a closed tab runs on out of sight, to be reopened (Tasks, "Reopen closed tab"),
    /// before it ends, in seconds; 0 = it ends at once.
    pub close_grace: u32,
    /// Reopen the sidebar's folders that were open last time; `open_in` are those, per workspace id.
    pub remember_folders: bool,
    pub open_in: BTreeMap<String, Vec<String>>,
    /// How the sidebar orders a workspace's sessions and folders, by workspace id: "name" or
    /// "date" (last changed first); none = the order they were dragged into.
    pub sidebar_sort: BTreeMap<String, String>,
    /// The size of the sidebar's session and folder names, in pixels.
    pub sidebar_font_size: u32,
    /// How the sidebar lays its tree out: "calm", "sections" (top-level folders as headings) or
    /// "detailed" (each session with its address under its name).
    pub sidebar_layout: String,
    /// Tips turned off with "Don't remind me again" (ui/lib/Hint.svelte), by id.
    pub quiet_hints: Vec<String>,
    /// Interface language (a `ui/locales` file name, like "de" or "zh-CN"); "" follows the system.
    pub language: String,
    /// The activity bar and the sidebar beside it show (Settings › Appearance); off, the tabs have
    /// the whole window.
    pub sidebars: bool,
    /// How round the panels' corners are, in pixels; smaller things (menus, buttons) go along in
    /// proportion (ui/app.css `--r-window`). 0: square.
    pub corner_radius: u32,
    /// The room between the window's panels (the sidebar, the tab bar, the panes), in pixels. 0: they
    /// meet, with one line between two.
    pub panel_spacing: u32,
    /// The lines round panels and panes: their colour, `#rrggbb` or "" for the theme's, and how much
    /// of it shows, 0 (none) to 1 (ui/app.css `--line`). Menus and dialogs take the colour whole.
    pub border_color: String,
    pub border_opacity: f32,
    /// Scroll bars show, the terminals' (`scrollbar`) too; off, everything still scrolls without one.
    pub scrollbars: bool,
    /// Nothing in the interface glides or fades, as when the system asks for less motion.
    pub less_motion: bool,
    pub sidebar_width: u32,
    /// The sidebar is a narrow column of buttons, leaving the room to the tabs.
    pub sidebar_collapsed: bool,
    /// The getting-started list on the start screen (Settings › General). A new install starts
    /// with it (`Default`); a settings file from before it existed has no such field and keeps it
    /// off, so people who already know their way around don't get it.
    #[serde(default)]
    pub guide: bool,
    /// The list's steps done so far (ui/lib/Guide.svelte ids), and `pill-seen` once the tab bar's
    /// progress pill has had its one pulse (App.svelte).
    pub guide_done: Vec<String>,
    /// The ids of the saved sessions opened last on this device, newest first, for the start
    /// screen's Recent list (App.svelte `open`).
    pub recent: Vec<String>,
    /// Keyboard shortcuts changed from the defaults: action → key chord ("" = none).
    /// The actions and their defaults are in the UI (ui/lib/actions.ts).
    pub shortcuts: BTreeMap<String, String>,
    /// How far the pane-edge shortcuts (Ctrl+Shift+arrows) move an edge, in pixels.
    pub pane_step: u32,
    /// Closing the window hides it to the tray and the sessions run on (tray.rs).
    pub keep_running: bool,
    /// Start xtermium when you sign in to the computer (support.rs `autostart`).
    pub start_at_login: bool,
    /// Desktop notifications: new versions and connections dropped.
    pub notifications: bool,
    /// Say when a newer release is on GitHub (Settings › About).
    pub update_notify: bool,
    /// Run above the normal scheduling priority (support.rs `priority`; may need administrator rights).
    pub high_priority: bool,
    /// Hex SHA-256 of the custom.css the user kept; a different one asks again (support.rs `custom_css`).
    pub custom_css: String,
    /// The outline on terminals broadcast types into: a style from `OUTLINES`, its colour (`#rrggbb`
    /// or "" for the accent) and how much of it shows (0.3 to 1: they must never lose it).
    pub broadcast_outline: String,
    pub broadcast_outline_color: String,
    pub broadcast_outline_opacity: f32,
    /// The focused pane's ring glides to the next pane when the focus moves; false: it jumps.
    pub focus_animated: bool,
    /// The layout that takes over when a closed tab leaves side by side, stacked or the grid with
    /// fewer tabs than panes: one of `FALLBACKS`.
    pub layout_fallback: String,
    /// The focused pane's ring while broadcast is off: a style from `OUTLINES`, its colour (`#rrggbb`
    /// or "" for the accent) and how much of it shows (0.1 to 1; "off" is for none).
    pub focus_outline: String,
    pub focus_color: String,
    pub focus_opacity: f32,
    /// The focused pane's ring while broadcast is on: a style from `OUTLINES`, its colour (`#rrggbb`
    /// or "" for the text's) and how much of it shows (0.1 to 1).
    pub broadcast_focus: String,
    pub broadcast_focus_color: String,
    pub broadcast_focus_opacity: f32,
    /// The interface's accent colour (`#rrggbb`); "" = the built-in gold.
    pub accent: String,
    /// The app's own icon (Settings › Appearance): a square `data:image/png` URL shown on the
    /// windows, the taskbar, the tray, the title bar and the start screen; "" = the mark.
    pub app_icon: String,
    /// An http(s) address the start screen's logo opens in the browser when clicked; "" = none.
    pub logo_link: String,
    /// Terminal colour schemes the user imported, next to the built-in `SCHEMES`.
    pub custom_schemes: Vec<Scheme>,
    /// Images used as session or folder icons, kept to pick again (ui/lib/Appearance.svelte).
    pub custom_icons: Vec<CustomIcon>,
    /// The workspace in use ("" the default one); changed only by switching (main.rs `workspace`).
    pub workspace: String,
}

/// What's behind the window. The picture or shader itself is in its own file (main.rs
/// `background_set`); only `show`, `fit` and `tint` change with the other settings.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Background {
    /// "" for none, "image" (PNG, JPEG, GIF, SVG, WebP) or "shader" (a GLSL fragment shader).
    pub kind: String,
    /// Where it came from, to show: a file name or a link.
    pub name: String,
    /// How much it shows through the window's colours, 0.05 to 0.95.
    pub show: f32,
    /// How a picture fits the window: one of `FITS`.
    pub fit: String,
    /// The colour a shader is seen through: "" for none, "accent" for the interface's accent, or
    /// a `#rrggbb` of one's own.
    pub tint: String,
    /// When it was set (unix ms): windows fetch it again when this changes.
    pub stamp: u64,
}

/// Whether shaders move with the sound, and how strong each effect is: 0 is off, 1 as made, 2 the
/// most (ui/lib/sound.svelte.ts `EFFECTS`, `LEVELS`).
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct BackgroundSound {
    /// This device only: a synced copy must not start listening here.
    pub on: bool,
    /// Faster on the beat.
    pub rush: f32,
    /// Nearer on the beat.
    pub zoom: f32,
    /// Brighter on the beat.
    pub glow: f32,
    /// Faster when it's loud.
    pub speed: f32,
    /// How small a sound still moves things: 0.25 to 4, 1 as made (src/sound/ear.rs).
    pub sense: f32,
}

impl Default for BackgroundSound {
    fn default() -> Self {
        BackgroundSound { on: false, rush: 1.0, zoom: 1.0, glow: 1.0, speed: 1.0, sense: 1.0 }
    }
}

impl Settings {
    /// A background's setting and its file's name: every workspace's (`workspace` ""), or one
    /// workspace's own (its id; an entry is made for one that has none yet, and `sanitize`
    /// drops those still empty). None for anything that isn't an id: it names a file.
    pub fn background_of(&mut self, workspace: &str) -> Option<(&mut Background, String)> {
        if workspace.is_empty() {
            return Some((&mut self.background, "background".into()));
        }
        let id = workspace.len() == 32 && workspace.bytes().all(|b| b.is_ascii_hexdigit());
        id.then(|| (self.workspace_backgrounds.entry(workspace.into()).or_default(), format!("background-{workspace}")))
    }
}

impl Default for Background {
    fn default() -> Self {
        Background { kind: String::new(), name: String::new(), show: 0.25, fit: "fill".into(), tint: String::new(), stamp: 0 }
    }
}

/// A terminal highlight rule: a regular expression (Rust syntax, `(?i)` for any case) and the
/// colour (`#rrggbb`) its matches are drawn in.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Highlight {
    pub pattern: String,
    pub color: String,
}

impl Highlight {
    pub fn defaults() -> Vec<Highlight> {
        let h = |pattern: &str, color: &str| Highlight { pattern: pattern.into(), color: color.into() };
        vec![
            h(r"(?i)\b(error|err|fatal|fail(ed|ure)?|crit(ical)?|panic|emerg(ency)?|denied|refused)\b", "#ef5f6b"),
            h(r"(?i)\b(warn(ing)?|deprecated|timeout|timed out)\b", "#e6c472"),
            h(r"(?i)\b(ok|success(ful)?|pass(ed)?|done|ready|started|running)\b", "#7fd88f"),
            h(r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5}|/\d{1,2})?\b", "#5fa8f5"),
            // IPv6: in full, or shortened with "::" (2001:db8::1).
            h(r"\b(?:[0-9a-fA-F]{1,4}:){3,7}[0-9a-fA-F]{1,4}\b|\b(?:[0-9a-fA-F]{1,4}:)+:(?:[0-9a-fA-F]{1,4}(?::[0-9a-fA-F]{1,4})*)?", "#5fa8f5"),
        ]
    }

    /// The rules that work, ready to match; none while highlighting is off. Each colour is made
    /// to read on the terminal's background `bg` (`readable`), so one rule serves dark and light
    /// schemes.
    pub fn compile(on: bool, rules: &[Highlight], bg: u32) -> Vec<(regex::Regex, u32)> {
        if !on {
            return vec![];
        }
        rules
            .iter()
            .filter_map(|h| {
                let c = u32::from_str_radix(h.color.strip_prefix('#')?, 16).ok().filter(|_| h.color.len() == 7)?;
                Some((regex::RegexBuilder::new(&h.pattern).size_limit(1 << 20).build().ok()?, readable(c, bg)))
            })
            .collect()
    }
}

/// `c` (0xRRGGBB) made to hold 4.5:1 (WCAG AA for text) on `bg`: darkened on a light background,
/// lightened on a dark one, in OKLCH so it keeps its hue and strength rather than going grey. A
/// colour that already reads is kept as it is, so a rule made for dark terminals is unchanged
/// there and still reads on a white one. A yellow can't be dark and still look yellow (it turns
/// olive), so on a light background it takes the light theme's warning orange (`--warn`) instead.
pub fn readable(c: u32, bg: u32) -> u32 {
    if contrast(c, bg) >= 4.5 {
        return c;
    }
    let lin = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let gam = |v: f64| if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    let [r, g, b] = [16, 8, 0].map(|s| lin(((c >> s) & 0xff) as f64 / 255.0));
    let [l, m, s] = [
        0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b,
        0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b,
        0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b,
    ]
    .map(f64::cbrt);
    let lightness = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let (mut chroma, mut hue) = (a.hypot(bb), bb.atan2(a).to_degrees().rem_euclid(360.0));
    let light = luminance(bg) > 0.179;
    // A grey's hue is rounding noise, often in the yellows: only a real yellow turns orange.
    if light && chroma >= 0.05 && (60.0..115.0).contains(&hue) {
        // `--warn`'s hue and strength on the light theme (#a34800)
        (hue, chroma) = (48.5, chroma.max(0.138));
    }
    let (ca, sa) = (hue.to_radians().cos(), hue.to_radians().sin());
    for i in 1..=200 {
        let lt = lightness + if light { -0.005 } else { 0.005 } * i as f64;
        if !(0.0..=1.0).contains(&lt) {
            break;
        }
        // Lose strength, not hue, where the colour falls outside what a screen shows.
        let mut k = chroma;
        let rgb = loop {
            let (a, b) = (k * ca, k * sa);
            let [l, m, s] = [
                lt + 0.3963377774 * a + 0.2158037573 * b,
                lt - 0.1055613458 * a - 0.0638541728 * b,
                lt - 0.0894841775 * a - 1.2914855480 * b,
            ]
            .map(|v| v * v * v);
            let rgb = [
                4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
                -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
                -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
            ];
            if rgb.iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v)) || k < 0.001 {
                break rgb;
            }
            k *= 0.97;
        };
        let out = rgb.iter().fold(0, |o, v| o << 8 | (gam(v.clamp(0.0, 1.0)) * 255.0).round() as u32);
        if contrast(out, bg) >= 4.5 {
            return out;
        }
    }
    if light { 0 } else { 0xffffff }
}

/// A colour's relative luminance (WCAG).
fn luminance(c: u32) -> f64 {
    let ch = |s: u32| {
        let v = ((c >> s) & 0xff) as f64 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

/// The WCAG contrast ratio of two colours.
fn contrast(a: u32, b: u32) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct CustomIcon {
    pub name: String,
    /// A `data:image/…` URL.
    pub data: String,
}

/// Styles of the broadcast outline and of the focused pane's ring in broadcast (ui/app.css
/// `.outline`); "off" draws none.
pub const OUTLINES: &[&str] = &["ring", "breathe", "fade", "static", "dashed", "march", "rainbow", "off"];

/// Layouts that take any number of tabs (ui/App.svelte `Layout`), for `layout_fallback`.
pub const FALLBACKS: &[&str] = &["single", "tiles", "dynamic"];

/// How a background picture fits the window (ui/lib/Backdrop.svelte): "fill" covers it, cut to
/// fit; "stretch" covers it, out of proportion; "fit" shows all of it; "tile" repeats it at its
/// size; "center" shows it once at its size.
pub const FITS: &[&str] = &["fill", "stretch", "fit", "tile", "center"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            ui_scale: 1.0,
            effect: Effect::None,
            opacity: 0.95,
            scheme: "xtermium Dark".into(),
            font: String::new(),
            font_size: 14.0,
            override_sessions: true,
            cursor: Cursor::Block,
            cursor_blink: true,
            line_height: 1.0,
            pane_padding: 5,
            scrollbar: true,
            highlight: true,
            highlights: Highlight::defaults(),
            background: Background::default(),
            workspace_backgrounds: BTreeMap::new(),
            background_sound: BackgroundSound::default(),
            scrollback: 20_000,
            scroll_on_output: false,
            copy_on_select: true,
            right_click_paste: true,
            strip_paste: true,
            editor_wrap: false,
            editor_tab: 4,
            editor_guides: true,
            editor_marks: false,
            editor_past_end: false,
            editor_preview: false,
            log_to_file: false,
            log_encrypt: false,
            log_path: String::new(),
            log_append: true,
            log_leave_out: vec![],
            shot_encrypt: false,
            web: Web::External,
            shell: Portable::default(),
            ssh_user: String::new(),
            ssh_key: String::new(),
            ssh_keys_dir: String::new(),
            ssh_password: Secret::default(),
            ssh_ciphers: crate::ssh::default_ciphers(),
            ssh_keepalive: 30,
            ssh_compression: false,
            rdp_quality: 0,
            rdp_threads: 0,
            rdp_clipboard: 3,
            rdp_sound: 0,
            rdp_keyboard: true,
            rdp_scale: true,
            smb_auto_login: true,
            automation: false,
            automation_port: crate::profiles::port(),
            automation_network: false,
            automation_token: Secret::default(),
            agent_rule: crate::config::AgentRule::Ask,
            agent_grants: Vec::new(),
            agent_log: true,
            sync: false,
            sync_token: Secret::default(),
            sync_email: String::new(),
            sync_pro: false,
            sync_settings: false,
            sync_backgrounds: false,
            sync_logins: false,
            sync_ssh_keys: false,
            account_button: true,
            coop_button: true,
            coop_quality: Quality::Average,
            coop_idle: 120,
            coop_log: true,
            reach: false,
            confirm_close: true,
            auto_reconnect: true,
            restore_tabs: false,
            start_new_window: false,
            tabs_by_workspace: false,
            status_bar: true,
            server_stats: ServerStats::Text,
            server_stats_secs: 3,
            single_click_open: false,
            quick_shell: true,
            start_shell: Portable::default(),
            close_grace: 15,
            remember_folders: true,
            open_in: BTreeMap::new(),
            sidebar_sort: BTreeMap::new(),
            sidebar_font_size: 13,
            sidebar_layout: "calm".into(),
            quiet_hints: vec![],
            language: String::new(),
            sidebar_width: 280,
            sidebars: true,
            corner_radius: 8,
            panel_spacing: 8,
            border_color: String::new(),
            border_opacity: 1.0,
            scrollbars: true,
            less_motion: false,
            sidebar_collapsed: false,
            guide: true,
            guide_done: vec![],
            recent: vec![],
            shortcuts: BTreeMap::new(),
            pane_step: 21,
            keep_running: true,
            start_at_login: false,
            notifications: false,
            update_notify: true,
            high_priority: false,
            custom_css: String::new(),
            broadcast_outline: "static".into(),
            broadcast_outline_color: String::new(),
            broadcast_outline_opacity: 1.0,
            focus_animated: true,
            layout_fallback: "single".into(),
            focus_outline: "static".into(),
            focus_color: String::new(),
            focus_opacity: 1.0,
            broadcast_focus: "dashed".into(),
            broadcast_focus_color: String::new(),
            broadcast_focus_opacity: 1.0,
            accent: String::new(),
            app_icon: String::new(),
            logo_link: String::new(),
            custom_schemes: vec![],
            custom_icons: vec![],
            workspace: String::new(),
        }
    }
}

impl Settings {
    /// Stored encrypted in `settings.xtm`; unreadable or missing settings fall back to defaults.
    pub fn load() -> Self {
        Self::read().unwrap_or_default()
    }

    /// The stored settings, the defaults when there are none yet; an error when they can't be read.
    pub fn read() -> anyhow::Result<Self> {
        let text = zeroize::Zeroizing::new(crate::config::read("settings")?);
        Self::parse(&text).map(Option::unwrap_or_default)
    }

    /// A settings file's text, cleaned: an older version may have saved it under wider limits.
    /// No text at all is a new install: it gets the defaults, not an older file's missing fields.
    fn parse(text: &str) -> anyhow::Result<Option<Self>> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let mut settings: Self = toml::from_str(text)?;
        settings.sanitize();
        Ok(Some(settings))
    }

    /// Makes the automation token if there is none yet; true if it did. It's made once and kept
    /// from then on, through restarts and upgrades, until "New token" replaces it.
    /// It opens while xtermium is sealed too: assistants go on, and the server knows them by it.
    pub fn ensure_token(&mut self) -> bool {
        let none = self.automation_token.is_empty();
        if none {
            self.automation_token = crate::vault::hex(&crate::vault::random::<32>()).into();
        }
        self.automation_token = self.automation_token.lasting();
        none
    }

    pub fn save(&self) -> anyhow::Result<()> {
        crate::config::write("settings", &zeroize::Zeroizing::new(toml::to_string_pretty(self)?))
    }

    /// Whether open terminals need restyling after a change from `old`.
    pub fn restyles(&self, old: &Settings) -> bool {
        let key = |s: &Settings| {
            (
                (s.scheme.clone(), s.font.clone(), s.font_size, s.override_sessions, s.cursor, s.cursor_blink),
                (s.line_height, s.scrollback, s.scroll_on_output, s.copy_on_select, s.right_click_paste, s.strip_paste),
            )
        };
        key(self) != key(old)
            || self.custom_schemes != old.custom_schemes
            || (self.highlight, &self.highlights) != (old.highlight, &old.highlights)
    }

    /// Copies the fields that belong to this device from `from`: the account and what it syncs,
    /// automation and what it may do, being reachable from the account's other computers, start at login and priority
    /// (a synced copy must not open a listener or change the OS here), the default SSH password (passwords travel only with the saved logins), the
    /// window's layout, the kept custom.css, what the background is (its own file), the
    /// workspaces' own backgrounds, and whether this computer's sound is listened to.
    fn take_device_fields(&mut self, from: &Settings) {
        self.sync = from.sync;
        self.sync_token = from.sync_token.clone();
        self.sync_email = from.sync_email.clone();
        self.sync_pro = from.sync_pro;
        (self.sync_settings, self.sync_backgrounds, self.sync_logins) = (from.sync_settings, from.sync_backgrounds, from.sync_logins);
        self.sync_ssh_keys = from.sync_ssh_keys;
        self.reach = from.reach;
        self.ssh_keys_dir = from.ssh_keys_dir.clone();
        self.automation = from.automation;
        self.automation_port = from.automation_port;
        self.automation_network = from.automation_network;
        self.automation_token = from.automation_token.clone();
        (self.agent_rule, self.agent_log) = (from.agent_rule, from.agent_log);
        self.agent_grants = from.agent_grants.clone();
        self.workspace = from.workspace.clone();
        self.start_at_login = from.start_at_login;
        self.high_priority = from.high_priority;
        self.rdp_threads = from.rdp_threads;
        self.ssh_password = from.ssh_password.clone();
        self.custom_css = from.custom_css.clone();
        (self.open_in, self.sidebar_sort) = (from.open_in.clone(), from.sidebar_sort.clone());
        self.sidebar_width = from.sidebar_width;
        (self.sidebars, self.sidebar_collapsed) = (from.sidebars, from.sidebar_collapsed);
        (self.guide, self.guide_done) = (from.guide, from.guide_done.clone());
        self.recent = from.recent.clone();
        let (b, f) = (&mut self.background, &from.background);
        (b.kind, b.name, b.stamp) = (f.kind.clone(), f.name.clone(), f.stamp);
        self.workspace_backgrounds = from.workspace_backgrounds.clone();
        self.background_sound.on = from.background_sound.on;
    }

    /// The copy of the settings that goes to the cloud when "Settings" is ticked: this device's
    /// own fields (`take_device_fields`) at their defaults, so it reads the same from any device.
    pub fn for_cloud(&self) -> Settings {
        let mut s = self.clone();
        s.take_device_fields(&Settings::default());
        // The default is the profile's own port: two profiles of one account would each see the other's as a change.
        s.automation_port = 8721;
        s
    }

    /// A copy from the cloud (`for_cloud` of another device) as it applies here: this device's
    /// fields stay as `mine` has them. `for_cloud` of the result is the copy it came from, so
    /// pulling never looks like a change of this device's own.
    pub fn applied_over(mut self, mine: &Settings) -> Settings {
        self.take_device_fields(mine);
        self
    }

    /// The scheme in effect, resolving "Auto" against the current light/dark mode.
    pub fn scheme(&self, dark: bool) -> &Scheme {
        let family = if self.scheme == "Auto" { Some("xtermium") } else { self.scheme.strip_suffix(" Auto") };
        let name = match family.and_then(|f| PAIRS.iter().find(|p| p.0 == f)) {
            Some(p) => if dark { p.1 } else { p.2 },
            None => self.scheme.as_str(),
        };
        SCHEMES.iter().chain(&self.custom_schemes).find(|s| s.name == name).unwrap_or(&SCHEMES[0])
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Scheme {
    pub name: Cow<'static, str>,
    pub bg: u32,
    pub fg: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
}

pub fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// The built-in schemes come in pairs, one for each theme: a family's name, then its dark and its
/// light scheme. `"<family> Auto"` (and `"Auto"`, xtermium's) is the one the theme in use asks for.
/// ui/lib/schemes.ts `PAIRS` is the same list.
pub const PAIRS: &[(&str, &str, &str)] = &[("xtermium", "xtermium Dark", "xtermium Light"), ("Solarized", "Solarized Dark", "Solarized Light"), ("Catppuccin", "Catppuccin Mocha", "Catppuccin Latte")];

pub const SCHEMES: &[Scheme] = &[
    Scheme {
        // The brand's: the website's ink on its near-black, a phosphor-amber block cursor and
        // selection; the greys are neutral, the colours as before.
        name: Cow::Borrowed("xtermium Dark"),
        bg: 0x0b0b0d,
        fg: 0xe6e6e1,
        cursor: 0xffb000,
        selection: 0x4a3608,
        ansi: [
            0x1d1d22, 0xef5f6b, 0x7fd88f, 0xe6c472, 0x5fa8f5, 0xc792ea, 0x56c8d8, 0xc9c9c4, //
            0x50505a, 0xff7a85, 0x98e6a6, 0xf2d48f, 0x82bdff, 0xd8a8f5, 0x79dbe8, 0xffffff,
        ],
    },
    Scheme {
        name: Cow::Borrowed("xtermium Light"),
        bg: 0xffffff,
        fg: 0x141414,
        cursor: 0xffb000,
        selection: 0xf6e3b4,
        // Every colour but white holds 4.5:1 on the background, darkened in OKLCH so it keeps its hue
        // (`readable`); the yellows are orange, since a yellow dark enough to read turns mustard.
        ansi: [
            0x2b2b2e, 0xd1343f, 0x218433, 0x9c5100, 0x1f62c6, 0x8e3fb0, 0x0f7f8c, 0x9d9da6, //
            0x6e6e76, 0xd53840, 0x028536, 0xb5591e, 0x3070d4, 0x9d55bd, 0x027e8b, 0x4f4f57,
        ],
    },
    Scheme {
        name: Cow::Borrowed("Solarized Dark"),
        bg: 0x002b36,
        fg: 0x839496,
        cursor: 0x93a1a1,
        selection: 0x073642,
        ansi: [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, //
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    },
    Scheme {
        name: Cow::Borrowed("Solarized Light"),
        bg: 0xfdf6e3,
        fg: 0x657b83,
        cursor: 0x586e75,
        selection: 0xeee8d5,
        ansi: [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, //
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    },
    Scheme {
        name: Cow::Borrowed("Catppuccin Mocha"),
        bg: 0x1e1e2e,
        fg: 0xcdd6f4,
        cursor: 0xf5e0dc,
        selection: 0x45475a,
        ansi: [
            0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de, //
            0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
        ],
    },
    Scheme {
        name: Cow::Borrowed("Catppuccin Latte"),
        bg: 0xeff1f5,
        fg: 0x4c4f69,
        cursor: 0xdc8a78,
        selection: 0xacb0be,
        ansi: [
            0x5c5f77, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xacb0be, //
            0x6c6f85, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xbcc0cc,
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    /// As versions before 0.13 wrote them, when they were plain text in memory.
    #[test]
    fn passwords_are_stored_as_ever() {
        let none = toml::to_string_pretty(&Settings::default()).unwrap();
        let text = [("ssh_password", "hunter2"), ("automation_token", "ab12"), ("sync_token", "tok")].iter().fold(
            none,
            |t, (name, value)| {
                assert!(t.contains(&format!("\n{name} = \"\"\n")));
                t.replace(&format!("\n{name} = \"\"\n"), &format!("\n{name} = \"{value}\"\n"))
            },
        );
        let read: Settings = toml::from_str(&text).unwrap();
        assert!(
            read.ssh_password == "hunter2".into()
                && read.automation_token == "ab12".into()
                && read.sync_token == "tok".into()
        );
        assert_eq!(toml::to_string_pretty(&read).unwrap(), text);
    }

    /// Highlight colours read on a white terminal and stay as chosen on a dark one.
    /// Settings stored before the editor's options existed load with their defaults, and a tab
    /// size the editor doesn't offer becomes 4.
    #[test]
    fn editor_options_default_and_clean() {
        let old: Settings = toml::from_str("theme = \"Dark\"\n").unwrap();
        assert_eq!((old.editor_wrap, old.editor_tab, old.editor_guides, old.editor_marks, old.editor_past_end, old.editor_preview), (false, 4, true, false, false, false));
        for (given, kept) in [(2, 2), (4, 4), (8, 8), (0, 4), (3, 4), (16, 4), (255, 4)] {
            let mut s = Settings { editor_tab: given, ..Settings::default() };
            s.sanitize();
            assert_eq!(s.editor_tab, kept, "tab size {given}");
        }
    }

    /// A tab size that is no number the editor offers, in a synced or hand-edited file (300, -1,
    /// 2.5), must not fail the whole settings file: it reads as 4.
    #[test]
    fn any_number_is_a_tab_size() {
        for (given, kept) in [("300", 4), ("-1", 4), ("2.5", 4), ("0", 4), ("8", 8), ("2", 2), ("9223372036854775807", 4)] {
            let s: Settings = toml::from_str(&format!("editor_tab = {given}\nscrollback = 7\n")).unwrap_or_else(|e| panic!("{given}: {e}"));
            assert_eq!((s.editor_tab, s.scrollback), (kept, 7), "toml {given}");
            let s: Settings = serde_json::from_str(&format!("{{\"editor_tab\": {given}, \"scrollback\": 7}}")).unwrap_or_else(|e| panic!("{given}: {e}"));
            assert_eq!((s.editor_tab, s.scrollback), (kept, 7), "json {given}");
        }
    }

    #[test]
    fn highlight_colours_read_on_any_terminal() {
        for h in Highlight::defaults() {
            let c = u32::from_str_radix(&h.color[1..], 16).unwrap();
            assert_eq!(readable(c, 0x0b0b0d), c, "{} changed on dark", h.color);
            let on_white = readable(c, 0xffffff);
            assert!(contrast(on_white, 0xffffff) >= 4.5, "{} is {on_white:06x} on white", h.color);
            assert!(contrast(on_white, 0xffffff) < 5.5, "{} darkened further than it needs", h.color);
        }
        // The warning yellow turns orange on white, not olive: much more red than green.
        let w = readable(0xe6c472, 0xffffff);
        assert!(w >> 16 > (w >> 8 & 0xff) + 0x40, "warning on white is {w:06x}");
        // Too dark for a dark terminal: lightened instead.
        assert!(contrast(readable(0x202060, 0x0b0b0d), 0x0b0b0d) >= 4.5);
    }

    /// Text in any of the light scheme's colours reads on its background (white, slot 7, is for
    /// backgrounds).
    #[test]
    fn a_familys_auto_follows_the_theme() {
        let mut s = Settings { scheme: "Catppuccin Auto".into(), ..Settings::default() };
        assert_eq!((s.scheme(true).name.as_ref(), s.scheme(false).name.as_ref()), ("Catppuccin Mocha", "Catppuccin Latte"));
        s.scheme = "Auto".into();
        assert_eq!(s.scheme(false).name, "xtermium Light");
        s.scheme = "Gone Auto".into();
        assert_eq!(s.scheme(false).name, "xtermium Dark");
        assert_eq!(Settings::default().scheme(false).name, "xtermium Dark", "dark terminals out of the box");
        for p in PAIRS {
            assert!(SCHEMES.iter().any(|s| s.name == p.1) && SCHEMES.iter().any(|s| s.name == p.2), "{p:?}");
        }
    }

    #[test]
    fn light_scheme_colours_read() {
        let light = SCHEMES.iter().find(|s| s.name == "xtermium Light").unwrap();
        for (i, c) in light.ansi.iter().enumerate().filter(|(i, _)| *i != 7) {
            assert!(contrast(*c, light.bg) >= 4.5, "colour {i} ({c:06x}) is {:.2}:1", contrast(*c, light.bg));
        }
        assert!(contrast(light.fg, light.bg) >= 4.5);
    }

    /// A grey highlight rule (dim timestamps, say) darkens on a light terminal but stays grey:
    /// only a real yellow turns orange.
    #[test]
    fn grey_highlights_stay_grey_on_light() {
        for grey in [0x888888, 0x999999, 0xaaaaaa, 0xb0b0b0, 0x8a8a80] {
            let c = readable(grey, 0xffffff);
            let [r, g, b] = [16, 8, 0].map(|s| ((c >> s) & 0xff) as i32);
            assert!((r - b).abs() <= 12 && (r - g).abs() <= 12, "{grey:06x} became {c:06x}");
            assert!(contrast(c, 0xffffff) >= 4.5, "{grey:06x} became {c:06x}");
        }
        let yellow = readable(0xe0c040, 0xffffff);
        let (r, g) = ((yellow >> 16) as i64, ((yellow >> 8) & 0xff) as i64);
        assert!(r - g > 40, "a yellow turns orange: {yellow:06x}");
    }

    /// A new install (no settings file yet) starts with the getting-started list; a file saved
    /// before it existed doesn't.
    #[test]
    fn a_new_install_gets_the_guide() {
        assert!(Settings::parse("").unwrap().is_none() && Settings::parse("opacity = ").is_err(), "no file: `load` takes the defaults");
        assert!(Settings::default().guide);
        assert!(!Settings::parse("sidebar_collapsed = false").unwrap().unwrap().guide);
    }

    /// A saved opacity below the lowest readable one is raised to it.
    #[test]
    fn a_low_opacity_is_raised() {
        for (saved, loaded) in [(0.9, 0.9), (0.6, 0.8)] {
            assert_eq!(Settings::parse(&format!("opacity = {saved}\n")).unwrap().unwrap().opacity, loaded);
        }
    }
}
