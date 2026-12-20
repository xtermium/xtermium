//! Sessions, folders and tunnels (`sessions.xtm`), trusted server keys (`known.xtm`), and the
//! encrypted storage they and the settings live in.

use crate::vault::{self, Key};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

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

/// Moves each of `from` into `to` (`Store::hoist`): left out when the same is there, kept as
/// "<name> (<ws>)" when one of its name differs.
fn hoist_named<T: Serialize>(to: &mut Vec<T>, from: Vec<T>, ws: &str, name: fn(&mut T) -> &mut String) {
    for mut x in from {
        let n = name(&mut x).clone();
        let there = to.iter_mut().position(|e| *name(e) == n).map(|i| serde_json::to_value(&to[i]).ok());
        match there {
            Some(v) if v == serde_json::to_value(&x).ok() => {}
            Some(_) => {
                *name(&mut x) = format!("{n} ({ws})");
                to.push(x);
            }
            None => to.push(x),
        }
    }
}

/// A saved layout: its pane arrangement (ui/App.svelte `Layout`: single, columns, rows, grid,
/// tiles), the sessions on screen in tab-strip order with the pane each was in and the name its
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
    pub password: String,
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
    pub password: String,
    /// Private key path. Empty = agent / default keys / password.
    #[serde(default)]
    pub key: Portable,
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

    /// Empty on this computer (another system's value may still be set).
    pub fn is_empty(&self) -> bool {
        self.here().is_empty()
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
fn portable_unset(p: &Portable) -> bool {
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
        password: Option<String>,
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
        #[serde(default)]
        env: String,
        /// A past conversation to go on with, by the tool's id for it (the session history panel,
        /// `agent_history`). Only a tab's session carries one; a saved session never (clean.rs).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        resume: String,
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
        /// A shared login's id: its password is used.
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
/// Tools whose sessions were once built in (OpenCode, GitHub Copilot, Cursor's CLI); a saved one
/// becomes a custom command with the same flags (clean.rs), so it still opens.
pub const AGENTS_GONE: &[&str] = &["opencode", "copilot", "cursor"];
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
        v.extend(args.split_whitespace().map(String::from));
        v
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
    pub password: Option<String>,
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

/// The data folder, which holds everything xtermium keeps: `XTERMIUM_HOME` (portable installs),
/// or `~/.xtermium`. What older versions kept in the OS config folder moves there on first use.
pub fn dir() -> PathBuf {
    if cfg!(test) {
        // Tests never touch the real data folder, not even where XTERMIUM_HOME names it (the Scoop
        // install sets it for the user); ssh.rs `test_home` uses this one too.
        return std::env::temp_dir().join(format!("xtermium-test-{}", std::process::id()));
    }
    if let Some(d) = std::env::var_os("XTERMIUM_HOME") {
        return d.into();
    }
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = directories::BaseDirs::new().map_or_else(|| PathBuf::from(".xtermium"), |d| d.home_dir().join(".xtermium"));
        match directories::ProjectDirs::from("", "", "xtermium") {
            Some(old) => moved(old.config_dir(), home),
            None => home,
        }
    })
    .clone()
}

/// `new`, with the data in `old` moved there (and its key's keychain entry, named after the
/// folder) when only `old` has any. `old` while it can't move, to try again at the next start:
/// while an older xtermium runs on it (it holds instance.rs's lock) or a browser holds its files.
/// ponytail: a move to another drive (a roaming AppData on a server) fails every time and the
/// data stays where it was; copy and delete if that comes up.
fn moved(old: &Path, new: PathBuf) -> PathBuf {
    if new.exists() || !old.exists() {
        return new;
    }
    let running = File::options().write(true).open(old.join("instance.lock")).is_ok_and(|f| f.try_lock().is_err());
    let key = keychain_of(old).and_then(|e| e.get_password().ok());
    if running || std::fs::rename(old, &new).is_err() {
        return old.to_path_buf();
    }
    if let (Some(k), Some(e)) = (key, keychain_of(&new))
        && e.set_password(&k).is_ok()
    {
        let _ = keychain_of(old).map(|e| e.delete_credential());
    }
    // `%APPDATA%\xtermium`, left empty (elsewhere the parent is a shared folder like ~/.config).
    #[cfg(windows)]
    let _ = old.parent().map(std::fs::remove_dir);
    new
}

/// Makes the data folder, for this user alone (Unix mode 700): besides the encrypted files it
/// holds plain ones, website profiles' cookies, terminal logs, browser data, which a shared
/// computer's other users could otherwise read. Called at start (instance.rs `claim`).
pub fn private(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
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
        let dir = dir().join("temp").join(std::process::id().to_string());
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
/// a recovery passphrase can bring it back on another device or after a reinstall.
static KEY: Mutex<Option<Key>> = Mutex::new(None);

/// Encrypted files: `<name>.xtm` in the config dir.
const FILES: [&str; 11] = ["sessions", "settings", "known", "tabs", "sync", "logins", "background", "automation-cert", "lock", "reach", "agent-log"];

/// Every encrypted file there can be: `FILES`, and the workspaces' own backgrounds
/// (`background-<workspace id>`, `Settings::background_of`).
fn files() -> Vec<String> {
    let own = std::fs::read_dir(dir()).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().strip_suffix(".xtm")?.to_string();
        let id = name.strip_prefix("background-")?;
        (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(name)
    });
    FILES.iter().map(|f| f.to_string()).chain(own).collect()
}
const RECOVERY: &str = "recovery.key";

pub enum KeyState {
    Ready,
    /// Files are encrypted but the key isn't in the keychain: unlock with the recovery passphrase.
    Locked {
        recoverable: bool,
    },
}

/// One keychain entry per data folder, so portable installs (`XTERMIUM_HOME`) keep their own key.
fn keychain() -> Option<keyring::Entry> {
    keychain_of(&dir())
}

fn keychain_of(dir: &Path) -> Option<keyring::Entry> {
    use sha2::{Digest, Sha256};
    let id = vault::hex(&Sha256::digest(dir.to_string_lossy().as_bytes())[..8]);
    keyring::Entry::new("xtermium", &format!("data-key-{id}")).ok()
}

fn path(name: &str) -> PathBuf {
    dir().join(format!("{name}.xtm"))
}

pub fn set_key(k: Key) {
    *KEY.lock().unwrap() = Some(k);
}

pub fn key() -> Result<Key> {
    KEY.lock().unwrap().ok_or_else(|| anyhow::anyhow!("sessions are locked"))
}

/// Loads the key from the keychain, or makes one on first run. Returns a note for the user when
/// the keychain can't hold it.
pub fn init_key() -> (KeyState, String) {
    if let Some(k) = keychain().and_then(|e| e.get_password().ok()).and_then(|h| vault::unhex(&h).ok())
        && let Ok(k) = Key::try_from(k)
    {
        set_key(k);
        return (KeyState::Ready, String::new());
    }
    if files().iter().any(|f| path(f).exists()) {
        return (KeyState::Locked { recoverable: has_recovery() }, String::new());
    }
    let k = vault::random::<32>();
    set_key(k);
    match keychain().map(|e| e.set_password(&vault::hex(&k))) {
        Some(Ok(())) => (KeyState::Ready, String::new()),
        _ => (
            KeyState::Ready,
            "The OS keychain isn't available. Set a recovery passphrase in Settings > Security: you'll need it to open your sessions next time.".into(),
        ),
    }
}

pub fn has_recovery() -> bool {
    dir().join(RECOVERY).exists()
}

/// Brings the key back from the recovery passphrase and puts it in the keychain.
pub fn unlock(passphrase: &str) -> Result<()> {
    let r: vault::Recovery = toml::from_str(&std::fs::read_to_string(dir().join(RECOVERY))?)?;
    let k = vault::unwrap(passphrase, &r)?;
    set_key(k);
    if let Some(e) = keychain() {
        let _ = e.set_password(&vault::hex(&k));
    }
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
    write_plain(&dir().join(RECOVERY), text.as_bytes())
}

/// Makes `new` the data key, encrypting every stored file again under it (joining a synced
/// account, whose key the other devices use).
///
/// ponytail: files are rewritten one by one; a crash halfway leaves some under each key, and
/// the recovery passphrase only opens the new ones. Write them all aside first if that matters.
pub fn rekey(new: Key) -> Result<()> {
    let old = key()?;
    let mut plain = vec![];
    for f in files().into_iter().filter(|f| path(f).exists()) {
        let text = vault::open(&old, &f, &std::fs::read(path(&f))?)?;
        plain.push((f, text));
    }
    set_key(new);
    for (f, p) in plain {
        write_plain(&path(&f), &vault::seal(&new, &f, &p))?;
    }
    crate::snapshot::rekey(&old, &new)?;
    if let Some(e) = keychain() {
        let _ = e.set_password(&vault::hex(&new));
    }
    Ok(())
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
    let r = vault::wrap(passphrase, &key()?)?;
    write_plain(&dir().join(RECOVERY), toml::to_string_pretty(&r)?.as_bytes())
}

/// Locked with no way back: set the unreadable files aside and start over with a new key.
pub fn start_over() -> Result<()> {
    for f in files() {
        if path(&f).exists() {
            std::fs::rename(path(&f), dir().join(format!("{f}.xtm.unreadable")))?;
        }
    }
    let _ = std::fs::remove_file(dir().join(RECOVERY));
    let k = vault::random::<32>();
    set_key(k);
    if let Some(e) = keychain() {
        let _ = e.set_password(&vault::hex(&k));
    }
    Ok(())
}

pub fn write_plain(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    // Write-then-rename so a crash never leaves a truncated file. On disk before the rename: after
    // a power cut the file system may otherwise keep the rename but not the data, an empty file.
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut f, data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Takes `<name>.xtm` away (a workspace's own background, once it shows nothing).
pub fn remove(name: &str) {
    let _ = std::fs::remove_file(path(name));
}

pub fn write(name: &str, text: &str) -> Result<()> {
    write_plain(&path(name), &vault::seal(&key()?, name, text.as_bytes()))
}

/// The decrypted contents of `<name>.xtm`. On first run after an upgrade, the old plain-text
/// files are read instead, encrypted, checked, and removed.
pub fn read(name: &str, plain: &[&str], convert: impl FnOnce(Vec<String>) -> Result<String>) -> Result<String> {
    if path(name).exists() {
        let data = std::fs::read(path(name))?;
        return Ok(String::from_utf8(vault::open(&key()?, name, &data)?)?);
    }
    let old: Vec<PathBuf> = plain.iter().map(|p| dir().join(p)).collect();
    if !old.iter().any(|p| p.exists()) {
        return Ok(String::new());
    }
    let text = convert(old.iter().map(|p| std::fs::read_to_string(p).unwrap_or_default()).collect())?;
    write(name, &text)?;
    let back = vault::open(&key()?, name, &std::fs::read(path(name))?)?;
    if back != text.as_bytes() {
        anyhow::bail!("could not verify the encrypted {name} file; plain-text copy kept");
    }
    for p in old.iter().filter(|p| p.exists()) {
        std::fs::remove_file(p)?;
    }
    Ok(text)
}

/// The decrypted contents of `<name>.xtm`, or None when there is no such file (sync sends only
/// the files that exist).
pub fn read_if(name: &str) -> Option<String> {
    path(name).exists().then(|| read(name, &[], |_| Ok(String::new())).ok()).flatten()
}

impl Store {
    pub fn load() -> Result<Self> {
        Ok(toml::from_str(&read("sessions", &["sessions.toml"], |t| Ok(t.concat()))?)?)
    }

    pub fn save(&self) -> Result<()> {
        write("sessions", &toml::to_string_pretty(self)?)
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
        for s in other.sessions {
            if !self.sessions.iter().any(|e| e.name == s.name && e.folder == s.folder) {
                self.sessions.push(s);
            }
        }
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
    pub fn resolve(&self, kind: &mut Kind) -> Option<String> {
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
            Kind::Rdp { user, credential, .. } => {
                let c = self.credential(credential)?;
                *user = c.user.clone();
                Some(c.password.clone()).filter(|p| !p.is_empty())
            }
            Kind::Vnc { credential, .. } => self.credential(credential).map(|c| c.password.clone()).filter(|p| !p.is_empty()),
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
        self.hoist();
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

    /// Workspaces keep only their sessions and folders apart. Shared logins, tunnels, snippets and
    /// layouts a workspace kept of its own (as each one did before) move to the top, for all: the
    /// same ones merge, and one differing from another of its name (a login: of its id) is kept
    /// beside it as "<name> (<workspace>)".
    fn hoist(&mut self) {
        for w in &mut self.workspaces {
            let d = &mut w.data;
            for mut c in std::mem::take(&mut d.credentials) {
                match self.credentials.iter().find(|e| e.id == c.id) {
                    Some(e) if *e == c => continue,
                    Some(_) => {
                        let id = (2..).map(|n| format!("{}{n}", c.id)).find(|id| !self.credentials.iter().any(|e| e.id == *id)).unwrap();
                        d.relogin(&c.id, &id);
                        (c.id, c.name) = (id, format!("{} ({})", c.name, w.name));
                    }
                    None => {}
                }
                self.credentials.push(c);
            }
            hoist_named(&mut self.tunnels, std::mem::take(&mut d.tunnels), &w.name, |t| &mut t.name);
            hoist_named(&mut self.snippets, std::mem::take(&mut d.snippets), &w.name, |s| &mut s.name);
            hoist_named(&mut self.layouts, std::mem::take(&mut d.layouts), &w.name, |l| &mut l.name);
        }
    }

    /// Sessions, tunnels and layouts using shared login `from` use `to` instead.
    fn relogin(&mut self, from: &str, to: &str) {
        let swap = |id: &mut String| {
            if id == from {
                *id = to.into();
            }
        };
        for s in self.sessions.iter_mut().chain(self.layouts.iter_mut().flat_map(|l| &mut l.panes)) {
            match &mut s.kind {
                Kind::Ssh(ssh) => {
                    swap(&mut ssh.target.credential);
                    if let Some(j) = &mut ssh.jump {
                        swap(&mut j.credential);
                    }
                }
                Kind::Rdp { credential, .. }
                | Kind::Vnc { credential, .. }
                | Kind::Browser { credential, .. }
                | Kind::Kvm { credential, .. }
                | Kind::Winrm { credential, .. } => swap(credential),
                _ => {}
            }
        }
        for t in &mut self.tunnels {
            swap(&mut t.ssh.credential);
        }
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
    pub fn sync_sessions(&mut self, from: &Store) {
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
        for s in &mut self.sessions {
            let key = (s.folder.clone(), s.name.clone());
            s.agent_rule = rules.get(&key).map_or(s.agent_rule, |r| s.agent_rule.max(*r));
            s.id = sessions.get(&key).cloned().unwrap_or_default();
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
        use sha2::{Digest, Sha256};
        let mut changed = false;
        let mut nth = std::collections::HashMap::<String, u32>::new();
        let mut own = |id: &mut String, what: String| {
            let ok = !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric());
            if ok && seen.insert(id.clone()) {
                return;
            }
            let n = nth.entry(what.clone()).or_default();
            *n += 1;
            let worked = named.map(|ws| vault::hex(&Sha256::digest(format!("xtermium id\0{ws}\0{what}\0{n}").as_bytes())[..16]));
            *id = worked.filter(|w| !seen.contains(w)).unwrap_or_else(|| vault::hex(&vault::random::<16>()));
            seen.insert(id.clone());
            changed = true;
        };
        own(&mut self.id, "workspace".into());
        self.sessions.iter_mut().for_each(|s| own(&mut s.id, format!("session\0{}\0{}", s.folder, s.name)));
        self.folders.iter_mut().for_each(|f| own(&mut f.id, format!("folder\0{}", f.path)));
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

    pub fn subtree(&self, folder: &str) -> Store {
        if folder.is_empty() {
            return self.clone();
        }
        let inside = |p: &str| p == folder || p.starts_with(&format!("{folder}/"));
        Store {
            sessions: self.sessions.iter().filter(|s| inside(&s.folder)).cloned().collect(),
            folders: self.folders.iter().filter(|f| inside(&f.path)).cloned().collect(),
            ..Default::default()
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
        t
    }

    pub fn load() -> Tabs {
        read("tabs", &[], |_| Ok(String::new())).ok().and_then(|t| toml::from_str::<Tabs>(&t).ok()).unwrap_or_default()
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
    /// Certificate authorities the person added for SSH servers: `algorithm base64` → the hosts
    /// each may vouch for, `*.example.com,!old.example.com` (certs.rs)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ca: BTreeMap<String, String>,
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

impl Known {
    fn load() -> Result<Self> {
        let text = read("known", &["known_hosts", "known_rdp"], |old| {
            Ok(toml::to_string(&Known::from_plain(&old[0], &old[1]))?)
        })?;
        Ok(toml::from_str(&text)?)
    }

    /// Old plain files: OpenSSH `known_hosts` lines (unhashed ones; hashed hosts are asked again)
    /// and `host:port sha256` lines.
    fn from_plain(known_hosts: &str, known_rdp: &str) -> Self {
        let mut k = Known::default();
        for line in known_hosts.lines() {
            let mut f = line.split_whitespace();
            let (Some(hosts), Some(algo), Some(b64)) = (f.next(), f.next(), f.next()) else { continue };
            for h in hosts.split(',').filter(|h| !h.starts_with('|')) {
                let id = match h.strip_prefix('[').and_then(|h| h.split_once("]:")) {
                    Some((host, port)) => format!("{host}:{port}"),
                    None => format!("{h}:22"),
                };
                k.ssh.insert(id, format!("{algo} {b64}"));
            }
        }
        for (id, fp) in known_rdp.lines().filter_map(|l| l.split_once(' ')) {
            k.rdp.insert(id.into(), fp.trim().into());
        }
        k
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
            write("known", &after)?;
        }
        Ok(r)
    }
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
    /// The workspace it was saved in, when each kept its own; read only to merge them (`one_each`).
    #[serde(default, skip_serializing)]
    pub workspace: String,
    /// What it opens: `user@host:port` (SSH), `rdp:user@host:port`, `vnc:host:port`.
    pub id: String,
    pub password: String,
}

/// Saved logins as one list for every workspace: of the ones each workspace kept (before), the
/// default workspace's wins, then the first.
fn one_each(mut list: Vec<Login>) -> Vec<Login> {
    list.sort_by_key(|x| !x.workspace.is_empty());
    let mut seen = std::collections::HashSet::new();
    list.retain(|x| seen.insert(x.id.clone()));
    list.iter_mut().for_each(|x| x.workspace.clear());
    list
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
        logins(|l| *l = one_each(list))?;
    }
    Ok(())
}

/// Replaces the saved logins with another device's `logins.xtm` text (sync), deletions included.
pub fn replace_logins(text: &str) -> Result<()> {
    let list = one_each(toml::from_str::<Logins>(text)?.list);
    logins(|l| *l = list)
}

/// Runs `f` on the saved logins (loaded on first use); saves if `f` changed them.
pub fn logins<R>(f: impl FnOnce(&mut Vec<Login>) -> R) -> Result<R> {
    let mut guard = LOGINS.lock().unwrap();
    let list = match guard.as_mut() {
        Some(l) => l,
        None => guard.insert(one_each(toml::from_str::<Logins>(&read("logins", &[], |_| Ok(String::new()))?)?.list)),
    };
    let before = list.clone();
    let r = f(list);
    if *list != before {
        write("logins", &toml::to_string(&Logins { list: list.clone() })?)?;
    }
    Ok(r)
}

/// The OS keychain entry a password was remembered in before `logins.xtm`.
fn keychain_login(id: &str) -> Option<keyring::Entry> {
    keyring::Entry::new("xtermium", id).ok()
}

/// The password saved for `id`. Ones still in the OS keychain (where they were kept before) move
/// over the first time they're used.
pub fn login(id: &str) -> Option<String> {
    let saved = logins(|l| l.iter().find(|x| x.id == id).map(|x| x.password.clone()));
    if let Ok(Some(p)) = saved {
        return Some(p);
    }
    let old = keychain_login(id)?;
    let p = old.get_password().ok()?;
    if remember(id, &p).is_ok() {
        let _ = old.delete_credential();
    }
    Some(p)
}

/// Saves a password, for every workspace.
pub fn remember(id: &str, password: &str) -> Result<()> {
    logins(|l| match l.iter_mut().find(|x| x.id == id) {
        Some(x) => x.password = password.into(),
        None => l.push(Login { id: id.into(), password: password.into(), ..Default::default() }),
    })
}

pub fn forget(id: &str) {
    let _ = logins(|l| l.retain(|x| x.id != id));
    if let Some(e) = keychain_login(id) {
        let _ = e.delete_credential();
    }
}


#[cfg(test)]
mod tests {
    use super::*;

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

    /// The data moves from the old folder once, and never over data already in the new one, nor
    /// while an older xtermium runs on it.
    #[test]
    fn data_moves_to_the_new_folder() {
        let base = std::env::temp_dir().join(format!("xtermium-move-test-{}", std::process::id()));
        let (old, new) = (base.join("old"), base.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("sessions.xtm"), "x").unwrap();
        let held = File::create(old.join("instance.lock")).unwrap();
        held.try_lock().unwrap();
        assert_eq!(moved(&old, new.clone()), old, "an older xtermium runs on it: it stays");
        drop(held);
        assert_eq!(moved(&old, new.clone()), new);
        assert!(new.join("sessions.xtm").exists() && !old.exists());
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(moved(&old, new.clone()), new, "the new folder has data: nothing moves");
        assert!(old.exists());
        let _ = std::fs::remove_dir_all(base);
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

    #[test]
    fn plain_known_hosts_convert() {
        let k = Known::from_plain(
            "[127.0.0.1]:2222 ssh-ed25519 AAAA1\nexample.com,192.0.2.11 ssh-rsa BBBB comment\n|1|hashed|= ssh-ed25519 CCCC\n",
            "win:3389 abcd\n",
        );
        assert_eq!(k.ssh["127.0.0.1:2222"], "ssh-ed25519 AAAA1");
        assert_eq!(k.ssh["example.com:22"], "ssh-rsa BBBB");
        assert_eq!(k.ssh["192.0.2.11:22"], "ssh-rsa BBBB");
        assert_eq!(k.ssh.len(), 3);
        assert_eq!(k.rdp["win:3389"], "abcd");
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
        assert_eq!((s.target.user.as_str(), s.target.password.as_deref()), ("admin", Some("s3cret")));
        // What's stored names the login, never its password.
        let text = toml::to_string(&Session::new("db1", "", kind.clone())).unwrap();
        assert!(text.contains("credential = \"c1\"") && !text.contains("s3cret"), "{text}");

        let mut rdp =
            Kind::Rdp { host: "w".into(), port: 3389, user: String::new(), quality: None, credential: "c1".into(), smb_login: None, no_shares: false, folder: String::new(), microphone: false, kdc: String::new(), rd_gateway: String::new() };
        assert_eq!(store.resolve(&mut rdp).as_deref(), Some("s3cret"));
        assert!(matches!(&rdp, Kind::Rdp { user, .. } if user == "admin"));
        let mut own = Kind::Vnc { host: "v".into(), port: 5900, credential: "gone".into(), view_only: false, tls: false, jpeg: false };
        assert_eq!(store.resolve(&mut own), None, "an unknown login changes nothing");
        assert!(store.gateway(&rdp).is_none());

        // A login's gateway: the jump host of SSH sessions without one, the way in for the rest.
        let gw = Gateway { host: "bastion".into(), port: 2222, user: "gw".into(), password: "pw".into(), key: Default::default() };
        store.credentials[0].gateway = Some(gw);
        let web = Kind::Browser { url: "https://pve:8006".into(), credential: "c1".into(), profile: String::new() };
        let e = store.gateway(&web).unwrap();
        assert_eq!((e.host.as_str(), e.port, e.user.as_str(), e.password.as_deref()), ("bastion", 2222, "gw", Some("pw")));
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

    #[test]
    fn subtree_and_merge() {
        let s = |name: &str, folder: &str| Session::new(name, folder, Kind::Shell { program: Default::default(), dir: Default::default() });
        let mut store = Store {
            sessions: vec![s("a", "Prod"), s("b", "Prod/DB"), s("c", "Production")],
            tunnels: vec![],
            folders: vec![Folder { path: "Prod".into(), tags: vec!["eu".into()], ..Default::default() }],
            ..Default::default()
        };
        let sub = store.subtree("Prod");
        assert_eq!(sub.sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let mut incoming = sub.clone();
        incoming.sessions.push(s("d", "Prod"));
        incoming.folders[0].tags.push("critical".into());
        assert_eq!(store.merge(incoming), (1, 0));
        assert_eq!(store.folders[0].tags, ["eu", "critical"]);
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

    /// Bringing another workspace's sessions in never loosens a rule, and a clone keeps them.
    #[test]
    fn workspace_syncs_keep_the_stricter_rule() {
        use AgentRule::{Allow, Ask, Read};
        const SAME: AgentRule = AgentRule::Default;
        let s = |name: &str, rule| Session { agent_rule: rule, ..Session::new(name, "", Kind::Telnet { host: name.into(), port: 23 }) };
        for (here, there, after) in [(Read, Allow, Read), (Ask, SAME, Ask), (SAME, Read, Read), (Allow, SAME, SAME), (SAME, Allow, SAME), (Allow, Allow, Allow)] {
            let mut to = Store { sessions: vec![s("a", here)], ..Default::default() };
            to.sync_sessions(&Store { sessions: vec![s("a", there), s("new", Ask)], ..Default::default() });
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
        all.workspaces[0].data.sync_sessions(&src);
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
    /// out with them and its changes to them go to the top. A workspace's own copies (from when
    /// each kept its own) move up: the same merge, a differing one is kept beside, renamed, and
    /// the workspace's sessions follow its new id.
    #[test]
    fn workspaces_keep_only_sessions_apart() {
        let s = |name: &str, credential: &str| Session::new(name, "", Kind::Vnc { host: "h".into(), port: 5900, credential: credential.into(), view_only: false, tls: false, jpeg: false });
        let login = |id: &str, user: &str| Credential { id: id.into(), name: id.into(), user: user.into(), ..Default::default() };
        let snippet = |name: &str, text: &str| Snippet { name: name.into(), text: text.into(), run: true };
        let mut all = Store { sessions: vec![s("home", "c1")], credentials: vec![login("c1", "root")], snippets: vec![snippet("ls", "ls")], ..Default::default() };
        let old = Store {
            sessions: vec![s("job", "c1"), s("db", "c2")],
            credentials: vec![login("c1", "admin"), login("c2", "dba")],
            snippets: vec![snippet("ls", "ls"), snippet("df", "df -h"), snippet("ls", "ls -la")],
            ..Default::default()
        };
        all.workspaces.push(Workspace { name: "Work".into(), data: old });

        let (mut work, rest) = all.split("Work");
        let ids: Vec<_> = work.credentials.iter().map(|c| (c.id.as_str(), c.name.as_str())).collect();
        assert_eq!(ids, [("c1", "c1"), ("c12", "c1 (Work)"), ("c2", "c2")]);
        let cred = |s: &Session| match &s.kind {
            Kind::Vnc { credential, .. } => credential.clone(),
            _ => unreachable!(),
        };
        assert_eq!((cred(&work.sessions[0]), cred(&work.sessions[1])), ("c12".into(), "c2".into()), "its sessions keep their own login");
        let snippets: Vec<_> = work.snippets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(snippets, ["ls", "df", "ls (Work)"]);
        assert!(rest.workspaces[0].data.credentials.is_empty() && rest.workspaces[0].data.snippets.is_empty());

        work.snippets.clear();
        let back = rest.join("Work", &work);
        assert!(back.snippets.is_empty() && back.workspaces[0].data.snippets.is_empty(), "a change in any workspace is everyone's");
        let (home, _) = back.split("");
        assert_eq!(home.credentials.len(), 3, "the default workspace has them too");
        assert_eq!(one_each(vec![
            Login { workspace: "Work".into(), id: "a".into(), password: "w".into() },
            Login { workspace: String::new(), id: "a".into(), password: "d".into() },
            Login { workspace: "Work".into(), id: "b".into(), password: "b".into() },
        ]), [Login { id: "a".into(), password: "d".into(), ..Default::default() }, Login { id: "b".into(), password: "b".into(), ..Default::default() }]);
    }


    /// Moving to another workspace takes the picked sessions and whole folders; what's there
    /// already stays, and shared logins (every workspace's) stay where they are.
    #[test]
    fn moving_between_workspaces() {
        let s = |name: &str, folder: &str, credential: &str| {
            Session::new(name, folder, Kind::Vnc { host: "h".into(), port: 5900, credential: credential.into(), view_only: false, tls: false, jpeg: false })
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
            crate::vault::export_seal("pw", toml::to_string_pretty(&src.subtree("Prod")).unwrap().as_bytes()).unwrap();
        let back: Store =
            toml::from_str(std::str::from_utf8(&crate::vault::export_open("pw", &file).unwrap()).unwrap()).unwrap();
        let mut dst = Store::default();
        assert_eq!(dst.merge(back), (1, 0));
        assert_eq!(dst.sessions[0].folder, "Prod/DB");
        assert_eq!(dst.folders, src.folders);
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
