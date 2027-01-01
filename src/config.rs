//! Sessions, folders and tunnels (`sessions.xtm`), trusted server keys (`known.xtm`), and the
//! encrypted storage they and the settings live in.

use crate::shield::{Secret, Shielded};
use crate::vault::{self, Key};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use zeroize::Zeroizing;

/// A list of sessions without the ones this version can't read (a kind it no longer has, like
/// the asciinema replays it once had): one of those mustn't cost the whole file.
fn readable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Session>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(d)?.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Store {
    #[serde(default, rename = "session", deserialize_with = "readable")]
    pub sessions: Vec<Session>,
    #[serde(default, rename = "tunnel")]
    pub tunnels: Vec<Tunnel>,
    /// Folders with something to remember (tags). Folders also exist implicitly through sessions.
    #[serde(default, rename = "folder")]
    pub folders: Vec<Folder>,
    /// Saved commands to type into a terminal (Snippets).
    #[serde(default, rename = "snippet")]
    pub snippets: Vec<Snippet>,
    /// Logins sessions can share (Credentials): change the password once, for all of them.
    #[serde(default, rename = "credential")]
    pub credentials: Vec<Credential>,
    /// Saved layouts (the tab bar's Layouts menu): sessions opened together, one per pane.
    #[serde(default, rename = "layout", skip_serializing_if = "Vec::is_empty")]
    pub layouts: Vec<Layout>,
    /// The other workspaces (Settings > Workspaces), each with sessions and folders of its own;
    /// the sessions and folders above are the default one's. Everything else here (shared logins,
    /// tunnels, snippets, layouts) is every workspace's. Synced and backed up with it.
    #[serde(default, rename = "workspace", skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<Workspace>,
    /// A system prompt for this workspace's AI agent sessions (Settings › General), added to each
    /// tool's own prompt as a tab opens (`automation::agent_launch`); each workspace keeps its own,
    /// as `split` and `join` move the whole workspace record.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent_prompt: String,
    /// This workspace's own id (`Store::ids`): the same through a rename, so what belongs to a
    /// workspace (an open tab) is told by it, never by the name. Travels with the workspace's
    /// record as `agent_prompt` does.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// This workspace's colour (`#rrggbb`, "" for none): the title bar's field wears it, so two
    /// workspaces aren't taken for each other.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
}

/// Puts each of `from` into `to`, in place of the one `same` says it is, else at the end.
fn upsert<T: Clone>(to: &mut Vec<T>, from: &[T], same: impl Fn(&T, &T) -> bool) {
    for x in from {
        match to.iter_mut().find(|t| same(t, x)) {
            Some(t) => *t = x.clone(),
            None => to.push(x.clone()),
        }
    }
}

/// A saved layout: its pane arrangement (ui/App.svelte `Layout`: single, columns, rows, grid,
/// tiles, dynamic), the sessions on screen in tab-strip order with the pane each was in and the name its
/// tab was given, and the panes' sizes. Opening one takes the saved session of the same folder
/// and name if there is one, so later edits apply; else this copy.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Layout {
    pub name: String,
    #[serde(default)]
    pub arrangement: String,
    #[serde(default, rename = "pane", deserialize_with = "readable")]
    pub panes: Vec<Session>,
    /// The pane each of `panes` was in, `OFF_SCREEN` for a tab of a group that was in none; empty
    /// (older layouts): one after another.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<u32>,
    /// The name each of `panes`' tabs was given in the tab strip; "" for none.
    #[serde(default, rename = "label", skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// The colour each of `panes`' tabs was given, "" for none, and the points added to its font size.
    #[serde(default, rename = "color", skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zoom: Vec<i32>,
    /// The tab groups (by id), and the one each of `panes` was in, "" for none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<TabGroup>,
    #[serde(default, rename = "in", skip_serializing_if = "Vec::is_empty")]
    pub grouped: Vec<String>,
    /// The panes' sizes as they were dragged; None: even.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sizes: Option<Sizes>,
    /// How a dynamic arrangement is split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<Split>,
}

/// A part of a dynamic arrangement (ui/lib/split.ts `Split`), split in two: `b` below `a`, or to its
/// right, `at` being `a`'s share of the room. A part that's None is a pane.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Split {
    pub down: bool,
    pub at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a: Option<Box<Split>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b: Option<Box<Split>>,
}

impl Split {
    /// Whether every line is somewhere between its parts, and there aren't more parts than a layout
    /// has panes (which also bounds how deep it goes).
    pub fn is_sound(&self) -> bool {
        fn count(s: &Split, left: usize) -> Option<usize> {
            if !(s.at > 0.0 && s.at < 1.0) {
                return None;
            }
            [&s.a, &s.b].into_iter().try_fold(left, |left, part| match part {
                Some(p) => count(p, left),
                None => left.checked_sub(1),
            })
        }
        count(self, 64).is_some()
    }
}

impl Layout {
    /// `at` of a tab in no pane (ui/App.svelte `OFF_SCREEN`).
    pub const OFF_SCREEN: u32 = 255;
}

/// A group of tabs in the strip (ui/lib/groups.ts).
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct TabGroup {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub icon: String,
    /// Folded to its header.
    #[serde(default)]
    pub shut: bool,
}

/// Pane sizes (ui/lib/actions.ts `Sizes`): each row's share of the height, and each pane's share
/// of its row's width, as fractions.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Sizes {
    pub rows: Vec<f64>,
    pub cols: Vec<Vec<f64>>,
}

/// A workspace besides the default one: its sessions and folders (the rest of `data` stays
/// empty: that is every workspace's, at the top of the store).
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Workspace {
    pub name: String,
    #[serde(default)]
    pub data: Store,
}

/// A login kept once and used by many sessions (an endpoint's or RDP/VNC/website session's
/// `credential` is its id). Stored encrypted with the sessions, and synced with them.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Credential {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: Secret,
    /// Private key path (SSH).
    #[serde(default)]
    pub key: Portable,
    /// Sessions using this login connect through this SSH server: as the jump host of an SSH
    /// session without one of its own, a forwarded port for RDP and VNC, a SOCKS proxy for websites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<Gateway>,
}

/// An SSH server to connect through (Credential::gateway).
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Gateway {
    pub host: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: Secret,
    /// Private key path. Empty = agent / default keys / password.
    #[serde(default)]
    pub key: Portable,
}

/// The id of the `n`th thing of this description in workspace `ws`, worked out from those: two computers give the same one.
fn worked_id(ws: &str, what: &str, n: u32) -> String {
    use sha2::{Digest, Sha256};
    vault::hex(&Sha256::digest(format!("xtermium id\0{ws}\0{what}\0{n}").as_bytes())[..16])
}

/// A program or path stored with a session or login: the same everywhere, or one for each system.
/// Sessions sync between Windows, macOS and Linux computers, and `C:\Users\me\tools\pwsh.exe` means
/// nothing on the others; `Each` keeps a value per system and `here()` is this computer's.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum Portable {
    One(String),
    Each {
        #[serde(default)]
        windows: String,
        #[serde(default)]
        macos: String,
        #[serde(default)]
        linux: String,
    },
}

impl Default for Portable {
    fn default() -> Self {
        Self::One(String::new())
    }
}

impl From<String> for Portable {
    fn from(s: String) -> Self {
        Self::One(s)
    }
}

impl From<&str> for Portable {
    fn from(s: &str) -> Self {
        Self::One(s.into())
    }
}

impl Portable {
    /// This computer's value. Systems other than Windows and macOS read Linux's, the nearest kin.
    pub fn here(&self) -> &str {
        match self {
            Self::One(s) => s,
            Self::Each { windows, macos, linux } => match std::env::consts::OS {
                "windows" => windows,
                "macos" => macos,
                _ => linux,
            },
        }
    }

    /// The value for a server reached over SSH: Linux's, the system nearly every one runs.
    pub fn there(&self) -> &str {
        match self {
            Self::One(s) => s,
            Self::Each { linux, .. } => linux,
        }
    }

    /// Empty on this computer (another system's value may still be set).
    pub fn is_empty(&self) -> bool {
        self.here().is_empty()
    }

    /// A program stored as one value for every system goes to the ones that can have it, so
    /// PowerShell set on Windows isn't started on Linux. Worked out from the text alone: every
    /// computer the settings sync to gets the same. A bare name (`bash`, `pwsh`) stays for all.
    pub fn to_its_system(&mut self) {
        let Self::One(s) = self else { return };
        let first = s.trim_start_matches('"').split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
        let (windows, unix) = if s.contains('\\') || s.to_ascii_lowercase().contains(".exe") || ["cmd", "powershell", "wsl"].contains(&first.as_str()) {
            (std::mem::take(s), String::new())
        } else if first.starts_with(['/', '~', '$']) {
            (String::new(), std::mem::take(s))
        } else {
            return;
        };
        *self = Self::Each { windows, macos: unix.clone(), linux: unix };
    }

    /// Cleans every value, this system's and the others'.
    pub fn clean(&mut self) {
        match self {
            Self::One(s) => *s = crate::clean::text(s),
            Self::Each { windows, macos, linux } => {
                for s in [windows, macos, linux] {
                    *s = crate::clean::text(s);
                }
            }
        }
    }
}

/// Nothing set for any system, so the field can be left out of the file. `Portable::is_empty`
/// would also drop the other systems' values when this one's is empty.
pub(crate) fn portable_unset(p: &Portable) -> bool {
    match p {
        Portable::One(s) => s.is_empty(),
        Portable::Each { windows, macos, linux } => windows.is_empty() && macos.is_empty() && linux.is_empty(),
    }
}

impl Gateway {
    pub fn endpoint(&self) -> Endpoint {
        Endpoint {
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            key: self.key.clone(),
            credential: String::new(),
            password: Some(self.password.clone()).filter(|p| !p.is_empty()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Snippet {
    pub name: String,
    /// Typed as it is; `{{name}}` placeholders are asked for first. Line breaks press Enter.
    pub text: String,
    /// Press Enter after the text.
    #[serde(default = "yes")]
    pub run: bool,
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Folder {
    /// Its own id (`Store::ids`), the same through a rename or a move. Only folders with a
    /// record here have one: sessions still name their folder by its path.
    #[serde(default)]
    pub id: String,
    /// `/`-separated, like `Session::folder`.
    pub path: String,
    /// Search terms for the folder and everything in it.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Sidebar colour (`#rrggbb`), inherited by sessions without their own; empty = none.
    #[serde(default)]
    pub color: String,
    /// Sidebar icon: a built-in icon name or a `data:` image; empty = the folder icon.
    #[serde(default)]
    pub icon: String,
    /// A built-in icon stays still on hover instead of moving.
    #[serde(default, skip_serializing_if = "is_false")]
    pub still: bool,
    /// Place among its sibling folders, from 1, once dragged into one; 0 = by name, after those.
    #[serde(default)]
    pub order: u32,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Session {
    /// Its own id (`Store::ids`), the same through a rename or a move, and unlike any other
    /// session's in any workspace: two sessions of one name are still two sessions.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Folder path in the tree, `/`-separated. Empty = root.
    #[serde(default)]
    pub folder: String,
    pub kind: Kind,
    #[serde(default)]
    pub style: Style,
    /// Sidebar colour (`#rrggbb`); empty = the folder's, else the kind's.
    #[serde(default)]
    pub color: String,
    /// Sidebar icon: a built-in icon name or a `data:` image; empty = the kind's icon.
    #[serde(default)]
    pub icon: String,
    /// A built-in icon stays still on hover instead of moving.
    #[serde(default, skip_serializing_if = "is_false")]
    pub still: bool,
    #[serde(default)]
    pub notes: String,
    /// What AI assistants and scripts may do with it through xtermium's tools (agent_guard.rs).
    /// Only the person sets it: no tool takes it or shows it.
    #[serde(default, skip_serializing_if = "AgentRule::is_default")]
    pub agent_rule: AgentRule,
    /// How its file panel reaches files: "" its kind's own way (SFTP for SSH and VNC, shared
    /// folders over SMB for RDP), "sftp", "smb", or "off" for no file transfer at all (`files_how`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub files: String,
    /// Whether its terminal's output is saved to a file: "" as Settings > Terminal > Logging says,
    /// "on" or "off".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub log: String,
    /// Its log's own file (`Settings::log_path` says how it's written); "" the one Settings names.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub log_path: String,
    /// When it was made or last changed, in milliseconds since 1970 (`Store::stamp`); 0 = unknown,
    /// left out of the file so a store from before stamps reads the same on every computer.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub modified: u64,
}

impl Session {
    /// How its file panel reaches files when nothing was switched in the panel: what `files`
    /// says, else its kind's own way. An RDP session from before `files` says off with `no_shares`.
    pub fn files_how(&self) -> &'static str {
        match (self.files.as_str(), &self.kind) {
            ("off", _) | (_, Kind::Rdp { no_shares: true, .. }) => "off",
            ("sftp", _) => "sftp",
            ("smb", _) => "smb",
            (_, Kind::Rdp { .. }) => "smb",
            _ => "sftp",
        }
    }

    pub fn new(name: impl Into<String>, folder: impl Into<String>, kind: Kind) -> Self {
        Self {
            id: String::new(),
            name: name.into(),
            folder: folder.into(),
            kind,
            style: Style::default(),
            color: String::new(),
            icon: String::new(),
            still: false,
            notes: String::new(),
            agent_rule: AgentRule::Default,
            files: String::new(),
            log: String::new(),
            log_path: String::new(),
            modified: 0,
        }
    }
}

/// What AI assistants and scripts (the MCP server, the command line) may do with a session, from
/// the loosest to the strictest: of two, the greater one holds. `Default` is the one in Settings ›
/// MCP (`Settings::agent_rule`); it sits above `Allow`, since it may mean any of them.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Debug)]
#[serde(rename_all = "lowercase")]
pub enum AgentRule {
    Allow,
    #[default]
    #[serde(rename = "")]
    Default,
    /// Everything that acts waits for a yes from the person at the computer.
    Ask,
    /// Reading only.
    Read,
}

impl AgentRule {
    fn is_default(&self) -> bool {
        *self == Self::Default
    }
}

/// A rule this version doesn't know (a newer one's, a damaged or hand-made file's) is the
/// strictest: it was set to hold an assistant back, and the session must still load.
impl<'de> Deserialize<'de> for AgentRule {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(d)?.as_str() {
            Some("") => Self::Default,
            Some("allow") => Self::Allow,
            Some("ask") => Self::Ask,
            _ => Self::Read,
        })
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Now, in milliseconds since 1970.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
// Sessions number in the hundreds at most: an unboxed SSH variant costs nothing worth boxing for.
#[allow(clippy::large_enum_variant)]
pub enum Kind {
    Ssh(Ssh),
    Shell {
        #[serde(default)]
        program: Portable,
        /// The folder it starts in, "" for the home folder ("Open in xtermium" from a folder).
        #[serde(default, skip_serializing_if = "portable_unset")]
        dir: Portable,
    },
    Serial {
        port: String,
        baud: u32,
    },
    Rdp {
        host: String,
        #[serde(default = "rdp_port")]
        port: u16,
        #[serde(default)]
        user: String,
        /// Picture quality against speed (0 quality, 1 balanced, 2 speed); None: the global
        /// setting (Settings > Defaults).
        #[serde(default)]
        quality: Option<u8>,
        /// A shared login's id: its user and password are used.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        credential: String,
        /// The file panel logs in to the host's shares (SMB) as the desktop's login, without
        /// asking; None: the global setting (Settings > Defaults).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        smb_login: Option<bool>,
        /// The file panel doesn't open the host's shared folders for this session at all.
        #[serde(default, skip_serializing_if = "is_false")]
        no_shares: bool,
        /// A folder of this computer the desktop gets as a drive ("xtermium"), to read and write.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        folder: String,
        /// The desktop hears this computer's microphone.
        #[serde(default, skip_serializing_if = "is_false")]
        microphone: bool,
        /// The domain controller (KDC) to sign in through with Kerberos, `host` or `host:port`;
        /// "" signs in with NTLM.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        kdc: String,
        /// The RD Gateway the host is reached through, `host` or `host:port` (HTTPS); "" for none.
        /// It is signed in to as the desktop is.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        rd_gateway: String,
    },
    Browser {
        url: String,
        /// A shared login's id: its SSH gateway, if it has one, carries the pages.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        credential: String,
        /// Its own browser profile (web.rs), where its cookies and sign-ins stay between runs:
        /// random hex, given when it's stored (clean.rs `profiles`).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        profile: String,
    },
    Telnet {
        host: String,
        #[serde(default = "telnet_port")]
        port: u16,
    },
    /// PowerShell remoting: the local PowerShell enters a session on the host over WinRM (term.rs
    /// `run_winrm`), with the password xtermium has or asks for. No `user`: the Windows login (domain).
    Winrm {
        host: String,
        #[serde(default = "winrm_port")]
        port: u16,
        #[serde(default)]
        user: String,
        /// WinRM over HTTPS (5986) instead of HTTP (5985).
        #[serde(default)]
        https: bool,
        /// HTTPS without checking the server's certificate: self-signed outside a domain.
        #[serde(default)]
        insecure: bool,
        /// A shared login's id: its user and password are used.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        credential: String,
        /// The shared login's password, filled in to connect (Store::resolve); never stored.
        #[serde(skip)]
        password: Option<Secret>,
    },
    /// An AI coding agent's command line, run locally in `dir` (empty: the home folder):
    /// `tool` is one of `AGENTS` (run with the flags for `mode`, `effort` and `model`, then
    /// `args`), or "custom" (`args` is the whole command). Everything here is for that run
    /// only: the tool's own configuration on this computer is never changed.
    Agent {
        tool: String,
        #[serde(default)]
        args: String,
        #[serde(default)]
        dir: Portable,
        /// How much it asks, one of `AGENT_MODES`; "" leaves the tool's default.
        #[serde(default)]
        mode: String,
        /// Reasoning effort, one of `AGENT_EFFORTS`; "" leaves the tool's default.
        #[serde(default)]
        effort: String,
        /// Claude Code's ultracode: it plans a workflow of several agents for each substantial task
        /// (`agent_mcp::turn_off`). Off leaves the tool's own setting.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ultracode: bool,
        /// The model, as the tool names it; "" leaves its default.
        #[serde(default)]
        model: String,
        /// MCP servers turned off for this session, by name (`agent_mcp::turn_off`).
        #[serde(default)]
        mcp_off: Vec<String>,
        /// Skills turned off for this session, by name (`agent_mcp::turn_off`): the agent isn't
        /// told of them, which saves tokens.
        #[serde(default)]
        skills_off: Vec<String>,
        /// The servers and the skills there were when the person last chose among them: one the
        /// tool learned of since stays off until they tick it (`agent_mcp::unseen`). None in a
        /// session from before this was kept, until the UI fills it in (App.svelte `knowAgents`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp_known: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skills_known: Option<Vec<String>>,
        /// Environment variables for the tool, one `NAME=value` a line (`Kind::agent_env`); they
        /// go over the ones xtermium sets, so a session can point a tool at another key or host.
        /// Plain text in memory too, unlike a saved password (shield.rs `Secret`): it's free text that
        /// the page shows and edits.
        #[serde(default)]
        env: String,
        /// A past conversation to go on with, by the tool's id for it (the session history panel,
        /// `agent_history`). Only a tab's session carries one; a saved session never (clean.rs).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        resume: String,
        /// A handoff note to start from, by its id (the Handoffs panel, `automation::with_handoff`).
        /// Like `resume` only a tab's, and only for its first run (`Kind::forget_handoff`).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        handoff: String,
        /// The workspace's system prompt (`Store::agent_prompt`), filled in as the tab opens
        /// (`Store::resolve`); never stored with the session.
        #[serde(skip)]
        prompt: String,
    },
    /// A text file of this computer, edited in a tab (textfile.rs, ui/lib/TextFile.svelte). An
    /// empty path, or one that's gone, asks for the file and keeps the answer.
    File {
        #[serde(default)]
        path: String,
        /// The id of the saved session whose server holds the file, reached over that session's
        /// open tab (SFTP or SMB, as its file panel goes); "": a file of this computer.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        session: String,
    },
    Vnc {
        host: String,
        #[serde(default = "vnc_port")]
        port: u16,
        /// Who to sign in as, where the server asks (a Mac's account, TLS with a user), and whose files
        /// the file panel shows; empty: nobody in particular.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        user: String,
        /// A shared login's id: its user and password are used.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        credential: String,
        /// Looking only: no keys, pointer, clipboard or resizing go to the desktop.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        view_only: bool,
        /// Over TLS, the server known by its certificate (VeNCrypt X509); it must offer that.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tls: bool,
        /// For slow links: busy areas (photos, video) may come as JPEG, a little soft at first.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        jpeg: bool,
    },
    /// A server's BMC console: the BMC's own HTML5 console in a website view (web.rs), signed in
    /// with the shared login. `vendor`: whose BMC (`KVM_VENDORS`), which decides how it signs in and
    /// where its console is (kvm.rs).
    Kvm {
        #[serde(default = "supermicro")]
        vendor: String,
        host: String,
        #[serde(default = "https_port")]
        port: u16,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        credential: String,
    },
    /// A two-column file manager: this computer beside a server, reached over SFTP, S3 or FTP
    /// (files.rs). `target` is the server as an SSH session's is, for SFTP and FTP; for S3 its
    /// `user` is the access key id. A shared login is `target.credential`; the password or secret
    /// key is never kept here: it comes from that login, a remembered one or a prompt.
    Files {
        how: FilesHow,
        #[serde(flatten)]
        target: Endpoint,
        /// SFTP only: a host to hop through.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jump: Option<Endpoint>,
        /// S3: the server's address (`https://…`); "" is AWS.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        endpoint: String,
        /// S3: "" is us-east-1.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        region: String,
        /// S3: "" lists the buckets the key may see.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        bucket: String,
        /// S3: the bucket is in the path, not in the host name (MinIO, Garage).
        #[serde(default, skip_serializing_if = "is_false")]
        path_style: bool,
        /// FTP only.
        #[serde(default, skip_serializing_if = "FtpTls::is_default")]
        tls: FtpTls,
        /// The folder the right column opens in.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        start: String,
        /// The folder the left column opens in, on this computer.
        #[serde(default, skip_serializing_if = "portable_unset")]
        local: Portable,
    },
    /// A place where containers run, and what runs there (the Containers tab): the engine's own
    /// program (`docker`, `podman`, `kubectl`) is run on this computer, or on the host of the saved
    /// SSH session `on` names. With a `pin`, the session is one container opened straight into its
    /// shell or logs.
    Containers {
        engine: Engine,
        /// "" is this computer, else a saved SSH session's id, looked up in the workspace in use.
        /// A copy of both points at the copied server (`Store::ids`, `sync_sessions`, `merge`).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        on: String,
        /// Docker: a context's name; Kubernetes: a kubeconfig context. "" is the current one, which
        /// is never changed.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        context: String,
        /// Kubernetes: "" is every namespace.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        namespace: String,
        /// "" is `docker`, `podman` or `kubectl`; else another name or path, one for each system.
        #[serde(default, skip_serializing_if = "portable_unset")]
        program: Portable,
        /// The shell to try in a container; "" tries `bash`, then `sh`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        shell: String,
        /// A pinned container; none for the place itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pin: Option<Pin>,
        /// The SSH session `on` names, as it connects: its shared login filled in
        /// (`Store::resolve`). Never stored, synced, exported or sent to the page, and Kind has no
        /// `Debug`, so a password in it can't reach a log by accident.
        #[serde(skip)]
        via: Option<Box<Ssh>>,
    },
}

/// What a Containers session talks to.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Docker,
    Podman,
    Kubernetes,
}

/// A container pinned as a session: by name (Docker, Podman), or `kind/name` (Kubernetes) and the
/// container in it when there are several.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Pin {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub container: String,
    #[serde(default, skip_serializing_if = "PinOpen::is_default")]
    pub open: PinOpen,
}

/// What a pinned container opens.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum PinOpen {
    #[default]
    Shell,
    Logs,
}

impl PinOpen {
    fn is_default(&self) -> bool {
        *self == Self::Shell
    }
}

/// What a Files session reaches its server by.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum FilesHow {
    #[default]
    Sftp,
    S3,
    Ftp,
}

/// How an FTP connection is encrypted.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum FtpTls {
    /// Plain FTP that upgrades to TLS on the same port (AUTH TLS).
    #[default]
    Explicit,
    /// TLS from the first byte, usually port 990.
    Implicit,
    /// Nothing is encrypted.
    None,
}

impl FtpTls {
    fn is_default(&self) -> bool {
        *self == Self::Explicit
    }
}

fn https_port() -> u16 {
    443
}

/// The BMCs a console session can be for (ui/lib/api.ts `KVM_VENDORS`).
pub const KVM_VENDORS: &[&str] = &["supermicro", "idrac", "ilo", "megarac"];

fn supermicro() -> String {
    KVM_VENDORS[0].into()
}

/// The agent tools (ui/lib/api.ts `AGENTS`), each started as the command of its name: Claude
/// Code, Codex and omp (Oh My Pi, omp.sh). Any other agent is a "custom" command.
pub const AGENTS: &[&str] = &["claude", "codex", "omp"];
/// How much an agent asks: before edits and commands, before commands only, or never.
pub const AGENT_MODES: &[&str] = &["ask", "edit", "auto"];
/// Reasoning effort levels, as Claude Code, Codex and omp spell them.
pub const AGENT_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// `f value` onto a command line, unless the value is empty.
fn flag(v: &mut Vec<String>, f: &str, value: &str) {
    if !value.is_empty() {
        v.extend([f.to_string(), value.to_string()]);
    }
}

impl Kind {
    /// The ids of the shared logins it points at ("" for none).
    pub fn logins_mut(&mut self) -> Vec<&mut String> {
        match self {
            Kind::Ssh(ssh) => {
                std::iter::once(&mut ssh.target).chain(&mut ssh.jump).map(|e| &mut e.credential).collect()
            }
            Kind::Files { target, jump, .. } => {
                std::iter::once(target).chain(jump).map(|e| &mut e.credential).collect()
            }
            Kind::Rdp { credential, .. }
            | Kind::Vnc { credential, .. }
            | Kind::Browser { credential, .. }
            | Kind::Kvm { credential, .. }
            | Kind::Winrm { credential, .. } => vec![credential],
            _ => Vec::new(),
        }
    }

    /// Where a Files session reaches, as an assistant's rule is kept for it (agent_guard): the
    /// server's host and port for SFTP and FTP; for S3 `bucket@host`, one place for a bucket
    /// whatever the style of its address or the region written (`s3::place`), so a rule on one
    /// bucket holds for it however it is reached and doesn't close another bucket of the same
    /// provider. Nothing for any other kind, nor for an S3 address that doesn't parse.
    pub fn files_place(&self) -> Option<(String, u16)> {
        let Kind::Files { how, target, endpoint, region, bucket, .. } = self else {
            return None;
        };
        match how {
            FilesHow::S3 => crate::s3::place(endpoint, region, bucket),
            _ => Some((target.host.clone(), target.port)),
        }
    }

    /// What an agent session runs, word by word: the program, the tool's own spelling of the mode,
    /// effort and model (left out where it has none), then the user's arguments, last so they win.
    /// Every flag holds for that run only. "custom" runs `args` as it is.
    pub fn agent_argv(tool: &str, args: &str, mode: &str, effort: &str, model: &str, resume: &str) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        if tool != "custom" {
            v.push(tool.into());
            match tool {
                "claude" => {
                    flag(&mut v, "--resume", resume);
                    flag(&mut v, "--permission-mode", match mode { "ask" => "manual", "edit" => "acceptEdits", "auto" => "auto", _ => "" });
                    flag(&mut v, "--effort", effort);
                    flag(&mut v, "--model", model);
                }
                "codex" => {
                    // Going on with a conversation is a subcommand; its options follow it.
                    if !resume.is_empty() {
                        v.extend(["resume".to_string(), resume.to_string()]);
                    }
                    // Without its shared background server every setting here, xtermium's MCP server
                    // included, holds for this run alone instead of for every Codex on the computer.
                    v.push("--no-daemon".into());
                    // A read-only sandbox asks before every write; workspace-write asks only at its edges.
                    flag(&mut v, "--ask-for-approval", match mode { "ask" | "edit" => "on-request", "auto" => "never", _ => "" });
                    flag(&mut v, "--sandbox", match mode { "ask" => "read-only", "edit" | "auto" => "workspace-write", _ => "" });
                    if !effort.is_empty() {
                        flag(&mut v, "-c", &format!("model_reasoning_effort=\"{effort}\""));
                    }
                    flag(&mut v, "--model", model);
                }
                "omp" => {
                    flag(&mut v, "--resume", resume);
                    flag(&mut v, "--approval-mode", match mode { "ask" => "always-ask", "edit" => "write", "auto" => "yolo", _ => "" });
                    flag(&mut v, "--thinking", effort);
                    flag(&mut v, "--model", model);
                }
                _ => {}
            }
        }
        if tool == "custom" {
            return crate::term::command_words(args);
        }
        v.extend(split_words(args));
        v
    }

    /// The next run doesn't start from the handoff note again.
    pub fn forget_handoff(&mut self) {
        if let Kind::Agent { handoff, .. } = self {
            handoff.clear();
        }
    }

    /// The same on one line, for a tab's label.
    pub fn agent_command(tool: &str, args: &str, mode: &str, effort: &str, model: &str, resume: &str) -> String {
        Self::agent_argv(tool, args, mode, effort, model, resume).join(" ")
    }

    /// A session's environment variables from its `env` text: one `NAME=value` a line, blank lines
    /// and `#` comments skipped, the value kept as written (quotes included).
    pub fn agent_env(env: &str) -> Vec<(String, String)> {
        env.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .collect()
    }
}

/// The words of a line of arguments. What is in quotes is one word, the quotes off, as a shell reads it. A quote
/// does that only at the start of a word or after `=`, and with its partner, so `don't` and `{"a":1}` stay as typed;
/// a backslash is a letter (Windows paths).
pub fn split_words(line: &str) -> Vec<String> {
    let mut words = vec![];
    let mut word: Option<String> = None;
    let mut rest = line.chars();
    while let Some(c) = rest.next() {
        if c.is_whitespace() {
            words.extend(word.take());
            continue;
        }
        let w = word.get_or_insert_default();
        if matches!(c, '"' | '\'')
            && (w.is_empty() || w.ends_with('='))
            && let Some((quoted, after)) = rest.as_str().split_once(c)
        {
            w.push_str(quoted);
            rest = after.chars();
        } else {
            w.push(c);
        }
    }
    words.extend(word);
    words
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
pub struct Ssh {
    #[serde(flatten)]
    pub target: Endpoint,
    #[serde(default)]
    pub jump: Option<Endpoint>,
    /// Typed into the shell right after login.
    #[serde(default)]
    pub command: String,
    /// Ciphers to offer, best first; empty: Settings > Defaults.
    #[serde(default)]
    pub ciphers: Vec<String>,
    /// Seconds between keepalives, 0 for none; None: Settings > Defaults.
    #[serde(default)]
    pub keepalive: Option<u32>,
    /// zlib compression; None: Settings > Defaults.
    #[serde(default)]
    pub compression: Option<bool>,
    /// Let the server use this computer's SSH agent (ssh -A): for git or hopping on from it.
    #[serde(default)]
    pub agent_forward: bool,
    /// Don't ask this server for its CPU, memory and disk (stats.rs): one that runs a fixed command
    /// for the key, or a network device that calls itself OpenSSH.
    #[serde(default)]
    pub no_usage: bool,
    /// The server's ports opened here again at the next connect (ports.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<Port>,
    /// "Open these again next time" is off: none are remembered.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ports_off: bool,
}

/// A port of a server, opened on this computer.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Port {
    /// The port, or `host:port` of a machine the server reaches.
    pub to: String,
    /// The number here, only when the person chose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<u16>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Endpoint {
    pub host: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    /// Private key path. Empty = agent / default keys / password.
    #[serde(default)]
    pub key: Portable,
    /// A shared login's id (Store::credentials): its user, key and password are used instead.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub credential: String,
    /// The shared login's password, filled in to connect (Store::resolve); never stored.
    #[serde(skip)]
    pub password: Option<Secret>,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 22,
            user: String::new(),
            key: Portable::default(),
            credential: String::new(),
            password: None,
        }
    }
}

impl Endpoint {
    pub fn label(&self) -> String {
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
        format!("{user}{}:{}", self.host, self.port)
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Style {
    /// System font family; empty = built-in monospace.
    pub font: String,
    pub font_size: f32,
    pub term: String,
    pub fg: Option<[u8; 3]>,
    pub bg: Option<[u8; 3]>,
    pub cursor: Option<[u8; 3]>,
    /// ANSI 0-15.
    pub palette: Option<Vec<[u8; 3]>>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            font: String::new(),
            font_size: 14.0,
            term: "xterm-256color".into(),
            fg: None,
            bg: None,
            cursor: None,
            palette: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum TunnelKind {
    Local,
    Remote,
    Dynamic,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Tunnel {
    pub name: String,
    pub kind: TunnelKind,
    pub ssh: Endpoint,
    #[serde(default = "localhost")]
    pub bind: String,
    pub listen_port: u16,
    /// Unused for Dynamic.
    #[serde(default)]
    pub dest_host: String,
    #[serde(default)]
    pub dest_port: u16,
    /// Started when xtermium opens.
    #[serde(default)]
    pub autostart: bool,
}

fn ssh_port() -> u16 {
    22
}
fn rdp_port() -> u16 {
    3389
}
fn telnet_port() -> u16 {
    23
}
fn winrm_port() -> u16 {
    5985
}
fn vnc_port() -> u16 {
    5900
}
fn localhost() -> String {
    "127.0.0.1".into()
}

/// This process's data folder, which holds everything xtermium keeps: the one of the profile it runs
/// (profiles.rs), for Default `base` itself.
pub fn dir() -> PathBuf {
    if cfg!(test) {
        // Tests never touch the real data folder, not even where XTERMIUM_HOME names it (the Scoop
        // install sets it for the user); ssh.rs `test_home` uses this one too. Emptied first: the system gives a
        // process the number of one that ended, whose folder, with its lock and its keys, is still there.
        static OURS: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
            let dir = std::env::temp_dir().join(format!("xtermium-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            dir
        });
        return OURS.clone();
    }
    crate::profiles::dir()
}

/// The folder the profiles are in, and Default's data folder: `XTERMIUM_HOME` (Scoop, portable
/// installs), or `~/.xtermium`.
pub fn base() -> PathBuf {
    if let Some(d) = std::env::var_os("XTERMIUM_HOME") {
        return d.into();
    }
    directories::BaseDirs::new().map_or_else(|| PathBuf::from(".xtermium"), |d| d.home_dir().join(".xtermium"))
}

/// Makes the data folder, for this user alone (Unix mode 700): besides the encrypted files it
/// holds plain ones, website profiles' cookies, terminal logs, browser data, which a shared
/// computer's other users could otherwise read. Called at start (instance.rs `claim`).
/// On Windows the user profile sees to that, and a folder made outside it gets rules of its own;
/// one that was there is left as it is.
pub fn private(dir: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        windows_private::make(dir, Path::new(&profile));
    }
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(windows)]
mod windows_private {
    use std::path::Path;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{CreateDirectoryW, GetDriveTypeW};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{HSTRING, PWSTR};

    /// Makes `dir`, if it isn't there or is empty (a folder just picked for a profile; nothing in it can count on
    /// the rules it had), with access for this user alone: anywhere outside `profile` it would
    /// otherwise take its parent's rules, which on most drives let every user of the computer read and change it.
    /// Not on a removable or network drive: a portable folder has to open on the next computer. Whatever fails
    /// here, `private` still makes the folder.
    pub(super) fn make(dir: &Path, profile: &Path) {
        let Ok(dir) = std::path::absolute(dir) else { return };
        let lower = |p: &Path| Path::new(&p.to_string_lossy().to_lowercase()).to_path_buf();
        if lower(&dir).starts_with(lower(profile)) {
            return;
        }
        let (Some(root), Some(parent)) = (dir.ancestors().last(), dir.parent()) else { return };
        // DRIVE_FIXED.
        if unsafe { GetDriveTypeW(&HSTRING::from(root.as_os_str())) } != 3 || std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let Some(sid) = user_sid() else { return };
        // (`remove_dir` takes an empty folder only.)
        if dir.exists() && (dir.is_symlink() || std::fs::remove_dir(&dir).is_err()) {
            return;
        }
        // A protected DACL (nothing inherited) with one rule: this user, everything, and so what is made inside.
        let rules = HSTRING::from(format!("D:P(A;OICI;FA;;;{sid})"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(&rules, SDDL_REVISION_1, &mut descriptor, None)
                .is_err()
            {
                return;
            }
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: false.into(),
            };
            let _ = CreateDirectoryW(&HSTRING::from(dir.as_os_str()), Some(&attributes));
            LocalFree(Some(HLOCAL(descriptor.0)));
        }
    }

    /// The signed-in user's SID, as written in rules ("S-1-5-21-…").
    pub(super) fn user_sid() -> Option<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
            // u64s, so the TOKEN_USER the system writes there is aligned.
            let mut buf = [0u64; 32];
            let mut len = 0;
            let got = GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                size_of_val(&buf) as u32,
                &mut len,
            );
            let _ = CloseHandle(token);
            got.ok()?;
            let user = &*buf.as_ptr().cast::<TOKEN_USER>();
            let mut text = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
            let sid = text.to_string().ok();
            LocalFree(Some(HLOCAL(text.0.cast())));
            sid
        }
    }
}

/// The windows' browser data (WebView2, WebKitGTK; macOS keeps it in its own place), shared by
/// website views that have no profile of their own (web.rs).
pub fn webview_dir() -> PathBuf {
    dir().join("webview")
}

// ---- this run's passing data: <data folder>/temp/<process id> ----
// Browser profiles of gateway and console tabs (web.rs), terminal images spilled to disk (main.rs)
// and agents' MCP settings (automation.rs). Each xtermium holds `.lock` in its own folder while
// it runs; a folder whose lock is free belongs to one that ended (or crashed), and goes when the
// next one starts.

static TEMP: OnceLock<Option<(PathBuf, File)>> = OnceLock::new();

/// This run's folder for passing data, made on first use.
pub fn temp() -> Option<&'static Path> {
    let made = TEMP.get_or_init(|| {
        let dir = dir().join("temp").join(crate::flatpak::run_name());
        std::fs::create_dir_all(&dir).ok()?;
        let lock = File::create(dir.join(".lock")).ok()?;
        lock.try_lock().ok()?;
        Some((dir, lock))
    });
    made.as_ref().map(|(dir, _)| dir.as_path())
}

/// Removes the passing data of runs that have ended. At start, off the main thread (main.rs):
/// a crash leaves whole browser profiles behind.
pub fn sweep_temp() {
    if let Some(base) = temp().and_then(Path::parent) {
        sweep(base);
    }
    if crate::flatpak::inside() {
        crate::flatpak::sweep();
    }
}

fn sweep(base: &Path) {
    for dir in std::fs::read_dir(base).into_iter().flatten().flatten().map(|e| e.path()) {
        // No lock file: a run that never got going.
        let ended = File::open(dir.join(".lock")).map_or(true, |f| f.try_lock().is_ok());
        if ended {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

// ---- the data key and encrypted files ----

/// Everything stored is encrypted with this key (see vault.rs). It lives in the OS keychain;
/// a recovery passphrase can bring it back on another device or after a reinstall. In memory it is
/// encrypted too (shield.rs).
static KEY: Mutex<Option<Shielded>> = Mutex::new(None);

/// Encrypted files: `<name>.xtm` in the config dir.
const FILES: [&str; 15] = ["sessions", "settings", "known", "tabs", "sync", "logins", "background", "automation-cert", "lock", "reach", "agent-log", "coop-log", "handoffs", "ftp-plain", "send"];

/// Every encrypted file there can be: `FILES`, and the workspaces' own backgrounds
/// (`background-<workspace id>`, `Settings::background_of`).
fn files_in(dir: &Path) -> Vec<String> {
    let own = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().strip_suffix(".xtm")?.to_string();
        // A send's list of files (send.rs).
        if let Some(id) = name.strip_prefix("send-") {
            return (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(name);
        }
        let id = name.strip_prefix("background-")?;
        (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(name)
    });
    FILES.iter().map(|f| f.to_string()).chain(own).collect()
}
pub const RECOVERY: &str = "recovery.key";

pub enum KeyState {
    Ready,
    /// The lock's password opens it, or the recovery passphrase (seal.rs).
    Sealed,
    /// Files are encrypted but the key isn't in the keychain: unlock with the recovery passphrase.
    Locked {
        recoverable: bool,
    },
}

/// The name of a data folder's keychain entry, one each, so portable installs (`XTERMIUM_HOME`) keep their own key.
/// It goes by the folder's path, as versions up to 0.11 look for it; a second one goes by the
/// folder's own id (`folder_id`), so a folder that was moved, or is named another way, still opens.
fn entry_of(dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let id = vault::hex(&Sha256::digest(dir.to_string_lossy().as_bytes())[..8]);
    format!("data-key-{id}")
}

fn entry_by_id(id: &str) -> String {
    format!("data-key-id-{id}")
}

/// The system's credential store.
#[cfg(not(test))]
mod keychain {
    fn entry(name: &str) -> keyring::Result<keyring::Entry> {
        keyring::Entry::new("xtermium", name)
    }

    /// None when there is no such entry, or no store at all. An error when the store doesn't say: it is locked,
    /// or the person refused.
    pub fn get(name: &str) -> Result<Option<String>, ()> {
        match entry(name).and_then(|e| e.get_password()) {
            Ok(text) => Ok(Some(text)),
            Err(keyring::Error::NoEntry | keyring::Error::NoDefaultStore) => Ok(None),
            Err(_) => Err(()),
        }
    }

    pub fn set(name: &str, text: &str) -> bool {
        entry(name).is_ok_and(|e| e.set_password(text).is_ok())
    }

    pub fn delete(name: &str) {
        let _ = entry(name).map(|e| e.delete_credential());
    }
}

/// The tests', which never touch the person's own.
#[cfg(test)]
pub mod keychain {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    static KEPT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
    /// A computer without one.
    pub static NONE: AtomicBool = AtomicBool::new(false);
    /// One that lets nothing be deleted.
    pub static STUCK: AtomicBool = AtomicBool::new(false);
    /// One that is locked.
    pub static LOCKED: AtomicBool = AtomicBool::new(false);

    pub fn get(name: &str) -> Result<Option<String>, ()> {
        if LOCKED.load(Relaxed) {
            return Err(());
        }
        Ok(KEPT.lock().unwrap().get(name).filter(|_| !NONE.load(Relaxed)).cloned())
    }

    pub fn set(name: &str, text: &str) -> bool {
        !NONE.load(Relaxed)
            && !LOCKED.load(Relaxed)
            && KEPT.lock().unwrap().insert(name.into(), text.into()).is_none_or(|_| true)
    }

    pub fn delete(name: &str) {
        if !STUCK.load(Relaxed) && !LOCKED.load(Relaxed) {
            KEPT.lock().unwrap().remove(name);
        }
    }
}

/// The data folder's own id, 32 hex digits. No secret: it only names the key in the keychain.
const FOLDER_ID: &str = "folder.id";

fn folder_id(dir: &Path) -> Option<String> {
    let id = std::fs::read_to_string(dir.join(FOLDER_ID)).ok()?.trim().to_string();
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

/// The folder's id, given to one that has none. None for a folder that isn't there yet or can't
/// be written: its key then goes by its path alone.
fn own_folder_id(dir: &Path) -> Option<String> {
    if let Some(id) = folder_id(dir) {
        return Some(id);
    }
    if !dir.is_dir() {
        return None;
    }
    write_plain(&dir.join(FOLDER_ID), vault::hex(&vault::random::<16>()).as_bytes()).ok()?;
    folder_id(dir)
}

/// The names of the keychain's entries for a data folder.
pub fn entries(dir: &Path) -> Vec<String> {
    std::iter::once(entry_of(dir)).chain(folder_id(dir).map(|id| entry_by_id(&id))).collect()
}

/// Those of a folder that is gone.
pub fn forget_keys(entries: &[String]) {
    entries.iter().for_each(|e| keychain::delete(e));
}

fn kept(entry: &str) -> Option<Key> {
    key_of(keychain::get(entry).ok()?)
}

fn key_of(text: Option<String>) -> Option<Key> {
    let text = Zeroizing::new(text?);
    vault::whole(&Zeroizing::new(vault::unhex(&text).ok()?))
}

/// Whether the keychain says what it has for `dir` (or there is none): not while it is locked.
pub fn keychain_reads(dir: &Path) -> bool {
    entries(dir).iter().all(|e| keychain::get(e).map(Zeroizing::new).is_ok())
}

/// The keys the keychain has for `dir`.
pub fn stored_keys(dir: &Path) -> Vec<Key> {
    entries(dir).iter().filter_map(|e| kept(e)).collect()
}

/// Puts the key in the keychain; whether it reads back from there.
pub fn put_key(dir: &Path, k: &Key) -> bool {
    keep_key_in(dir, k) && kept(&entry_of(dir)).as_ref() == Some(k)
}

/// Takes the key out of the keychain, whichever entries have it; whether none has it any more. One that can't be
/// read may have it, and stays: it could be another folder's.
pub fn take_key_out(dir: &Path, k: &Key) -> bool {
    let entries = entries(dir);
    entries.iter().filter(|e| kept(e).as_ref() == Some(k)).for_each(|e| keychain::delete(e));
    entries.iter().all(|e| keychain::get(e).is_ok_and(|text| key_of(text).as_ref() != Some(k)))
}

/// Puts the key in the keychain, under the folder's path and its id, and notes whether it's kept
/// by the path (`no_keychain`). An entry that has it already isn't written again: a keychain may ask at each.
fn keep_key(k: &Key) {
    set_kept(keep_key_in(&dir(), k));
}

/// Notes whether the next start finds this run's key by itself, or by the lock's password (seal.rs).
pub fn set_kept(kept: bool) {
    UNKEPT.store(!kept, std::sync::atomic::Ordering::Relaxed);
}

fn keep_key_in(dir: &Path, k: &Key) -> bool {
    let keep = |entry: String| {
        kept(&entry).as_ref() == Some(k) || keychain::set(&entry, &Zeroizing::new(vault::hex(k.as_slice())))
    };
    if let Some(id) = own_folder_id(dir) {
        keep(entry_by_id(&id));
    }
    keep(entry_of(dir))
}

/// Gives the new, empty data folder `dir` its key, and the recovery passphrase that opens it. Not
/// without the keychain: the first start would make another key, which the passphrase doesn't open.
pub fn new_recovery(dir: &Path, passphrase: &str) -> Result<()> {
    let k = Key::new(vault::random());
    let r = vault::wrap(passphrase, &k)?;
    if !keep_key_in(dir, &k) {
        anyhow::bail!("The OS keychain isn't available: make the profile without a passphrase, then set one in its Settings › Security.");
    }
    write_plain(&dir.join(RECOVERY), toml::to_string_pretty(&r)?.as_bytes())
}

/// Whether `k` opens any of the encrypted files in `dir`; None when there are none, or not one
/// of them can be read just now.
pub fn opens(dir: &Path, k: &Key) -> Option<bool> {
    let mut read = false;
    for f in files_in(dir) {
        let Ok(sealed) = std::fs::read(dir.join(format!("{f}.xtm"))) else { continue };
        if vault::open(k, &f, &sealed).is_ok() {
            return Some(true);
        }
        read = true;
    }
    read.then_some(false)
}

pub fn any_files(dir: &Path) -> bool {
    files_in(dir).iter().any(|f| dir.join(format!("{f}.xtm")).exists())
}

/// The folder's key among those the keychain has: the one by its path, else the one by its id.
/// One that opens nothing there is another folder's (this one was moved to where that one was,
/// or is a copy whose key changed since), and saving under it would lose what is there.
fn choose(by_path: Option<Key>, by_id: impl FnOnce() -> Option<Key>, opens: impl Fn(&Key) -> Option<bool>) -> Option<Key> {
    by_path.filter(|k| opens(k) != Some(false)).or_else(|| by_id().filter(|k| opens(k) != Some(false)))
}

fn path(name: &str) -> PathBuf {
    dir().join(format!("{name}.xtm"))
}

pub fn set_key(k: impl Into<Key>) {
    *KEY.lock().unwrap() = Some(Shielded::new(k.into().as_slice()));
}

/// Every read and write of the encrypted files needs it, so this is what stops them while xtermium is sealed.
pub fn key() -> Result<Key> {
    crate::seal::check()?;
    KEY.lock().unwrap().as_ref().and_then(Shielded::open_key).ok_or_else(|| anyhow::anyhow!("sessions are locked"))
}

/// The key as it is kept in memory, for what holds on to it (an encrypted log being written): it doesn't
/// open while xtermium is sealed.
pub fn shielded_key() -> Option<Shielded> {
    KEY.lock().unwrap().clone()
}

/// Set while this run has a key that no keychain took.
static UNKEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether no keychain holds this run's key: a Linux desktop without one, or a new account's first sign-in.
pub fn no_keychain() -> bool {
    UNKEPT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether what is saved now can't be read again at the next start: no keychain, and no recovery passphrase to
/// bring the key back.
pub fn unkept() -> bool {
    no_keychain() && !has_recovery()
}

/// Loads the key from the keychain, or makes one on first run.
pub fn init_key() -> KeyState {
    let dir = dir();
    // Whatever the keychain has: a crash while Seal was turned on, or an older version, can have left it there.
    if crate::seal::there(&dir) && !crate::seal::left_over(&dir) {
        return KeyState::Sealed;
    }
    let by_id = || folder_id(&dir).and_then(|id| kept(&entry_by_id(&id)));
    if let Some(k) = choose(kept(&entry_of(&dir)), by_id, |k| opens(&dir, k)) {
        set_key(k.clone());
        // (It came from the keychain: whether both entries can be written now changes nothing.)
        keep_key_in(&dir, &k);
        return KeyState::Ready;
    }
    if any_files(&dir) {
        return KeyState::Locked { recoverable: has_recovery() };
    }
    let k = Key::new(vault::random());
    set_key(k.clone());
    keep_key(&k);
    KeyState::Ready
}

pub fn has_recovery() -> bool {
    dir().join(RECOVERY).exists()
}

fn recovery() -> Result<vault::Recovery> {
    Ok(toml::from_str(&std::fs::read_to_string(dir().join(RECOVERY))?)?)
}

/// The data key that the recovery passphrase opens.
pub fn recover(passphrase: &str) -> Result<Key> {
    vault::unwrap(passphrase, &recovery()?)
}

/// Whether recovery.key says by itself that it has the data key `k`, which one from an earlier version doesn't.
/// It may be of a key the data had before: a crash as an account was joined leaves it behind.
pub fn recovery_proved(k: &Key) -> bool {
    recovery().is_ok_and(|r| vault::proved(&r, k))
}

/// Brings the key back from the recovery passphrase and puts it in the keychain.
pub fn unlock(passphrase: &str) -> Result<()> {
    let k = recover(passphrase)?;
    set_key(k.clone());
    keep_key(&k);
    Ok(())
}

/// When the synced files (sessions, trusted keys) last changed, in Unix seconds.
pub fn modified() -> Option<u64> {
    ["sessions", "known"]
        .iter()
        .filter_map(|f| std::fs::metadata(path(f)).and_then(|m| m.modified()).ok())
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .max()
}

/// `recovery.key` as it is on disk (sync uploads it).
pub fn recovery_text() -> Option<String> {
    std::fs::read_to_string(dir().join(RECOVERY)).ok()
}

pub fn set_recovery_text(text: &str) -> Result<()> {
    write_plain(&dir().join(RECOVERY), text.as_bytes())?;
    crate::seal::recovery_written()
}

/// Makes `new` the data key, encrypting every stored file again under it (joining a synced
/// account, whose key the other devices use), and `recovery` the recovery key that goes with it.
///
/// ponytail: files are rewritten one by one; a crash halfway leaves some under each key, and
/// the recovery passphrase only opens the new ones. Write them all aside first if that matters. (With Seal on,
/// seal.key has both keys meanwhile, and the next opening finishes it.)
pub fn rekey(new: Key, recovery: Option<&str>) -> Result<()> {
    let old = key()?;
    let dir = dir();
    let seal = crate::seal::on();
    if seal {
        crate::seal::changing(&new, recovery)?;
    }
    if let Err(e) = rekey_in(&dir, &old, &new, || set_key(new.clone())) {
        if seal && key().is_ok_and(|k| k == old) {
            let _ = crate::seal::unchanged(); // else the next opening makes the change after all
        }
        return Err(e);
    }
    if seal {
        // The files have the new key, and seal.key both: what fails here is done at the next opening.
        if let Err(e) = crate::seal::changed() {
            eprintln!("the change of the data key isn't finished: {e:#}");
        }
        return Ok(());
    }
    // Kept as soon as the files need it, whatever becomes of the restore points: without it they'd open
    // no more after a restart.
    keep_key(&new);
    crate::snapshot::rekey(&old, &new);
    // Only what opens earlier logs and screenshots: that it can't be written must not stop the caller, who
    // has the recovery key for the new data key still to write.
    if let Err(e) = keep_old_key(&dir, &old, &new) {
        eprintln!("the earlier data key wasn't kept: {e:#}");
    }
    recovery.map_or(Ok(()), set_recovery_text)
}

/// Gives the key `new` to everything of `dir` that `old` still opens, its restore points included, and notes
/// `old` among the earlier ones. Done again, it changes nothing.
pub fn reseal(dir: &Path, old: &Key, new: &Key) -> Result<()> {
    for f in files_in(dir) {
        let file = dir.join(format!("{f}.xtm"));
        if !file.exists() {
            continue;
        }
        // (A damaged file, which neither opens, stays as it is.)
        let sealed = std::fs::read(&file).with_context(|| format!("{f}.xtm can't be read"))?;
        if let Ok(plain) = vault::open(old, &f, &sealed).map(Zeroizing::new) {
            write_plain(&file, &vault::seal(new, &f, &plain))?;
        }
    }
    crate::snapshot::rekey(old, new);
    if old_keys_in(dir, new).contains(old) { Ok(()) } else { keep_old_key(dir, old, new) }
}

/// Seals the files of `dir` under `new`; `switch` runs once all are read, to make it the key in use.
fn rekey_in(dir: &Path, old: &Key, new: &Key, switch: impl FnOnce()) -> Result<()> {
    let file = |f: &str| dir.join(format!("{f}.xtm"));
    let mut plain = vec![];
    for f in files_in(dir).into_iter().filter(|f| file(f).exists()) {
        let text = std::fs::read(file(&f))
            .map_err(Into::into)
            .and_then(|b| vault::open(old, &f, &b))
            .map_err(|e: anyhow::Error| e.context(format!("{f}.xtm can't be read")))?;
        plain.push((f, text));
    }
    switch();
    for (f, p) in plain {
        write_plain(&file(&f), &vault::seal(new, &f, &p))?;
    }
    Ok(())
}

/// The data keys this folder had before, sealed with the one it has: the logs and screenshots written under
/// them aren't sealed again (they can be anywhere, and some still being written), so they open with these.
const OLD_KEYS: &str = "old-keys";

/// None when there are none, or the file was sealed with a key that `current` isn't.
fn old_keys_in(dir: &Path, current: &Key) -> Vec<Key> {
    let sealed = std::fs::read(dir.join(format!("{OLD_KEYS}.xtm"))).ok();
    let text = sealed.and_then(|b| vault::open(current, OLD_KEYS, &b).ok()).and_then(|b| String::from_utf8(b).ok());
    let text = Zeroizing::new(text.unwrap_or_default());
    text.lines().filter_map(|l| vault::whole(&Zeroizing::new(vault::unhex(l).ok()?))).collect()
}

/// Adds `old` to the earlier keys, sealed with `new`. A list that `old` doesn't open (an older xtermium changed
/// the key since, which leaves it alone) is set aside, not written over.
fn keep_old_key(dir: &Path, old: &Key, new: &Key) -> Result<()> {
    let file = format!("{OLD_KEYS}.xtm");
    let mut keys = old_keys_in(dir, old);
    if keys.is_empty() && dir.join(&file).exists() {
        aside(dir, &file)?;
    }
    keys.push(old.clone());
    let text = Zeroizing::new(keys.iter().map(|k| vault::hex(k.as_slice()) + "\n").collect::<String>());
    write_plain(&dir.join(&file), &vault::seal(new, OLD_KEYS, text.as_bytes()))
}

/// The data key, then the ones before it, for what can be sealed with any of them.
pub fn keys() -> Result<Vec<Key>> {
    let current = key()?;
    let old = old_keys_in(&dir(), &current);
    Ok(std::iter::once(current).chain(old).collect())
}

/// Sets the recovery passphrase. Changing one there is takes `current`, so whoever sits at an
/// unlocked computer can't swap in a passphrase of their own.
pub fn set_recovery(passphrase: &str, current: &str) -> Result<()> {
    if let Some(text) = recovery_text() {
        let r: vault::Recovery = toml::from_str(&text)?;
        if vault::unwrap(current, &r).is_err() {
            anyhow::bail!("The current passphrase is wrong.");
        }
    }
    let r = vault::wrap(passphrase, &*key()?)?;
    set_recovery_text(&toml::to_string_pretty(&r)?)
}

/// Puts `<name>.xtm`, which can't be read, out of the way of the next save, beside where it was and
/// over none put there before. Returns its new name.
pub fn set_aside(name: &str) -> Result<String> {
    aside(&dir(), &format!("{name}.xtm"))
}

/// Renames `file` in `dir` to `<file>.unreadable` (`-2`, `-3`…: none put there before is written over).
pub fn aside(dir: &Path, file: &str) -> Result<String> {
    let free = |n: &String| !dir.join(n).exists();
    let to = std::iter::once(format!("{file}.unreadable"))
        .chain((2..).map(|i| format!("{file}.unreadable-{i}")))
        .find(free)
        .unwrap_or_default();
    std::fs::rename(dir.join(file), dir.join(&to))?;
    Ok(to)
}

/// What the old key opens, and its passphrase-sealed copy, all kept: a backup of the key or the
/// passphrase can still open them. `recovery.key` must lose its name, so that the new key is never
/// paired with the old passphrase, and so must `seal.key`, last: until then it says that there is data.
fn put_all_aside(dir: &Path) -> Result<()> {
    for f in files_in(dir).into_iter().map(|f| format!("{f}.xtm")).chain([
        RECOVERY.into(),
        format!("{OLD_KEYS}.xtm"),
        crate::seal::FILES[0].into(),
    ]) {
        if dir.join(&f).exists() {
            aside(dir, &f)?;
        }
    }
    Ok(())
}

/// Locked with no way back: set the unreadable files aside and start over with a new key.
pub fn start_over() -> Result<()> {
    // It would take the lock away with the rest: the lock screen has no way past it. Sealed since the start,
    // there is nothing behind it: no tab is open, and what is set aside stays as closed as it was.
    anyhow::ensure!(!crate::lock::is_locked() || crate::seal::at_start(), "Unlock xtermium first.");
    put_all_aside(&dir())?;
    let k = Key::new(vault::random());
    crate::seal::start_over(&k);
    set_key(k.clone());
    keep_key(&k);
    Ok(())
}

pub fn write_plain(path: &Path, data: &[u8]) -> Result<()> {
    // One write at a time: two of the same file share its temporary one, and could mix into a file that opens no more.
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(path.parent().unwrap())?;
    // Write-then-rename so a crash never leaves a truncated file. On disk before the rename: after
    // a power cut the file system may otherwise keep the rename but not the data, an empty file.
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    crate::seal::step(true)?;
    std::io::Write::write_all(&mut f, data)?;
    f.sync_all()?;
    drop(f);
    crate::seal::step(false)?;
    std::fs::rename(tmp, path)?;
    crate::seal::step(false)
}

/// Has the disk keep the name `path` just got or lost, before something counts on it. Where the system can't (a
/// network folder) it is as sure as any other save.
pub fn flush_name(path: &Path) {
    #[cfg(unix)]
    let of = path.parent().and_then(|d| File::open(d).ok());
    // Windows writes its log of names out with any file it is asked to.
    #[cfg(windows)]
    let of = File::options().write(true).open(path).ok();
    let _ = of.map(|f| f.sync_all());
}

pub fn missing(name: &str) -> bool {
    !path(name).exists()
}

/// Takes `<name>.xtm` away (a workspace's own background, once it shows nothing).
pub fn remove(name: &str) {
    if crate::seal::check().is_ok() {
        let _ = std::fs::remove_file(path(name));
    }
}

pub fn write(name: &str, text: &str) -> Result<()> {
    write_plain(&path(name), &vault::seal(&*key()?, name, text.as_bytes()))
}

/// The decrypted contents of `<name>.xtm`; empty when there is no such file. While xtermium is sealed never that:
/// with its drive away for a moment, whoever keeps what was read would have nothing, and save it once it's back.
pub fn read(name: &str) -> Result<String> {
    crate::seal::check()?;
    if !path(name).exists() {
        return Ok(String::new());
    }
    Ok(String::from_utf8(vault::open(&*key()?, name, &std::fs::read(path(name))?)?)?)
}

/// The decrypted contents of `<name>.xtm` for who changes and writes it next. An error while there is no key,
/// or when the disk doesn't give the file: taken for empty, it would be written over with nothing. One that no
/// key opens counts as none, or nothing could ever be kept there again, and is set aside. Not while a change of
/// the data key is only half done: the next opening gives this file the new one (`seal::halfway`).
pub fn read_to_change(name: &str) -> Result<String> {
    let keys = keys()?;
    if !path(name).exists() {
        return Ok(String::new());
    }
    let sealed = std::fs::read(path(name))?;
    if let Some(text) = keys.iter().find_map(|k| String::from_utf8(vault::open(k, name, &sealed).ok()?).ok()) {
        return Ok(text);
    }
    anyhow::ensure!(
        !crate::seal::halfway(),
        "The change of your data's key isn't finished. Lock xtermium and unlock it again to finish it."
    );
    set_aside(name)?;
    Ok(String::new())
}

/// The decrypted contents of `<name>.xtm`, or None when there is no such file (sync sends only
/// the files that exist).
pub fn read_if(name: &str) -> Option<String> {
    path(name).exists().then(|| read(name).ok()).flatten()
}

impl Store {
    pub fn load() -> Result<Self> {
        Ok(toml::from_str(&Zeroizing::new(read("sessions")?))?)
    }

    pub fn save(&self) -> Result<()> {
        write("sessions", &Zeroizing::new(toml::to_string_pretty(self)?))
    }

    /// Moves folder `from` to path `to`, its subfolders and sessions along, as the sidebar's
    /// rename does: folders that end up on the same path become one (tags joined, the first
    /// colour and icon kept).
    pub fn move_folder(&mut self, from: &str, to: &str) {
        let inside = |p: &str| p == from || p.starts_with(&format!("{from}/"));
        let moved = |p: &str| if inside(p) { format!("{to}{}", &p[from.len()..]) } else { p.to_string() };
        for s in &mut self.sessions {
            s.folder = moved(&s.folder);
        }
        let mut folders: Vec<Folder> = vec![];
        for mut f in std::mem::take(&mut self.folders) {
            f.path = moved(&f.path);
            match folders.iter_mut().find(|m| m.path == f.path) {
                Some(m) => {
                    for t in f.tags {
                        if !m.tags.contains(&t) {
                            m.tags.push(t);
                        }
                    }
                    if m.color.is_empty() {
                        m.color = f.color;
                    }
                    if m.icon.is_empty() {
                        m.icon = f.icon;
                    }
                }
                None => folders.push(f),
            }
        }
        self.folders = folders;
    }

    /// Adds sessions, tunnels and folder tags that aren't there yet. Returns (sessions, tunnels) added.
    pub fn merge(&mut self, other: Store) -> (usize, usize) {
        let before = (self.sessions.len(), self.tunnels.len());
        let mut moved = std::collections::HashMap::<String, String>::new();
        for mut s in other.sessions {
            // Only what was here before counts: two of one name in the file itself both come.
            if let Some(here) = self.sessions[..before.0].iter().find(|e| e.name == s.name && e.folder == s.folder) {
                // Skipped: what came with it stands on the one that is here, as in a workspace sync.
                if !s.id.is_empty() && !here.id.is_empty() && s.id != here.id {
                    moved.insert(s.id, here.id.clone());
                }
            } else {
                // An id already taken here is a copy's: new one, and places that came with it follow.
                if !s.id.is_empty() && self.sessions.iter().any(|e| e.id == s.id) {
                    let new = vault::hex(&vault::random::<16>());
                    moved.insert(std::mem::replace(&mut s.id, new.clone()), new);
                }
                self.sessions.push(s);
            }
        }
        follow(&mut self.sessions[before.0..], &moved);
        for t in other.tunnels {
            if !self.tunnels.iter().any(|e| e.name == t.name) {
                self.tunnels.push(t);
            }
        }
        for c in other.credentials {
            if !self.credentials.iter().any(|e| e.id == c.id) {
                self.credentials.push(c);
            }
        }
        for s in other.snippets {
            if !self.snippets.iter().any(|e| e.name == s.name) {
                self.snippets.push(s);
            }
        }
        for l in other.layouts {
            if !self.layouts.iter().any(|e| e.name == l.name) {
                self.layouts.push(l);
            }
        }
        for f in other.folders {
            match self.folders.iter_mut().find(|e| e.path == f.path) {
                Some(e) => {
                    e.tags.extend(f.tags.into_iter().filter(|t| !e.tags.contains(t)).collect::<Vec<_>>());
                    if e.color.is_empty() {
                        e.color = f.color;
                    }
                    if e.icon.is_empty() {
                        (e.icon, e.still) = (f.icon, f.still);
                    }
                    if e.order == 0 {
                        e.order = f.order;
                    }
                }
                None => self.folders.push(f),
            }
        }
        (self.sessions.len() - before.0, self.tunnels.len() - before.1)
    }

    /// The sessions and folders in `folder` and below; everything, tunnels included, for "".
    pub fn credential(&self, id: &str) -> Option<&Credential> {
        self.credentials.iter().find(|c| !id.is_empty() && c.id == id)
    }

    /// The SSH gateway of an endpoint's shared login: the way in to it (tunnels).
    pub fn endpoint_gateway(&self, e: &Endpoint) -> Option<Endpoint> {
        self.credential(&e.credential)?.gateway.as_ref().map(Gateway::endpoint)
    }

    /// An endpoint as it connects: a shared login's user, key and password filled in.
    pub fn resolve_endpoint(&self, e: &mut Endpoint) {
        if let Some(c) = self.credential(&e.credential) {
            e.user = c.user.clone();
            if !c.key.is_empty() {
                e.key = c.key.clone();
            }
            e.password = Some(c.password.clone()).filter(|p| !p.is_empty());
        }
    }

    /// A session as it connects: shared logins filled in. Returns the password an RDP or VNC
    /// session gets from one (SSH endpoints and WinRM sessions carry theirs).
    pub fn resolve(&self, kind: &mut Kind) -> Option<Secret> {
        match kind {
            Kind::Ssh(s) => {
                // The login's gateway is the jump host, unless the session names its own.
                if s.jump.is_none() {
                    s.jump = self.credential(&s.target.credential).and_then(|c| c.gateway.as_ref()).map(Gateway::endpoint);
                }
                self.resolve_endpoint(&mut s.target);
                if let Some(j) = &mut s.jump {
                    self.resolve_endpoint(j);
                }
                None
            }
            // The login fills in the server's user (S3: the access key id), key and password; for
            // SFTP, an SSH connection, its gateway is the jump host as an SSH session's is.
            Kind::Files { how, target, jump, .. } => {
                if *how == FilesHow::Sftp && jump.is_none() {
                    *jump = self.credential(&target.credential).and_then(|c| c.gateway.as_ref()).map(Gateway::endpoint);
                }
                self.resolve_endpoint(target);
                if let Some(j) = jump {
                    self.resolve_endpoint(j);
                }
                None
            }
            // The saved SSH session `on` names, as it connects. Any other kind, or none, leaves it empty.
            Kind::Containers { on, via, .. } => {
                *via = None;
                if let Some(Session { kind: Kind::Ssh(s), .. }) = self.sessions.iter().find(|s| !on.is_empty() && s.id == *on) {
                    let mut kind = Kind::Ssh(s.clone());
                    self.resolve(&mut kind);
                    if let Kind::Ssh(s) = kind {
                        *via = Some(Box::new(s));
                    }
                }
                None
            }
            Kind::Rdp { user, credential, .. } | Kind::Vnc { user, credential, .. } => {
                let c = self.credential(credential)?;
                *user = c.user.clone();
                Some(c.password.clone()).filter(|p| !p.is_empty())
            }
            Kind::Winrm { user, credential, password, .. } => {
                let c = self.credential(credential)?;
                *user = c.user.clone();
                *password = Some(c.password.clone()).filter(|p| !p.is_empty());
                None
            }
            Kind::Agent { prompt, .. } => {
                *prompt = self.agent_prompt.clone();
                None
            }
            _ => None,
        }
    }

    /// The SSH gateway an RDP, VNC or website session reaches its host through (its login's).
    pub fn gateway(&self, kind: &Kind) -> Option<Endpoint> {
        let (Kind::Rdp { credential, .. }
        | Kind::Vnc { credential, .. }
        | Kind::Browser { credential, .. }
        | Kind::Kvm { credential, .. }) = kind
        else {
            return None;
        };
        self.credential(credential)?.gateway.as_ref().map(Gateway::endpoint)
    }

    /// Workspace `name` ("" the default one) taken out of the whole store: its sessions and
    /// folders with what every workspace has (shared logins, tunnels, snippets, layouts), and the
    /// rest with an empty place where it was. `join` puts them back together.
    pub fn split(mut self, name: &str) -> (Store, Store) {
        let workspaces = std::mem::take(&mut self.workspaces);
        if name.is_empty() {
            return (self, Store { workspaces, ..Default::default() });
        }
        let mut rest = Store { workspaces, ..self };
        let mut data = rest.workspaces.iter_mut().find(|w| w.name == name).map(|w| std::mem::take(&mut w.data)).unwrap_or_default();
        data.credentials = rest.credentials.clone();
        data.tunnels = rest.tunnels.clone();
        data.snippets = rest.snippets.clone();
        data.layouts = rest.layouts.clone();
        (data, rest)
    }

    /// The rest of a `split` with `data` back in workspace `name`'s place (made if missing): its
    /// sessions and folders there, what every workspace has at the top.
    pub fn join(&self, name: &str, data: &Store) -> Store {
        let mut data = Store { workspaces: vec![], ..data.clone() };
        if name.is_empty() {
            data.workspaces = self.workspaces.clone();
            return data;
        }
        let mut all = self.clone();
        all.credentials = std::mem::take(&mut data.credentials);
        all.tunnels = std::mem::take(&mut data.tunnels);
        all.snippets = std::mem::take(&mut data.snippets);
        all.layouts = std::mem::take(&mut data.layouts);
        match all.workspaces.iter_mut().find(|w| w.name == name) {
            Some(w) => w.data = data,
            None => all.workspaces.push(Workspace { name: name.into(), data }),
        }
        all
    }

    /// The saved session of this id, here or in one of the other workspaces.
    pub fn session_by_id_mut(&mut self, id: &str) -> Option<&mut Session> {
        if id.is_empty() {
            return None;
        }
        self.sessions.iter_mut().chain(self.workspaces.iter_mut().flat_map(|w| &mut w.data.sessions)).find(|s| s.id == id)
    }

    /// Takes sessions (by index) and folders (with everything in them) out, for another workspace.
    pub fn take_out(&mut self, sessions: &[usize], folders: &[String]) -> Store {
        let inside = |p: &str| folders.iter().any(|f| p == f || p.starts_with(&format!("{f}/")));
        let mut out = Store::default();
        let mut i = 0;
        self.sessions.retain(|s| {
            let go = sessions.contains(&i) || inside(&s.folder);
            i += 1;
            if go {
                out.sessions.push(s.clone());
            }
            !go
        });
        out.folders = self.folders.iter().filter(|f| inside(&f.path)).cloned().collect();
        self.folders.retain(|f| !inside(&f.path));
        out
    }

    /// Workspace `name`'s data in the whole store: "" is the default one, the fields at the top.
    pub fn data_mut(&mut self, name: &str) -> Option<&mut Store> {
        if name.is_empty() {
            return Some(self);
        }
        self.workspaces.iter_mut().find(|w| w.name == name).map(|w| &mut w.data)
    }

    /// Workspace `name`'s sessions and folders, on their own.
    pub fn data(&self, name: &str) -> Option<Store> {
        let d = if name.is_empty() { self } else { &self.workspaces.iter().find(|w| w.name == name)?.data };
        Some(Store { sessions: d.sessions.clone(), folders: d.folders.clone(), ..Default::default() })
    }

    /// Sync (Settings > Workspaces): the sessions and folders of `from` come into this workspace.
    /// What both have is updated (sessions by folder and name), what's new is added, nothing is
    /// removed. The stricter rule for assistants of the two stays: a sync never loosens one.
    pub fn sync_sessions(&mut self, from: &Store, named: &str) {
        // What was here keeps its own id; what comes new gets one (`own_ids`), never the source's.
        let sessions: std::collections::HashMap<(String, String), String> = self.sessions.iter().map(|s| ((s.folder.clone(), s.name.clone()), s.id.clone())).collect();
        let mut rules = std::collections::HashMap::<(String, String), AgentRule>::new();
        for s in &self.sessions {
            // Names may repeat: the strictest of them.
            rules.entry((s.folder.clone(), s.name.clone())).and_modify(|r| *r = s.agent_rule.max(*r)).or_insert(s.agent_rule);
        }
        let folders: std::collections::HashMap<String, String> = self.folders.iter().map(|f| (f.path.clone(), f.id.clone())).collect();
        upsert(&mut self.sessions, &from.sessions, |a, b| a.folder == b.folder && a.name == b.name);
        upsert(&mut self.folders, &from.folders, |a, b| a.path == b.path);
        let mut nth = std::collections::HashMap::<(String, String), u32>::new();
        let mut taken: std::collections::HashSet<String> = sessions.values().cloned().collect();
        for s in &mut self.sessions {
            let key = (s.folder.clone(), s.name.clone());
            s.agent_rule = rules.get(&key).map_or(s.agent_rule, |r| s.agent_rule.max(*r));
            // A new one needs its id now: a place that came with its server points at it.
            s.id = match sessions.get(&key) {
                Some(id) => id.clone(),
                // From what it is, as `ids` works it out: another computer doing this sync gives it the same one.
                None => {
                    let nth = nth.entry(key.clone()).or_insert(0);
                    *nth += 1;
                    Some(worked_id(named, &format!("session\0{}\0{}", key.0, key.1), *nth)).filter(|w| taken.insert(w.clone())).unwrap_or_else(|| vault::hex(&vault::random::<16>()))
                }
            };
        }
        // Places that came with their server point at this workspace's copy of it, not the source's.
        let mine: std::collections::HashMap<(&str, &str), &str> = self.sessions.iter().map(|s| ((s.folder.as_str(), s.name.as_str()), s.id.as_str())).collect();
        let moved: std::collections::HashMap<String, String> =
            from.sessions.iter().filter(|s| !s.id.is_empty()).filter_map(|s| Some((s.id.clone(), mine.get(&(s.folder.as_str(), s.name.as_str()))?.to_string()))).collect();
        let came: std::collections::HashSet<(String, String)> = from.sessions.iter().map(|s| (s.folder.clone(), s.name.clone())).collect();
        for s in self.sessions.iter_mut().filter(|s| came.contains(&(s.folder.clone(), s.name.clone()))) {
            follow(std::slice::from_mut(s), &moved);
        }
        for f in &mut self.folders {
            f.id = folders.get(&f.path).cloned().unwrap_or_default();
        }
    }

    /// Gives this workspace, its sessions and its folders ids of their own (32 hex digits): one
    /// without, or with one already `seen` (a copy's), gets a new one. True if one changed. A
    /// session new in the UI comes with its id (api.ts `newSession`), and keeps it.
    ///
    /// `named`: the workspace's name, when the whole store is given its ids (`own_ids`). A new id
    /// is then worked out from what the thing is (the workspace, its folder and name, which of
    /// several alike), not drawn: two computers that sync, each giving ids to the same store from
    /// before there were any, give the same ones, so neither sees a change the other didn't make
    /// (sync.rs would call that a conflict and ask which copy to keep). Without it, or when that
    /// id is taken, the id is random.
    pub fn ids(&mut self, seen: &mut std::collections::HashSet<String>, named: Option<&str>) -> bool {
        let mut changed = false;
        let mut nth = std::collections::HashMap::<String, u32>::new();
        let mut renamed = std::collections::HashMap::<String, String>::new();
        let mut own = |id: &mut String, what: String| {
            let ok = !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric());
            if ok && seen.insert(id.clone()) {
                return;
            }
            let n = nth.entry(what.clone()).or_default();
            *n += 1;
            let worked = named.map(|ws| worked_id(ws, &what, *n));
            let was = std::mem::replace(id, worked.filter(|w| !seen.contains(w)).unwrap_or_else(|| vault::hex(&vault::random::<16>())));
            seen.insert(id.clone());
            if !was.is_empty() {
                renamed.insert(was, id.clone());
            }
            changed = true;
        };
        own(&mut self.id, "workspace".into());
        self.sessions.iter_mut().for_each(|s| own(&mut s.id, format!("session\0{}\0{}", s.folder, s.name)));
        self.folders.iter_mut().for_each(|f| own(&mut f.id, format!("folder\0{}", f.path)));
        // A copy's places follow the copy of their server, not the original's.
        follow(&mut self.sessions, &renamed);
        changed
    }

    /// Every workspace, session and folder, in every workspace, gets an id of its own: copies (a
    /// cloned or synced workspace's) get new ones. Returns whether one changed.
    /// Stamps the sessions that are new or changed since `old` (the same workspace's data as it
    /// was) with `now`, for the sidebar's "Sort by date". The interface and automation save
    /// through here; a sync, an import or a restore brings its own stamps.
    pub fn stamp(&mut self, old: &Store, now: u64) {
        let was: std::collections::HashMap<&str, &Session> = old.sessions.iter().map(|s| (s.id.as_str(), s)).collect();
        for s in &mut self.sessions {
            if was.get(s.id.as_str()).is_none_or(|o| **o != *s) {
                s.modified = now;
            }
        }
    }

    pub fn own_ids(&mut self) -> bool {
        let mut seen = Default::default();
        let mut changed = self.ids(&mut seen, Some(""));
        for w in &mut self.workspaces {
            changed |= w.data.ids(&mut seen, Some(&w.name));
        }
        changed
    }


    /// Every website session, in every workspace, gets a browser profile of its own: copies (a
    /// cloned or synced workspace's) get new ones. Returns whether one changed, and the profiles.
    pub fn own_profiles(&mut self) -> (bool, std::collections::HashSet<String>) {
        let mut seen = Default::default();
        let mut changed = self.profiles(&mut seen);
        for w in &mut self.workspaces {
            changed |= w.data.profiles(&mut seen);
        }
        (changed, seen)
    }

    /// Puts what `take_out` took in: sessions all (names may repeat, as they may anywhere),
    /// shared logins and folder settings that aren't here yet.
    pub fn put_in(&mut self, mut moved: Store) {
        self.sessions.append(&mut moved.sessions);
        self.merge(moved);
    }

    /// The sessions with these ids and the folders at these paths, with everything below them; all
    /// of it, tunnels too, when nothing is picked.
    pub fn pick(&self, ids: &[String], folders: &[String]) -> Store {
        if ids.is_empty() && folders.is_empty() {
            return self.clone();
        }
        let inside = |p: &str| folders.iter().any(|f| p == f || p.starts_with(&format!("{f}/")));
        let mut sessions: Vec<Session> =
            self.sessions.iter().filter(|s| ids.contains(&s.id) || inside(&s.folder)).cloned().collect();
        // The shared logins they use go along, or an import would unlink them.
        let used: std::collections::HashSet<String> =
            sessions.iter_mut().flat_map(|s| s.kind.logins_mut()).map(|id| id.clone()).collect();
        Store {
            sessions,
            folders: self.folders.iter().filter(|f| inside(&f.path)).cloned().collect(),
            credentials: self.credentials.iter().filter(|c| used.contains(&c.id)).cloned().collect(),
            ..Default::default()
        }
    }
}

/// Points each Containers session in `sessions` at the new id of its server (`moved`: old id to
/// new), for sessions copied together with their server. A server that wasn't copied isn't in
/// `moved`, so `on` stays as it was.
fn follow(sessions: &mut [Session], moved: &std::collections::HashMap<String, String>) {
    for s in sessions {
        if let Kind::Containers { on, .. } = &mut s.kind
            && let Some(to) = moved.get(on.as_str())
        {
            *on = to.clone();
        }
    }
}

/// The tabs open when xtermium last closed (`tabs.xtm`), for Settings > General > Reopen tabs.
#[derive(Serialize, Deserialize, Default)]
pub struct Tabs {
    #[serde(default, rename = "tab", deserialize_with = "readable")]
    pub tabs: Vec<Session>,
    /// The names tabs were given (renamed in the tab strip), by position; "" for none.
    #[serde(default, rename = "label")]
    pub labels: Vec<String>,
    /// The id of the workspace each tab was opened in (`Store::id`), by position.
    #[serde(default, rename = "workspace")]
    pub workspaces: Vec<String>,
    /// The tab groups, and the id of the one each tab is in, by position; "" for none.
    #[serde(default, rename = "in")]
    pub grouped: Vec<String>,
    #[serde(default, rename = "group")]
    pub groups: Vec<TabGroup>,
}

impl Tabs {
    /// Several windows' tabs as one list, each by position still.
    pub fn joined<'a>(all: impl Iterator<Item = &'a Tabs>) -> Tabs {
        let mut t = Tabs::default();
        for w in all {
            let n = w.tabs.len();
            let even = |l: &[String]| l.iter().cloned().chain(std::iter::repeat(String::new())).take(n).collect::<Vec<_>>();
            t.tabs.extend_from_slice(&w.tabs);
            t.labels.extend(even(&w.labels));
            t.workspaces.extend(even(&w.workspaces));
            t.grouped.extend(even(&w.grouped));
            t.groups.extend_from_slice(&w.groups);
        }
        t.tabs.iter_mut().for_each(|s| s.kind.forget_handoff());
        t
    }

    pub fn load() -> Tabs {
        read("tabs").ok().and_then(|t| toml::from_str::<Tabs>(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        write("tabs", &toml::to_string(self)?)
    }
}

// ---- trusted server keys (SSH host keys, RDP server keys) ----

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Known {
    /// `host:port` → `algorithm base64`
    #[serde(default)]
    pub ssh: BTreeMap<String, String>,
    /// `host:port` → SHA-256 of the server's public key
    #[serde(default)]
    pub rdp: BTreeMap<String, String>,
    /// `host:port` → SHA-256 of a BMC's (self-signed) HTTPS certificate (kvm.rs)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub https: BTreeMap<String, String>,
    /// `host:port` → SHA-256 of the certificate of an FTP server the system's roots don't vouch for (ftp.rs)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ftp: BTreeMap<String, String>,
    /// Certificate authorities the person added for SSH servers: `algorithm base64` → the hosts
    /// each may vouch for, `*.example.com,!old.example.com` (certs.rs)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ca: BTreeMap<String, String>,
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
/// A change of the trusted servers, or of the saved logins, couldn't be written: memory alone has it.
static KNOWN_UNSAVED: AtomicBool = AtomicBool::new(false);
static LOGINS_UNSAVED: AtomicBool = AtomicBool::new(false);

/// Writes `<name>.xtm`, and notes whether that is still to do (`save_caches`).
fn write_cache(name: &str, text: &str, unsaved: &AtomicBool) -> Result<()> {
    unsaved.store(true, Relaxed);
    write(name, text)?;
    unsaved.store(false, Relaxed);
    Ok(())
}

impl Known {
    fn load() -> Result<Self> {
        Ok(toml::from_str(&read("known")?)?)
    }

    /// Runs `f` on the trusted keys (loaded on first use); saves if `f` changed them.
    pub fn with<R>(f: impl FnOnce(&mut Known) -> R) -> Result<R> {
        let mut guard = KNOWN.lock().unwrap();
        let known = match guard.as_mut() {
            Some(k) => k,
            None => guard.insert(Known::load()?),
        };
        let before = toml::to_string(known)?;
        let r = f(known);
        let after = toml::to_string(known)?;
        if after != before {
            write_cache("known", &after, &KNOWN_UNSAVED)?;
        }
        Ok(r)
    }
}

/// Writes what an earlier save of the trusted servers or the saved logins couldn't. Only that: a list that was
/// read as empty while the folder's drive was away is never put over the one that is there.
pub fn save_caches() -> Result<()> {
    if let Some(known) = KNOWN.lock().unwrap().as_ref().filter(|_| KNOWN_UNSAVED.load(Relaxed)) {
        write_cache("known", &toml::to_string(known)?, &KNOWN_UNSAVED)?;
    }
    if let Some(list) = LOGINS.lock().unwrap().as_ref().filter(|_| LOGINS_UNSAVED.load(Relaxed)) {
        write_cache("logins", &Zeroizing::new(toml::to_string(&Logins { list: list.clone() })?), &LOGINS_UNSAVED)?;
    }
    Ok(())
}

/// xtermium is sealed: the trusted servers and the saved logins leave memory, to be read again once it's open.
pub fn drop_caches() {
    (*KNOWN.lock().unwrap(), *LOGINS.lock().unwrap()) = (None, None);
    KNOWN_UNSAVED.store(false, Relaxed);
    LOGINS_UNSAVED.store(false, Relaxed);
}

// ---- FTP servers the person agreed to send a password to unencrypted ----

static PLAIN: Mutex<()> = Mutex::new(());

/// The `host:port` of every FTP server this computer's person said yes to. A file of its own
/// (`ftp-plain.xtm`), not part of `Known`: an agreement given on one computer is not given on the
/// others, so it is never synced, exported or counted as data, and a sync that brings another
/// computer's keys leaves it alone.
pub fn plain_list() -> Vec<String> {
    let _one = PLAIN.lock().unwrap();
    plain_read().unwrap_or_default()
}

/// An error when it can't be read now (`read_to_change`).
fn plain_read() -> Result<Vec<String>> {
    #[derive(Deserialize, Default)]
    struct Kept {
        #[serde(default)]
        ids: Vec<String>,
    }
    Ok(toml::from_str::<Kept>(&read_to_change("ftp-plain")?).unwrap_or_default().ids)
}

fn plain_write(ids: &[String]) -> Result<()> {
    #[derive(Serialize)]
    struct Kept<'a> {
        ids: &'a [String],
    }
    write("ftp-plain", &toml::to_string(&Kept { ids })?)
}

pub fn plain_known(id: &str) -> bool {
    plain_list().iter().any(|i| i == id)
}

pub fn plain_allow(id: &str) -> Result<()> {
    let _one = PLAIN.lock().unwrap();
    let mut ids = plain_read()?;
    if !ids.iter().any(|i| i == id) {
        ids.push(id.into());
        plain_write(&ids)?;
    }
    Ok(())
}

pub fn plain_forget(id: &str) -> Result<()> {
    let _one = PLAIN.lock().unwrap();
    let mut ids = plain_read()?;
    ids.retain(|i| i != id);
    plain_write(&ids)
}

// ---- the workspace in use, and passwords remembered when asked for (Settings > Saved logins) ----

static WORKSPACE: Mutex<String> = Mutex::new(String::new());

/// The workspace in use ("" the default one); kept in the settings.
pub fn workspace() -> String {
    WORKSPACE.lock().unwrap().clone()
}

pub fn set_workspace(name: &str) {
    *WORKSPACE.lock().unwrap() = name.into();
}

/// A password saved with "Remember the password" (`logins.xtm`, this device only), for every
/// workspace.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Login {
    /// What it opens: `user@host:port` (SSH), `rdp:user@host:port`, `vnc:host:port` or `vnc:user@host:port`.
    pub id: String,
    pub password: Secret,
}

#[derive(Serialize, Deserialize, Default)]
struct Logins {
    #[serde(default, rename = "login")]
    list: Vec<Login>,
}

static LOGINS: Mutex<Option<Vec<Login>>> = Mutex::new(None);

/// The saved logins as a restore point (snapshot.rs) carries them: `[[login]]` tables.
pub fn logins_text() -> Result<String> {
    Ok(toml::to_string(&Logins { list: logins(|l| l.clone())? })?)
}

/// Puts back the saved logins of a restore point (`logins_text`); text without them (a backup
/// file) leaves them as they are.
pub fn restore_logins(text: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Carried {
        login: Option<Vec<Login>>,
    }
    if let Some(list) = toml::from_str::<Carried>(text)?.login {
        logins(|l| *l = list)?;
    }
    Ok(())
}

/// Replaces the saved logins with another device's `logins.xtm` text (sync), deletions included.
pub fn replace_logins(text: &str) -> Result<()> {
    let list = toml::from_str::<Logins>(text)?.list;
    logins(|l| *l = list)
}

/// Runs `f` on the saved logins (loaded on first use); saves if `f` changed them.
pub fn logins<R>(f: impl FnOnce(&mut Vec<Login>) -> R) -> Result<R> {
    let mut guard = LOGINS.lock().unwrap();
    let list = match guard.as_mut() {
        Some(l) => l,
        None => guard.insert(toml::from_str::<Logins>(&Zeroizing::new(read("logins")?))?.list),
    };
    let before = list.clone();
    let r = f(list);
    if *list != before {
        write_cache("logins", &Zeroizing::new(toml::to_string(&Logins { list: list.clone() })?), &LOGINS_UNSAVED)?;
    }
    Ok(r)
}

/// The password saved for `id`. An error while xtermium is sealed, also since a moment ago, never "there is
/// none": the person would be asked for it behind the lock screen.
pub fn login(id: &str) -> Result<Option<Secret>, crate::seal::Closed> {
    let found = logins(|l| l.iter().find(|x| x.id == id).map(|x| x.password.clone()));
    crate::seal::check()?;
    Ok(found.ok().flatten())
}

/// Saves a password, for every workspace.
pub fn remember(id: &str, password: impl Into<Secret>) -> Result<()> {
    let password = password.into();
    logins(|l| match l.iter_mut().find(|x| x.id == id) {
        Some(x) => x.password = password,
        None => l.push(Login { id: id.into(), password }),
    })
}

pub fn forget(id: &str) {
    let _ = logins(|l| l.retain(|x| x.id != id));
}


#[cfg(test)]
mod tests {
    use super::*;

    /// A file that can't be read is kept beside the new one, and the next such one beside both.
    #[test]
    fn unreadable_files_are_kept() {
        for n in ["test-aside.xtm.unreadable", "test-aside.xtm.unreadable-2"] {
            let _ = std::fs::remove_file(dir().join(n));
        }
        for (text, name) in [("one", "test-aside.xtm.unreadable"), ("two", "test-aside.xtm.unreadable-2")] {
            write_plain(&path("test-aside"), text.as_bytes()).unwrap();
            assert!(read("test-aside").is_err());
            assert_eq!(set_aside("test-aside").unwrap(), name);
            assert!(missing("test-aside"));
            assert_eq!(std::fs::read_to_string(dir().join(name)).unwrap(), text);
            assert_eq!(read("test-aside").unwrap(), "");
        }
        assert!(set_aside("test-aside").is_err(), "nothing there to keep");
    }

    /// Who changes a file that no key opens begins with nothing, and what was there is kept beside it.
    #[test]
    fn a_damaged_file_is_kept_before_it_is_changed() {
        let _ = std::fs::remove_file(dir().join("test-change.xtm.unreadable"));
        set_key([7; 32]);
        write_plain(&path("test-change"), b"junk").unwrap();
        assert_eq!(read_to_change("test-change").unwrap(), "");
        assert_eq!(std::fs::read(dir().join("test-change.xtm.unreadable")).unwrap(), b"junk");
        write("test-change", "text").unwrap();
        assert_eq!(read_to_change("test-change").unwrap(), "text");
    }

    /// The folder's drive goes away for a moment: what is asked for then isn't taken for nothing and saved over
    /// what there is once the drive is back.
    #[test]
    fn lists_read_while_the_folder_is_away_arent_saved() {
        if !crate::seal::tests::alone("config::tests::lists_read_while_the_folder_is_away_arent_saved") {
            return;
        }
        set_key([7; 32]);
        remember("root@db1:22", "pw").unwrap();
        Known::with(|k| k.rdp.insert("host:3389".into(), "aa".into())).unwrap();
        let files = ["known", "logins"].map(|f| (path(f), std::fs::read(path(f)).unwrap()));
        let away = || files.iter().for_each(|(p, _)| std::fs::remove_file(p).unwrap());
        let back = || files.iter().for_each(|(p, b)| std::fs::write(p, b).unwrap());
        let same = || files.iter().all(|(p, b)| std::fs::read(p).unwrap() == *b);

        // Sealed, nothing is known of them.
        crate::seal::start();
        drop_caches();
        away();
        assert!(Known::with(|_| ()).is_err() && login("root@db1:22").is_err() && read("known").is_err());
        back();
        crate::shield::unseal(&[7; 32].into());
        crate::seal::reopened();
        set_key([7; 32]);
        assert!(Known::with(|k| k.rdp.contains_key("host:3389")).unwrap());

        // Open, they are empty as far as anyone can tell, which nobody changed them to.
        drop_caches();
        away();
        assert!(Known::with(|k| k.rdp.is_empty()).unwrap() && login("root@db1:22") == Ok(None));
        back();
        save_caches().unwrap();
        assert!(same(), "not written over");

        // A change that couldn't be written is written by the next try.
        drop_caches();
        Known::with(|_| ()).unwrap();
        *KEY.lock().unwrap() = None;
        assert!(Known::with(|k| k.rdp.insert("b:3389".into(), "bb".into())).is_err());
        set_key([7; 32]);
        save_caches().unwrap();
        assert!(read("known").unwrap().contains("b:3389"));
    }

    /// Writes of one file at once each land whole, one after the other.
    #[test]
    fn writes_of_one_file_at_once_dont_mix() {
        let path = dir().join("at-once-test").join("file.xtm");
        std::thread::scope(|s| {
            for i in 1..=4 {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..50 {
                        write_plain(path, &vec![i as u8; i * 1000]).unwrap();
                    }
                });
            }
        });
        let last = std::fs::read(&path).unwrap();
        assert!(last.len() == usize::from(last[0]) * 1000 && last.iter().all(|b| *b == last[0]));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// The key changes on joining an account: what was sealed under earlier ones still opens.
    #[test]
    fn earlier_keys_are_kept() {
        let d = dir().join("old-keys-test");
        let _ = std::fs::remove_dir_all(&d);
        let [one, two, three] = [1, 2, 3].map(|n| Key::new([n; 32]));
        write_plain(&d.join("sessions.xtm"), &vault::seal(&one, "sessions", b"mine")).unwrap();
        for (old, new) in [(&one, &two), (&two, &three)] {
            rekey_in(&d, old, new, || ()).unwrap();
            keep_old_key(&d, old, new).unwrap();
        }
        assert_eq!(vault::open(&three, "sessions", &std::fs::read(d.join("sessions.xtm")).unwrap()).unwrap(), b"mine");
        assert!(old_keys_in(&d, &three) == [one.clone(), two.clone()]);
        // A list under a key this one doesn't open is set aside, not lost.
        keep_old_key(&d, &one, &two).unwrap();
        assert!(old_keys_in(&d, &two) == [one.clone()] && d.join("old-keys.xtm.unreadable").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A data folder made outside the user profile is this user's alone; one that was there keeps its rules.
    #[cfg(windows)]
    #[test]
    fn a_new_folder_outside_the_profile_is_the_users_alone() {
        let d = dir().join("acl-test");
        let _ = std::fs::remove_dir_all(&d);
        let rules = |p: &Path| {
            let out = d.join("rules.txt");
            let done = std::process::Command::new("icacls").arg(p).arg("/save").arg(&out).output().unwrap();
            assert!(done.status.success(), "{done:?}");
            // UTF-16: the name, then the rules in SDDL.
            let bytes = std::fs::read(&out).unwrap();
            String::from_utf16_lossy(
                &bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>(),
            )
        };
        std::fs::create_dir_all(d.join("there")).unwrap();
        std::fs::write(d.join("there").join("in use"), "").unwrap();
        // The temporary folder is in the profile, so another is given as the profile.
        let elsewhere = d.join("profile");
        windows_private::make(&d.join("there"), &elsewhere);
        assert!(!rules(&d.join("there")).contains("D:P"), "a folder in use");
        windows_private::make(&elsewhere.join("inside"), &elsewhere);
        assert!(!elsewhere.join("inside").exists(), "the profile's rules do there");
        std::fs::create_dir_all(d.join("new").join("data")).unwrap(); // picked in the dialog: there, and empty
        windows_private::make(&d.join("new").join("data"), &elsewhere);
        windows_private::make(&d.join("new").join("other"), &elsewhere);
        assert!(rules(&d.join("new").join("other")).contains("D:P"));
        let made = rules(&d.join("new").join("data"));
        let acl = made.split_once("D:P").expect("nothing inherited").1.trim();
        assert!(acl.ends_with(&format!("(A;OICI;FA;;;{})", windows_private::user_sid().unwrap())), "{made}");
        assert_eq!(acl.matches('(').count(), 1, "{made}");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Starting over keeps the recovery key beside the files it opens, over none kept before.
    #[test]
    fn starting_over_keeps_the_recovery_key() {
        let d = dir().join("start-over-test");
        let _ = std::fs::remove_dir_all(&d);
        for round in ["one", "two"] {
            write_plain(&d.join("sessions.xtm"), round.as_bytes()).unwrap();
            write_plain(&d.join(RECOVERY), round.as_bytes()).unwrap();
            put_all_aside(&d).unwrap();
            assert!(!d.join(RECOVERY).exists() && !d.join("sessions.xtm").exists());
        }
        for (file, text) in [
            ("recovery.key.unreadable", "one"),
            ("recovery.key.unreadable-2", "two"),
            ("sessions.xtm.unreadable-2", "two"),
        ] {
            assert_eq!(std::fs::read_to_string(d.join(file)).unwrap(), text, "{file}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// A moved folder's key is found by the folder's id, and never one that opens nothing there.
    #[test]
    fn a_moved_folder_finds_its_key() {
        let (own, other) = (Key::new([1; 32]), Key::new([2; 32]));
        let (own_key, other_key) = (|| Some(own.clone()), || Some(other.clone()));
        let fits = |k: &Key| Some(*k == own);
        assert_eq!(choose(own_key(), || panic!("not asked for"), fits), own_key(), "where it always was");
        assert_eq!(choose(None, own_key, fits), own_key(), "moved");
        assert_eq!(choose(other_key(), own_key, fits), own_key(), "moved to where another folder was");
        assert_eq!(choose(own_key(), other_key, fits), own_key(), "a copy, its twin's key changed");
        assert_eq!(choose(None, other_key, fits), None, "the key changed under an older version, then it moved");
        assert_eq!(choose(own_key(), || None, |_| None), own_key(), "files that can't be read say nothing");

        let base = dir().join("moved-test");
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!((own_folder_id(&base), opens(&base, &own)), (None, None), "no folder yet, and none is made");
        assert!(!base.exists());
        write_plain(&base.join("known.xtm"), &vault::seal(&own, "known", b"x")).unwrap();
        assert_eq!((opens(&base, &own), opens(&base, &other)), (Some(true), Some(false)));
        // One damaged file doesn't make the key wrong.
        write_plain(&base.join("sessions.xtm"), b"damaged").unwrap();
        assert_eq!(opens(&base, &own), Some(true));
        let id = own_folder_id(&base).unwrap();
        let moved = base.with_file_name("moved-test-2");
        let _ = std::fs::remove_dir_all(&moved);
        std::fs::rename(&base, &moved).unwrap();
        assert_eq!(own_folder_id(&moved), Some(id.clone()), "the id goes along");
        std::fs::write(moved.join(FOLDER_ID), "../../x").unwrap();
        assert_eq!(folder_id(&moved), None);
        assert_ne!(own_folder_id(&moved), Some(id), "a damaged one is replaced");
        let _ = std::fs::remove_dir_all(moved);
    }

    /// A save stamps the sessions that are new or changed, and no other; an unstamped session
    /// is written as it was before stamps.
    #[test]
    fn stamps_changed_sessions() {
        let session = |id: &str, name: &str| Session { id: id.into(), ..Session::new(name, "", Kind::Shell { program: Default::default(), dir: Default::default() }) };
        let old = Store { sessions: vec![session("a", "one"), session("b", "two")], ..Default::default() };
        let mut new = Store { sessions: vec![session("a", "one"), session("b", "renamed"), session("c", "three")], ..Default::default() };
        new.stamp(&old, 7);
        assert_eq!(new.sessions.iter().map(|s| s.modified).collect::<Vec<_>>(), [0, 7, 7]);
        // Saved again unchanged, the stamps stay.
        let mut again = new.clone();
        again.stamp(&new, 9);
        assert_eq!(again.sessions.iter().map(|s| s.modified).collect::<Vec<_>>(), [0, 7, 7]);
        assert!(!serde_json::to_string(&new.sessions[0]).unwrap().contains("modified"));
    }

    /// A default shell from before each system had its own goes to the systems that can run it.
    #[test]
    fn one_shell_goes_to_its_system() {
        let of = |s: &str| {
            let mut p = Portable::from(s);
            p.to_its_system();
            p
        };
        let each = |w: &str, u: &str| Portable::Each { windows: w.into(), macos: u.into(), linux: u.into() };
        for w in ["powershell", "powershell.exe -NoLogo", "PowerShell", "cmd", "wsl.exe -d Debian", r"C:\Program Files\Git\bin\bash.exe", r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#] {
            assert_eq!(of(w), each(w, ""), "{w}");
        }
        for u in ["/bin/zsh -l", "/usr/bin/fish", "~/bin/nu", "$SHELL"] {
            assert_eq!(of(u), each("", u), "{u}");
        }
        for all in ["", "bash", "pwsh -NoLogo", "nu"] {
            assert_eq!(of(all), Portable::from(all), "{all}");
        }
        let mut set = each("cmd", "/bin/sh");
        set.to_its_system();
        assert_eq!(set, each("cmd", "/bin/sh"));
    }

    /// A path stored as a plain string (older data) still reads, a per-system one reads as such,
    /// both write back unchanged, and this computer gets its own system's value.
    #[test]
    fn portable_paths() {
        let one: Portable = serde_json::from_str(r#""/bin/zsh""#).unwrap();
        assert_eq!(one, Portable::One("/bin/zsh".into()));
        assert_eq!(serde_json::to_string(&one).unwrap(), r#""/bin/zsh""#);
        let text = r#"{"windows":"pwsh.exe","macos":"/bin/zsh","linux":"/bin/bash"}"#;
        let each: Portable = serde_json::from_str(text).unwrap();
        assert!(matches!(each, Portable::Each { .. }));
        assert_eq!(serde_json::to_string(&each).unwrap(), text);
        let want = match std::env::consts::OS {
            "windows" => "pwsh.exe",
            "macos" => "/bin/zsh",
            _ => "/bin/bash",
        };
        assert_eq!(each.here(), want);
        // Another system's value alone keeps the field in the file.
        let other: Portable = serde_json::from_str(r#"{"linux":"/srv"}"#).unwrap();
        assert!(!portable_unset(&other));
        assert!(portable_unset(&Portable::Each { windows: String::new(), macos: String::new(), linux: String::new() }));
        let shell = Kind::Shell { program: one, dir: other };
        let back: Kind = serde_json::from_str(&serde_json::to_string(&shell).unwrap()).unwrap();
        assert!(back == shell, "inside a session's kind too");
    }

    /// The data folder is the user's alone, also when it was made more openly before.
    #[cfg(unix)]
    #[test]
    fn data_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("xtermium-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        private(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sweep_keeps_running_runs_only() {
        let base = std::env::temp_dir().join(format!("xtermium-temp-test-{}", std::process::id()));
        let (live, ended, old) = (base.join("1"), base.join("2"), base.join("3"));
        for d in [&live, &ended, &old] {
            std::fs::create_dir_all(d.join("web")).unwrap();
        }
        let held = File::create(live.join(".lock")).unwrap();
        held.try_lock().unwrap();
        drop(File::create(ended.join(".lock")).unwrap());
        sweep(&base);
        assert!(live.join("web").exists(), "a running xtermium's data stays");
        assert!(!ended.exists() && !old.exists(), "ended runs' data goes");
        drop(held);
        let _ = std::fs::remove_dir_all(base);
    }

    /// A session of a kind this version doesn't have (an asciinema replay, from before) is left
    /// out; the rest of the file still loads, from TOML on disk as from JSON off the UI.
    #[test]
    fn unreadable_sessions_are_skipped() {
        let toml = "[[session]]\nname = \"old\"\nfolder = \"\"\n[session.kind]\ntype = \"replay\"\npath = \"a.cast\"\n\n\
                    [[session]]\nname = \"web\"\nfolder = \"Prod\"\n[session.kind]\ntype = \"shell\"\nprogram = \"\"\n";
        let s: Store = toml::from_str(toml).unwrap();
        assert_eq!(s.sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["web"]);
        let json = r#"{"session":[{"name":"old","folder":"","kind":{"type":"replay","path":"a"}},{"name":"web","folder":"","kind":{"type":"shell"}}]}"#;
        let s: Store = serde_json::from_str(json).unwrap();
        assert_eq!(s.sessions.len(), 1);
    }

    /// The files as versions before 0.13 wrote them, when a password in memory was plain text: read, and
    /// written back to the byte.
    #[test]
    fn passwords_are_stored_as_ever() {
        let store = r#"session = []
tunnel = []
folder = []
snippet = []

[[credential]]
id = "c1"
name = "ops"
user = "admin"
password = 's3 "cr\et é'
key = ""

[credential.gateway]
host = "bastion"
port = 22
user = ""
password = "pw"
key = ""

[[credential]]
id = "c2"
name = "none"
user = ""
password = ""
key = ""
"#;
        let read: Store = toml::from_str(store).unwrap();
        assert_eq!(read.credentials[0].password, r#"s3 "cr\et é"#.into());
        assert_eq!(read.credentials[0].gateway.as_ref().unwrap().password, "pw".into());
        assert_eq!(toml::to_string_pretty(&read).unwrap(), store);

        let logins = "[[login]]\nid = \"u@h:22\"\npassword = \"p'w\"\n";
        assert_eq!(toml::to_string(&toml::from_str::<Logins>(logins).unwrap()).unwrap(), logins);
        assert!(!format!("{:?} {:?}", read.credentials, toml::from_str::<Logins>(logins).unwrap().list).contains("pw"));
    }

    #[test]
    fn shared_logins() {
        let mut store = Store::default();
        store.credentials.push(Credential {
            id: "c1".into(),
            name: "prod admin".into(),
            user: "admin".into(),
            password: "s3cret".into(),
            key: Default::default(),
            gateway: None,
        });
        let mut ssh = Ssh::default();
        ssh.target.host = "db1".into();
        ssh.target.user = "me".into();
        ssh.target.credential = "c1".into();
        let mut kind = Kind::Ssh(ssh);
        assert_eq!(store.resolve(&mut kind), None, "SSH endpoints carry their password");
        let Kind::Ssh(s) = &kind else { panic!() };
        assert_eq!((s.target.user.as_str(), s.target.password.clone()), ("admin", Some("s3cret".into())));
        // What's stored names the login, never its password.
        let text = toml::to_string(&Session::new("db1", "", kind.clone())).unwrap();
        assert!(text.contains("credential = \"c1\"") && !text.contains("s3cret"), "{text}");

        let mut rdp =
            Kind::Rdp { host: "w".into(), port: 3389, user: String::new(), quality: None, credential: "c1".into(), smb_login: None, no_shares: false, folder: String::new(), microphone: false, kdc: String::new(), rd_gateway: String::new() };
        assert_eq!(store.resolve(&mut rdp), Some("s3cret".into()));
        assert!(matches!(&rdp, Kind::Rdp { user, .. } if user == "admin"));
        let mut own = Kind::Vnc { host: "v".into(), port: 5900, user: "old".into(), credential: "gone".into(), view_only: false, tls: false, jpeg: false };
        assert_eq!(store.resolve(&mut own), None, "an unknown login changes nothing");
        assert!(matches!(&own, Kind::Vnc { user, .. } if user == "old"));
        let mut vnc = Kind::Vnc { host: "v".into(), port: 5900, user: "old".into(), credential: "c1".into(), view_only: false, tls: false, jpeg: false };
        assert_eq!(store.resolve(&mut vnc), Some("s3cret".into()));
        assert!(matches!(&vnc, Kind::Vnc { user, .. } if user == "admin"), "the login's user wins, as for RDP");
        assert!(store.gateway(&rdp).is_none());

        // A login's gateway: the jump host of SSH sessions without one, the way in for the rest.
        let gw = Gateway { host: "bastion".into(), port: 2222, user: "gw".into(), password: "pw".into(), key: Default::default() };
        store.credentials[0].gateway = Some(gw);
        let web = Kind::Browser { url: "https://pve:8006".into(), credential: "c1".into(), profile: String::new() };
        let e = store.gateway(&web).unwrap();
        assert_eq!((e.host.as_str(), e.port, e.user.as_str(), e.password), ("bastion", 2222, "gw", Some("pw".into())));
        assert!(store.gateway(&rdp).is_some() && store.gateway(&own).is_none());
        let mut ssh = Ssh::default();
        ssh.target.credential = "c1".into();
        let mut kind = Kind::Ssh(ssh.clone());
        store.resolve(&mut kind);
        assert!(matches!(&kind, Kind::Ssh(s) if s.jump.as_ref().unwrap().host == "bastion"));
        ssh.jump = Some(Endpoint { host: "own".into(), ..Default::default() });
        let mut kind = Kind::Ssh(ssh);
        store.resolve(&mut kind);
        assert!(matches!(&kind, Kind::Ssh(s) if s.jump.as_ref().unwrap().host == "own"), "the session's own jump host wins");
    }

    /// A Files session goes through TOML as it was, and what is left at its default isn't written.
    #[test]
    fn files_sessions_round_trip() {
        let sftp = Kind::Files {
            how: FilesHow::Sftp,
            target: Endpoint { host: "db1".into(), credential: "c1".into(), ..Default::default() },
            jump: None,
            endpoint: String::new(),
            region: String::new(),
            bucket: String::new(),
            path_style: false,
            tls: FtpTls::Explicit,
            start: String::new(),
            local: Portable::default(),
        };
        let text = toml::to_string(&Session::new("x", "", sftp.clone())).unwrap();
        for left_out in ["endpoint", "region", "bucket", "path_style", "tls", "start", "local", "jump"] {
            assert!(!text.contains(left_out), "{left_out} is a default: {text}");
        }
        assert!(text.contains("type = \"files\"") && text.contains("how = \"sftp\""), "{text}");
        assert_eq!(text.matches("credential").count(), 1, "a shared login is named once: {text}");
        let back: Session = toml::from_str(&text).unwrap();
        assert!(back.kind == sftp);

        let full = Kind::Files {
            how: FilesHow::Ftp,
            target: Endpoint { host: "ftp.example".into(), port: 990, user: "me".into(), ..Default::default() },
            jump: None,
            endpoint: "https://s3.example".into(),
            region: "eu-west-1".into(),
            bucket: "logs".into(),
            path_style: true,
            tls: FtpTls::Implicit,
            start: "/srv".into(),
            local: Portable::Each { windows: "C:/Work".into(), macos: String::new(), linux: "/work".into() },
        };
        let text = toml::to_string(&Session::new("y", "", full.clone())).unwrap();
        assert!(text.contains("how = \"ftp\"") && text.contains("tls = \"implicit\""), "{text}");
        assert!(toml::from_str::<Session>(&text).unwrap().kind == full);
        let s3: Session = toml::from_str("name = \"z\"\n[kind]\ntype = \"files\"\nhow = \"s3\"\nhost = \"\"\nuser = \"AKIA\"\nbucket = \"b\"\n").unwrap();
        assert!(matches!(&s3.kind, Kind::Files { how: FilesHow::S3, target, bucket, tls: FtpTls::Explicit, .. } if target.user == "AKIA" && bucket == "b" && target.port == 22));
    }

    #[test]
    fn known_keeps_ftp_trust_and_old_stores_still_load() {
        // A store from before FTP has no such fields, and writes none back while it has nothing in them.
        let old: Known = toml::from_str("[ssh]\n\"h:22\" = \"ssh-ed25519 AAAA\"\n[rdp]\n").unwrap();
        assert!(old.ftp.is_empty());
        let text = toml::to_string(&old).unwrap();
        assert!(!text.contains("ftp"), "{text}");
        let mut k = Known::default();
        k.ftp.insert("h:21".into(), "ab".repeat(32));
        let back: Known = toml::from_str(&toml::to_string(&k).unwrap()).unwrap();
        assert!(back.ftp == k.ftp, "fingerprints go on syncing like rdp's");
    }

    #[test]
    fn the_unencrypted_agreement_stays_on_this_computer() {
        set_key([7; 32]);
        plain_allow("plain-test.example:21").unwrap();
        // Not in Known, so not in what sync sends, an export, a backup, or `has_data`.
        let sent = Known::with(|k| toml::to_string(k).unwrap()).unwrap();
        assert!(!sent.contains("plain-test"), "{sent}");
        // A sync that brings another computer's Known replaces ours; the agreement stays.
        Known::with(|k| *k = Known::default()).unwrap();
        assert!(plain_known("plain-test.example:21"));
        assert!(files_in(&dir()).contains(&"ftp-plain".to_string()), "it is sealed and re-sealed with the other files");
        plain_forget("plain-test.example:21").unwrap();
        assert!(!plain_known("plain-test.example:21"));
    }

    fn place(engine: Engine, on: &str) -> Kind {
        Kind::Containers { engine, on: on.into(), context: String::new(), namespace: String::new(), program: Portable::default(), shell: String::new(), pin: None, via: None }
    }

    fn server(name: &str, id: &str) -> Session {
        Session { id: id.into(), ..Session::new(name, "", Kind::Ssh(Ssh { target: Endpoint { host: format!("{name}.example"), user: "me".into(), password: Some("secret".into()), ..Default::default() }, ..Default::default() })) }
    }

    fn on_of(s: &Session) -> String {
        let Kind::Containers { on, .. } = &s.kind else { panic!("not a place") };
        on.clone()
    }

    /// A place goes through TOML as it was; defaults and the resolved login are left out.
    #[test]
    fn containers_sessions_round_trip() {
        let plain = place(Engine::Docker, "");
        let text = toml::to_string(&Session::new("x", "", plain.clone())).unwrap();
        assert!(text.contains("type = \"containers\"") && text.contains("engine = \"docker\""), "{text}");
        for left_out in ["on", "context", "namespace", "program", "shell", "pin", "via"] {
            assert!(!text.lines().any(|l| l.starts_with(left_out)), "{left_out} is a default: {text}");
        }
        assert!(toml::from_str::<Session>(&text).unwrap().kind == plain);

        let full = Kind::Containers {
            engine: Engine::Kubernetes,
            on: "abc123".into(),
            context: "prod".into(),
            namespace: "web".into(),
            program: Portable::Each { windows: "kubectl.exe".into(), macos: String::new(), linux: "sudo kubectl".into() },
            shell: "zsh".into(),
            pin: Some(Pin { name: "deployment/web".into(), container: "app".into(), open: PinOpen::Logs }),
            via: Some(Box::new(Ssh { target: Endpoint { host: "hunter-host".into(), password: Some("hunter2".into()), ..Default::default() }, ..Default::default() })),
        };
        let text = toml::to_string(&Session::new("y", "", full.clone())).unwrap();
        assert!(text.contains("engine = \"kubernetes\"") && text.contains("open = \"logs\""), "{text}");
        let json = serde_json::to_string(&Session::new("y", "", full.clone())).unwrap();
        for out in [&text, &json] {
            assert!(!out.contains("via") && !out.contains("hunter"), "the resolved login never leaves: {out}");
        }
        let Kind::Containers { via, pin, .. } = toml::from_str::<Session>(&text).unwrap().kind else { panic!() };
        assert!(via.is_none() && pin.unwrap().open == PinOpen::Logs);
        // A pin names only what it has to: the way it opens is the shell.
        let pin: Session = toml::from_str("name = \"z\"\n[kind]\ntype = \"containers\"\nengine = \"podman\"\n[kind.pin]\nname = \"web\"\n").unwrap();
        assert!(matches!(&pin.kind, Kind::Containers { engine: Engine::Podman, pin: Some(Pin { open: PinOpen::Shell, container, .. }), .. } if container.is_empty()));
    }

    /// `via` is the SSH session `on` names, in the workspace in use, as it connects (its shared
    /// login filled in); an id that isn't there, or a session that isn't SSH, leaves it empty.
    #[test]
    fn a_place_resolves_its_server() {
        let login = Credential { id: "cred".into(), name: "ops".into(), user: "ops".into(), password: "pw".into(), ..Default::default() };
        let mut web = server("web", "ssh1");
        if let Kind::Ssh(s) = &mut web.kind {
            s.target.credential = "cred".into();
        }
        let shell = Session { id: "sh1".into(), ..Session::new("local", "", Kind::Shell { program: Default::default(), dir: Default::default() }) };
        let store = Store { sessions: vec![web, shell], credentials: vec![login], ..Default::default() };
        let via = |on: &str| {
            let mut k = place(Engine::Docker, on);
            store.resolve(&mut k);
            let Kind::Containers { via, .. } = k else { panic!() };
            via
        };
        let v = via("ssh1").expect("the server is found");
        assert_eq!(
            (v.target.host.as_str(), v.target.user.as_str(), v.target.password.clone()),
            ("web.example", "ops", Some("pw".into()))
        );
        assert!(via("").is_none(), "this computer");
        assert!(via("gone").is_none(), "an id that isn't there");
        assert!(via("sh1").is_none(), "only an SSH session counts");
    }

    /// A copy of a place together with its server points at the copied server; a copy made
    /// without it keeps `on`.
    #[test]
    fn a_cloned_place_follows_its_server() {
        let mut all = Store { sessions: vec![server("web", "a1"), Session { id: "c1".into(), ..Session::new("docker", "", place(Engine::Docker, "a1")) }], ..Default::default() };
        // A workspace clone: the same ids, then given their own (`own_ids`).
        let copy = all.data("").unwrap();
        all.workspaces.push(Workspace { name: "Work (clone)".into(), data: copy });
        all.own_ids();
        let (orig, copy) = (&all.sessions, &all.workspaces[0].data.sessions);
        assert_eq!(on_of(&orig[1]), orig[0].id, "the original is untouched");
        assert_ne!(copy[0].id, orig[0].id);
        assert_eq!(on_of(&copy[1]), copy[0].id, "the copy follows its own server");

        // A workspace sync: the place is new there, its server too.
        let mut there = Store::default();
        there.sync_sessions(&all.data("").unwrap(), "");
        there.own_ids();
        assert_eq!(on_of(&there.sessions[1]), there.sessions[0].id);
        assert_ne!(there.sessions[0].id, "a1");
        // Synced again, the same places update under their ids and keep pointing.
        let ids: Vec<String> = there.sessions.iter().map(|s| s.id.clone()).collect();
        there.sync_sessions(&all.data("").unwrap(), "");
        there.own_ids();
        assert_eq!(there.sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), ids);
        assert_eq!(on_of(&there.sessions[1]), ids[0]);

        // Copied without its server: `on` stays as it was.
        let mut alone = Store::default();
        alone.sync_sessions(&Store { sessions: vec![all.sessions[1].clone()], ..Default::default() }, "");
        alone.own_ids();
        assert_eq!(on_of(&alone.sessions[0]), "a1");

        // An import brings sessions whose ids are taken here: the place follows its own server.
        let mut here = Store { sessions: vec![server("other", "a1")], ..Default::default() };
        here.merge(all.data("").unwrap());
        here.own_ids();
        let (srv, plc) = (&here.sessions[1], &here.sessions[2]);
        assert_eq!(srv.name, "web");
        assert_eq!(on_of(plc), srv.id);
        assert_ne!(srv.id, "a1");
    }

    /// An import whose server is skipped (a session of that folder and name is here already) brings
    /// its places and pins to the one that is here, as a workspace sync does.
    #[test]
    fn an_import_that_skips_a_server_points_at_the_one_here() {
        let mut pin = place(Engine::Docker, "a1");
        if let Kind::Containers { pin: p, .. } = &mut pin {
            *p = Some(Pin { name: "api".into(), container: String::new(), open: PinOpen::Shell });
        }
        let incoming = Store { sessions: vec![server("web", "a1"), Session { id: "c1".into(), ..Session::new("api", "", pin) }], ..Default::default() };
        let mut here = Store { sessions: vec![server("web", "z9")], ..Default::default() };
        here.merge(incoming);
        here.own_ids();
        assert_eq!(here.sessions.len(), 2, "the server is not added twice");
        assert_eq!(on_of(&here.sessions[1]), here.sessions[0].id, "the pin stands on the server that is here");
    }

    #[test]
    fn an_ftp_place_is_its_host_and_port_whatever_the_encryption() {
        let ftp = |host: &str, port, tls| Kind::Files {
            how: FilesHow::Ftp,
            target: Endpoint { host: host.into(), port, ..Default::default() },
            jump: None,
            endpoint: String::new(),
            region: String::new(),
            bucket: String::new(),
            path_style: false,
            tls,
            start: String::new(),
            local: Portable::default(),
        };
        for tls in [FtpTls::Explicit, FtpTls::Implicit, FtpTls::None] {
            assert_eq!(ftp("ftp.example", 21, tls).files_place(), Some(("ftp.example".to_string(), 21)));
        }
        assert_eq!(ftp("ftp.example", 990, FtpTls::Implicit).files_place(), Some(("ftp.example".to_string(), 990)));
    }

    #[test]
    fn files_places() {
        let s3 = |endpoint: &str, region: &str, bucket: &str, path_style| Kind::Files {
            how: FilesHow::S3,
            target: Endpoint::default(),
            jump: None,
            endpoint: endpoint.into(),
            region: region.into(),
            bucket: bucket.into(),
            path_style,
            tls: FtpTls::Explicit,
            start: String::new(),
            local: Portable::default(),
        };
        // One bucket is one place, in either style, with the region as written or none.
        let aws = Some(("b@s3.amazonaws.com".to_string(), 443));
        assert_eq!(s3("", "eu-west-1", "b", false).files_place(), aws);
        assert_eq!(s3("", "", "b", true).files_place(), aws);
        assert_eq!(s3("https://s3.amazonaws.com", "", "b", true).files_place(), aws);
        assert_eq!(s3("", "", "", false).files_place(), Some(("s3.amazonaws.com".into(), 443)));
        assert_eq!(s3("http://minio:9000", "", "b", true).files_place(), Some(("b@minio".into(), 9000)));
        assert_eq!(s3("http://minio:9000", "", "b", false).files_place(), Some(("b@minio".into(), 9000)));
        assert_eq!(s3("minio.lan", "", "b", false).files_place(), Some(("b@minio.lan".into(), 443)));
        assert_eq!(s3("http://[::1]:3900", "", "b", true).files_place(), Some(("b@[::1]".into(), 3900)));
        assert_eq!(s3("", "", "my.bucket", false).files_place(), Some(("my.bucket@s3.amazonaws.com".into(), 443)));
        assert_eq!(s3("https://not a host", "", "b", true).files_place(), None);
        assert_eq!(Kind::Telnet { host: "h".into(), port: 23 }.files_place(), None);
    }

    #[test]
    fn subtree_and_merge() {
        let s = |name: &str, folder: &str| Session::new(name, folder, Kind::Shell { program: Default::default(), dir: Default::default() });
        let mut store = Store {
            sessions: vec![s("a", "Prod"), s("b", "Prod/DB"), s("c", "Production")],
            tunnels: vec![],
            folders: vec![Folder { path: "Prod".into(), tags: vec!["eu".into()], ..Default::default() }],
            ..Default::default()
        };
        let sub = store.pick(&[], &["Prod".into()]);
        store.sessions[2].id = "c1".into();
        assert_eq!(store.pick(&["c1".into()], &["Prod/DB".into()]).sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(sub.sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let mut incoming = sub.clone();
        incoming.sessions.push(s("d", "Prod"));
        incoming.folders[0].tags.push("critical".into());
        assert_eq!(store.merge(incoming.clone()), (1, 0));
        assert_eq!(store.folders[0].tags, ["eu", "critical"]);
        // Two of one name in the file (a server's RDP and its SSH) both come; again, neither does.
        incoming.sessions = vec![s("twin", "Prod"), s("twin", "Prod")];
        assert_eq!(store.merge(incoming.clone()), (2, 0));
        assert_eq!(store.merge(incoming), (0, 0));
    }

    /// The rule for assistants: left out while it's the default; a value this version doesn't know
    /// (a newer version's, synced or imported) is the strictest, and the session still loads.
    #[test]
    fn unknown_agent_rules_are_strict() {
        let mut store = Store { sessions: vec![Session::new("a", "", Kind::Telnet { host: "a".into(), port: 23 })], ..Default::default() };
        let text = toml::to_string(&store).unwrap();
        assert!(!text.contains("agent_rule"), "{text}");
        store.sessions[0].agent_rule = AgentRule::Ask;
        let text = toml::to_string(&store).unwrap();
        let back = |text: &str| toml::from_str::<Store>(text).unwrap().sessions[0].agent_rule;
        assert_eq!(back(&text), AgentRule::Ask);
        for (odd, rule) in [("\"later\"", AgentRule::Read), ("3", AgentRule::Read), ("[\"allow\"]", AgentRule::Read), ("\"Allow\"", AgentRule::Read), ("\"allow\"", AgentRule::Allow), ("\"\"", AgentRule::Default)] {
            assert_eq!(back(&text.replace("\"ask\"", odd)), rule, "{odd}");
        }
        assert!(AgentRule::Allow < AgentRule::Default && AgentRule::Default < AgentRule::Ask && AgentRule::Ask < AgentRule::Read);
        // In Settings, "Default" has nothing to fall back on.
        let mut s: crate::Settings = toml::from_str("agent_rule = \"\"").unwrap();
        s.sanitize();
        assert_eq!(s.agent_rule, AgentRule::Read);
        assert_eq!(toml::from_str::<crate::Settings>("").unwrap().agent_rule, AgentRule::Ask, "settings from before it");
    }

    /// Two computers that do the same sync of the same workspace end with the same ids for what came new: sync (sync.rs)
    /// would see twins otherwise, a session each side made.
    #[test]
    fn a_workspace_sync_gives_the_same_new_ids_on_every_computer() {
        let s = |name: &str| Session { id: format!("src-{name}"), ..Session::new(name, "Prod", Kind::Telnet { host: name.into(), port: 23 }) };
        let src = Store { sessions: vec![s("a"), s("b")], ..Default::default() };
        let mut one = Store { sessions: vec![Session { id: "mine".into(), ..Session::new("b", "Prod", Kind::Telnet { host: "b".into(), port: 23 }) }], ..Default::default() };
        let mut two = one.clone();
        one.sync_sessions(&src, "Work");
        two.sync_sessions(&src, "Work");
        let ids = |st: &Store| st.sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&one), ids(&two));
        assert_eq!(one.sessions[0].id, "mine", "what was here keeps its id");
        assert_ne!(one.sessions[0].id, one.sessions[1].id);
        let mut other = Store { sessions: vec![one.sessions[0].clone()], ..Default::default() };
        other.sync_sessions(&src, "Else");
        assert_ne!(other.sessions[1].id, one.sessions[1].id, "another workspace, another id");
        let before = ids(&one);
        one.sync_sessions(&src, "Work");
        assert_eq!(ids(&one), before, "synced again, the same");
    }

    /// Bringing another workspace's sessions in never loosens a rule, and a clone keeps them.
    #[test]
    fn workspace_syncs_keep_the_stricter_rule() {
        use AgentRule::{Allow, Ask, Read};
        const SAME: AgentRule = AgentRule::Default;
        let s = |name: &str, rule| Session { agent_rule: rule, ..Session::new(name, "", Kind::Telnet { host: name.into(), port: 23 }) };
        for (here, there, after) in [(Read, Allow, Read), (Ask, SAME, Ask), (SAME, Read, Read), (Allow, SAME, SAME), (SAME, Allow, SAME), (Allow, Allow, Allow)] {
            let mut to = Store { sessions: vec![s("a", here)], ..Default::default() };
            to.sync_sessions(&Store { sessions: vec![s("a", there), s("new", Ask)], ..Default::default() }, "");
            assert_eq!((to.sessions[0].agent_rule, to.sessions[1].agent_rule), (after, Ask), "{here:?} with {there:?}");
        }
        assert_eq!(Store { sessions: vec![s("a", Read)], ..Default::default() }.data("").unwrap().sessions[0].agent_rule, Read);
    }

    /// Each workspace comes out on its own and goes back where it was; the file keeps them all.
    /// Workspaces, sessions and folders have ids of their own: kept once given (through a split,
    /// a join and a sync), new for a copy, never shared between two of them.
    #[test]
    fn everything_has_its_own_id() {
        let s = |name: &str| Session::new(name, "Prod", Kind::Shell { program: Default::default(), dir: Default::default() });
        let mut all = Store { sessions: vec![s("a"), s("a")], folders: vec![Folder { path: "Prod".into(), ..Default::default() }], ..Default::default() };
        all.workspaces.push(Workspace { name: "Work".into(), data: Store { sessions: vec![s("a")], ..Default::default() } });
        // Two computers holding the same store from before there were ids give the same ones, so
        // sync sees no change on either that the other didn't make.
        let mut other = all.clone();
        assert!(all.own_ids());
        other.own_ids();
        assert_eq!(toml::to_string(&all).unwrap(), toml::to_string(&other).unwrap());
        let ids = |st: &Store| -> Vec<String> {
            let of = |d: &Store| [d.id.clone()].into_iter().chain(d.sessions.iter().map(|s| s.id.clone())).chain(d.folders.iter().map(|f| f.id.clone())).collect::<Vec<_>>();
            of(st).into_iter().chain(st.workspaces.iter().flat_map(|w| of(&w.data))).collect()
        };
        let first = ids(&all);
        assert_eq!(first.len(), 6);
        assert!(first.iter().all(|i| i.len() == 32), "{first:?}");
        assert_eq!(first.iter().collect::<std::collections::HashSet<_>>().len(), 6, "two sessions of one name are still two");
        assert!(!all.own_ids(), "given once");
        assert_eq!(ids(&all), first);

        // In and out of use, a workspace keeps its id.
        let (work, rest) = all.clone().split("Work");
        assert_eq!(work.id, first[4]);
        assert_eq!(ids(&rest.join("Work", &work)), first);

        // A clone is a copy: new ids for it, the original's stay.
        let copy = all.workspaces[0].data.clone();
        all.workspaces.push(Workspace { name: "Work (clone)".into(), data: copy });
        assert!(all.own_ids());
        assert_eq!(ids(&all)[..6], first[..]);
        assert_eq!(ids(&all).iter().collect::<std::collections::HashSet<_>>().len(), 8);

        // Sync updates what's there under its own id, and what's new gets one of its own.
        let src = Store { sessions: all.sessions.clone(), ..Default::default() };
        let was = all.workspaces[0].data.sessions[0].id.clone();
        all.workspaces[0].data.sessions[0].folder = "Prod".into();
        all.workspaces[0].data.sync_sessions(&src, "Work");
        all.own_ids();
        assert_eq!(all.workspaces[0].data.sessions[0].id, was);
        assert_eq!(ids(&all)[..4], first[..4], "the source keeps its ids");
    }

    #[test]
    fn workspaces_split_and_join() {
        let s = |name: &str| Session::new(name, "", Kind::Shell { program: Default::default(), dir: Default::default() });
        let names = |st: &Store| st.sessions.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        let mut all = Store { sessions: vec![s("home")], agent_prompt: "home rules".into(), ..Default::default() };
        all.workspaces.push(Workspace { name: "Work".into(), data: Store { sessions: vec![s("job")], agent_prompt: "work rules".into(), ..Default::default() } });

        let (work, rest) = all.clone().split("Work");
        assert_eq!((names(&work), names(&rest)), (vec!["job".to_string()], vec!["home".to_string()]));
        assert_eq!((work.agent_prompt.as_str(), rest.agent_prompt.as_str()), ("work rules", "home rules"), "each workspace keeps its own agent prompt");
        assert!(rest.workspaces[0].data.sessions.is_empty(), "the workspace's place is empty while it's out");
        let mut work = work;
        work.sessions.push(s("job2"));
        let back = rest.join("Work", &work);
        assert_eq!(names(&back.workspaces[0].data), ["job", "job2"]);
        assert_eq!(names(&back), ["home"]);

        let (home, rest) = back.clone().split("");
        assert_eq!((names(&home), names(&rest), rest.workspaces.len()), (vec!["home".to_string()], vec![], 1));
        let text = toml::to_string_pretty(&rest.join("", &home)).unwrap();
        let again: Store = toml::from_str(&text).unwrap();
        assert_eq!((names(&again), names(&again.workspaces[0].data)), (vec!["home".to_string()], vec!["job".to_string(), "job2".to_string()]));
        // A name not there yet makes the workspace.
        assert_eq!(rest.join("New", &Store::default()).workspaces.len(), 2);
    }

    /// Shared logins, tunnels, snippets and layouts are every workspace's: each workspace comes
    /// out with them and its changes to them go to the top.
    #[test]
    fn workspaces_keep_only_sessions_apart() {
        let s = |name: &str| Session::new(name, "", Kind::Shell { program: Default::default(), dir: Default::default() });
        let mut all = Store {
            sessions: vec![s("home")],
            credentials: vec![Credential { id: "c1".into(), name: "c1".into(), ..Default::default() }],
            snippets: vec![Snippet { name: "ls".into(), text: "ls".into(), run: true }],
            ..Default::default()
        };
        all.workspaces.push(Workspace { name: "Work".into(), data: Store { sessions: vec![s("job")], ..Default::default() } });

        let (mut work, rest) = all.split("Work");
        assert_eq!((work.sessions[0].name.as_str(), work.credentials.len(), work.snippets.len()), ("job", 1, 1));
        work.snippets.clear();
        let back = rest.join("Work", &work);
        assert!(back.snippets.is_empty() && back.workspaces[0].data.snippets.is_empty(), "a change in any workspace is everyone's");
        let (home, _) = back.split("");
        assert_eq!((home.sessions[0].name.as_str(), home.credentials.len()), ("home", 1), "the default workspace has them too");
    }

    /// Moving to another workspace takes the picked sessions and whole folders; what's there
    /// already stays, and shared logins (every workspace's) stay where they are.
    #[test]
    fn moving_between_workspaces() {
        let s = |name: &str, folder: &str, credential: &str| {
            Session::new(name, folder, Kind::Vnc { host: "h".into(), port: 5900, user: String::new(), credential: credential.into(), view_only: false, tls: false, jpeg: false })
        };
        let names = |st: &Store| st.sessions.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        let login = |id: &str| Credential { id: id.into(), name: id.into(), ..Default::default() };
        let mut here = Store {
            sessions: vec![s("a", "", "c1"), s("b", "Prod", ""), s("c", "Prod/Web", "c2"), s("d", "Production", ""), s("e", "", "c1")],
            folders: vec![Folder { path: "Prod/Web".into(), color: "#ff0000".into(), ..Default::default() }],
            credentials: vec![login("c1"), login("c2"), login("c3")],
            ..Default::default()
        };
        let moved = here.take_out(&[0], &["Prod".into()]);
        assert_eq!((names(&moved), names(&here)), (["a", "b", "c"].map(String::from).to_vec(), ["d", "e"].map(String::from).to_vec()));
        assert_eq!(moved.folders.len(), 1);
        assert!(here.folders.is_empty() && here.credentials.len() == 3 && moved.credentials.is_empty());
        let mut there = Store { sessions: vec![s("a", "", "")], ..Default::default() };
        there.put_in(moved);
        assert_eq!((names(&there).len(), there.folders[0].color.as_str()), (4, "#ff0000"));
    }

    /// What a folder export file carries survives the trip: encrypt, decrypt, parse, merge.
    #[test]
    fn folder_export_round_trip() {
        let mut src = Store::default();
        src.sessions.push(Session::new(
            "db",
            "Prod/DB",
            Kind::Ssh(Ssh { target: Endpoint { host: "192.0.2.15".into(), ..Default::default() }, ..Default::default() }),
        ));
        src.folders.push(Folder { path: "Prod".into(), tags: vec!["eu".into()], ..Default::default() });
        let file =
            crate::vault::export_seal("pw", toml::to_string_pretty(&src.pick(&[], &["Prod".into()])).unwrap().as_bytes()).unwrap();
        let back: Store =
            toml::from_str(std::str::from_utf8(&crate::vault::export_open("pw", &file).unwrap()).unwrap()).unwrap();
        let mut dst = Store::default();
        assert_eq!(dst.merge(back), (1, 0));
        assert_eq!(dst.sessions[0].folder, "Prod/DB");
        assert_eq!(dst.folders, src.folders);

        // The shared logins the picked sessions use travel too, and no others.
        src.credentials =
            ["c1", "c2"].map(|id| Credential { id: id.into(), name: id.into(), ..Default::default() }).into();
        let Kind::Ssh(ssh) = &mut src.sessions[0].kind else { unreachable!() };
        ssh.target.credential = "c1".into();
        let mut part = src.pick(&[], &["Prod".into()]);
        part.sanitize();
        assert_eq!(part.credentials.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c1"]);
        let Kind::Ssh(ssh) = &part.sessions[0].kind else { unreachable!() };
        assert_eq!(ssh.target.credential, "c1");
    }

    #[test]
    fn moving_a_folder_takes_everything_inside_and_merges() {
        let s = |name: &str, folder: &str| Session::new(name, folder, Kind::Shell { program: Default::default(), dir: Default::default() });
        let mut store = Store {
            sessions: vec![s("a", "Prod"), s("b", "Prod/Web"), s("c", "Production"), s("d", "Lab")],
            folders: vec![
                Folder { path: "Prod".into(), tags: vec!["eu".into()], ..Default::default() },
                Folder { path: "Prod/Web".into(), color: "#ff0000".into(), ..Default::default() },
                Folder { path: "Lab".into(), tags: vec!["test".into()], icon: "server".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        store.move_folder("Prod", "Lab");
        let folders: Vec<&str> = store.sessions.iter().map(|s| s.folder.as_str()).collect();
        assert_eq!(folders, ["Lab", "Lab/Web", "Production", "Lab"], "a name that only starts the same stays");
        assert_eq!(store.folders.len(), 2);
        assert_eq!(store.folders[0].path, "Lab");
        assert_eq!((store.folders[0].tags.clone(), store.folders[0].icon.as_str()), (vec!["eu".to_string(), "test".to_string()], "server"));
        assert_eq!((store.folders[1].path.as_str(), store.folders[1].color.as_str()), ("Lab/Web", "#ff0000"));
    }

}
