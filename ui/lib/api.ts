// Types mirroring the Rust side (src/config.rs, src/settings.rs) and thin command wrappers.

import { type Address, addressLabel } from "./actions";
import { alphas } from "./backdrop";
import { invoke } from "@tauri-apps/api/core";
import type { TabGroup } from "./groups";
import type { Split } from "./split";
import { _, N_ } from "./i18n.svelte";

/** A program or path stored with a session or login (src/config.rs `Portable`): the same on every
 *  system, or one for each, since sessions sync between Windows, macOS and Linux computers. */
export type Portable = string | { windows: string; macos: string; linux: string };
export const SYSTEMS: [keyof Exclude<Portable, string>, string][] = [["windows", "Windows"], ["macos", "macOS"], ["linux", "Linux"]];
/** This computer's system as Rust names it (`std::env::consts::OS`); boot sets it (state.svelte.ts),
 *  here rather than read from `app` because state.svelte.ts imports this module. */
export const system = { os: "" };
/** This computer's value of a Portable; systems other than Windows and macOS read Linux's, as in Rust. */
export const here = (p: Portable): string => (typeof p === "string" ? p : (p[system.os as keyof typeof p] ?? p.linux ?? ""));

export type Endpoint = { host: string; port: number; user: string; key: Portable; credential?: string };
export type Rgb = [number, number, number];
export type Style = {
  font: string;
  font_size: number;
  term: string;
  fg: Rgb | null;
  bg: Rgb | null;
  cursor: Rgb | null;
  palette: Rgb[] | null;
};
export type Kind =
  /** `ciphers` empty, `keepalive` (seconds, 0 off) and `compression` null: Settings > Defaults. */
  | ({
      type: "ssh";
      jump: Endpoint | null;
      command: string;
      ciphers: string[];
      keepalive: number | null;
      compression: boolean | null;
      agent_forward: boolean;
      /** Don't ask this server for its CPU, memory and disk. */
      no_usage: boolean;
      /** The server's ports opened on this computer at every connect (src/ports.rs), written by the backend. */
      ports?: { to: string; local?: number }[];
      /** "Open these again next time" is off. */
      ports_off?: boolean;
    } & Endpoint)
  /** `dir`: the folder it starts in ("" or none: home), as "Open in xtermium" in File Explorer opens it. */
  | { type: "shell"; program: Portable; dir?: Portable }
  | { type: "serial"; port: string; baud: number }
  /** `quality`: 0 quality, 1 balanced, 2 speed (RDP_QUALITY); null = the global setting. */
  /** `smb_login`: the file panel logs in to the shares as the desktop's login; null = the global setting.
   *  `no_shares`: the file panel doesn't open the host's shared folders at all. */
  | { type: "rdp"; host: string; port: number; user: string; quality: number | null; credential?: string; smb_login?: boolean | null; no_shares?: boolean; /** A folder here the desktop gets as a drive. */ folder?: string; /** The desktop hears this computer's microphone. */ microphone?: boolean; /** The domain controller to sign in through with Kerberos; none: NTLM. */ kdc?: string; /** The RD Gateway the host is reached through. */ rd_gateway?: string }
  /** `credential`: a shared login whose SSH gateway carries the pages. */
  | { type: "browser"; url: string; credential?: string; /** Its own browser profile (src/web.rs), given when stored. */ profile?: string }
  | { type: "telnet"; host: string; port: number }
  /** PowerShell remoting: `https` 5986, `insecure` skips the certificate check; no `user`: the Windows login;
   *  `credential`: a shared login, whose user and password are used. */
  | { type: "winrm"; host: string; port: number; user: string; https: boolean; insecure: boolean; credential?: string }
  | { type: "vnc"; host: string; port: number; /** Who to sign in as where the server asks (a Mac, TLS with a user), and whose files the file panel shows. */ user?: string; credential?: string; /** Looking only: nothing typed, clicked or copied goes to the desktop. */ view_only?: boolean; /** Over TLS, the server known by its certificate (VeNCrypt X509). */ tls?: boolean; /** Busy areas may come as JPEG, for slow links. */ jpeg?: boolean }
  /** A BMC's console (`vendor` from KVM_VENDORS), signed in with the shared login. */
  | { type: "kvm"; vendor: string; host: string; port: number; credential?: string }
  /** An AI agent's command line in folder `dir` ("" = home): `tool` from AGENTS, run with the flags for `mode`
   *  (AGENT_MODES), `effort` (AGENT_EFFORTS) and `model` ("" = the tool's default) and then `args`; "custom": `args` is the command.
   *  `mcp_off` and `skills_off` name what stays off in the session, `mcp_known` and `skills_known` what there
   *  was to choose from then: one that came since is off too; `env` is its variables, one NAME=value a line;
   *  `resume` (a tab's session only) a past conversation to go on with, by the tool's id for it;
   *  `handoff` (likewise) the handoff note its first run starts from. */
  | { type: "agent"; tool: string; args: string; dir: Portable; mode: string; effort: string; /** Claude Code only: it plans a workflow of several agents for each substantial task. */ ultracode?: boolean; model: string; mcp_off: string[]; skills_off: string[]; mcp_known?: string[]; skills_known?: string[]; env: string; resume?: string; handoff?: string }
  /** A tab someone in your Terminal Co-op ring shares with you (App.svelte `openRemote`): `tab` is its
   *  number at the owner, `picture` a remote desktop rather than a terminal. Never stored or saved. */
  | { type: "coop"; tab: number; picture: boolean; /** An editor tab's text, to read (TextFile.svelte). */ file?: boolean; owner: string }
  /** A text file edited in a tab (TextFile.svelte): of this computer ("": the tab asks for it), or
   *  with `on` (a tab's only, never stored) a file on the server that tab's file panel is open on. */
  | { type: "file"; path: string; on?: number; /** The saved session whose server holds the file, by id; none: this computer. */ session?: string }
  /** A file manager: this computer beside a server reached over SFTP, S3 or FTP (src/config.rs `Kind::Files`). `host`, `port`,
   *  `user`, `key`, `jump` and `credential` are an SSH session's, for SFTP and FTP; S3's access key id is `user`. A password or
   *  secret key is never stored: a shared login (`credential`) or a prompt gives it. `endpoint` "" is AWS, `region` "" us-east-1;
   *  `tls` is FTP's; `start` the folder the right column opens in, `local` the left column's. */
  | ({ type: "files"; how: FilesHow; jump?: Endpoint | null; endpoint?: string; region?: string; bucket?: string; path_style?: boolean; tls?: FtpTls; start?: string; local?: Portable } & Endpoint)
  /** A place where containers run (src/config.rs `Kind::Containers`): `on` is "" for this computer, else a saved SSH session's id
   *  in the workspace in use. `context` is Docker's or Kubernetes's, "" the current one; `namespace` Kubernetes's, "" all of them;
   *  `program` "" the engine's own, `shell` "" tries bash, then sh. With a `pin`, one container opened as a session. */
  | { type: "containers"; engine: Engine; on?: string; context?: string; namespace?: string; program?: Portable; shell?: string; pin?: Pin | null };
/** What a Files session reaches its server by. */
export type FilesHow = "sftp" | "s3" | "ftp";
/** How an FTP connection is encrypted: TLS upgraded on the same port, TLS from the first byte, or none. */
export type FtpTls = "explicit" | "implicit" | "none";
/** A container pinned as a session, and what it opens (src/config.rs `Pin`). */
export type Pin = { name: string; container?: string; open?: "shell" | "logs" };
export type KindName = Kind["type"];
/** What a Containers session talks to. */
export type Engine = "docker" | "podman" | "kubernetes";
export const ENGINES: [Engine, string][] = [["docker", "Docker"], ["podman", "Podman"], ["kubernetes", "Kubernetes"]];
/** The program an engine runs when a session names none (src/config.rs `Engine`). */
export const ENGINE_PROGRAM: Record<Engine, string> = { docker: "docker", podman: "podman", kubernetes: "kubectl" };
/** Shown as a picture (Rdp.svelte), not a terminal. */
export const isDesktop = (k: Kind) => k.type === "rdp" || k.type === "vnc";
/** Terminal sessions: they get the terminal look and settings. */
export const broadcasts = (k: Kind) => ["ssh", "shell", "serial", "telnet", "winrm", "agent"].includes(k.type) || (k.type === "containers" && !!k.pin);
/** Sessions broadcast reaches: terminals, remote desktops and BMC consoles (src/broadcast.rs `joins`). */
export const joinsBroadcast = (k: Kind) => k.type !== "browser" && k.type !== "coop" && k.type !== "file" && k.type !== "files" && (k.type !== "containers" || !!k.pin);
/** BMC console vendors (src/config.rs `KVM_VENDORS`) and their names. */
export const KVM_VENDORS: [string, string][] = [
  ["supermicro", "Supermicro"],
  ["idrac", "Dell iDRAC"],
  ["ilo", "HPE iLO"],
  ["megarac", "AMI MegaRAC (ASUS, Gigabyte, ASRock Rack)"],
];
/** Agent tools (src/config.rs `AGENTS`) by the program that runs them, then "custom" for any other agent. */
export const AGENTS: [string, string][] = [
  ["claude", "Claude Code"],
  ["codex", "Codex"],
  ["omp", "omp (Oh My Pi)"],
  ["custom", N_("Custom command")],
];
/** How much an agent asks (src/config.rs `AGENT_MODES`); "" leaves the tool's default. */
export const AGENT_MODES: [string, string][] = [
  ["ask", N_("Ask before edits and commands")],
  ["edit", N_("Edit freely, ask before commands")],
  ["auto", N_("Run everything without asking")],
];
/** Reasoning effort (`AGENT_EFFORTS`), for the tools that take it. */
export const AGENT_EFFORTS = ["low", "medium", "high", "xhigh", "max"];
export const EFFORT_TOOLS = ["claude", "codex", "omp"];
/** The agent tools whose sessions can turn MCP servers off (src/agent_mcp.rs `TOOLS`); omp has no way to for one run. */
export const MCP_TOOLS = ["claude", "codex"];
/** The agent tools whose sessions can turn skills off (src/agent_mcp.rs `SKILL_TOOLS`). */
export const SKILL_TOOLS = ["claude", "codex", "omp"];
/** `color`: `#rrggbb` or "" (folder's, else the kind's). `icon`: a built-in icon name, a `data:` image, or "". */
export type Session = { /** Its own id (src/config.rs `Store::ids`): the same through a rename or a move. */ id: string; name: string; folder: string; kind: Kind; style: Style; color: string; icon: string; /** A built-in icon doesn't move on hover. */ still?: boolean; notes: string; /** What assistants and scripts may do with it (AGENT_RULES); none: Settings › MCP says. */ agent_rule?: AgentRule; /** How its file panel reaches files: none its kind's own way (SFTP for SSH and VNC, SMB for RDP), or no file transfer at all. */ files?: "" | "sftp" | "smb" | "off"; /** Whether its terminal's output is saved to a file: none as Settings › Terminal says. */ log?: "" | "on" | "off"; /** Its log's own file, with {date}, {time}, {session}, {host} and {folder}; none: the one Settings › Terminal names. */ log_path?: string; /** When it was made or last changed, in ms since 1970 (the backend stamps it on save). */ modified?: number };
/** What AI assistants and scripts may do (src/config.rs `AgentRule`); "" on a session: the default in Settings › MCP. */
export type AgentRule = "" | "read" | "ask" | "allow";
export const AGENT_RULES: [AgentRule, string][] = [["allow", N_("Allow")], ["ask", N_("Ask first")], ["read", N_("Read only")]];
/** An assistant waiting for a yes (src/agent_guard.rs `Question`). `what`: all it would do, with what doesn't show
 *  written out; `tab`: it can be allowed for the tab; `until`: when it counts as denied, in ms since 1970. */
export type AgentQuestion = { id: number; who: string; tool: string; targets: { name: string; host: string }[]; what: string; tab: boolean; /** The yes holds for this once and nothing longer is offered (stopping or restarting a container). */ once: boolean; until: number };
/** `same` and `always` hold from now on: for exactly that call, or anything that tool does there. */
export type AgentAnswer = "once" | "tab" | "same" | "always" | "deny";
/** A call that was always allowed (src/agent_guard.rs `Grant`). `exactly`: the fingerprint of the one call, "" for any. */
export type AgentGrant = { id: string; tool: string; name: string; host: string; exactly: string; what: string; who: string; at: number };
/** What a tool that acts does, for the question (src/agent_guard.rs `ACTING`, whose test checks they're all here). */
export const AGENT_DOES: Record<string, string> = {
  run: N_("Run a command"),
  type: N_("Type text"),
  key: N_("Press keys"),
  click: N_("Click"),
  move: N_("Move the pointer"),
  drag: N_("Drag"),
  scroll: N_("Scroll"),
  open: N_("Open a tab"),
  close: N_("Close the tab"),
  focus: N_("Bring the tab to the front"),
  reconnect: N_("Connect the tab again"),
  detach: N_("Move the tab to a window of its own"),
  attach: N_("Put the tab back in the main window"),
  screenshot: N_("Save a picture to a file on this computer"),
  web_click: N_("Click something on the page"),
  web_fill: N_("Fill in a field on the page"),
  web_go: N_("Go to another address"),
  web_eval: N_("Run a script in the page"),
  upload: N_("Copy a file from this computer to the host"),
  download: N_("Copy a file from the host to this computer"),
  file_read: N_("Read a file on the host"),
  file_write: N_("Write a file on the host"),
  file_manage: N_("Make, move or delete files on the host"),
  tab_edit: N_("Name, colour or move the tab"),
  panes: N_("Show tabs side by side"),
  session_save: N_("Save a session"),
  session_delete: N_("Delete a session, and its rule for assistants with it"),
  folder_save: N_("Change a folder"),
  move_to_workspace: N_("Move sessions to another workspace"),
  workspace_switch: N_("Switch to another workspace"),
  workspace_clone: N_("Copy a workspace"),
  workspace_sync: N_("Bring one workspace's sessions into another"),
  restore_point_take: N_("Keep a restore point"),
  layout_open: N_("Open a saved layout"),
  snippet_save: N_("Save a snippet"),
  snippet_delete: N_("Delete a snippet"),
  tunnel_save: N_("Save a tunnel"),
  tunnel_start: N_("Start a tunnel"),
  tunnel_stop: N_("Stop a tunnel"),
  tunnel_delete: N_("Delete a tunnel"),
  handoff_save: N_("Save a handoff note"),
  container: N_("Start a container, or open its shell or logs"),
  "container exec": N_("Run a command in a container"),
  "run without a tab": N_("Run a command without a tab"),
};
/** A row of the activity log (src/agent_log.rs): `count` calls alike from `at` to `last`; `chars`: how long the text was that isn't kept. */
export type AgentRow = { at: number; last: number; who: string; tool: string; place: string; what: string; chars?: number; outcome: string; count: number };
/** How a call ended, and the colour it's said in. */
export const AGENT_OUTCOMES: Record<string, [string, string]> = {
  done: [N_("Done"), "weak"],
  failed: [N_("Failed"), "warn"],
  refused: [N_("Refused by a rule"), "error"],
  denied: [N_("Denied by you"), "error"],
  unanswered: [N_("Not answered: denied"), "error"],
  cancelled: [N_("Cancelled"), "warn"],
  locked: [N_("Refused: locked"), "error"],
};
/** Names the backend gives callers (src/automation.rs), translated where they're shown. */
export const AGENT_NAMES = [N_("Command line"), N_("Unknown assistant")];
export type TunnelKind = "Local" | "Remote" | "Dynamic";
export type Tunnel = {
  name: string;
  kind: TunnelKind;
  ssh: Endpoint;
  bind: string;
  listen_port: number;
  dest_host: string;
  dest_port: number;
  /** Started when xtermium opens. */
  autostart?: boolean;
};
/** A folder with something to remember; folders also exist through their sessions' paths. */
export type Folder = { id?: string; path: string; tags: string[]; color: string; icon: string; still?: boolean; /** Place among its siblings from 1; 0 = by name, after. */ order?: number };
/** `agent_prompt`: this workspace's system prompt for AI agent sessions (Settings › General), added to each tool's own. */
export type Store = { session: Session[]; tunnel: Tunnel[]; folder: Folder[]; snippet: Snippet[]; credential: Credential[]; layout: SavedLayout[]; agent_prompt: string; /** The workspace's own id, and its colour (`#rrggbb` or ""). */ id: string; color: string };
/** Sessions opened together in a pane arrangement (App.svelte `Layout`): `pane` in tab-strip
 *  order, `at` the pane each was in (255: none, it was in a group), `label` the name its tab was
 *  given ("" none), `color` its colour and `zoom` its font's, `groups` the tab groups and `in` the one
 *  each was in, `sizes` the panes' sizes as dragged (none: even), `split` how a dynamic one is split. Older layouts have only `pane`, one per pane in order. */
export type SavedLayout = { name: string; arrangement: string; pane: Session[]; at?: number[]; label?: string[]; color?: string[]; zoom?: number[]; groups?: TabGroup[]; in?: string[]; sizes?: { rows: number[]; cols: number[][] }; split?: Split };
/** A login sessions can share (`credential` on an endpoint or RDP/VNC/website session is its id).
 *  `gateway`: an SSH server those sessions connect through. */
export type Credential = { id: string; name: string; user: string; password: string; key: Portable; gateway?: Gateway | null };
export type Gateway = { host: string; port: number; user: string; password: string; key: Portable };
/** A saved command. `text` may hold `{{name}}` placeholders; `run` presses Enter after it. */
export type Snippet = { name: string; text: string; run: boolean };

export type Effect = "None" | "Transparent";
export type CursorShape = "Block" | "Bar" | "Underline";
export type Settings = {
  theme: "System" | "Dark" | "Light";
  ui_scale: number;
  effect: Effect;
  opacity: number;
  scheme: string;
  font: string;
  font_size: number;
  override_sessions: boolean;
  cursor: CursorShape;
  cursor_blink: boolean;
  line_height: number;
  /** Room between a terminal's text and its pane's edges, in pixels. */
  pane_padding: number;
  /** A scroll bar on terminals. */
  scrollbar: boolean;
  /** Highlight rules: text in the default colour matching a pattern (Rust regex) gets its colour. */
  highlight: boolean;
  highlights: { pattern: string; color: string }[];
  /** Behind the whole window: every workspace's, and a workspace's own by its id (`backgroundOf`
   *  picks); the pictures or shaders come from `background_get`. */
  background: Background;
  workspace_backgrounds: Record<string, Background>;
  /** Shaders move with what this computer plays, and how strong each effect is (sound.svelte.ts
   *  `EFFECTS`, `LEVELS`; 0 is off). `on` is this device's own: it doesn't sync. */
  background_sound: { on: boolean; rush: number; zoom: number; glow: number; speed: number; sense: number };
  scrollback: number;
  /** Output brings a terminal scrolled back to the bottom; off, it stays where it is. */
  scroll_on_output: boolean;
  copy_on_select: boolean;
  right_click_paste: boolean;
  /** Trim whitespace off the start and end of terminal pastes. */
  strip_paste: boolean;
  /** The file editor's options, from its "…" menu (TextFile.svelte): long lines go on in the next
   *  row; how wide a tab is (2, 4 or 8); lines at each tab stop of the indentation; marks over
   *  spaces and tabs; the last line can scroll up to the top; HTML and Markdown open as a preview. */
  editor_wrap: boolean;
  editor_tab: number;
  editor_guides: boolean;
  editor_marks: boolean;
  editor_past_end: boolean;
  /** An HTML or Markdown file opens as its preview. */
  editor_preview: boolean;
  /** Save each terminal tab's output to a text file in the logs folder. */
  log_to_file: boolean;
  /** Seal logs with the data key; off, a log is a plain text file. */
  log_encrypt: boolean;
  /** The log's file, with {date}, {time}, {session}, {host} and {folder}; "" a new file per tab. */
  log_path: string;
  /** With `log_path`: add to a file that's already there, rather than start it again. */
  log_append: boolean;
  /** Your own regular expressions for what logs leave out: a pattern's first group, else its match. */
  log_leave_out: string[];
  /** Seal screenshots of tabs with the data key; off, plain PNG files. */
  shot_encrypt: boolean;
  web: "External" | "Embedded";
  /** Local shell's program, for each system; empty: the system's own. */
  shell: Portable;
  ssh_user: string;
  ssh_key: string;
  ssh_password: string;
  /** RDP picture quality against speed, for sessions without their own (RDP_QUALITY). */
  /** SSH ciphers to offer, best first; keepalive seconds (0 off); zlib compression. */
  ssh_ciphers: string[];
  ssh_keepalive: number;
  ssh_compression: boolean;
  rdp_quality: number;
  /** Threads that decode RDP pictures on this device; 0 for one per core. */
  rdp_threads: number;
  /** What crosses RDP's shared clipboard: 1 this computer's to the desktop, 2 the desktop's here, 3 both, 0 nothing. */
  rdp_clipboard: number;
  /** Where RDP desktops' sound plays: 0 on this computer, 1 on the remote computer, 2 nowhere. */
  rdp_sound: number;
  /** A remote desktop with the keyboard takes the Windows keys and system shortcuts from this computer. */
  rdp_keyboard: boolean;
  /** RDP desktops draw at this screen's scaling (150% on a dense one). */
  rdp_scale: boolean;
  /** RDP file panels log in to the host's shares as the desktop's login (sessions can override). */
  smb_auto_login: boolean;
  /** Local automation: MCP server and the `xtermium` command line (Settings > MCP). */
  automation: boolean;
  automation_port: number;
  /** Listen on every network interface (0.0.0.0) rather than only on this computer. */
  automation_network: boolean;
  automation_token: string;
  /** What assistants and scripts may do where a session doesn't say, and whether what they did is recorded. */
  agent_rule: AgentRule;
  /** What they may always do (only `agent_grants_remove` and an answer change it). */
  agent_grants: AgentGrant[];
  agent_log: boolean;
  /** Cloud sync (docs/sync.md): on while signed in; the server ("" = xtermium's), the account's token and email. */
  sync: boolean;
  sync_token: string;
  sync_email: string;
  /** The account had Pro when the server last answered (`loadAccount`); kept so it holds offline. */
  sync_pro: boolean;
  /** What else syncs, each only when ticked (Settings › Account and sync): the settings, the three background files, the saved logins. */
  sync_settings: boolean;
  sync_backgrounds: boolean;
  sync_logins: boolean;
  sync_ssh_keys: boolean;
  ssh_keys_dir: string;
  /** The account button in the sidebar; always shown while signed in. */
  account_button: boolean;
  /** The Terminal Co-op button in the sidebar; always shown with Pro or while a ring is on. */
  coop_button: boolean;
  /** The pictures of websites and BMC consoles shared in a ring: how often and how finely (src/settings.rs `Quality`). */
  coop_quality: "low" | "average" | "high";
  /** Minutes away from the mouse and keyboard after which a ring you started ends; 0: never. */
  coop_idle: number;
  /** A log is kept of each ring you start (src/coop_log.rs); its guests are told. */
  coop_log: boolean;
  /** This computer's tabs can be opened from your other computers. */
  reach: boolean;
  confirm_close: boolean;
  auto_reconnect: boolean;
  restore_tabs: boolean;
  /** The tab strip shows only the tabs opened in the workspace in use. */
  tabs_by_workspace: boolean;
  status_bar: boolean;
  /** The server's CPU, memory and disk in an SSH tab's status bar (src/settings.rs `ServerStats`), every so many seconds. */
  server_stats: "off" | "text" | "graphs" | "both";
  server_stats_secs: number;
  single_click_open: boolean;
  /** With no tabs open, typing on the start screen opens a local shell with what was typed. */
  quick_shell: boolean;
  /** The program the start screen's prompt runs commands in; "" = `shell`. */
  start_shell: Portable;
  /** Seconds a closed tab runs on out of sight, to be reopened, before it ends; 0 = at once. */
  close_grace: number;
  /** The sidebar's open folders come back next time (`open_in`, by workspace id). */
  remember_folders: boolean;
  open_in: Record<string, string[]>;
  /** The sidebar's order by workspace id: "name" or "date" (last changed first); none = as dragged. */
  sidebar_sort: Record<string, "name" | "date">;
  /** The size of the sidebar's session and folder names, in pixels. */
  sidebar_font_size: number;
  /** How the sidebar lays its tree out: top-level folders as headings in "sections", each session's
   *  address under its name in "detailed". */
  sidebar_layout: "calm" | "sections" | "detailed";
  /** Tips turned off with "Don't remind me again" (Hint.svelte), by id. */
  quiet_hints: string[];
  /** A ui/locales file name; "" follows the system. */
  language: string;
  /** The activity bar and the sidebar beside it show; off, the tabs have the whole window. */
  sidebars: boolean;
  /** The panels' corners and the room between them, in pixels (0 to 21; `shape`). */
  corner_radius: number;
  panel_spacing: number;
  /** The lines round panels and panes (app.css `--line`; what floats keeps its own whole): `#rrggbb`, "" = the theme's; and how much shows, 0 to 1. */
  border_color: string;
  border_opacity: number;
  /** Scroll bars show, the terminals' (`scrollbar`) too. */
  scrollbars: boolean;
  /** Nothing glides or fades, whatever the system says of motion (motion.ts `still`). */
  less_motion: boolean;
  /** Starting xtermium while it runs opens another window (src/wins.rs). */
  start_new_window: boolean;
  sidebar_width: number;
  /** The sidebar is a narrow column of buttons (App.svelte). */
  sidebar_collapsed: boolean;
  /** Shortcuts changed from the defaults (actions.ts): action → chord, "" = none. */
  shortcuts: Record<string, string>;
  /** Pixels the pane-edge shortcuts move an edge by. */
  pane_step: number;
  /** Closing the window hides it to the tray; the sessions run on (src/tray.rs). */
  keep_running: boolean;
  /** Start xtermium at sign-in. */
  start_at_login: boolean;
  /** Desktop notifications: new versions, dropped connections. */
  notifications: boolean;
  /** Say when a newer release is out (About). */
  update_notify: boolean;
  /** Run above the normal process priority (may need administrator rights; takes a restart to undo). */
  high_priority: boolean;
  /** Hex SHA-256 of the custom.css kept; a different one asks again at start (App.svelte). */
  custom_css: string;
  /** The outline on terminals broadcast types into (app.css `.outline`) and its colour. */
  broadcast_outline: string;
  /** `#rrggbb`; "" = the accent. */
  broadcast_outline_color: string;
  /** How much of it shows, 0.3 to 1; the two rings' below from 0.1. */
  broadcast_outline_opacity: number;
  /** The focused pane's ring glides to the next pane; false: it jumps. */
  focus_animated: boolean;
  /** The layout after a closed tab leaves side by side, stacked or the grid with too few (actions.ts `layoutAfterClose`). */
  layout_fallback: "single" | "tiles" | "dynamic";
  /** The focused pane's ring while broadcast is off (`OUTLINES`) and its colour, `#rrggbb`; "" = the accent. */
  focus_outline: string;
  focus_color: string;
  focus_opacity: number;
  /** The focused pane's ring while broadcast is on (`OUTLINES`) and its colour, `#rrggbb`; "" = the text's. */
  broadcast_focus: string;
  broadcast_focus_color: string;
  broadcast_focus_opacity: number;
  /** The interface's accent colour, `#rrggbb`; "" = the built-in amber. */
  accent: string;
  /** The getting-started list on the start screen (Guide.svelte); `guide_done`: the steps done,
   *  and `pill-seen` once the tab bar's progress pill has pulsed. */
  guide: boolean;
  guide_done: string[];
  /** The ids of the saved sessions opened last on this device, newest first (the start screen's Recent). */
  recent: string[];
  /** The app's own icon, a 256px square `data:image/png` URL (images.ts `appIcon`); "" = the mark. */
  app_icon: string;
  /** An http(s) address the start screen's logo opens; "" = none. */
  logo_link: string;
  /** Imported terminal colour schemes (Settings > Appearance). */
  custom_schemes: Scheme[];
  /** Images used as icons, kept to pick again (Appearance.svelte); `data` is a `data:image/…` URL. */
  custom_icons: { name: string; data: string }[];
  /** The workspace in use ("" the default); only the `workspace` command changes it. */
  workspace: string;
};
/** A password saved with "Remember the password" (Settings > Saved logins): `id` is
 *  `user@host:port` (SSH), `rdp:user@host:port` or `vnc:host:port` (`vnc:user@host:port`). */
export type Login = { id: string; password: string };
/** Workspaces besides the default one (""), the one in use, and its data. */
/** A workspace as listed: the default one's name is "". */
export type WorkspaceInfo = { id: string; name: string; color: string };
export type Workspaces = { workspace_list: WorkspaceInfo[]; workspaces: string[]; workspace: string; store: Store };
/** What's behind the window (src/settings.rs `Background`): a picture or a shader, how much shows. */
export type Background = { kind: "" | "image" | "shader"; name: string; show: number; fit: Fit; tint: string; stamp: number };
/** How a background picture fits the window (src/settings.rs `FITS`). */
export type Fit = "fill" | "stretch" | "fit" | "tile" | "center";
export const FITS: [Fit, string][] = [["fill", N_("Fill")], ["stretch", N_("Stretch")], ["fit", N_("Fit")], ["tile", N_("Tile")], ["center", N_("Centre")]];

/** Styles of the broadcast outline and of the focused pane's ring (src/settings.rs `OUTLINES`). */
export const OUTLINES: [string, string][] = [
  ["ring", N_("Ring")],
  ["breathe", N_("Breathing")],
  ["fade", N_("Fade")],
  ["static", N_("Static")],
  ["dashed", N_("Dashed")],
  ["march", N_("Marching")],
  ["rainbow", N_("Rainbow")],
  ["off", N_("None")],
];
export type Scheme = { name: string; bg: number; fg: number; cursor: number; selection: number; ansi: number[] };
export type Boot = {
  store: Store;
  notice: string;
  /** Set when stored data can't be read until the recovery passphrase is entered; true if it can be. */
  locked: boolean | null;
  /** The lock (src/lock.rs) is on: the lock screen comes first. */
  lock: boolean;
  /** xtermium is sealed (see `SealEvent`): nothing else here is real but `lock`, `recovery`, `version` and `os`.
   *  Call `boot` again once the `seal` event says "open". Until then this page may do no more than it may while
   *  sealed, so the nothing it shows is never saved over the data. */
  sealed: boolean;
  recovery: boolean;
  /** Nothing keeps the data key and there is no recovery passphrase: what is saved now is lost at the next start. */
  unkept: boolean;
  settings: Settings;
  /** Tabs to reopen (Settings > General). */
  tabs: Session[];
  /** The names the reopened tabs were given; "" for none. */
  labels: string[];
  /** The workspace each of `tabs` was opened in, by position. */
  tab_workspaces: string[];
  /** The group (by id) each was in, and the groups. */
  tab_grouped: string[];
  tab_groups: TabGroup[];
  workspace_list: WorkspaceInfo[];
  workspaces: string[];
  workspace: string;
  schemes: Scheme[];
  /** SSH ciphers xtermium can use, best first. */
  ciphers: string[];
  version: string;
  os: string;
};

// ---- the lock and Seal (src/lock.rs, src/seal.rs, src/main.rs `seal_now` and `open_sealed`) ----
//
//   lock_info() → LockInfo · lock_now() · lock_set({ change: LockChange }) · lock_unlock({ proof }): while sealed only
//   { with: "password", secret } opens it · unlock({ passphrase }): the recovery
//   passphrase, which opens a sealed one as well · start_over(): allowed from the lock screen only while xtermium
//   hasn't been opened since it started · seal_ready() (see "sealing").
//
// While sealed every other command that needs what is out of reach refuses with "xtermium is sealed. Unlock it on
// this computer first." (main.rs `WHILE_SEALED` has those that work). `open_term` does, too, but for a local shell;
// `save_tabs` keeps the list and writes it once open. Commands of tabs that are open go on working.
//
// As it opens, in this order: `workspaces` and `settings-changed`, `seal` "open", `lock` false.

/** The `seal` event, in every window. "sealing": send the saves that are held back, then call `seal_ready`; it goes
 *  on after 2 s without, and may not come to it (unlocked meanwhile, or the disk is full: then it's only locked,
 *  "open" follows, `LockInfo.trouble` says why, and it is tried again every 10 s).
 *  "sealed": the page lets go of the sessions, and of whatever lists hosts beside the open tabs; the store it is
 *  left with is never saved (state.svelte.ts `emptied`). "open": the data is back; what waited (a reconnect, a sync) goes on, and a page that
 *  booted sealed boots again. `notice`: what went wrong as the data was read, or "". */
export type SealEvent = { state: "sealing" | "sealed" | "open"; notice: string };

/** What a command that needs what is out of reach says while sealed (src/seal.rs `CLOSED`). */
export const SEALED = "xtermium is sealed. Unlock it on this computer first.";

/** What `lock_set` changes (src/lock.rs `Change`), within five minutes of an unlock. An empty secret removes that way
 *  to unlock; the password's turns Seal off first.
 *  `seal`: `secret` is the lock's password to turn it on. To turn it off, "": only where the computer has no
 *  credential store it is refused with a sentence that asks for the recovery passphrase, then given here. It
 *  needs a password and a recovery passphrase, and doesn't go with `after` "never". `passphrase`: that one, to turn
 *  it on where `LockInfo.proved` is false.
 *  A first password also sets `after` to "system" ("15" where the system doesn't say), `agents`, and `seal` if there
 *  is a recovery passphrase that is `proved`. */
export type LockChange =
  | { set: "password" | "pin"; secret: string }
  | { set: "passkey"; passkey: unknown }
  | { set: "biometrics" | "agents"; on: boolean }
  | { set: "after"; after: string }
  | { set: "seal"; on: boolean; secret: string; passphrase?: string };

/** Tab state from the backend's frames. */
export type Meta = {
  cursor: [number, number] | null;
  /** Rows scrolled back from the bottom, and rows of scrollback above the screen (terminals). */
  scrollback?: [number, number];
  title: string;
  alive: boolean;
  /** The session finished on its own (logout, exit): the tab closes. */
  ended: boolean;
  /** The connection dropped after it was up: the tab may reconnect by itself. */
  lost: boolean;
  /** The login was refused or cancelled: retrying by itself would only ask again (terminals). */
  refused?: boolean;
  /** The shell's folder as it reports it (OSC 7), "" until it does (terminals). */
  cwd?: string;
  /** The output is being saved to a file (terminals). */
  log?: boolean;
  /** Something is selected here (terminals). */
  selected?: boolean;
  /** Ctrl is over a link. */
  link: boolean;
  scrolled: boolean;
  images: { hash: string; dst: number[]; uv: number[] }[];
  /** While Terminal Co-op shares the tab: the stable row number of the top row on screen, and
   *  whether the program takes the mouse (terminals). */
  shared?: [number, boolean];
};

/** A server's port opened here (src/ports.rs `View`). `moved`: not the number asked for. */
export type OpenPort = { to: string; local: number; moved: boolean; problem: "" | "refused" | "closed"; url: string; traffic: TunnelStats };
/** What a tab's ports panel shows (src/ports.rs `State`). */
export type PortsState = {
  connected: boolean;
  saved: boolean;
  reopen: boolean;
  listing: "ok" | "offline" | "unsupported" | "off" | "failed" | "unasked";
  listed: { to: string; port: number; program: string; local_only: boolean }[];
  wanted: string[];
  open: OpenPort[];
};
export type TabPorts = { tab: number; name: string; ports: OpenPort[] };

export type TunnelStats = {
  live: boolean;
  status: string;
  history: [number, number][];
  active: number;
  total: number;
  sent: number;
  received: number;
  target: string;
};

export const HOMEPAGE = "https://xtermium.com";
export const GITHUB = "https://github.com/xtermium/xtermium";

/** The symbols font comes last, so it draws only what the others lack: the icons of prompts and tools
 *  (private use characters), which WebKitGTK looks for in no font that isn't named here. */
export const DEFAULT_MONO = `ui-monospace, "Cascadia Mono", Consolas, "DejaVu Sans Mono", Menlo, monospace, "Symbols Nerd Font Mono", "Symbols Nerd Font"`;

/** CSS font stack for a family name; empty = the default monospace. */
export function fontStack(family: string): string {
  return family ? `"${family.replace(/"/g, "")}", ${DEFAULT_MONO}` : DEFAULT_MONO;
}

/** Makes this window as see-through as the settings say. Two layers make up any place: the window's
 *  ground and the panel or terminal on it. The ground lets through (1 - opacity) to the power
 *  `GROUND` (backdrop.ts) and the panel the rest, so together they're exactly the setting. Anything between them
 *  paints only `--solid`.
 *  A background (`picture`, Backdrop.svelte) lies on the ground under every panel, the title bar
 *  included, and is seen through them the same way: it shows at its strength to the power `GROUND`,
 *  and the panels over it let through the rest, so anywhere in the window it is as strong as set. */
export function seeThrough(s: Settings, picture?: Background) {
  const root = document.documentElement.style;
  const { window, chrome, picture: shown } = alphas(s.effect === "None" ? 0 : 1 - s.opacity, picture?.kind ? picture.show : 0);
  root.setProperty("--window-alpha", String(window));
  root.setProperty("--chrome-alpha", String(chrome));
  root.setProperty("--picture-alpha", String(shown));
  root.setProperty("--solid", chrome < 1 ? "0" : "1");
  // For styles only a see-through window needs (app.css: stronger ink, tints, solid floats).
  document.documentElement.toggleAttribute("data-see-through", chrome < 1);
  // Solid things over a shader are as dark as the ground looks under it (app.css).
  root.setProperty("--ground", String(1 - (picture?.show ?? 0)));
  document.documentElement.toggleAttribute("data-shader", picture?.kind === "shader");
  // A floating layer (`--float-alpha`) goes solid with the flag (app.css): on the glass, anything
  // less and the screen behind a dialog or menu shows through its text.
}

/** Gives the interface the shape set in Settings › Appearance: the panels' corners (menus and buttons
 *  follow in proportion), the room between them, their lines, and whether scroll bars show (app.css). */
export function shape(s: Settings) {
  const root = document.documentElement;
  root.style.setProperty("--r-window", `${s.corner_radius}px`);
  root.style.setProperty("--panel-gap", `${s.panel_spacing}px`);
  s.border_color ? root.style.setProperty("--border-color", s.border_color) : root.style.removeProperty("--border-color");
  root.style.setProperty("--border-opacity", `${s.border_opacity * 100}%`);
  // Panels that meet share one line; so near, the focused pane's ring has no room around it.
  root.toggleAttribute("data-merged", s.panel_spacing === 0);
  root.toggleAttribute("data-snug", s.panel_spacing < 3);
  root.toggleAttribute("data-still", s.less_motion);
  root.dataset.bars = s.scrollbars ? "on" : "off";
}

export const css = (rgb: number, alpha = 1) =>
  alpha >= 1
    ? `#${rgb.toString(16).padStart(6, "0")}`
    : `rgba(${rgb >> 16}, ${(rgb >> 8) & 255}, ${rgb & 255}, ${alpha})`;

export function human(b: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = b <= 0 ? 0 : Math.min(Math.floor(Math.log2(b) / 10), units.length - 1);
  const v = b / 2 ** (10 * i);
  return i === 0 ? `${v.toFixed(0)} B` : `${v.toFixed(1)} ${units[i]}`;
}

export function host(k: Kind): string {
  switch (k.type) {
    case "ssh":
      return `${k.user ? k.user + "@" : ""}${k.host}:${k.port}`;
    case "shell":
      return here(k.program);
    case "serial":
      return `${k.port} @ ${k.baud}`;
    case "rdp":
      return `${k.host}:${k.port}`;
    case "browser":
      return k.url;
    case "telnet":
      return `telnet ${k.host}:${k.port}`;
    case "winrm":
      return `winrm ${k.user ? k.user + "@" : ""}${k.host}:${k.port}`;
    case "vnc":
      return `vnc ${k.host}:${k.port}`;
    case "kvm":
      return `bmc ${k.host}:${k.port}`;
    case "agent":
      return (k.tool === "custom" ? k.args : `${k.tool} ${k.args}`).trim();
    case "coop":
      return `co-op ${k.owner}`;
    case "file":
      return k.path;
    case "files":
      return k.how === "s3" ? (k.bucket ? `s3://${k.bucket}` : `s3 ${k.endpoint || "amazonaws.com"}`) : `${k.how} ${k.user ? k.user + "@" : ""}${k.host}:${k.port}`;
    case "containers":
      return [k.engine, k.pin?.name, k.context].filter(Boolean).join(" ");
  }
}

export const KIND_ICON: Record<KindName, string> = {
  ssh: "lock-alt",
  shell: "terminal",
  serial: "chip",
  rdp: "desktop",
  browser: "globe",
  telnet: "server",
  winrm: "network",
  vnc: "laptop",
  kvm: "tv",
  agent: "bot",
  coop: "group",
  file: "file",
  files: "files",
  containers: "containers",
};

/** A session's own picture when it has none: its type's, except a pinned container, which is one box where a place is
 *  a row of them. */
export const kindIcon = (k: Kind) => (k.type === "containers" && k.pin ? "container" : KIND_ICON[k.type]);

/** Cable colour per connection type (app.css). */
export const KIND_COLOR: Record<KindName, string> = {
  ssh: "var(--k-ssh)",
  shell: "var(--k-shell)",
  serial: "var(--k-serial)",
  rdp: "var(--k-rdp)",
  browser: "var(--k-browser)",
  telnet: "var(--k-telnet)",
  winrm: "var(--k-winrm)",
  vnc: "var(--k-vnc)",
  kvm: "var(--k-kvm)",
  agent: "var(--k-agent)",
  coop: "var(--k-coop)",
  file: "var(--k-file)",
  files: "var(--k-files)",
  containers: "var(--k-containers)",
};

/** The saved SSH sessions a Containers session can be on, by name; where names repeat, with their folder. */
export function sshSessions(sessions: Session[]): { id: string; label: string }[] {
  const ssh = sessions.filter((s) => s.kind.type === "ssh");
  return ssh.map((s) => ({ id: s.id, label: s.folder && ssh.filter((o) => o.name === s.name).length > 1 ? `${s.name} (${s.folder})` : s.name }));
}

export { portOk } from "./store";
export const newEndpoint = (): Endpoint => ({ host: "", port: 22, user: "", key: "" });
export const newStyle = (): Style => ({
  font: "",
  font_size: 14,
  term: "xterm-256color",
  fg: null,
  bg: null,
  cursor: null,
  palette: null,
});

export function newKind(t: KindName): Kind {
  switch (t) {
    case "ssh":
      return { type: "ssh", ...newEndpoint(), jump: null, command: "", ciphers: [], keepalive: null, compression: null, agent_forward: false, no_usage: false };
    case "shell":
      return { type: "shell", program: "" };
    case "serial":
      return { type: "serial", port: "", baud: 115200 };
    case "rdp":
      return { type: "rdp", host: "", port: 3389, user: "", quality: null };
    case "browser":
      return { type: "browser", url: "https://" };
    case "telnet":
      return { type: "telnet", host: "", port: 23 };
    case "winrm":
      return { type: "winrm", host: "", port: 5985, user: "", https: false, insecure: false };
    case "vnc":
      return { type: "vnc", host: "", port: 5900, user: "" };
    case "kvm":
      return { type: "kvm", vendor: "supermicro", host: "", port: 443, credential: "" };
    case "agent":
      return { type: "agent", tool: "claude", args: "", dir: "", mode: "", effort: "", model: "", mcp_off: [], skills_off: [], env: "" };
    case "coop":
      return { type: "coop", tab: 0, picture: false, owner: "" };
    case "file":
      return { type: "file", path: "" };
    case "files":
      return { type: "files", how: "sftp", ...newEndpoint(), jump: null, endpoint: "", region: "", bucket: "", path_style: false, tls: "explicit", start: "", local: "" };
    case "containers":
      return { type: "containers", engine: "docker", on: "", context: "", namespace: "", program: "", shell: "" };
  }
}

/** Channel payloads: raw messages arrive as an ArrayBuffer (or a byte array when small). */
export function bytes(m: unknown): Uint8Array {
  if (m instanceof ArrayBuffer) return new Uint8Array(m);
  if (m instanceof Uint8Array) return m;
  return Uint8Array.from(m as number[]);
}

/** A moment as "2 h ago", "3 d ago", or the date once it is far. */
export function ago(ms: number): string {
  if (!ms) return "";
  const s = Math.max(0, (Date.now() - ms) / 1000);
  if (s < 60) return _("just now");
  if (s < 3600) return _("{n} min ago", { n: Math.floor(s / 60) });
  if (s < 86400) return _("{n} h ago", { n: Math.floor(s / 3600) });
  if (s < 7 * 86400) return _("{n} d ago", { n: Math.floor(s / 86400) });
  return new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

export const openUrl = (url: string) => invoke("open_url", { url });

/** The name of a copy: the first is "name (copy)", then "name (copy 2)" (`n` is 1 for the first). */
export const copyName = (name: string, n: number) => (n === 1 ? _("{name} (copy)", { name }) : _("{name} (copy {n})", { name, n }));

/** An id for something new (a session, a copy): 32 hex digits, as the backend makes them. */
export const newId = () => crypto.randomUUID().replaceAll("-", "");

export const newSession = (kind: KindName = "ssh", folder = "", name = ""): Session => ({
  id: newId(),
  name,
  folder,
  kind: newKind(kind),
  style: newStyle(),
  color: "",
  icon: "",
  notes: "",
});

/** Names in the order a person counts: "web-2" before "web-10", whatever their case. */
const names = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
export const byName = (a: string, b: string) => names.compare(a, b);

/** File formats for import and export (src/formats). */
export type Format = "xtermium" | "mobaxterm" | "mremoteng" | "openssh";
export const FORMATS: { id: Format; name: string; note: string }[] = [
  { id: "xtermium", name: N_("xtermium (encrypted)"), note: N_("Everything, protected by a passphrase. Import it on any xtermium.") },
  { id: "mobaxterm", name: "MobaXterm (.mxtsessions)", note: N_("SSH, RDP and website sessions, folders, terminal colours and tunnels.") },
  { id: "mremoteng", name: "mRemoteNG (.xml)", note: N_("SSH, RDP, VNC, telnet, PowerShell and website sessions with their folders. Passwords are left out.") },
  { id: "openssh", name: N_("OpenSSH config"), note: N_("SSH sessions as Host entries, with jump hosts and port forwards. Paste into ~/.ssh/config.") },
];

/** Built-in icons a session or folder can use instead of its kind's (assets/icons/session). One picked
 *  before a name left this list keeps its old drawing (Icon.svelte `sessionIcon`). */
export const ICONS = [
  "server", "desktop", "laptop", "terminal", "lock-alt", "chip", "globe", "file", "bot", "tv", "network", "folder",
  // infrastructure and devops
  "database", "storage", "router", "switch", "access-point", "firewall", "vpn", "load-balancer", "container", "cluster", "cloud", "monitor", "pipeline", "git", "github", "key",
  // to tell things apart at a glance
  "rocket", "flame", "bolt", "planet", "radar", "satellite", "atom", "ghost", "gem", "skull", "coffee", "gamepad", "camera", "printer",
];

/** What each of them is called, in order. */
export const ICON_NAMES = [
  N_("Server"), N_("Desktop"), N_("Laptop"), N_("Terminal"), N_("Padlock"), N_("Chip"), N_("Globe"),
  N_("File"), N_("Robot"), N_("TV"), N_("Network"), N_("Folder"), N_("Database"), N_("Disk"),
  N_("Router"), N_("Network switch"), N_("Access point"), N_("Firewall"), N_("VPN"), N_("Load balancer"), N_("Container"),
  N_("Cluster"), N_("Cloud"), N_("Monitoring"), N_("Pipeline"), N_("Git branch"), N_("GitHub"), N_("Key"),
  N_("Rocket"), N_("Flame"), N_("Lightning"), N_("Planet"), N_("Radar"), N_("Satellite"), N_("Atom"),
  N_("Ghost"), N_("Gem"), N_("Skull"), N_("Coffee"), N_("Game controller"), N_("Camera"), N_("Printer"),
];

/** Swatches for marking a session, folder or tab (its name and tab line; the icon keeps its kind's
 *  colour), and for the broadcast outline. No amber: amber text means picked, or a link. */
export const COLORS = ["#5c8df0", "#33b8a6", "#b5c14a", "#9c70e6", "#dd6b9c", "#4fb86a", "#ec6a6a", "#e08a3c", "#8a96a3"];
/** A mark's colour for an icon: its lightness held so that it reads on the theme, as a marked name's is (app.css `.tinted`). */
export const marked = (color: string) => color && `oklab(from ${color} clamp(var(--tint-lo), l, var(--tint-hi)) a b)`;
/** The default accent, phosphor amber (`--gold` in app.css), for the few places that must name it
 *  whatever accent is picked: its own swatch, a colour field with nothing picked yet. */
export const AMBER = "#ffb000";
/** A Co-op ring's owner wears amber on every computer, whatever accent each has picked (coop.ts `memberColor`). */
export const OWNER_COLOR = AMBER;

/** Accents offered besides the default amber: five hues that can't be taken for it or for each
 *  other, each light enough to carry dark text as a fill; with the amber and the picker, seven ways.
 *  On the light theme it is the fill, the wash and the marks, as the amber is there, and text stays
 *  in ink (App.svelte `accent`). */
export const ACCENTS: [name: string, colour: string][] = [
  [N_("Coral"), "#f0776a"],
  [N_("Green"), "#7fd88f"],
  [N_("Teal"), "#4fc9c0"],
  [N_("Blue"), "#6ea8fe"],
  [N_("Violet"), "#b592f5"],
];

/** RDP picture quality against speed, by level (the helper's `config` has the details). */
export const RDP_QUALITY = [
  { name: N_("Quality"), note: N_("Lossless picture and the full desktop look. Best on a LAN.") },
  { name: N_("Balanced"), note: N_("Compressed (RemoteFX), slightly softer picture; no wallpaper or animations.") },
  { name: N_("Speed"), note: N_("Compressed, fewer colours and a plain desktop, for slow or distant links.") },
];

/** A session for an address typed in the palette (actions.ts `quickConnect`; automation's: src/automation.rs `quick_connect`). */
export function addressSession(a: Address): Session {
  if (a.type === "sftp" || a.type === "ftp" || a.type === "s3") {
    // A File transfer tab. FTP from here is plain: it asks before a password goes out (src/ftp.rs `agree`).
    const s = newSession("files", "", addressLabel(a));
    Object.assign(s.kind, { how: a.type, host: a.host, port: a.port, user: a.user, bucket: a.bucket ?? "", start: a.start ?? "", tls: a.type === "ftp" ? "none" : "explicit" });
    return s;
  }
  const s = newSession(a.type, "", addressLabel(a));
  Object.assign(s.kind, { host: a.host, port: a.port }, "user" in s.kind && { user: a.user });
  return s;
}

/** The latest release on GitHub (src/support.rs `update_check`). */
export type Update = { version: string; newer: boolean; page: string; download: string | null; keeper: { by: "own" | "person" } | { by: "manager"; name: string; command: string } };

// ---- Terminal Co-op (src/coop.rs) ----
//
// Commands (Tauri turns Rust's snake_case argument names into camelCase):
//   owner:  coop_create() · coop_refresh() every 2 s while the dialog is open · coop_passcode() ·
//           coop_approve({ user }) · coop_decline({ user }) · coop_kick({ user }) · coop_rename({ user, name }) · coop_end() ·
//           coop_share({ tab, on }) · coop_cursor({ tab, col, row }) · coop_control({ tab, user }) (user "": take it back) ·
//           coop_decline_control({ tab, user }) · the ring log (src/coop_log.rs, this computer's only):
//           coop_log() → CoopLogRing[], newest first · coop_log_export({ ring, format }) (ring null: all;
//           "csv" or "json"; the Save dialog; the path, or null if cancelled) · coop_log_delete({ ring })
//   viewer: coop_join({ passcode }) · coop_leave() · coop_cursor({ tab, col, row }) · coop_ask_control({ ringTab, want }) ·
//           coop_open_remote({ ringTab, out }) (a Channel, like tab_attach) · coop_remote_key({ ringTab, key }) ·
//           coop_remote_text({ ringTab, text }) · coop_remote_mouse({ ringTab, ev, cw, ch }) (the term_key / term_text /
//           term_mouse arguments; cw, ch: one of your cells in device pixels, as term_resize takes) ·
//           coop_remote_input({ ringTab, ev }) (rdp_input's events, for pictures) · coop_close_remote({ ringTab, channel }) (the view
//           closed: channel is the closed Channel's id, so the backend lets go of it)
//   both:   coop_state() → CoopEvent, for when the window starts or reloads · coop_traffic() → CoopTraffic[], read
//           every second while the dialog is open.
// coop_create, coop_refresh, coop_passcode, coop_approve, coop_decline, coop_kick, coop_rename and coop_join answer with a
// CoopEvent; the others answer nothing (coop_open_remote: whether the tab is still shared). Any of them refuses
// with a sentence for the person. Every change also arrives as the `coop` event, at most 20 times a second.

/** A person in a ring, the owner first (`owner`). `state` as the server has it: "pending" while they
 *  wait for the owner's yes, "approved" once in, "kicked" when removed or turned down (only the owner
 *  sees those). `you`: this is you. `online`: their app is connected to the owner's now. `image` is
 *  a picture URL or null. */
export type CoopMember = { id: string; name: string; image: string | null; state: string; owner?: boolean; you?: boolean; online?: boolean; /** Let in to watch only. */ view_only?: boolean; /** How this computer's connection to them goes and its round trip; absent when there is none or nothing is known. */ route?: "direct" | "relay"; ms?: number; /** The ring is logged and their app is too old to be told. */ untold?: boolean };
/** A computer of yours that can be reached now (src/coop.rs `reach_devices`): `os` is "windows", "macos" or "linux";
 *  `paired`: this computer was paired with it, so its tabs open without a code;
 *  `on`: false for a paired one that can't be reached, listed so it can be forgotten. */
export type CoopComputer = { id: string; name: string; os: string; paired: boolean; on: boolean };
/** Whether this computer can be reached (src/coop.rs `reach_status`): standing by, the computers that have its
 *  tabs open, why not, the computers paired with it (`at`: when, unix seconds) and the pairing code it shows. */
export type ReachStatus = { standing: boolean; guests: string[]; error: string; paired: { id: string; name: string; os: string; at: number }[]; code: { code: string; until: number } | null };
/** A system as the lists name it. */
export const OS_NAME: Record<string, string> = { windows: "Windows", macos: "macOS", linux: "Linux" };
/** The ring you are in. `owner`: you started it; only then `passcode` is set, until `passcode_until`
 *  (unix seconds; 0 for a viewer). `state`: "open" for the owner; for a viewer "pending" (waiting for
 *  the owner's yes), "connecting", then "joined". */
export type CoopRing = { id: string; passcode: string | null; passcode_until: number; owner: boolean; state: "open" | "pending" | "connecting" | "joined"; members: CoopMember[]; /** One account's computers, not a ring of people: the owner is the computer reached. */ reach?: boolean; /** The owner keeps a log of this ring. */ logged?: boolean };
/** A tab shared with you; `id` is its number at the owner (what coop_open_remote and coop_remote_* take as
 *  `ringTab`). "text": a terminal of `cols` × `rows` cells, shown with Terminal.svelte's decoder; "picture":
 *  Rdp.svelte's messages (`w` × `h` pixels; 0 until the picture's own size message arrives), and for a
 *  website the message COOP_MSG_JPEG: `[6]` then a JPEG of the whole page, to draw scaled to fit. `site`: a website, where copy and paste
 *  work with this computer's clipboard (coop_remote_select, coop_remote_paste) while you have control. */
export type CoopRemote = { id: number; title: string; kind: "text" | "picture" | "file"; cols: number; rows: number; w: number; h: number; owner_name: string; site?: boolean };
export const COOP_MSG_JPEG = 6;
/** A shared editor tab's text, whole (src/coop.rs `MSG_TEXT`). */
export const COOP_MSG_TEXT = 32;
/** The bytes a person has sent (`up`) and received (`down`) in the ring since their connection opened.
 *  The owner hears of everyone's; a viewer of their own, and of the owner's while nobody else is in. */
export type CoopTraffic = { id: string; up: number; down: number };
/** Where another person's pointer is over a shared tab (`tab` is the owner's number for it): a cell of
 *  a text tab, a pixel (`col` = x, `row` = y) of a picture. Never your own. */
export type CoopCursor = { tab: number; user_id: string; name: string; image: string | null; col: number; row: number };
/** A click in the ring (the `coop-click` event): a cell or a pixel, which button, and when it arrived (`at`, performance.now()). */
export type CoopClick = { tab: number; user_id: string; name: string; col: number; row: number; button: number; at: number };
/** Another person's selection on a shared terminal tab: its ends in stable rows (`Meta.shared`). */
export type CoopSelection = { tab: number; user_id: string; a: [number, number]; b: [number, number]; block: boolean };
/** A guest and a shared desktop (`tab` is the owner's number for it): the one driving it (`control`),
 *  or one asking to (`wants`). A shared desktop with nobody in `control` is the owner's to drive. */
export type CoopControl = { tab: number; user_id: string };
/** The `coop` event: all of it, whenever any of it changes. `shared`: your own tabs (by their id) that
 *  you share. `control`: who drives each shared desktop a guest drives; `wants`: the guests asking for
 *  control (the owner sees everyone's, a guest their own). When the ring is over `ring` is null, and
 *  `ended` says why when it wasn't you: "pro" (the owner's Pro lapsed), "kicked", "ended" (the owner
 *  ended it), "lost" (the connection), "signed-out"; `message` is the sentence to show. */
export type CoopEvent = { ring: CoopRing | null; shared: number[]; remote: CoopRemote[]; cursors: CoopCursor[]; selections?: CoopSelection[]; control?: CoopControl[]; wants?: CoopControl[]; /** Guests who typed or pasted in a shared tab just now (the owner's side). */ typing?: CoopControl[]; ended?: string; message?: string };
/** One row of a ring's log (src/coop_log.rs `Event`): `at` in milliseconds, `name` and `account` of who
 *  it is about, `note` the reason ("ended"), the new name ("renamed") or "direct"/"relay" ("route"),
 *  `count` the inputs gathered into a "typed", "pasted" or "clicked". */
export type CoopLogEvent = "started" | "ended" | "log-on" | "log-off" | "asked" | "approved" | "approved-to-watch" | "declined" | "may-type" | "may-watch" | "renamed" | "removed" | "left" | "connected" | "back" | "lost" | "route" | "shared" | "unshared" | "control-asked" | "control-declined" | "control-given" | "control-back" | "typed" | "pasted" | "clicked";
export type CoopLogRow = { at: number; event: CoopLogEvent; name: string; account: string; tab: { id: number; name: string; kind: string; host: string } | null; note: string; count: number };
/** A ring you started: oldest row first; `live`: it is on now; `trimmed`: rows let go to keep it short. */
/** One send or receive with another person (src/send.rs `View`, the `send` event). */
export type SendView = {
  id: string;
  role: "send" | "receive";
  state: "waiting" | "asked" | "connecting" | "offered" | "running" | "paused" | "done" | "declined" | "cancelled" | "ended";
  peer: string;
  image: string | null;
  passcode: string | null;
  passcode_until: number;
  expires: number;
  /** The first 200 picked things, of `tops`. */
  top: { name: string; dir: boolean; size: number }[];
  tops: number;
  files: number;
  bytes: number;
  files_done: number;
  bytes_done: number;
  speed: number;
  eta: number | null;
  way: "direct" | "relay" | null;
  current: string;
  folder: string;
  skipped: string[];
  skips: number;
  failed: string[];
  failures: number;
  message: string;
};
export type CoopLogRing = { id: string; started: number; rows: CoopLogRow[]; trimmed: number; live: boolean };
