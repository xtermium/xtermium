<script lang="ts" module>
  import ColorPick from "./ColorPick.svelte";
  import { app, failed, saveStore } from "./state.svelte";
  // The page you were on, kept while the app runs.
  let last = "general";
  /** Turns the open Settings window to a page. */
  let turn: ((p: string) => void) | null = null;
  /** Opens Settings on page `p`, from anywhere: a link on text that names a setting. Already
   *  open, it turns to that page. */
  export function openSettings(p: string) {
    last = p;
    turn?.(p);
    app.showSettings = true;
  }
</script>

<script lang="ts">
  // Settings window, one page per category. Changes apply (and save) as you make them;
  // App.svelte watches them.
  import { onDestroy, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { ACTIONS, chord, defaultKeys, isWheel, keysOf, OS, score, shown, TERMINAL_KEYS, wheelChord } from "./actions";
  import { ACCENTS, AMBER, openUrl, OS_NAME, OUTLINES, type CursorShape, type Login, type ReachStatus, type Settings } from "./api";
  import About from "./About.svelte";
  import AgentLog from "./AgentLog.svelte";
  import BackgroundPicker from "./BackgroundPicker.svelte";
  import SchemePicker from "./SchemePicker.svelte";
  import SoundPicker from "./SoundPicker.svelte";
  import TerminalPreview from "./TerminalPreview.svelte";
  import Icon from "./Icon.svelte";
  import Secret from "./Secret.svelte";
  import Keys from "./Keys.svelte";
  import { appIcon } from "./images";
  import Logo from "./Logo.svelte";
  import Modal from "./Modal.svelte";
  import Ciphers from "./Ciphers.svelte";
  import Export from "./Export.svelte";
  import Import from "./Import.svelte";
  import PathInput from "./PathInput.svelte";
  import QualityBar from "./QualityBar.svelte";
  import Quota from "./Quota.svelte";
  import { _, LOCALES, N_, nativeName, pick } from "./i18n.svelte";
  import { ACCOUNT, boot, confirmIt, copySecret, copyText, loadLock, lock, shortcut, signOut, syncNow, toast, workspaceOp } from "./state.svelte";
  import { TOKEN } from "./store";
  import { passkeyMake, passkeysWork } from "./passkey";
  import { settle } from "./motion";
  import Pager from "./Pager.svelte";
  import Permissions from "./Permissions.svelte";
  import { openProfile, profiles } from "./profiles.svelte";
  import ProfilesPage from "./ProfilesPage.svelte";
  import { filled } from "./slider";

  /** Settings › Shortcuts: what's typed to find one, and which to show. */
  let chordQuery = $state("");
  let keyShow = $state<"all" | "changed" | "default">("all");

  /** The broadcast outlines' and the borders' own colours, besides the default (the accent, amber) and the picker:
   *  five that can't be taken for each other or for it. */
  type LineColor = "focus_color" | "broadcast_outline_color" | "broadcast_focus_color";
  /** Ready colours for the lines around panes, with their names. */
  const LINE_COLORS: [string, string][] = $derived([["#ec6a6a", _("Coral")], ["#4fb86a", _("Green")], ["#33b8a6", _("Teal")], ["#5c8df0", _("Blue")], ["#9c70e6", _("Violet")]]);

  /** What crosses RDP's shared clipboard (src/rdp.rs `TO_DESKTOP`, `FROM_DESKTOP`): the mode, its name and its tip. */
  const CLIPBOARD: [number, string, string][] = [
    [0, N_("Off"), N_("Nothing crosses the clipboard")],
    [1, N_("To the desktop"), N_("What you copy here can be pasted on the remote desktop")],
    [2, N_("From the desktop"), N_("What you copy on the remote desktop can be pasted here")],
    [3, N_("Both ways"), N_("What you copy on either side can be pasted on the other")],
  ];

  /** Where RDP desktops' sound plays (src/rdp_proto.rs `Connect`'s `sound`, as `.rdp` files' `audiomode`): the mode and its name. */
  const SOUND: [number, string][] = [
    [0, N_("Play on this computer")],
    [1, N_("Leave on the remote computer")],
    [2, N_("Off")],
  ];

  /** `onrun`: runs a command in a new local shell (the MCP page's Run buttons; App.svelte). */
  let { onclose, onrun }: { onclose: () => void; onrun: (command: string) => void } = $props();
  const s = $derived(app.settings!);

  // ---- the app icon (Appearance): any picture, drawn into a square PNG ----
  let iconFile = $state<HTMLInputElement>();
  let restorePicker = $state<HTMLInputElement>();
  async function pickAppIcon() {
    const f = iconFile?.files?.[0];
    if (iconFile) iconFile.value = ""; // the same file again is a change too
    if (!f) return;
    if (f.size > 8 << 20) return toast(_("Pick a picture under 8 MB."));
    try {
      s.app_icon = await appIcon(f);
    } catch {
      toast(_("That file isn't a picture xtermium can read."));
    }
  }
  const transparent = $derived(s.effect !== "None");

  // Everyday first, then how connections behave, then accounts and safety; automation last.
  const PAGES: [string, string, string][] = [
    ["general", "cog", N_("General")],
    ["appearance", "adjust", N_("Appearance")],
    ["terminal", "terminal", N_("Terminal")],
    ["shortcuts", "grid-alt", N_("Shortcuts")],
    ["defaults", "server", N_("Defaults")],
    ["workspaces", "cluster", N_("Workspaces")],
    ["profiles", "identity", N_("Profiles")],
    ["logins", "log-in", N_("Saved logins")],
    ["keys", "key", N_("SSH keys")],
    ["backup", "backup", N_("Import and export")],
    ["sync", "user-circle", N_("Account and sync")],
    ["security", "lock-alt", N_("Security")],
    ["automation", "target-lock", N_("MCP")],
    ["permissions", "shield", N_("Permissions")],
    ["activity", "history", N_("Agent activity")],
    ["troubleshoot", "error", N_("Troubleshoot")],
    ["about", "info-circle", N_("About")],
  ];
  const pageName = (id: string) => _(PAGES.find((p) => p[0] === id)![2]);

  /** Holds a looping preview still while it's scrolled out of the page: the ring, march and rainbow
   *  outlines turn a custom property, which restyles the page every frame (165 times a second, about
   *  8% of a core, measured over CDP) even where nobody sees it. */
  function offscreenStill(el: HTMLElement) {
    const io = new IntersectionObserver(([e]) => el.classList.toggle("still", !e.isIntersecting));
    io.observe(el);
    return () => io.disconnect();
  }

  // ---- search: what each page shows, as it reads there ----
  const FINDS: Record<string, string[]> = {
    general: [
      N_("Language"),
      N_("Tabs"),
      N_("Ask before closing a tab that is still connected"),
      N_("Keep a closed tab running, to reopen it, for"),
      N_("Layout when too few tabs are left for the panes"),
      N_("Keep running in the tray when the window is closed, so tabs and background tasks go on"),
      N_("Reopen the tabs that were open when xtermium closed"),
      N_("Show a status bar under each pane: connection, uptime, encryption and response time"),
      N_("Server usage"),
      N_("Open a new window when xtermium is started again while it runs"),
      N_("This computer"),
      N_("Start xtermium when you sign in"),
      N_("Desktop notifications: a new version, a connection that dropped"),
      N_("Also when an AI agent is done or waiting for you"),
      N_("Run above the normal process priority (may need administrator rights; turning it off takes a restart)"),
      N_("Sessions"),
      N_("Open a session with one click (instead of a double-click)"),
      N_("Run commands from the start screen"),
      N_("Remember which folders are open in the sidebar"),
      N_("Open Browser sessions"),
      N_("External: in your default web browser"),
      N_("Embedded: inside an xtermium tab"),
    ],
    appearance: [
      N_("Theme"),
      N_("Interface scale"),
      N_("Corner radius"),
      N_("Spacing"),
      N_("Border colour"),
      N_("Sidebars"),
      N_("Show the activity bar and your sessions"),
      N_("Scroll bars"),
      N_("Show scroll bars, in terminals too"),
      N_("Less motion"),
      N_("Less motion: things change without gliding or fading"),
      N_("Sidebar text size"),
      N_("Window effect"),
      N_("Opacity"),
      N_("Accent"),
      N_("App icon"),
      N_("Logo link"),
      N_("Background"),
      N_("Sound"),
      N_("Move with what this computer plays"),
      N_("Focused pane"),
      N_("Broadcast outline"),
      N_("Broadcast focus"),
      N_("Reset appearance and terminal settings"),
    ],
    terminal: [
      N_("Colours"),
      N_("Font and cursor"),
      N_("Family"),
      N_("Size"),
      N_("Cursor"),
      N_("Line height"),
      N_("Pane padding"),
      N_("Behaviour"),
      N_("Scrollback"),
      N_("Copy on select"),
      N_("Right-click pastes"),
      N_("Strip whitespace from the start and end of what you paste"),
      N_("Show a scroll bar"),
      N_("Making a pane bigger or smaller with the keyboard changes it by"),
      N_("Scroll to the bottom on output"),
      N_("Highlight rules"),
      N_("Colour words and addresses in terminal output"),
      N_("Logging"),
      N_("Save what each terminal tab shows to a text file"),
      N_("Encrypt logs"),
      N_("Log file"),
      N_("Add to a log file that is already there"),
      N_("Screenshots"),
      N_("Encrypt screenshots"),
    ],
    shortcuts: [N_("Reset all shortcuts"), ...ACTIONS.map((a) => a.label)],
    defaults: [
      N_("Local shell"),
      N_("Program"),
      N_("SSH"),
      N_("Private key"),
      N_("Password"),
      N_("SSH connections"),
      N_("Ciphers"),
      N_("Keepalive"),
      N_("Compression"),
      N_("Reconnect automatically when a connection drops (up to 8 tries, waiting longer each time)"),
      N_("Remote desktop"),
      N_("Picture"),
      N_("Processor threads"),
      N_("Shared clipboard"),
      N_("Sound"),
      N_("Match this screen's scaling"),
      N_("The Windows key and system shortcuts (Win+E, Alt+Tab) go to the remote desktop while it has the keyboard"),
      N_("The file panel opens the host's shared folders (SMB) with the desktop's login, without asking"),
    ],
    workspaces: [N_("Default workspace"), N_("New workspace"), N_("Sync")],
    logins: [N_("Shared logins")],
    keys: [N_("New key"), N_("Create key"), N_("Public key")],
    backup: [N_("Import sessions…"), N_("Export sessions…"), N_("MobaXterm"), "mRemoteNG", N_("Restore points"), N_("Take a restore point"), N_("Back up everything"), N_("Restore everything")],
    sync: [
      N_("Account"),
      N_("Sign in"),
      N_("Create an account"),
      N_("Sign out"),
      N_("Manage account"),
      N_("Show the account button in the sidebar"),
      N_("Show the Terminal Co-op button in the sidebar"),
      N_("Keep a log of each ring you start"),
      N_("What syncs"),
      N_("Settings (look and defaults)"),
      N_("Backgrounds"),
      N_("Saved logins and passwords"),
      N_("Sync now"),
      N_("Delete the cloud copy"),
    ],
    security: [N_("Encryption"), N_("Recovery passphrase"), N_("Lock"), N_("PIN"), N_("Passkey"), N_("Windows Hello"), N_("Seal"), N_("AI assistants and the command line keep working while it's locked"), N_("Lock now"), N_("Trusted server keys"), N_("Certificate authorities for SSH servers")],
    automation: [N_("Let AI assistants and scripts control xtermium"), N_("Listen on"), N_("Port"), N_("Token"), N_("AI assistants (MCP)"), N_("Run"), N_("Command line")],
    permissions: [N_("What assistants and scripts may do"), N_("Sessions with a rule of their own"), N_("Always allowed")],
    activity: [N_("Keep a record of what AI assistants and scripts do through xtermium")],
    troubleshoot: [N_("Create bundle")],
    profiles: [N_("New profile"), N_("When xtermium starts, open")],
    about: [N_("Check for updates"), N_("Tell me when a new version is out")],
  };
  let query = $state("");
  /** Fuzzy over each setting as shown (and in English), best first: [page, text]. */
  const found = $derived.by(() => {
    if (!query.trim()) return [];
    const hits: [number, string, string][] = [];
    for (const [id, , label] of PAGES)
      for (const t of [label, ...FINDS[id]]) {
        const sc = Math.max(score(query, _(t)), score(query, t));
        if (sc >= 0) hits.push([sc, id, _(t)]);
      }
    return hits
      .sort((a, b) => b[0] - a[0])
      .slice(0, 40)
      .map(([, id, text]) => [id, text] as [string, string]);
  });

  /** Opens the setting's page and scrolls to it: its heading, check box, or label (with its
   *  field, the label's neighbour in the form), by what it says or by its tooltip, where the long
   *  wording went. */
  async function locate(id: string, text: string): Promise<HTMLElement[]> {
    page = id;
    if (id === "shortcuts") [keyShow, chordQuery] = ["all", ""];
    await tick();
    const body = document.querySelector(".window .body");
    const el = [...(body?.querySelectorAll<HTMLElement>("h3, label, .form > span, .form > [title], .shortcut > span, button, p") ?? [])].find((e) => e.textContent?.trim().startsWith(text) || e.title.startsWith(text));
    if (!el) return [];
    el.scrollIntoView({ block: "center" });
    const field = el.matches(".form > span, .shortcut > span") ? el.nextElementSibling : null;
    return field instanceof HTMLElement ? [el, field] : [el];
  }

  // While searching, the page follows the best hit and keeps it lit, so it's found at a glance.
  let lit: HTMLElement[] = [];
  $effect(() => {
    const best = found[0];
    lit.forEach((e) => e.classList.remove("lit"));
    lit = [];
    if (!best) return;
    locate(...best).then((els) => {
      if (found[0] !== best) return; // a newer search took over
      lit = els;
      lit.forEach((e) => e.classList.add("lit"));
    });
  });

  /** Goes to the setting: the search closes, the keyboard goes to its control, and it glows a
   *  moment longer. */
  async function reveal(id: string, text: string) {
    query = "";
    const els = await locate(id, text);
    const at = els.at(-1);
    const control = at?.matches("input, select, textarea, button") ? at : at?.querySelector<HTMLElement>("input, select, textarea, button");
    control?.focus({ preventScroll: true });
    for (const e of els) {
      e.classList.remove("found");
      void e.offsetWidth; // restarts the glow when found twice
      e.classList.add("found");
    }
  }
  /** Window effects, as the backend names them. */
  const EFFECTS: Record<string, string> = { None: N_("None"), Transparent: N_("Transparent") };
  /** Languages by their own names, in that order. */
  const languages = LOCALES.map((code) => [code, nativeName(code)]).sort((a, b) => a[1].localeCompare(b[1]));

  // ---- automation: MCP server and command line, off unless turned on ----
  /** "Open in xtermium" on File Explorer's folder menus: on or off, null where there's none (not Windows). */
  let explorerMenu = $state<boolean | null>(null);
  invoke<boolean | null>("explorer_menu").then((v) => (explorerMenu = v));
  async function setExplorerMenu(on: boolean) {
    try {
      await invoke("set_explorer_menu", { on, label: _("Open in xtermium") });
    } catch (e) {
      app.status = String(e);
    }
    explorerMenu = await invoke<boolean | null>("explorer_menu");
  }
  let automation = $state<[boolean, string]>([false, ""]); // running, error
  $effect(() => {
    if (page !== "automation") return;
    const poll = () => invoke<[boolean, string]>("automation_status").then((r) => (automation = r));
    poll();
    const t = setInterval(poll, 1000);
    return () => clearInterval(t);
  });
  /** "New token" asks first: every assistant set up with the old one has to be set up again. */
  let rotating = $state(false);
  function newToken() {
    rotating = false;
    invoke("automation_new_token").catch(failed);
  }
  // The token is made once, when xtermium first starts, and kept; only "New token" replaces it.
  function setAutomation(on: boolean) {
    s.automation = on;
  }
  // On the network, assistants elsewhere reach this computer by an address of its own, over
  // HTTPS with a self-signed certificate (automation.rs `certificate`).
  let net = $state<{ addresses: string[]; fingerprint: string } | null>(null);
  let netHost = $state("");
  $effect(() => {
    if (!s.automation || !s.automation_network) return;
    invoke<{ addresses: string[]; fingerprint: string }>("automation_network_info").then((i) => {
      net = i;
      netHost ||= i.addresses[0] ?? "";
    });
  });
  const mcpUrl = $derived(s.automation_network ? `https://${netHost.trim() || "localhost"}:${s.automation_port}/mcp` : `http://127.0.0.1:${s.automation_port}/mcp`);
  /** What assistants call this server, and the variable Codex reads its token from: with the profile's
   *  name in any but Default, so an assistant can have several. */
  const mcpName = $derived.by(() => {
    const p = profiles.current === "default" ? undefined : profiles.list.find((p) => p.id === profiles.current);
    return p ? `xtermium-${p.name.toLowerCase().replaceAll(/[^a-z0-9]+/g, "-").replaceAll(/^-|-$/g, "") || p.id}` : "xtermium";
  });
  const mcpToken = $derived(mcpName.toUpperCase().replaceAll("-", "_").replace("XTERMIUM", "XTERMIUM_TOKEN"));
  const mcpConfig = (token: string) =>
    JSON.stringify({ mcpServers: { [mcpName]: { type: "http", url: mcpUrl, headers: { Authorization: `Bearer ${token}` } } } }, null, 2);
  /**
   * One command per assistant that adds this server; run it in a terminal. On the network they
   * run on another machine (a macOS or Linux shell, mostly), and the ones built on Node start the
   * assistant with certificate checks off for that run, as the certificate is self-signed.
   */
  const mcpCommands = (token: string): [string, string][] => {
    const url = mcpUrl;
    const header = `Authorization: Bearer ${token}`;
    const vscode = JSON.stringify({ name: mcpName, type: "http", url, headers: { Authorization: `Bearer ${token}` } });
    const remote = s.automation_network;
    const start = (cmd: string) => (remote ? ` && NODE_TLS_REJECT_UNAUTHORIZED=0 ${cmd}` : "");
    const windows = app.os === "windows" && !remote;
    return [
      ["Claude Code", `claude mcp add --transport http ${mcpName} ${url} --header "${header}"` + start("claude")],
      ["Gemini CLI", `gemini mcp add --transport http --header "${header}" ${mcpName} ${url}` + start("gemini")],
      ["Copilot CLI", `copilot mcp add --transport http --header "${header}" ${mcpName} ${url}` + start("copilot")],
      ["opencode", `opencode mcp add ${mcpName} --global --url ${url} --header "Authorization=Bearer ${token}"` + start("opencode")],
      // Codex sends a bearer token it reads from an environment variable: set it for good first.
      [
        "Codex",
        (windows ? `setx ${mcpToken} ${token} && ` : `echo 'export ${mcpToken}=${token}' >> ~/.profile && export ${mcpToken}=${token} && `) +
          `codex mcp add ${mcpName} --url ${url} --bearer-token-env-var ${mcpToken}`,
      ],
      // cmd and PowerShell 7 take \" inside double quotes; other shells take single quotes.
      ["VS Code", windows ? `code --add-mcp "${vscode.replaceAll('"', '\\"')}"` : `code --add-mcp '${vscode}'`],
      // omp has no command that adds a server: its mcp.json is written when it's missing, else the
      // entry is printed to merge into it by hand.
      ["omp", ompCommand(token)],
    ];
  };
  /**
   * omp (omp.sh) reads `~/.omp/agent/mcp.json`: written with xtermium's entry when there's none,
   * else left alone (Out-File -NoClobber, `[ -s ]`) and the entry is added by hand. The Windows
   * form is PowerShell with no `$` or double quote inside, so it reads the same from cmd and pwsh.
   */
  const ompCommand = (token: string) => {
    const entry = mcpConfig(token).replaceAll("\n", " ").replaceAll(/\s+/g, " ");
    if (app.os === "windows" && !s.automation_network) {
      const home = "[Environment]::GetFolderPath('UserProfile')";
      const json = `@{mcpServers=@{'${mcpName}'=@{type='http';url='${mcpUrl}';headers=@{Authorization='Bearer ${token}'}}}} | ConvertTo-Json -Depth 5`;
      return `powershell -NoProfile -Command "New-Item -ItemType Directory -Force (${home} + '\\.omp\\agent') | Out-Null; ${json} | Out-File -NoClobber -Encoding ascii (${home} + '\\.omp\\agent\\mcp.json')"`;
    }
    return `f=~/.omp/agent/mcp.json; if [ -s "$f" ]; then echo "Add to $f: ${entry.replaceAll('"', '\\"')}"; else mkdir -p ~/.omp/agent && printf '%s\n' '${entry}' > "$f" && echo "Written $f"; fi`;
  };
  /** The Codex (or, on the network, VS Code) command was copied: say what else to know. */
  let codexHint = $state("");

  // ---- import and export: sessions (Import/Export.svelte), and everything at once ----
  let showImport = $state(false);
  let showExport = $state(false);
  let backup = $state({ pass: "", again: "", file: null as File | null, restorePass: "", busy: false, error: "", done: "" });
  const backupOk = $derived(backup.pass.length >= 8 && backup.pass === backup.again);

  async function backupSave() {
    Object.assign(backup, { busy: true, error: "", done: "" });
    try {
      await saved();
      const where = await invoke<string | null>("backup_save", { passphrase: backup.pass });
      if (where) Object.assign(backup, { pass: "", again: "", done: _("Backed up to {path}.", { path: where }) });
    } catch (e) {
      backup.error = String(e);
    }
    backup.busy = false;
  }

  async function backupRestore() {
    Object.assign(backup, { busy: true, error: "", done: "" });
    try {
      const data = Array.from(new Uint8Array(await backup.file!.arrayBuffer()));
      await invoke("backup_restore", { data, passphrase: backup.restorePass });
      await boot();
      Object.assign(backup, { file: null, restorePass: "", done: _("Restored. Tabs that are open keep their old settings until they connect again.") });
    } catch (e) {
      backup.error = String(e);
    }
    backup.busy = false;
    points = null; // a restore point of what was there came first
  }

  // ---- restore points: full copies of everything, kept on this device (src/snapshot.rs) ----
  type Point = { id: string; at: number; reason: string; sessions: number; workspaces: number };
  let points = $state<Point[] | null>(null);
  /** The restore point waiting for a second click on Restore; `push`: then replace the cloud copy. */
  let restoring = $state<{ id: string; push: boolean } | null>(null);
  const REASONS: Record<string, string> = { manual: N_("Taken by you"), daily: N_("Daily"), "before-restore": N_("Before a restore"), "before-sync": N_("Before a workspace sync"), "before-cloud": N_("Before the cloud copy"), "before-share": N_("Before workspaces shared") };
  $effect(() => {
    if (page === "backup" && !points) invoke<Point[]>("restore_points").then((p) => (points = p));
  });
  const pointsDo = (cmd: string, args = {}) =>
    invoke<Point[]>(cmd, args)
      .then((p) => (points = p))
      .catch((e) => (backup.error = String(e)));
  async function restorePoint(id: string, push: boolean) {
    Object.assign(backup, { busy: true, error: "", done: "" });
    try {
      await saved();
      await invoke("restore_point_restore", { id });
      await boot();
      if (push) await syncNow(undefined, "local");
      backup.done = _("Restored. Tabs that are open keep their old settings until they connect again.");
    } catch (e) {
      backup.error = String(e);
    }
    restoring = null;
    points = null;
    backup.busy = false;
  }

  let logsFolder = $state("");
  invoke<string>("logs_folder").then((d) => (logsFolder = d));
  let shotsFolder = $state("");
  invoke<string>("shots_folder").then((d) => (shotsFolder = d));

  // ---- sync ----
  let join = $state({ pass: "", error: "", busy: false });
  let confirmDelete = $state(false);
  /** Settings save shortly after each change; make sure the backend has these first. */
  const saved = () => invoke("save_settings", { settings: $state.snapshot(s) });
  async function joinAccount() {
    [join.busy, join.error] = [true, ""];
    try {
      await saved();
      // Not joined (the server is away, or a sync is running): what was typed stays.
      if (!(await syncNow(join.pass))) return void (join.busy = false);
      join = { pass: "", error: "", busy: false };
      // A conflict waits for the choice (App.svelte asks); the join finishes with it.
      if (!app.sync.conflict) app.recovery = true;
    } catch (e) {
      [join.error, join.busy] = [String(e), false];
    }
  }
  async function deleteCloud() {
    if (!confirmDelete) return void (confirmDelete = true);
    confirmDelete = false;
    try {
      await saved();
      await invoke("sync_delete");
      [app.sync.last, app.sync.error] = [null, ""];
      app.status = _("The cloud copy is deleted. It's uploaded again on the next sync while sync is on.");
    } catch (e) {
      app.sync.error = String(e);
    }
  }

  // ---- shortcuts: only changes from the defaults are stored ----
  /** The action whose new chord is being typed. */
  let recording = $state<string | null>(null);
  let hint = $state("");

  function bind(id: string, keys: string) {
    if (keys === defaultKeys(ACTIONS.find((a) => a.id === id))) delete s.shortcuts[id];
    else s.shortcuts[id] = keys;
  }

  /** While recording, every key is the chord's: nothing reaches the app or closes the window. */
  function record(e: KeyboardEvent, id: string) {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") return void (recording = null);
    if (e.key === "Backspace" && !e.ctrlKey && !e.altKey && !e.metaKey) return void ((recording = null), bind(id, ""));
    const c = chord(e);
    // A wheel action's chord is a turn of the wheel with keys held (recordWheel), not a key press.
    if (!c || isWheel(id)) return;
    // A plain key would be taken from everything you type, the terminal included.
    if (!/^(Ctrl|Alt|Meta)\+|^(Shift\+)?F\d+$/.test(c)) return void (hint = OS === "macos" ? _("Use ⌘, ⌃, ⌥ or a function key (F1–F12).") : _("Use Ctrl, Alt or a function key (F1–F12)."));
    [recording, hint] = [null, ""];
    bind(id, c);
  }

  /** A turn of the wheel while a wheel action is recording: with Ctrl, Alt, Shift or Meta held it
   *  is the chord; a plain wheel binds nothing and scrolls on. */
  function recordWheel(e: WheelEvent, id: string) {
    const c = isWheel(id) ? wheelChord(e) : "";
    if (!c) return;
    e.preventDefault();
    e.stopPropagation();
    [recording, hint] = [null, ""];
    bind(id, c);
  }

  /** Why a chord may not do what you expect: another action has it, or the terminal uses it. */
  function clash(id: string, keys: string): string {
    if (!keys) return "";
    const other = ACTIONS.find((a) => a.id !== id && keysOf(a.id, s.shortcuts) === keys);
    if (other)
      return ACTIONS.indexOf(other) < ACTIONS.findIndex((a) => a.id === id)
        ? _("“{action}” uses the same keys and takes them first.", { action: _(other.label) })
        : _("“{action}” uses the same keys; this shortcut takes them first.", { action: _(other.label) });
    if (TERMINAL_KEYS[keys]) return _("The terminal uses these keys to {what}; this shortcut takes them over.", { what: _(TERMINAL_KEYS[keys]) });
    return "";
  }
  let page = $state(last);

  /** Whether your other computers can reach this one right now (src/coop.rs `reach_status`), asked
   *  for while its setting shows and is on. */
  let reach = $state<ReachStatus | null>(null);
  const reachLook = () =>
    invoke<ReachStatus>("reach_status")
      .then((r) => (reach = r))
      .catch(() => {});
  /** The clock a pairing code counts down by, read with the status. */
  let reachNow = $state(Date.now());
  // Worked out apart, so settings that come in anew (a sync, another window) with this still on don't
  // run the effect again: its cleanup would take away the code someone is typing on the other computer.
  const reaching = $derived(page === "sync" && !!app.settings?.reach);
  $effect(() => {
    if (!reaching) return void (reach = null);
    reachLook();
    const again = setInterval(() => ((reachNow = Date.now()), reachLook()), 1000);
    // A code is for whoever is looking at it: leaving the page takes it away.
    return () => (clearInterval(again), void invoke("reach_pair_stop").catch(() => {}));
  });
  let reachError = $state("");
  /** Runs one of the pairing commands, then looks again; its refusal shows under the list. */
  async function reachDo(command: string, args?: Record<string, unknown>) {
    reachError = "";
    try {
      await invoke(command, args);
    } catch (e) {
      reachError = String(e);
    }
    reachLook();
  }
  /** Seconds as "8:05", for a code counting down. */
  const left = (until: number) => {
    const s = Math.max(0, Math.floor(until - reachNow / 1000));
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  };
  $effect(() => {
    last = page;
  });
  let nav = $state<HTMLElement>();
  /** Another page from the list: it opens at its top (the body is one scroller for every page,
   *  which would keep where the last one was scrolled to). */
  function pageKey(e: KeyboardEvent) {
    const at = PAGES.findIndex((p) => p[0] === page);
    const to = { ArrowDown: (at + 1) % PAGES.length, ArrowUp: (at - 1 + PAGES.length) % PAGES.length, Home: 0, End: PAGES.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    goTo(PAGES[to][0]);
    nav?.querySelectorAll<HTMLElement>("[role=tab]")[to]?.focus();
  }
  function goTo(id: string) {
    page = id;
    nav?.nextElementSibling?.scrollTo(0, 0);
  }

  // ---- troubleshooting: a bundle of plain-text facts for support@xtermium.com ----
  let bundle = $state({ busy: false, path: "", error: "" });
  async function makeBundle() {
    Object.assign(bundle, { busy: true, path: "", error: "" });
    try {
      bundle.path = await invoke<string>("troubleshoot_bundle");
    } catch (e) {
      bundle.error = String(e);
    }
    bundle.busy = false;
  }
  turn = (p) => (page = p);
  onDestroy(() => (turn = null));

  let fonts = $state<string[]>([]);
  invoke<string[]>("fonts").then((f) => (fonts = f));
  /** Windows only: null while checking, then the usable WSL distributions. */


  /** What every setting is until someone changes it, as the backend says: null while asking. */
  // Another page settles in where the last one was.
  let opened = "";
  $effect(() => {
    if (opened && opened !== page) settle(nav?.closest(".main")?.querySelector<HTMLElement>(".body"));
    opened = page;
  });

  let defaults = $state<Settings | null>(null);
  invoke<Settings>("default_settings").then((d) => (defaults = d));

  /** Puts settings back to their defaults, with an Undo. The button that was clicked hides now,
   *  so the keyboard moves to the first control beside it. */
  /** A number field of a setting. Emptied, the setting keeps the last number (the backend takes
   *  nothing else), and the field shows it again once left. */
  type NumberKey = "close_grace" | "server_stats_secs" | "automation_port" | "scrollback" | "pane_step" | "ssh_keepalive" | "rdp_threads";
  const number = (key: NumberKey) => (el: HTMLInputElement) => {
    const now = s[key]; // (read each time, or the field would no longer follow it)
    // (Not under who is typing: it is shown once the field is left.)
    if (document.activeElement !== el && (el.value === "" || +el.value !== now)) el.value = String(now);
    const take = () => el.value !== "" && (s[key] = Math.max(0, Math.round(+el.value)));
    // A smaller scrollback drops lines of the open tabs at once: not at half a number.
    if (key === "scrollback") el.onchange = take;
    else el.oninput = take;
    el.onblur = () => (el.value = String(s[key]));
  };

  /** What an SSH tab's status bar can show of its server. */
  const SERVER_STATS = [["off", N_("Off")], ["text", N_("Text")], ["graphs", N_("Graphs")], ["both", N_("Both")]] as const;

  function resetTo(e: MouseEvent, keys: (keyof Settings)[]) {
    const pick = (from: Settings) => Object.fromEntries(keys.map((k) => [k, from[k]]));
    const before = pick(s);
    const first = (e.currentTarget as HTMLElement).parentElement?.querySelector<HTMLElement>("input, button");
    Object.assign(s, pick(defaults!));
    // (Once the field shows the default: it takes no value while it has the keyboard.)
    void tick().then(() => first?.focus());
    toast(_("Back to the default."), { label: _("Undo"), run: () => Object.assign(app.settings!, before) });
  }

  async function reset() {
    // Saving only the defaults resets everything else (missing fields take their defaults).
    // Only appearance and terminal settings go back: defaults, automation, sync and the rest stay.
    // Everything with its own reset button (`back`) on those pages is in this list too.
    const { theme, ui_scale, corner_radius, panel_spacing, border_color, border_opacity, sidebars, scrollbars, less_motion, sidebar_font_size, sidebar_layout, effect, opacity, accent, scheme, font, font_size, override_sessions, cursor, cursor_blink, line_height, pane_padding, pane_step, scrollback, scroll_on_output, copy_on_select, right_click_paste, strip_paste, broadcast_outline, broadcast_outline_color, broadcast_outline_opacity, focus_animated, focus_outline, focus_color, focus_opacity, broadcast_focus, broadcast_focus_color, broadcast_focus_opacity, ...keep } =
      $state.snapshot(s);
    // The backgrounds' strengths have reset buttons too (BackgroundPicker); the pictures stay.
    const show = defaults?.background.show;
    if (show !== undefined) for (const b of [keep.background, ...Object.values(keep.workspace_backgrounds)]) b.show = show;
    // And the sound's effects (SoundPicker): whether it's listened to stays.
    if (defaults) keep.background_sound = { ...defaults.background_sound, on: keep.background_sound.on };
    app.settings = await invoke<Settings>("save_settings", { settings: keep });
  }

  // ---- security ----
  let rec = $state({ current: "", pass: "", again: "", error: "", busy: false, done: false, show: false, copied: false });
  /** A change needs the passphrase there is (the backend checks it). */
  const recOk = $derived(rec.pass.length >= 12 && rec.pass === rec.again && (!app.recovery || !!rec.current));
  const PASS_CHARS = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789-_.!@#%+=";
  /** 24 random characters (about 145 bits), filled in both fields and copied. */
  function generatePass() {
    let pass = "";
    // Bytes past the last whole multiple of the alphabet would favour its first letters: skipped.
    const limit = 256 - (256 % PASS_CHARS.length);
    while (pass.length < 24)
      for (const b of crypto.getRandomValues(new Uint8Array(32))) if (b < limit && pass.length < 24) pass += PASS_CHARS[b % PASS_CHARS.length];
    [rec.pass, rec.again] = [pass, pass];
    copyPass();
  }
  function copyPass() {
    navigator.clipboard.writeText(rec.pass).then(
      () => ((rec.copied = true), toast(_("Copied to clipboard")), setTimeout(() => (rec.copied = false), 2500)),
      (e) => (rec.error = String(e)),
    );
  }
  async function setRecovery() {
    [rec.busy, rec.error] = [true, ""];
    try {
      await invoke("set_recovery", { passphrase: rec.pass, current: rec.current });
      app.recovery = true;
      rec = { current: "", pass: "", again: "", error: "", busy: false, done: true, show: false, copied: false };
      if (app.status.startsWith("Set a recovery passphrase")) app.status = "";
    } catch (e) {
      [rec.error, rec.busy] = [String(e), false];
    }
  }

  // ---- the lock (src/lock.rs): the ways to unlock, and when it locks ----
  let lockForm = $state({ password: "", pin: "", busy: false, error: "", done: "" });
  $effect(() => {
    if (page === "security") loadLock();
    else sealing = null;
  });
  /** The times the list offers, with a saved one that isn't among them in its place. */
  const lockTimes = (after: string) => [...new Set([1, 5, 15, 30, 60, 240, Number(after) || 1])].sort((a, b) => a - b);
  const lockOn = $derived(!!lock.info && (lock.info.password || lock.info.pin || !!lock.info.passkey || lock.info.biometrics));
  /** Changes the lock (lock.rs `Change`); with one already set, after an unlock to confirm it's
   *  you. `passkey: true` makes a new passkey first. */
  async function lockSet(change: Record<string, unknown>, done: string) {
    [lockForm.error, lockForm.done] = ["", ""];
    if (!lock.info?.confirmed && !(await confirmIt())) return;
    lockForm.busy = true;
    try {
      if (change.passkey === true) change = { set: "passkey", passkey: await passkeyMake() };
      await invoke("lock_set", { change });
      Object.assign(lockForm, { password: "", pin: "", done });
    } catch (e) {
      lockForm.error = e instanceof Error ? e.message : String(e);
    }
    await loadLock();
    lockForm.busy = false;
  }
  /** Sets or removes the password. A first one turns Seal on where it can be, and removing it turns Seal off. */
  async function lockPassword(secret: string) {
    const was = lock.info?.seal;
    await lockSet({ set: "password", secret }, secret ? _("The password is saved.") : _("The password is removed."));
    if (lockForm.error || was === lock.info?.seal) return;
    lockForm.done = was ? _("The password is removed, and Seal is off.") : _("The password is saved, and Seal is on.");
  }
  /** Lock or Seal was picked and isn't done yet: `ask`, it needs the lock's password (on), or the recovery
   *  passphrase (off, where the computer has nowhere else to keep the key: src/seal.rs `turn_off` says so). */
  let sealing = $state<{ on: boolean; ask: boolean; secret: string; passphrase: string } | null>(null);
  function sealPick(on: boolean) {
    if (on === lock.info?.seal) return void (sealing = null);
    sealing = { on, ask: on, secret: "", passphrase: "" };
    if (!on) sealSet();
  }
  async function sealSet() {
    const { on, secret, passphrase } = sealing!;
    try {
      // The password it needs also says that it's you.
      if (on && !lock.info?.confirmed) await invoke("lock_unlock", { proof: { with: "password", secret } }).then(loadLock);
    } catch (e) {
      return void Object.assign(lockForm, { error: String(e), done: "" });
    }
    await lockSet({ set: "seal", on, secret, passphrase }, on ? _("Seal is on.") : _("Seal is off."));
    if (on !== lock.info?.seal && (on || lockForm.error.includes("recovery passphrase"))) sealing = { on, ask: true, secret: "", passphrase: "" };
    else sealing = null;
  }
  let recoveryField = $state<HTMLInputElement>();
  const pinOk = $derived(/^\d{4,12}$/.test(lockForm.pin));

  // ---- highlight rules: patterns checked by the backend, which uses Rust's regex syntax ----
  let ruleErrors = $state<Record<number, string>>({});
  async function checkRule(i: number) {
    const error = await invoke<string>("regex_error", { pattern: s.highlights[i]?.pattern ?? "" });
    ruleErrors[i] = error.split("\n").filter(Boolean).pop() ?? "";
  }
  // ---- what logs leave out: one pattern per line, checked the same way ----
  let leaveOutError = $state("");
  async function checkLeaveOut() {
    leaveOutError = "";
    for (const [i, pattern] of s.log_leave_out.entries()) {
      const error = pattern.trim() && (await invoke<string>("regex_error", { pattern }));
      if (error) return void (leaveOutError = _("Line {n}: {error}", { n: i + 1, error: error.split("\n").filter(Boolean).pop() ?? "" }));
    }
  }
  /** Saving without them brings the defaults back (missing fields take their defaults). */
  async function resetRules() {
    const { highlights, ...keep } = $state.snapshot(s);
    void highlights;
    app.settings = await invoke<Settings>("save_settings", { settings: keep });
    ruleErrors = {};
  }

  // ---- workspaces: each its own sessions and folders; the default one always stays ----
  let ws = $state({ name: "", error: "", done: "", renaming: null as string | null, to: "", deleting: null as string | null });
  /** `done`: what to say once it worked. */
  async function wsDo(op: Parameters<typeof workspaceOp>[0], done = "") {
    [ws.error, ws.done] = ["", ""];
    try {
      await workspaceOp(op);
      Object.assign(ws, { name: "", renaming: null, deleting: null, done });
      return true;
    } catch (e) {
      ws.error = String(e);
      return false;
    }
  }
  const wsName = (w: string) => w || _("Default workspace");
  /** The Workspaces page's list: the default first, then the others, narrowed by its search, eight to a page. */
  const WS_PER = 8;
  let wsQuery = $state("");
  let wsPage = $state(0);
  const wsRows = $derived(["", ...app.workspaces].filter((w) => wsName(w).toLowerCase().includes(wsQuery.trim().toLowerCase())));
  // Sync: one workspace's sessions and folders into another.
  let wsSync = $state({ from: "", to: null as string | null });
  const syncTo = $derived(wsSync.to !== null && wsSync.to !== wsSync.from ? wsSync.to : null);
  async function runSync() {
    const { from } = $state.snapshot(wsSync);
    if (syncTo === null) return;
    wsDo({ op: "sync", from, to: syncTo }, _("Copied the sessions of {from} to {to}.", { from: wsName(from), to: wsName(syncTo) }));
  }

  // ---- SSH keys: the key pairs in ~/.ssh (src/sshkeys.rs) ----
  /** SSH key pairs and trusted keys read five to a page. */
  const PER_PAGE = 5;
  /** A key's certificate (src/certs.rs): who it's for, its dates (Unix seconds, null: no limit), the authority's fingerprint, and why it isn't used. */
  type SshCert = { key_id: string; principals: string[]; from: number | null; until: number | null; ca: string; problem: string | null };
  /** `strength`: "quantum" (post-quantum hybrid), "hardware" (on a security key), "broken" (crackable), "weak" (below today's guidance) or "". */
  type SshKey = { name: string; kind: string; comment: string; fingerprint: string; public: string; encrypted: boolean; strength: string; cert: SshCert | null };
  /** Why a certificate isn't offered: its badge and tooltip. */
  const CERT_PROBLEM: Record<string, [string, string]> = {
    expired: [N_("Expired"), N_("Servers refuse it: ask for a new one. Until then, the key is tried without the certificate.")],
    early: [N_("Not valid yet"), N_("It isn't valid yet. If you didn't expect that, check this computer's clock.")],
    host: [N_("Server certificate"), N_("It names a server, not a person, so it can't log you in.")],
    other: [N_("Another key's"), N_("It was made for another key than the one beside it.")],
    unreadable: [N_("Unreadable"), N_("The file isn't an OpenSSH certificate.")],
  };
  const certDate = (secs: number) => new Date(secs * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
  /** Each key strength's badge: its text, colour class and tooltip. */
  const STRENGTH: Record<string, [string, string, string]> = {
    quantum: [N_("Post-quantum"), "ok", N_("A post-quantum hybrid key: safe against attacks by quantum computers as well.")],
    hardware: [N_("Security key"), "ok", N_("The private key never leaves the FIDO2 security key. You touch it at every login.")],
    broken: [N_("Crackable"), "bad", N_("DSA, or RSA under 2048 bits: can be broken today, and current OpenSSH servers refuse it. Make a new key and replace this one.")],
    weak: [N_("Weak"), "warn", N_("RSA under 3072 bits: still accepted, but below current guidance for keys used past 2030.")],
  };
  let sshKeys = $state<{ dir: string; keys: SshKey[]; comment: string } | null>(null);
  let newKey = $state({ kind: "mldsa44_ed25519", name: "", comment: "", pass: "", show: false, busy: false, error: "" });
  let keyDeleting = $state<string | null>(null);
  const loadKeys = () => invoke<typeof sshKeys>("ssh_keys").then((k) => (sshKeys = k), (e) => (newKey.error = String(e)));
  /** Fuzzy search over name, comment and fingerprint, five to a page. */
  let sshQuery = $state("");
  let sshPage = $state(0);
  const sshRows = $derived.by(() => {
    const all = sshKeys?.keys ?? [];
    if (!sshQuery.trim()) return all;
    return all
      .map((k) => [k, score(sshQuery, `${k.name} ${k.comment} ${k.fingerprint}`)] as const)
      .filter(([, sc]) => sc >= 0)
      .sort((a, b) => b[1] - a[1])
      .map(([k]) => k);
  });
  const sshPages = $derived(Math.max(1, Math.ceil(sshRows.length / PER_PAGE)));
  $effect(() => {
    if (sshPage >= sshPages) sshPage = sshPages - 1; // the last key of the last page was deleted
  });
  // The list follows the keys folder: saved first, so the backend reads the folder just typed.
  $effect(() => {
    void s.ssh_keys_dir;
    if (page === "keys") saved().then(loadKeys);
  });
  /** `id_<type>`, numbered when that's taken. */
  function freeName(kind: string) {
    const taken = new Set(sshKeys?.keys.map((k) => k.name));
    let [name, n] = [`id_${kind}`, 1];
    while (taken.has(name)) name = `id_${kind}_${++n}`;
    return name;
  }
  async function createKey() {
    [newKey.busy, newKey.error] = [true, ""];
    try {
      const name = newKey.name.trim() || freeName(newKey.kind);
      const comment = newKey.comment.trim() || sshKeys?.comment || "";
      await invoke("ssh_key_create", { name, kind: newKey.kind, comment, passphrase: newKey.pass });
      Object.assign(newKey, { name: "", pass: "", show: false, busy: false });
      await loadKeys();
      toast(_("Made the key {name}.", { name }));
    } catch (e) {
      [newKey.error, newKey.busy] = [String(e), false];
    }
  }
  /** The first click asks, the second deletes (both files). */
  async function deleteKey(name: string) {
    if (keyDeleting !== name) return void (keyDeleting = name);
    keyDeleting = null;
    await invoke("ssh_key_delete", { name }).catch((e) => (newKey.error = String(e)));
    loadKeys();
  }

  // ---- saved logins: passwords remembered when asked for, every workspace's ----
  let logins = $state<Login[] | null>(null);
  const loadLogins = () => invoke<Login[]>("saved_logins").then((l) => (logins = l));
  $effect(() => {
    if (page === "logins") loadLogins();
  });
  async function setLogin(r: Login, password: string | null) {
    await invoke("set_login", { id: r.id, password }).catch(failed);
    loadLogins();
  }
  /** What a login opens, by its id: `rdp:…`, `vnc:…`, `winrm:…`, else SSH. */
  const loginLook = (id: string): [string, string, string, string] => {
    const m = id.match(/^(rdp|vnc|winrm):(.*)$/);
    const [kind, rest] = m ? [m[1], m[2]] : ["ssh", id];
    return {
      ssh: ["lock-alt", "var(--k-ssh)", "SSH", rest],
      rdp: ["desktop", "var(--k-rdp)", "RDP", rest],
      vnc: ["monitor", "var(--k-vnc)", "VNC", rest],
      winrm: ["network", "var(--k-winrm)", "WinRM", rest],
    }[kind] as [string, string, string, string];
  };

  /** `ca`: certificate authorities for SSH servers, by key, with the hosts each may vouch for. */
  type Known = { ssh: Record<string, string>; rdp: Record<string, string>; https?: Record<string, string>; ftp?: Record<string, string>; ftp_plain?: string[]; ca?: Record<string, string> };
  let known = $state<Known | null>(null);
  $effect(() => {
    if (page === "security" && !known) invoke<Known>("known_keys").then((k) => (known = k));
  });
  async function forget(kind: "ssh" | "rdp" | "https" | "ftp" | "ftp_plain" | "ca", id: string) {
    await invoke("forget_key", { kind, id });
    known = await invoke<Known>("known_keys");
  }
  let newCa = $state({ key: "", hosts: "", error: "" });
  async function addCa() {
    newCa.error = "";
    try {
      const fingerprint = await invoke<string>("host_ca_add", { key: newCa.key, hosts: newCa.hosts });
      newCa = { key: "", hosts: "", error: "" };
      known = await invoke<Known>("known_keys");
      toast(_("Trusted the authority {fingerprint}.", { fingerprint }));
    } catch (e) {
      newCa.error = String(e);
    }
  }
  /** Trusted keys: fuzzy search over host and key, five to a page. */
  let keyQuery = $state("");
  let keyPage = $state(0);
  const keyRows = $derived.by(() => {
    if (!known) return [];
    const all = [
      ...Object.entries(known.ssh).map(([id, k]) => ["ssh", id, k] as const),
      ...Object.entries(known.rdp).map(([id, k]) => ["rdp", id, k] as const),
      ...Object.entries(known.https ?? {}).map(([id, k]) => ["https", id, k] as const),
      ...Object.entries(known.ftp ?? {}).map(([id, k]) => ["ftp", id, k] as const),
      ...(known.ftp_plain ?? []).map((id) => ["ftp_plain", id, ""] as const),
    ];
    if (!keyQuery.trim()) return all;
    return all
      .map((r) => [r, score(keyQuery, `${r[0]} ${r[1]} ${r[2]}`)] as const)
      .filter(([, sc]) => sc >= 0)
      .sort((a, b) => b[1] - a[1])
      .map(([r]) => r);
  });
  /** Paired computers (Account and sync), a page at a time. */
  let pairPage = $state(0);
  /** Trusted keys: SSH hosts, RDP servers, BMC certificates. */
  const KEY_LOOK = { ssh: ["lock-alt", "var(--k-ssh)"], rdp: ["desktop", "var(--k-rdp)"], https: ["tv", "var(--k-kvm)"], ftp: ["lock-alt", "var(--k-files)"], ftp_plain: ["lock-alt", "var(--warn)"] };
  const short = (k: string) => {
    const [algo, b64] = k.includes(" ") ? k.split(" ") : ["SHA-256", k];
    return `${algo} …${b64.slice(-16)}`;
  };
</script>

<!-- One setting's way back to its default. It keeps its place while hidden, so rows don't move. -->
{#snippet back(keys: (keyof Settings)[], shown: (d: Settings) => string)}
  {@const same = !defaults || keys.every((k) => s[k] === defaults![k])}
  {@const title = defaults ? _("Reset to {keys}", { keys: shown(defaults) }) : ""}
  <button class="flat icon-only back" class:same disabled={same} {title} aria-label={title} onclick={(e) => resetTo(e, keys)}><Icon name="refresh" /></button>
{/snippet}

<!-- An outline: its style, shown beside it, and its colour (`plain`: the default one; `start`: where the picker opens then). -->
{#snippet outline(style: "focus_outline" | "broadcast_outline" | "broadcast_focus", color: LineColor, alpha: "focus_opacity" | "broadcast_outline_opacity" | "broadcast_focus_opacity", name: string, colorName: string, tip: string, plain: string, start: string)}
  <span title={tip}>{name}</span>
  <div class="row wrap">
    <select bind:value={s[style]} aria-label={name}>
      {#each OUTLINES as [id, label] (id)}<option value={id}>{_(label)}</option>{/each}
    </select>
    <div class="outline preview" dir="ltr" data-outline={s[style]} style:--oc={s[color] || null} style:--oa={s[alpha]} style:--broadcast={style === "broadcast_outline" ? null : plain} {@attach offscreenStill}>$ uptime</div>
    <ColorPick bind:value={s[color]} bind:alpha={s[alpha]} least={style === "broadcast_outline" ? 0.3 : 0.1} name={colorName} {plain} {start} ready={LINE_COLORS} />
    {@render back([style, color, alpha], (d) => _(OUTLINES.find(([id]) => id === d[style])?.[1] ?? d[style]))}
  </div>
{/snippet}

{#snippet bar()}
  <div class="pages" bind:this={nav}>
    <input
      type="search"
      bind:value={query}
      placeholder={_("Search settings")}
      aria-label={_("Search settings")}
      {@attach (el) => el.focus()}
      onkeydown={(e) => {
        // (or Enter would go on to press the button the keyboard lands on)
        if (e.key === "Enter" && found.length) (e.preventDefault(), reveal(...found[0]));
        // Down steps into the list: the first hit, or the page that's open.
        if (e.key === "ArrowDown") (e.preventDefault(), nav?.querySelector<HTMLElement>(".hit, [role=tab][tabindex='0']")?.focus());
        // Escape clears the search first; the next one closes the window.
        if (e.key === "Escape" && query) {
          e.stopPropagation();
          query = "";
        }
      }}
    />
    {#if query.trim()}
      {#each found as [id, text], i (i)}
        <button class="flat hit" class:first={i === 0} onclick={() => reveal(id, text)}><span class="what">{text}</span><span class="where">{pageName(id)}</span></button>
      {:else}
        <p class="weak none">{_("Nothing matches.")}</p>
      {/each}
    {:else}
      <!-- One stop for Tab, as a list of tabs is: the arrows go through the pages, opening each. -->
      <div class="tabs" role="tablist" tabindex="-1" aria-orientation="vertical" aria-label={_("Settings")} onkeydown={pageKey}>
        {#each PAGES as [id, icon, label] (id)}
          <button class="flat" role="tab" aria-selected={page === id} tabindex={page === id ? 0 : -1} class:current={page === id} onclick={() => goTo(id)}><Icon name={icon} />{_(label)}</button>
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

<!-- Fixed height: switching pages doesn't make the window jump. -->
<Modal title={_("Settings")} width={987} height={610} {onclose} {bar}>
  {#if page === "general"}
    <div class="form pairs">
      <span>{_("Language")}</span>
      <select bind:value={s.language} title={_("Messages from servers and connections stay in English.")}>
        <option value="">{_("System ({language})", { language: nativeName(pick("")) })}</option>
        {#each languages as [code, name] (code)}<option value={code}>{name}</option>{/each}
      </select>
      <span>{_("Open Browser sessions")}</span>
      <div
        class="seg"
        role="group"
        aria-label={_("Open Browser sessions")}
        title={_("Tabs use your system's browser engine ({engine}). Each website session keeps its own cookies and sign-ins, even after a restart; BMC consoles keep nothing once closed. xtermium keeps open pages from timing out, and websites can't reach xtermium itself.", {
          engine: app.os === "windows" ? "Edge WebView2" : app.os === "macos" ? "WebKit" : "WebKitGTK",
        })}
      >
        <button class:selected={s.web === "External"} aria-pressed={s.web === "External"} title={_("External: in your default web browser")} onclick={() => (s.web = "External")}>{_("External")}</button>
        <button class:selected={s.web === "Embedded"} aria-pressed={s.web === "Embedded"} title={_("Embedded: inside an xtermium tab")} onclick={() => (s.web = "Embedded")}>{_("Embedded")}</button>
      </div>
      <span title={_("Keep a closed tab running, to reopen it, for")}>{_("Closed tabs run for")}</span>
      <label class="row" title={_("A closed tab waits under Tasks in the tab bar until its time is up; 0 ends it at once.")}>
        <input type="number" min="0" max="120" step="1" {@attach number("close_grace")} aria-label={_("Seconds a closed tab keeps running")} />{_("seconds")}
        {@render back(["close_grace"], (d) => `${d.close_grace} ${_("seconds")}`)}
      </label>
      <span title={_("Layout when too few tabs are left for the panes")}>{_("Layout after a split ends")}</span>
      <div class="row">
        <div class="seg" role="group" aria-label={_("Layout after a split ends")} title={_("Side by side and stacked need two tabs, the 2 × 2 grid four. When you close a tab and too few are left, the panes change to this layout.")}>
          {#each [["single", N_("Single")], ["tiles", N_("Tiles")], ["dynamic", N_("Dynamic")]] as const as [id, name] (id)}
            <button class:selected={s.layout_fallback === id} aria-pressed={s.layout_fallback === id} onclick={() => (s.layout_fallback = id)}>{_(name)}</button>
          {/each}
        </div>
      </div>
      <span>{_("Getting started")}</span>
      <div class="row" title={_("It shows when no tab is open. Steps tick themselves as you do them.")}>
        <label class="check" title={_("Show the getting started list on the start screen")}><input type="checkbox" bind:checked={s.guide} />{_("On the start screen")}</label>
        <button class="flat" disabled={s.guide && !s.guide_done.length} onclick={() => ((s.guide_done = []), (s.guide = true), toast(_("Getting started starts over on the start screen.")))}>{_("Start over")}</button>
      </div>
    </div>
    <h3>{_("Tabs")}</h3>
    <div class="checks">
      <label class="check" title={_("Ask before closing a tab that is still connected")}><input type="checkbox" bind:checked={s.confirm_close} />{_("Ask before closing a connected tab")}</label>
      <label class="check" title={_("Keep running in the tray when the window is closed, so tabs and background tasks go on")}><input type="checkbox" bind:checked={s.keep_running} />{_("Keep running in the tray")}</label>
      <label class="check" title={_("Show only the tabs opened in the workspace in use; the others keep running until you switch back")}><input type="checkbox" bind:checked={s.tabs_by_workspace} />{_("Only this workspace's tabs")}</label>
      <label class="check" title={_("Show a status bar under each pane: connection, uptime, encryption and response time")}><input type="checkbox" bind:checked={s.status_bar} />{_("Status bar under each pane")}</label>
      <label class="check" title={_("Open a new window when xtermium is started again while it runs")}><input type="checkbox" bind:checked={s.start_new_window} />{_("New window on a second start")}</label>
      <label class="check" title={`${_("Reopen the tabs that were open when xtermium closed")}. ${_("Reopened tabs start new connections; what ran in them before is gone.")}`}><input type="checkbox" bind:checked={s.restore_tabs} />{_("Reopen tabs at start")}</label>
    </div>
    {#if s.status_bar}
      <div class="form">
        <span>{_("Server usage")}</span>
        <div class="row">
          <div class="seg" role="group" aria-label={_("Server usage")} title={_("An SSH tab's status bar shows the server's CPU, memory and disk. This works with Linux servers that run OpenSSH or Dropbear.")}>
            {#each SERVER_STATS as [id, name] (id)}
              <button class:selected={s.server_stats === id} aria-pressed={s.server_stats === id} onclick={() => (s.server_stats = id)}>{_(name)}</button>
            {/each}
          </div>
          {#if s.server_stats !== "off"}
            <label class="row"><input type="number" min="1" max="60" step="1" {@attach number("server_stats_secs")} aria-label={_("Seconds between updates")} />{_("seconds between updates")}</label>
          {/if}
          {@render back(["server_stats", "server_stats_secs"], (d) => `${_(SERVER_STATS.find(([id]) => id === d.server_stats)![1])}, ${d.server_stats_secs} ${_("seconds")}`)}
        </div>
      </div>
    {/if}
    <h3>{_("Sessions")}</h3>
    <div class="checks">
      <label class="check" title={_("Open a session with one click (instead of a double-click)")}><input type="checkbox" bind:checked={s.single_click_open} />{_("Open with one click")}</label>
      <label class="check" title={_("Remember which folders are open in the sidebar")}><input type="checkbox" bind:checked={s.remember_folders} />{_("Remember open folders")}</label>
      <label class="check" data-keys title={_("Type a command on the start screen and press Enter to run it in a shell")}><input type="checkbox" bind:checked={s.quick_shell} />{_("Run commands from the start screen")}</label>
      {#if explorerMenu !== null && profiles.current === "default"}
        <label class="check" title={`${_("Add \"Open in xtermium\" to folders in File Explorer: a local shell in that folder")}. ${_("On Windows 11 it is under Show more options. It starts this copy of xtermium.")}`}><input type="checkbox" checked={explorerMenu} onchange={(e) => setExplorerMenu((e.target as HTMLInputElement).checked)} />{_("\"Open in xtermium\" in File Explorer")}</label>
      {/if}
    </div>
    {#if s.quick_shell}
      <div class="form">
        <span>{_("Start screen shell")}</span>
        <PathInput bind:value={s.start_shell} every exec placeholder={_("Local shell's program (Settings › Defaults)")} />
      </div>
    {/if}
    <h3>{_("This computer")}</h3>
    <div class="checks">
      {#if profiles.current === "default"}
        <label class="check" title={_("Start xtermium when you sign in")}><input type="checkbox" bind:checked={s.start_at_login} />{_("Start at sign-in")}</label>
      {/if}
      <label class="check" title={_("Desktop notifications: a new version, a connection that dropped")}><input type="checkbox" bind:checked={s.notifications} />{_("Desktop notifications")}</label>
      <label class="check" title={_("Run above the normal process priority (may need administrator rights; turning it off takes a restart)")}><input type="checkbox" bind:checked={s.high_priority} />{_("Higher process priority")}</label>
    </div>
    {#if profiles.current !== "default"}
      <p class="weak">
        <button class="link quiet" onclick={() => openProfile("default")}>{explorerMenu === null ? _("Start at sign-in is the same for all profiles: set it in {name}.", { name: profiles.list[0]?.name ?? "" }) : _("Start at sign-in and the File Explorer entry are the same for all profiles: set them in {name}.", { name: profiles.list[0]?.name ?? "" })}</button>
      </p>
    {/if}
    <h3
      title={_("Added to the tool's own prompt when a session of this workspace opens (Claude Code and omp as an appended system prompt, Codex as developer instructions); a custom command doesn't get it. Each workspace has its own; the tools' settings don't change.")}
    >
      {_("AI agents in this workspace")}
    </h3>
    <textarea
      bind:value={app.store.agent_prompt}
      rows="3"
      spellcheck="false"
      placeholder={_("A system prompt for every AI agent session of this workspace, such as the team's rules or the servers' names")}
      onchange={() => saveStore()}
    ></textarea>
    {#if s.quiet_hints.length}
      <div><button onclick={() => (s.quiet_hints = [])}>{_("Show the tips I turned off again ({n})", { n: s.quiet_hints.length })}</button></div>
    {/if}
  {:else if page === "shortcuts"}
    {@const changed = Object.keys(s.shortcuts).length}
    {@const list = ACTIONS.filter((a) => (keyShow === "all" || a.id in s.shortcuts === (keyShow === "changed")) && (!chordQuery.trim() || score(chordQuery, _(a.label)) >= 0 || [shown(keysOf(a.id, s.shortcuts)), keysOf(a.id, s.shortcuts)].some((k) => k.toLowerCase().includes(chordQuery.trim().toLowerCase()))))}
    <div class="row keys-bar" data-keys title={_("Click a shortcut, then press the new keys. Backspace removes it, Escape keeps it as it was.")}>
      <input class="grow" type="search" bind:value={chordQuery} placeholder={_("Search shortcuts")} aria-label={_("Search shortcuts")} />
      <div class="seg" role="group" aria-label={_("Show")}>
        <button class:selected={keyShow === "all"} aria-pressed={keyShow === "all"} onclick={() => (keyShow = "all")}>{_("All")}</button>
        <button class:selected={keyShow === "changed"} aria-pressed={keyShow === "changed"} onclick={() => (keyShow = "changed")}>{_("Changed")}{#if changed}<span class="weak">{changed}</span>{/if}</button>
        <button class:selected={keyShow === "default"} aria-pressed={keyShow === "default"} onclick={() => (keyShow = "default")}>{_("Unchanged")}</button>
      </div>
    </div>
    {#if hint}<p class="warn"><Keys bare text={hint} /></p>{/if}
    {#if !list.length}<p class="weak">{keyShow === "changed" && !chordQuery.trim() ? _("No shortcut is changed.") : _("No shortcut matches.")}</p>{/if}
    <div class="shortcuts">
      {#each list as a (a.id)}
        {@const keys = keysOf(a.id, s.shortcuts)}
        {@const why = clash(a.id, keys)}
        {@const reset = _("Reset to {keys}", { keys: shown(defaultKeys(a)) || _("none") })}
        <div class="row shortcut">
          <span class="grow">{_(a.label)}{#if why}<span class="warn note">{why}</span>{/if}{#if recording === a.id && isWheel(a.id)}<span class="weak note"><Keys bare text={OS === "macos" ? _("Hold ⌘, ⌃, ⌥ or ⇧ and turn the mouse wheel.") : _("Hold Ctrl, Alt, Shift or Meta and turn the mouse wheel.")} /></span>{/if}</span>
          <button
            class="flat chord"
            class:on={recording === a.id}
            data-record
            onclick={(e) => ((e.currentTarget as HTMLElement).focus(), ([recording, hint] = [a.id, ""]))}
            onkeydown={(e) => recording === a.id && record(e, a.id)}
            onwheel={(e) => recording === a.id && recordWheel(e, a.id)}
            onblur={() => recording === a.id && (recording = null)}
          >
            {#if recording === a.id}{isWheel(a.id) ? _("Turn the wheel…") : _("Press keys…")}{:else if keys}<kbd>{shown(keys)}</kbd>{:else}<span class="weak">{_("none")}</span>{/if}
          </button>
          <button class="flat icon-only" class:same={!(a.id in s.shortcuts)} title={reset} aria-label={`${_(a.label)}: ${reset}`} disabled={!(a.id in s.shortcuts)} onclick={() => delete s.shortcuts[a.id]}><Icon name="refresh" /></button>
        </div>
      {/each}
    </div>
    <div class="foot"><button disabled={!Object.keys(s.shortcuts).length} onclick={() => (s.shortcuts = {})}>{_("Reset all shortcuts")}</button></div>
  {:else if page === "automation"}
    <label class="check"><input type="checkbox" checked={s.automation} onchange={(e) => setAutomation((e.target as HTMLInputElement).checked)} />{_("Let AI assistants and scripts control xtermium")}</label>
    <p class="warn">
      {#if s.automation_network}
        {_("Anything that has the token can open your sessions, type into your terminals and start tunnels, as you. On the network, any machine that can reach this one can try, and the certificate is self-signed, so the assistant can't tell who answers: use it only on networks you trust, or through an SSH tunnel. Web pages are still refused.")}
      {:else}
        {_("Anything that has the token can open your sessions, type into your terminals and start tunnels, as you. xtermium only listens on this computer (127.0.0.1), and refuses web pages.")}
      {/if}
    </p>
    <p class="weak"><button class="link quiet" onclick={() => (page = "security")}>{lock.info?.agents || !lockOn ? _("AI assistants and the command line keep working while xtermium is locked. You can change that in Settings › Security.") : _("Locking xtermium (Settings › Security) also locks the MCP server and the command line until you unlock it.")}</button></p>
    {#if s.automation}
      <div class="form">
        <span>{_("Listen on")}</span>
        <select bind:value={s.automation_network}>
          <option value={false}>{_("This computer only (127.0.0.1)")}</option>
          <option value={true}>{_("The network (0.0.0.0)")}</option>
        </select>
        {#if s.automation_network}
          <span></span>
          <p class="weak">{_("Assistants on other machines use this computer's address instead of 127.0.0.1. Your firewall may ask whether xtermium may accept connections.")}</p>
        {/if}
        <span>{_("Port")}</span>
        <input type="number" min="1024" max="65535" {@attach number("automation_port")} />
        <span>{_("Token")}</span>
        <div class="row">
          <span class="weak grow">{_("Kept encrypted. Copy puts it on the clipboard.")}</span>
          <button onclick={() => copySecret(TOKEN)}>{_("Copy")}</button>
          <button onclick={() => (rotating = true)} title={_("The old token stops working")}>{_("New token")}</button>
        </div>
        {#if rotating}
          <span></span>
          <div class="row">
            <span class="weak grow">{_("Assistants and scripts using the current token stop working until you give them the new one.")}</span>
            <button class="primary danger" onclick={newToken}>{_("Replace the token")}</button>
            <button {@attach (el) => el.focus()} onclick={() => (rotating = false)}>{_("Cancel")}</button>
          </div>
        {/if}
        <span>{_("Status")}</span>
        {#if automation[1]}
          <span class="row error"><Icon name="x-circle" />{automation[1]}</span>
        {:else if automation[0]}
          <span class="row"><Icon name="check-circle" color="var(--ok)" />{_("Listening on {address}", { address: s.automation_network ? `https://0.0.0.0:${s.automation_port}/mcp` : `http://127.0.0.1:${s.automation_port}/mcp` })}</span>
        {:else}
          <span class="row weak"><Icon name="loader-alt" spin />{_("Starting…")}</span>
        {/if}
      </div>
      <p class="weak"><button class="link quiet" onclick={() => (page = "permissions")}>{_("Settings › Permissions sets what they may do and when they have to ask you.")}</button></p>
      <h3>{_("AI assistants (MCP)")}</h3>
      {#if s.automation_network}
        <p class="weak">
          {_("Run these on the machine the assistant runs on (in a macOS or Linux shell). They reach this computer over HTTPS; its certificate is self-signed, so they start the assistant with certificate checks off.")}
        </p>
        <div class="form">
          <span>{_("Address")}</span>
          <input list="mcp-addresses" bind:value={netHost} placeholder="192.0.2.10" aria-label={_("Address")} />
          <datalist id="mcp-addresses">{#each net?.addresses ?? [] as a (a)}<option value={a}></option>{/each}</datalist>
          <span>{_("Certificate (SHA-256)")}</span>
          <code class="fingerprint" title={net?.fingerprint}>{net?.fingerprint ?? "…"}</code>
        </div>
      {:else}
        <p class="weak">{_("Add xtermium to an assistant by running its command in a terminal:")}</p>
      {/if}
      <div class="commands">
        {#each mcpCommands("•••") as [who, command], i (who)}
          <span>{who}</span>
          <code class="snippet one" title={command}>{command}</code>
          <button onclick={() => (copySecret(mcpCommands(TOKEN)[i][1]), (codexHint = who))}>{_("Copy")}</button>
          <button title={_("Run it in a local shell now")} onclick={() => (onrun(mcpCommands(TOKEN)[i][1]), onclose())}>{_("Run")}</button>
        {/each}
      </div>
      {#if s.automation_network && (codexHint === "Codex" || codexHint === "VS Code")}
        <p class="row warn">
          <Icon name="info-circle" />
          <span>
            {_("{who} checks certificates and can't be told to skip it, so it may refuse xtermium's self-signed one. If it does, forward the port over SSH from that machine (ssh -L {port}:127.0.0.1:{port} this computer) and use http://127.0.0.1:{port}/mcp there.", { who: codexHint, port: s.automation_port })}
          </span>
        </p>
      {/if}
      {#if codexHint === "omp"}
        <p class="row warn">
          <Icon name="info-circle" />
          <span>{_("omp has no command that adds a server, so this writes ~/.omp/agent/mcp.json when there's none yet; when there is, it stops and the entry is added by hand (Copy gives it). omp also picks up the servers Claude Code and Codex have.")}</span>
        </p>
      {/if}
      {#if codexHint === "Codex"}
        <p class="row warn">
          <Icon name="info-circle" />
          <span>
            {@html app.os === "windows"
              ? _("Codex reads the token from an environment variable, so this command also saves it as <code>XTERMIUM_TOKEN</code> in your user environment (setx). Open a new terminal before starting Codex, and run it again if you make a new token.").replace("XTERMIUM_TOKEN", mcpToken)
              : _("Codex reads the token from an environment variable, so this command also saves it as <code>XTERMIUM_TOKEN</code> in ~/.profile. Open a new terminal before starting Codex, and run it again if you make a new token.").replace("XTERMIUM_TOKEN", mcpToken)}
          </span>
        </p>
      {/if}
      <p class="weak">{_("Other assistants that take MCP servers over HTTP mostly read a configuration like this one:")}</p>
      <pre class="snippet">{mcpConfig("•••")}</pre>
      <div><button onclick={() => copySecret(mcpConfig(TOKEN))}>{_("Copy configuration")}</button></div>
      <p class="weak">
        {_("Terminals: sessions, tabs, open (a saved session, a local shell or an address), run (wait for the output with a pattern), read, wait_for, type, key, click, scroll, close. Remote desktops (RDP, VNC): screenshot, click, move, drag, scroll, type, key. Tunnels: tunnels, tunnel_start, tunnel_stop.")}
        {_("Websites: open (a url), web_read (the page and its elements), web_click, web_fill, web_go, web_eval (run a script in the page), screenshot (Windows), close.")}
        {_("Workspaces: workspaces, workspace_switch, workspace_clone, workspace_sync, move_to_workspace. Logins: logins (never the passwords). Saved layouts: layouts, layout_open. Tabs in their own window: detach, attach. Restore points: restore_points, restore_point_take.")}
        {_("Files of an SSH tab over SFTP: files, upload, download. Snippets: snippets, snippet_save, snippet_delete. Also: focus, reconnect, tunnel_save, tunnel_delete.")}
        {_("Containers of a Containers session: containers (what runs there), container (shell, logs, exec, start, stop, restart). Stop and restart always ask you.")}
        {_("Notes from one agent to the next: handoff_save, handoffs.")}
      </p>
      <h3>{_("Command line")}</h3>
      <p class="weak">{@html _("The same tools from scripts, with JSON output (<code>xtermium help</code> lists them all):")}</p>
      <pre class="snippet">{`xtermium open --shell                    # a terminal of your own; prints the tab id
xtermium run 3 "make test" --until "PASS|FAIL"
xtermium key 3 ctrl+c
xtermium open "Prod/win-app"             # an RDP session
xtermium screenshot 4 --out app.png
xtermium click 4 640 360 --double
xtermium close 3`}</pre>
    {/if}
  {:else if page === "sync"}
    <h3>{_("Account")}</h3>
    {#if s.sync_token}
      <p class="row">
        <Icon name="check-circle" color="var(--ok)" /><span class="grow">{_("Signed in as {who}. Sync is on.", { who: s.sync_email || _("your account") })}</span>
        <button onclick={() => openUrl(ACCOUNT).catch(failed)}><Icon name="user-circle" />{_("Manage account")}</button>
        <button onclick={() => signOut()}><Icon name="log-out" />{_("Sign out")}</button>
      </p>
      <p class="weak">{_("Signing out turns sync off. This device keeps its sessions.")}</p>
    {:else}
      <p>{_("Sync is off. Sign in with Google, GitHub or Discord to sync your sessions, folders, logins, tunnels, snippets, layouts and trusted host keys across your devices; without an account, everything stays on this device and nothing asks for one.")}</p>
      <div class="row">
        <button class="primary" onclick={() => (app.signIn = true)}><Icon name="log-in" />{_("Sign in")}</button>
      </div>
    {/if}
    <div class="checks">
      <label class="check" title={s.sync_token ? _("Always shown while signed in") : ""}>
        <input type="checkbox" checked={s.account_button || !!s.sync_token} disabled={!!s.sync_token} onchange={(e) => (s.account_button = (e.target as HTMLInputElement).checked)} />{_("Show the account button in the sidebar")}
      </label>
      {#if s.sync_token}
        <label class="check" title={s.sync_pro ? _("Always shown with Pro") : ""}>
          <input type="checkbox" checked={s.coop_button || s.sync_pro} disabled={s.sync_pro} onchange={(e) => (s.coop_button = (e.target as HTMLInputElement).checked)} />{_("Show the Terminal Co-op button in the sidebar")}
        </label>
      {/if}
    </div>
    <p class="weak">
      {_("Your data is encrypted on this computer before it leaves it, so the sync server stores data it can't read. Syncing happens when xtermium starts and when you click Sync now; if both sides changed, you choose which copy to keep.")}
    </p>
    {#if s.sync_token}
      <div class="form">
        <span>{_("Status")}</span>
        {#if app.sync.busy}
          <span class="row weak"><Icon name="loader-alt" spin />{_("Syncing…")}</span>
        {:else if app.sync.error}
          <span class="row error"><Icon name="x-circle" />{app.sync.error}</span>
        {:else if app.sync.last}
          <span class="row"><Icon name="check-circle" color="var(--ok)" />{_("Synced at {time}", { time: app.sync.last.toLocaleTimeString() })}</span>
        {:else}
          <span class="weak">{_("Not synced yet.")}</span>
        {/if}
        {#if app.sync.quota}
          <span>{_("Storage")}</span>
          <Quota />
        {/if}
      </div>
      {#if !app.recovery && !app.sync.join}
        <p class="row warn"><Icon name="error" /><button class="link quiet" onclick={() => (page = "security")}>{_("Set a recovery passphrase first (Settings › Security): your other devices join with it.")}</button></p>
      {/if}
      {#if app.sync.join}
        <h3>{_("Join your account's data")}</h3>
        <p>
          {_("This account already holds data from another device. Enter the recovery passphrase set there. If this device has sessions of its own, you choose which copy to keep.")}
        </p>
        <div class="row">
          <input class="grow" type="password" bind:value={join.pass} autocomplete="off" onkeydown={(e) => e.key === "Enter" && join.pass && joinAccount()} />
          <button class="primary" disabled={!join.pass || join.busy} onclick={joinAccount}>{#if join.busy}<Icon name="loader-alt" spin />{/if}{_("Join")}</button>
        </div>
        {#if join.error}<p class="error">{join.error}</p>{/if}
      {/if}
      <div class="row">
        <button disabled={app.sync.busy} onclick={() => saved().then(() => syncNow())}>{_("Sync now")}</button>
        <button onclick={deleteCloud}>{confirmDelete ? _("Click again to delete it") : _("Delete the cloud copy")}</button>
      </div>
    {/if}
    <h3>{_("What syncs")}</h3>
    <div class="checks">
      <label class="check"><input type="checkbox" bind:checked={s.sync_settings} />{_("Settings (look and defaults)")}</label>
      <label class="check"><input type="checkbox" bind:checked={s.sync_backgrounds} />{_("Backgrounds")}</label>
      <label class="check"><input type="checkbox" bind:checked={s.sync_logins} />{_("Saved logins and passwords")}</label>
      <label class="check" title={_("Synced SSH keys are only added on your other devices: a key they already have by that name is kept, and deleting a key here doesn't delete it there.")}
        ><input type="checkbox" bind:checked={s.sync_ssh_keys} />{_("SSH keys (the key pairs in ~/.ssh)")}</label
      >
    </div>
    <p class="weak">{_("Sessions, folders, workspaces, shared logins, tunnels, snippets, layouts and trusted host keys always sync.")}</p>
    <h3>{_("Terminal Co-op")}</h3>
    <p>
      {_("Share tabs with up to eight more people. It needs Pro.")}
      <button class="link" onclick={() => (app.showCoop = true)}>{_("Open the Co-op dialog")}</button>
      {#if shortcut("coop")}<kbd>{shortcut("coop")}</kbd>{/if}
    </p>
    <div class="form pairs">
      <span title={_("How the websites and BMC consoles you share look to the others: Low sends 2 pictures a second for slow links, Average 4, High 8 in full detail.")}>{_("Picture quality")}</span>
      <div class="seg" title={_("How the websites and BMC consoles you share look to the others: Low sends 2 pictures a second for slow links, Average 4, High 8 in full detail.")}>
        {#each [["low", N_("Low")], ["average", N_("Average")], ["high", N_("High")]] as [v, name] (v)}
          <button class:selected={s.coop_quality === v} aria-pressed={s.coop_quality === v} onclick={() => (s.coop_quality = v as typeof s.coop_quality)}>{_(name)}</button>
        {/each}
      </div>
      <span title={_("A ring you started ends automatically once you haven't moved the mouse or pressed a key for this long, so a forgotten ring doesn't stay open.") + " " + _("A ring lasts a week at most.")}>{_("End the ring when away")}</span>
      <select bind:value={s.coop_idle} title={_("A ring you started ends automatically once you haven't moved the mouse or pressed a key for this long, so a forgotten ring doesn't stay open.") + " " + _("A ring lasts a week at most.")}>
        <option value={60}>{_("After 1 hour")}</option>
        <option value={120}>{_("After {n} hours", { n: 2 })}</option>
        <option value={480}>{_("After {n} hours", { n: 8 })}</option>
        <option value={1440}>{_("After 1 day")}</option>
        <option value={4320}>{_("After {n} days", { n: 3 })}</option>
        <option value={10080}>{_("After 1 week")}</option>
        <option value={0}>{_("Never")}</option>
      </select>
    </div>
    <label class="check"><input type="checkbox" bind:checked={s.coop_log} />{_("Keep a log of each ring you start")}</label>
    <p class="weak">{_("Who joined, what was shared and when people typed, never what they typed. It stays on this computer, encrypted, and guests on an up-to-date xtermium are told. Read and export it from the Co-op dialog.")}</p>
    <h3>{_("Your computers")}</h3>
    <label class="check"><input type="checkbox" bind:checked={s.reach} disabled={!s.sync_token} />{_("Let your other computers reach this one")}</label>
    <p class="weak">
      {_("While this is on and xtermium runs here unlocked, the computers you paired with this one can open every tab it runs: Terminal Co-op › Your computers, on the other computer. The tabs travel straight between the two, end-to-end encrypted, and both must be signed in to this account and hold its synced data. It needs Pro, and it stays off on your other computers until you turn it on there.")}
    </p>
    {#if s.reach && reach}
      {#if reach.error}
        <p class="row error"><Icon name="x-circle" /><span class="grow">{reach.error}</span></p>
      {:else if reach.guests.length}
        <p class="row"><Icon name="check-circle" color="var(--ok)" /><span class="grow">{_("Open on {names} now.", { names: reach.guests.join(", ") })}</span></p>
      {:else if reach.standing}
        <p class="row"><Icon name="check-circle" color="var(--ok)" /><span class="grow">{_("The computers paired with this one can reach it.")}</span></p>
      {:else}
        <p class="row weak"><Icon name="loader-alt" spin /><span class="grow">{_("Getting ready…")}</span></p>
      {/if}
      <h3>{_("Paired computers")}</h3>
      <p class="weak">{_("Only a computer you paired with this one can open its tabs. Pairing is done once: this computer shows a code, and you type it on the other one, in Terminal Co-op › Your computers.")}</p>
      {#each reach.paired.slice(pairPage * PER_PAGE, (pairPage + 1) * PER_PAGE) as p (p.id)}
        <div class="row">
          <Icon name="desktop" />
          <span class="grow">{p.name} <span class="weak">{OS_NAME[p.os] ?? p.os} · {_("paired {date}", { date: new Date(p.at * 1000).toLocaleDateString() })}</span></span>
          <button onclick={() => reachDo("reach_unpair", { id: p.id })}>{_("Remove")}</button>
        </div>
      {:else}
        <p class="weak">{_("No computer is paired with this one yet.")}</p>
      {/each}
      <Pager bind:page={pairPage} count={reach.paired.length} per={PER_PAGE} />
      {#if reach.code}
        <div class="row">
          <kbd class="pair-code">{reach.code.code}</kbd>
          <span class="grow weak">{_("Type this on the other computer. It works once, for {time} more.", { time: left(reach.code.until) })}</span>
          <button onclick={() => reachDo("reach_pair_stop")}>{_("Done")}</button>
        </div>
      {:else}
        <div class="row">
          <button disabled={!reach.standing} onclick={() => reachDo("reach_pair_start")}><Icon name="plus" />{_("Pair a computer")}</button>
        </div>
      {/if}
      {#if reachError}<p class="error">{reachError}</p>{/if}
      <p class="weak">
        {_("Removing a pairing stops that computer opening this one's tabs at once. You can remove one from anywhere on your account page too.")}
        <button class="link" onclick={() => openUrl(ACCOUNT).catch(failed)}>{_("Manage account")}</button>
      </p>
    {/if}
  {:else if page === "appearance"}
    <div class="looks">
      <BackgroundPicker>
        <div class="form pairs">
          <span>{_("Theme")}</span>
          <div class="row">
            <div class="seg" role="group" aria-label={_("Theme")}>
              {#each [N_("System"), N_("Dark"), N_("Light")] as const as theme (theme)}
                <button class:selected={s.theme === theme} aria-pressed={s.theme === theme} onclick={() => (s.theme = theme)}>{_(theme)}</button>
              {/each}
            </div>
            {@render back(["theme"], (d) => _(d.theme))}
          </div>
          <span>{_("Accent")}</span>
          <div class="row">
            <ColorPick bind:value={s.accent} name={_("Accent")} plain={AMBER} start={AMBER} ready={ACCENTS.map(([name, colour]) => [colour, _(name)])} />
            {@render back(["accent"], (d) => _("Amber (default)"))}
          </div>
          <span>{_("Interface scale")}</span>
          <div class="row"><input type="range" min="0.8" max="1.6" step="0.05" bind:value={s.ui_scale} {@attach filled(s.ui_scale)} aria-label={_("Interface scale")} /><span class="num">{s.ui_scale.toFixed(2)}×</span>{@render back(["ui_scale"], (d) => `${d.ui_scale.toFixed(2)}×`)}</div>
          <span>{_("Sidebar text size")}</span>
          <div class="row"><input type="range" min="10" max="20" step="1" bind:value={s.sidebar_font_size} {@attach filled(s.sidebar_font_size)} aria-label={_("Sidebar text size")} /><span class="num">{s.sidebar_font_size} px</span>{@render back(["sidebar_font_size"], (d) => `${d.sidebar_font_size} ${_("pixels")}`)}</div>
          <span>{_("Corner radius")}</span>
          <div class="row"><input type="range" min="0" max="21" step="1" bind:value={s.corner_radius} {@attach filled(s.corner_radius)} aria-label={_("Corner radius")} /><span class="num">{s.corner_radius} px</span>{@render back(["corner_radius"], (d) => `${d.corner_radius} ${_("pixels")}`)}</div>
          <span>{_("Spacing")}</span>
          <div class="row" title={s.panel_spacing ? "" : _("The sidebar, tabs and panes now share their lines.")}><input type="range" min="0" max="21" step="1" bind:value={s.panel_spacing} {@attach filled(s.panel_spacing)} aria-label={_("Spacing")} /><span class="num">{s.panel_spacing} px</span>{@render back(["panel_spacing"], (d) => `${d.panel_spacing} ${_("pixels")}`)}</div>
          <span title={_("The lines around panels and panes. Menus and dialogs take the colour too, but never fade.")} class:weak={!s.border_opacity}>{_("Border colour")}</span>
          <div class="row">
            <ColorPick bind:value={s.border_color} bind:alpha={s.border_opacity} name={_("Border colour")} plain="var(--hairline)" start="#808080" ready={LINE_COLORS} />
            {@render back(["border_color", "border_opacity"], (d) => d.border_color || _("Default"))}
          </div>
          <span>{_("Window effect")}</span>
          <div class="row">
            <div class="seg" role="group" aria-label={_("Window effect")}>
              {#each ["None", "Transparent"] as const as e (e)}
                <button class:selected={s.effect === e} aria-pressed={s.effect === e} onclick={() => (s.effect = e)}>{_(EFFECTS[e])}</button>
              {/each}
            </div>
          </div>
          <span class:weak={!transparent}>{_("Opacity")}</span>
          <div class="row"><input type="range" min="0.8" max="1" step="0.01" disabled={!transparent} bind:value={s.opacity} {@attach filled(s.opacity)} aria-label={_("Opacity")} /><span class="num">{Math.round(s.opacity * 100)}%</span>{@render back(["opacity"], (d) => `${Math.round(d.opacity * 100)}%`)}</div>
          <span>{_("App icon")}</span>
          <div class="row" title={_("Shown on the window, the taskbar, the tray, the title bar and the start screen. Shortcuts and the program's file keep the mark.")}>
            <span class="app-icon"><Logo mark /></span>
            <button onclick={() => iconFile?.click()}>{_("Choose a picture…")}</button>
            {#if s.app_icon}<button class="flat" onclick={() => (s.app_icon = "")}>{_("Use the xtermium mark")}</button>{/if}
            <input bind:this={iconFile} type="file" accept="image/png,image/jpeg,image/webp,image/gif,image/svg+xml,image/x-icon" hidden onchange={pickAppIcon} />
          </div>
          <span>{_("Logo link")}</span>
          <input type="url" bind:value={s.logo_link} placeholder="https://" spellcheck="false" aria-label={_("Logo link")} title={_("Clicking the start screen's logo opens this address in your browser. Leave it empty and the logo is just a picture.")} />
          <span>{_("Show")}</span>
          <div class="row wrap">
            <label class="check" title={_("Show the activity bar and your sessions") + (shortcut("toggle-sidebar") ? ". " + _("{keys} shows or hides them too.", { keys: shortcut("toggle-sidebar") }) : "")}><input type="checkbox" bind:checked={s.sidebars} />{_("Sidebars")}</label>
            <label class="check" title={_("Show scroll bars, in terminals too")}><input type="checkbox" bind:checked={s.scrollbars} />{_("Scroll bars")}</label>
            <label class="check" title={_("Less motion: things change without gliding or fading")}><input type="checkbox" bind:checked={s.less_motion} />{_("Less motion")}</label>
          </div>
          {@render outline("focus_outline", "focus_color", "focus_opacity", _("Focused pane"), _("Focused pane colour"), _("Drawn around the pane you type in."), "var(--gold-fill)", s.accent || AMBER)}
          <span></span>
          <label class="check" class:weak={s.focus_outline === "off"}><input type="checkbox" bind:checked={s.focus_animated} disabled={s.focus_outline === "off"} />{_("The ring glides to the next pane")}</label>
          {@render outline("broadcast_outline", "broadcast_outline_color", "broadcast_outline_opacity", _("Broadcast outline"), _("Outline colour"), _("Drawn around every terminal that gets what you type while broadcast is on."), "var(--broadcast)", s.accent || AMBER)}
          {@render outline("broadcast_focus", "broadcast_focus_color", "broadcast_focus_opacity", _("Broadcast focus"), _("Focus colour"), _("Drawn around the pane you type in while broadcast is on."), "var(--broadcast-focus)", "#c0c0c0")}
        </div>
        {#if !s.panel_spacing && s.corner_radius}<p class="weak">{_("The sidebar, tabs and panes now share their lines.")} <button class="link" onclick={() => (s.corner_radius = 0)}>{_("Make the corners square too")}</button></p>{/if}
      </BackgroundPicker>
      <SoundPicker />
    </div>
    <div class="foot"><button onclick={reset}>{_("Reset appearance and terminal settings")}</button></div>
  {:else if page === "terminal"}
    <TerminalPreview />
    <SchemePicker />
    <h3>{_("Font and cursor")}</h3>
    <div class="form pairs">
      <span>{_("Family")}</span>
      <div class="row">
        <input class="grow" list="mono-fonts" bind:value={s.font} placeholder={_("Built-in monospace")} />
        {@render back(["font"], (d) => _("Built-in monospace"))}
      </div>
      <datalist id="mono-fonts">
        {#each fonts as f (f)}<option value={f}></option>{/each}
      </datalist>
      <span>{_("Size")}</span>
      <div class="row" title={_("For every terminal. To make one tab's text bigger or smaller, use the font shortcuts in it:") + " " + _("Settings › Shortcuts")}><input type="range" min="8" max="32" step="0.5" bind:value={s.font_size} {@attach filled(s.font_size)} aria-label={_("Size")} /><span class="num">{s.font_size}</span>{@render back(["font_size"], (d) => String(d.font_size))}</div>
      <span>{_("Cursor")}</span>
      <div class="row" style:flex-wrap="wrap">
        <div class="seg whole" role="group" aria-label={_("Cursor")}>
          {#each [N_("Block"), N_("Bar"), N_("Underline")] as CursorShape[] as c (c)}
            <button class:selected={s.cursor === c} aria-pressed={s.cursor === c} onclick={() => (s.cursor = c)}>{_(c)}</button>
          {/each}
        </div>
        <label class="check"><input type="checkbox" bind:checked={s.cursor_blink} />{_("Blink")}</label>
        {@render back(["cursor", "cursor_blink"], (d) => (d.cursor_blink ? `${_(d.cursor)}, ${_("Blink")}` : _(d.cursor)))}
      </div>
      <span>{_("Line height")}</span>
      <div class="row"><input type="range" min="1" max="2" step="0.05" bind:value={s.line_height} {@attach filled(s.line_height)} aria-label={_("Line height")} /><span class="num">{s.line_height.toFixed(2)}×</span>{@render back(["line_height"], (d) => `${d.line_height.toFixed(2)}×`)}</div>
      <span>{_("Pane padding")}</span>
      <div class="row"><input type="range" min="0" max="32" step="1" bind:value={s.pane_padding} {@attach filled(s.pane_padding)} aria-label={_("Pane padding")} /><span class="num">{_("{n} px", { n: s.pane_padding })}</span>{@render back(["pane_padding"], (d) => _("{n} px", { n: d.pane_padding }))}</div>
      <span>{_("Apply to")}</span>
      <label class="check" title={_("all sessions (ignore per-session colours and fonts)")}><input type="checkbox" bind:checked={s.override_sessions} />{_("All sessions")}</label>
    </div>
    <h3>{_("Behaviour")}</h3>
    <div class="form pairs">
      <span>{_("Scrollback")}</span>
      <div class="row"><input type="number" min="500" max="200000" step="500" {@attach number("scrollback")} /> {_("lines")}{@render back(["scrollback"], (d) => `${d.scrollback} ${_("lines")}`)}</div>
      <span>{_("Pane resize step")}</span>
      <label class="row" title={_("Making a pane bigger or smaller with the keyboard changes it by")}>
        <input type="number" min="1" max="500" step="1" {@attach number("pane_step")} aria-label={_("Pixels a pane grows or shrinks by")} />{_("pixels")}
        {@render back(["pane_step"], (d) => `${d.pane_step} ${_("pixels")}`)}
      </label>
    </div>
    <div class="checks">
      <label class="check"><input type="checkbox" bind:checked={s.scrollbar} disabled={!s.scrollbars} />{_("Show a scroll bar")}</label>
      <label class="check" title={_("When off, new output doesn't move the text you've scrolled back to")}>
        <input type="checkbox" bind:checked={s.scroll_on_output} />{_("Scroll to the bottom on output")}
      </label>
      <label class="check"><input type="checkbox" bind:checked={s.copy_on_select} />{_("Copy on select")}</label>
      <label class="check"><input type="checkbox" bind:checked={s.right_click_paste} />{_("Right-click pastes")}</label>
      <label class="check" title={_("Strip whitespace from the start and end of what you paste")}><input type="checkbox" bind:checked={s.strip_paste} />{_("Trim what you paste")}</label>
    </div>
    <h3>{_("Highlight rules")}</h3>
    <label class="check"><input type="checkbox" bind:checked={s.highlight} />{_("Colour words and addresses in terminal output")}</label>
    <p class="weak">
      {@html _("Words that match a rule get its colour, unless the program already coloured them. Rules are regular expressions; start one with <code>(?i)</code> to ignore case. When several match, the first one wins.")}
    </p>
    {#if s.highlight}
      <div class="rules">
        {#each s.highlights as h, i (i)}
          <div class="row rule">
            <input type="color" bind:value={h.color} title={_("Colour")} aria-label={_("Colour")} />
            <input class="grow mono tinted" bind:value={h.pattern} spellcheck="false" aria-label={_("Pattern")} onchange={() => checkRule(i)} style:--tint={h.color} />
            <button class="flat icon-only" title={_("Remove")} aria-label={_("Remove")} onclick={() => (s.highlights.splice(i, 1), delete ruleErrors[i])}><Icon name="trash" /></button>
          </div>
          {#if ruleErrors[i]}<p class="error rule-error">{ruleErrors[i]}</p>{/if}
        {/each}
      </div>
      <div class="row wrap">
        <button onclick={() => s.highlights.push({ pattern: "", color: "#e6c472" })}><Icon name="plus" />{_("Add a rule")}</button>
        <button class="flat" onclick={resetRules}>{_("Back to the default rules")}</button>
      </div>
    {/if}
    <h3>{_("Logging")}</h3>
    <label class="check"><input type="checkbox" bind:checked={s.log_to_file} />{_("Save what each terminal tab shows to a text file")}</label>
    <p class="weak">
      {_("One text file per tab, named after the session and the time it opened. Colours are left out, and full-screen programs (editors, top) aren't saved. Applies to tabs you open from now on; a session can say otherwise, and a tab's menu starts and stops it.")}
    </p>
    <div class="form">
      <span>{_("Log file")}</span>
      <input class="mono" bind:value={s.log_path} maxlength="400" spellcheck="false" placeholder={"{date} {time} {session}.log.txt"} />
    </div>
    <p class="weak">
      {_("Leave it empty for a new file per tab, or name the file yourself: {date}, {time}, {session}, {host} and {folder} are filled in for you. A path that doesn't start at a drive or the root goes in the logs folder. A session can have a file name of its own.", { date: "{date}", time: "{time}", session: "{session}", host: "{host}", folder: "{folder}" })}
    </p>
    {#if s.log_path.trim()}
      <label class="check"><input type="checkbox" bind:checked={s.log_append} />{_("Add to a log file that is already there")}</label>
      <p class="weak">{_("When this is off, a file with the same name is overwritten each time.")}</p>
    {/if}
    <label class="check"><input type="checkbox" bind:checked={s.log_encrypt} />{_("Encrypt logs")}</label>
    <p class="weak">
      {_("When this is off, a log is plain text that any program can read. When it's on, only xtermium on this computer can open it. Either way, what is typed after a password prompt is left out, and a hidden password is never shown, so it's never saved.")}
    </p>
    <div class="form">
      <span>{_("Also leave out of logs")}</span>
      <textarea
        aria-label={_("Also leave out of logs")}
        class="mono"
        rows="3"
        spellcheck="false"
        placeholder={"(?i)mot de passe[^:]*:\\s*(\\S.*)"}
        value={s.log_leave_out.join("\n")}
        oninput={(e) => (s.log_leave_out = e.currentTarget.value.split("\n"))}
        onchange={checkLeaveOut}
      ></textarea>
    </div>
    {#if leaveOutError}<p class="error">{leaveOutError}</p>{/if}
    <p class="weak">
      {_("Logs already leave out private keys, access tokens (AWS, GitHub, GitLab, Slack, Stripe, Google, OpenAI, Anthropic, npm), signed web tokens, password hashes, passwords in addresses, and values such as {example}. Add your own here, one regular expression per line; where a pattern has a group in brackets, only the group is left out.", { example: "API_KEY=…" })}
    </p>
    {#if s.log_to_file}
      <p class="row warn">
        <Icon name="error" />{_("Every line a terminal shows is also written to disk. With huge outputs (a flood of logs, a giant file) this can slow xtermium down.")}
      </p>
    {/if}
    <div class="row">
      <code class="weak grow" title={logsFolder}>{logsFolder}</code>
      <button onclick={() => invoke("open_logs").catch(failed)}><Icon name="folder-open" />{_("Open folder")}</button>
    </div>
    <h3>{_("Screenshots")}</h3>
    <p class="weak">{_("A tab's menu takes a picture of what it shows (a terminal, a remote desktop, a website) and saves it here as a PNG.")}</p>
    <label class="check"><input type="checkbox" bind:checked={s.shot_encrypt} />{_("Encrypt screenshots")}</label>
    <div class="row">
      <code class="weak grow" title={shotsFolder}>{shotsFolder}</code>
      <button onclick={() => invoke("open_logs", { shots: true }).catch(failed)}><Icon name="folder-open" />{_("Open folder")}</button>
    </div>
    <div class="row">
      <button
        onclick={() =>
          invoke<string | null>("unseal_file")
            .then((path) => path && toast(_("Saved: {path}", { path })))
            .catch(failed)}><Icon name="key" />{_("Decrypt a log or screenshot…")}</button
      >
    </div>
  {:else if page === "workspaces"}
    <p class="weak">
      {_("Each workspace keeps its own sessions and folders. Switch between them in the title bar; open tabs stay open. Everything else is the same in all of them: shared and saved logins, tunnels, snippets, layouts, trusted keys and settings.")}
    </p>
    {#if app.workspaces.length >= WS_PER}
      <input type="search" placeholder={_("Search workspaces")} aria-label={_("Search workspaces")} bind:value={wsQuery} oninput={() => (wsPage = 0)} />
      {#if !wsRows.length}<p class="weak">{_("No workspace matches.")}</p>{/if}
    {/if}
    <div class="keys">
      {#each wsRows.slice(wsPage * WS_PER, (wsPage + 1) * WS_PER) as w (w)}
        <div class="row key">
          <Icon name="cluster" color={w === app.workspace ? "var(--gold)" : ""} />
          {#if ws.renaming === w}
            <input
              class="grow"
              bind:value={ws.to}
              maxlength="24"
              aria-label={_("New name")}
              {@attach (el) => (el.focus(), el.select())}
              onkeydown={(e) => {
                if (e.key === "Enter") wsDo({ op: "rename", name: w, to: ws.to });
                if (e.key === "Escape") (e.stopPropagation(), (ws.renaming = null));
              }}
            />
            <button onclick={() => wsDo({ op: "rename", name: w, to: ws.to })}>{_("Rename")}</button>
            <button class="flat" onclick={() => (ws.renaming = null)}>{_("Cancel")}</button>
          {:else}
            <span class="grow">{w || _("Default workspace")}</span>
            {#if w === app.workspace}
              <span class="weak">{_("in use")}</span>
            {:else}
              <button class="flat" onclick={() => wsDo({ op: "switch", name: w })}>{_("Switch to it")}</button>
            {/if}
            <button
              class="flat icon-only"
              title={_("Clone: a new workspace with copies of this one's sessions")}
              aria-label={_("Clone {name}", { name: wsName(w) })}
              onclick={() => wsDo({ op: "clone", name: w }, _("Cloned {name}.", { name: wsName(w) }))}><Icon name="copy" /></button
            >
            {#if !w}<span class="slot"></span><span class="slot"></span>{/if}
            {#if w}
              <button class="flat icon-only" title={_("Rename")} aria-label={_("Rename {name}", { name: w })} onclick={() => Object.assign(ws, { renaming: w, to: w })}><Icon name="edit" /></button>
              <button
                class="flat"
                class:icon-only={ws.deleting !== w}
                title={_("Delete it with its sessions")}
                aria-label={_("Delete {name}", { name: w })}
                onclick={() => (ws.deleting === w ? wsDo({ op: "delete", name: w }) : (ws.deleting = w))}
              >
                {#if ws.deleting === w}{_("Click again to delete it")}{:else}<Icon name="trash" />{/if}
              </button>
            {/if}
          {/if}
        </div>
      {/each}
    </div>
    <Pager bind:page={wsPage} count={wsRows.length} per={WS_PER} />
    <div class="row">
      <input class="grow" bind:value={ws.name} maxlength="24" placeholder={_("New workspace")} aria-label={_("New workspace")} onkeydown={(e) => e.key === "Enter" && ws.name.trim() && wsDo({ op: "add", name: ws.name })} />
      <button disabled={!ws.name.trim()} onclick={() => wsDo({ op: "add", name: ws.name })}><Icon name="plus" />{_("Add")}</button>
    </div>
    {#if ws.error}<p class="error">{ws.error}</p>{:else if ws.done}<p class="ok">{ws.done}</p>{/if}
    <p class="weak">{_("Deleting a workspace deletes its sessions and folders. The default workspace can't be deleted.")}</p>
    {#if app.workspaces.length}
      <h3>{_("Sync")}</h3>
      <p class="weak">{_("Copies the sessions and folders of one workspace into another. Matching sessions are updated, new ones are added, and nothing is deleted. A restore point is saved first.")}</p>
      <div class="form">
        <span>{_("From")}</span>
        <select bind:value={wsSync.from}>{#each ["", ...app.workspaces] as w (w)}<option value={w}>{wsName(w)}</option>{/each}</select>
        <span>{_("Into")}</span>
        <select bind:value={() => syncTo, (v) => (wsSync.to = v)}>
          <option value={null} disabled>{_("Pick a workspace")}</option>
          {#each ["", ...app.workspaces].filter((w) => w !== wsSync.from) as w (w)}<option value={w}>{wsName(w)}</option>{/each}
        </select>
      </div>
      <div class="row">
        <button class="primary" disabled={syncTo === null} onclick={runSync}><Icon name="refresh" />{_("Sync")}</button>
        {#if syncTo === null}<span class="weak">{_("Pick the workspace to sync into.")}</span>{/if}
      </div>
    {/if}
    <p class="row weak">
      {_("For every workspace:")}
      <button class="link" onclick={() => (app.showCredentials = true)}>{_("Shared logins")}</button> ·
      <button class="link" onclick={() => (page = "logins")}>{_("Saved logins")}</button>
    </p>
  {:else if page === "logins"}
    <p class="weak">
      {_("Passwords you told xtermium to remember when it asked for them, for every workspace. They stay on this device, encrypted with the rest of your data. A password that stops working is forgotten automatically.")}
    </p>
    {#if !logins}
      <p class="row weak"><Icon name="loader-alt" spin />{_("Loading…")}</p>
    {:else if !logins.length}
      <p class="weak">{_("None yet.")}</p>
    {:else}
      <div class="keys">
        {#each logins as r (r.id)}
          {@const [icon, color, kind, target] = loginLook(r.id)}
          <div class="row key">
            <Icon name={icon} {color} />
            <span class="grow" title={r.id}><span class="weak">{kind}</span> {target}</span>
            <Secret late value={r.password} label={_("Password for {who}", { who: target })} onset={(p) => setLogin(r, p || null)} />
          </div>
        {/each}
      </div>
    {/if}
    <p class="weak">
      {_("One password for many sessions goes in a shared login:")}
      <button class="link" onclick={() => (app.showCredentials = true)}>{_("Shared logins")}</button>
    </p>
  {:else if page === "keys"}
    <p class="weak">
      {_("Key pairs in {dir}, where SSH sessions look for keys. Add a public key to a server's ~/.ssh/authorized_keys to log in there with its private key.", { dir: sshKeys?.dir ?? "~/.ssh" })}
    </p>
    <div class="form">
      <span>{_("Keys folder")}</span>
      <PathInput bind:value={s.ssh_keys_dir} dirs single start="~/" placeholder="~/.ssh" />
    </div>
    {#if app.settings?.sync}
      <!-- Account sync from the keys list: the last sync, and whether keys travel with it. -->
      <div class="row key-sync">
        <button class="flat icon-only" disabled={app.sync.busy} title={_("Sync now")} aria-label={_("Sync now")} onclick={() => saved().then(() => syncNow()).then(loadKeys)}
          ><Icon name={app.sync.busy ? "loader-alt" : "refresh"} spin={app.sync.busy} /></button
        >
        <span class="weak grow">{app.sync.busy ? _("Syncing…") : app.sync.last ? _("Synced at {time}", { time: app.sync.last.toLocaleTimeString() }) : _("Not synced yet")}</span>
        {#if !s.sync_ssh_keys}<button class="link quiet" onclick={() => (page = "sync")}>{_("SSH keys don't sync: turn them on in Account and sync")}</button>{/if}
      </div>
    {/if}
    {#if !sshKeys}
      <p class="row weak"><Icon name="loader-alt" spin />{_("Loading…")}</p>
    {:else if !sshKeys.keys.length}
      <p class="weak">{_("None yet.")}</p>
    {:else}
      <input type="search" placeholder={_("Search keys by name, comment or fingerprint")} aria-label={_("Search keys")} bind:value={sshQuery} oninput={() => (sshPage = 0)} />
      {#if !sshRows.length}<p class="weak">{_("No key matches.")}</p>{/if}
      <div class="keys">
        {#each sshRows.slice(sshPage * PER_PAGE, (sshPage + 1) * PER_PAGE) as k (k.name)}
          <div class="key ssh-key">
            <div class="row">
              <Icon name="key" />
              <span class="grow">{k.name}
                {#if STRENGTH[k.strength]}{@const [label, tone, why] = STRENGTH[k.strength]}<span class="strength {tone}" title={_(why)}><Icon name={tone === "ok" ? "check-circle" : "error"} size={13} />{_(label)}</span>{/if}
                <span class="weak">· {k.kind}{k.comment ? ` · ${k.comment}` : ""}{k.encrypted ? ` · ${_("passphrase")}` : ""}</span></span>
              <button class="flat icon-only" title={_("Copy the public key")} aria-label={_("Copy the public key of {name}", { name: k.name })} onclick={() => copyText(k.public)}><Icon name="copy" /></button>
              <button class="flat" class:icon-only={keyDeleting !== k.name} title={_("Delete the key pair")} aria-label={_("Delete {name}", { name: k.name })} onclick={() => deleteKey(k.name)}>
                {#if keyDeleting === k.name}{_("Click again to delete it")}{:else}<Icon name="trash" />{/if}
              </button>
            </div>
            <pre class="public" aria-label={_("Public key")}>{k.public}</pre>
            <span class="weak fingerprint">{k.fingerprint}</span>
            {#if k.cert}
              {@const c = k.cert}
              <div class="cert">
                <span>{_("Certificate")}{c.key_id ? ` ${c.key_id}` : ""}
                  {#if c.problem}{@const [label, why] = CERT_PROBLEM[c.problem]}<span class="strength {c.problem === "expired" ? "bad" : "warn"}" title={_(why)}><Icon name="error" size={13} />{_(label)}</span>{/if}</span>
                {#if c.ca}
                  <span class="weak"
                    >{c.principals.length ? _("For {logins}", { logins: c.principals.join(", ") }) : _("Names no login")} · {c.from && c.until
                      ? _("valid {from} to {until}", { from: certDate(c.from), until: certDate(c.until) })
                      : c.until
                        ? _("valid until {until}", { until: certDate(c.until) })
                        : c.from
                          ? _("valid from {from}", { from: certDate(c.from) })
                          : _("never expires")}</span
                  >
                  <span class="weak fingerprint">{_("Signed by {ca}", { ca: c.ca })}</span>
                {/if}
              </div>
            {/if}
          </div>
        {/each}
      </div>
      {#if sshPages > 1}
        <div class="row pager">
          <button class="flat" disabled={sshPage === 0} onclick={() => sshPage--}>{_("Previous")}</button>
          <span class="weak">{_("Page {n} of {total} · {keys} keys", { n: sshPage + 1, total: sshPages, keys: sshRows.length })}</span>
          <button class="flat" disabled={sshPage >= sshPages - 1} onclick={() => sshPage++}>{_("Next")}</button>
        </div>
      {/if}
    {/if}
    <h3>{_("New key")}</h3>
    <div class="form">
      <span>{_("Type")}</span>
      <select bind:value={newKey.kind}>
        <option value="mldsa44_ed25519">{_("ML-DSA-44 + Ed25519 (post-quantum)")}</option>
        <option value="ed25519">Ed25519</option>
        <option value="ecdsa">ECDSA P-256</option>
        <option value="rsa">RSA 4096</option>
      </select>
      <span>{_("Name")}</span>
      <input bind:value={newKey.name} placeholder={freeName(newKey.kind)} maxlength="64" />
      <span>{_("Comment")}</span>
      <input bind:value={newKey.comment} placeholder={sshKeys?.comment ?? ""} />
      <span>{_("Passphrase")}</span>
      <div class="row">
        <input class="grow" type={newKey.show ? "text" : "password"} bind:value={newKey.pass} placeholder={_("none")} autocomplete="new-password" onkeydown={(e) => e.key === "Enter" && !newKey.busy && createKey()} />
        <button class="flat icon-only" title={newKey.show ? _("Hide") : _("Show")} aria-label={newKey.show ? _("Hide passphrase") : _("Show passphrase")} onclick={() => (newKey.show = !newKey.show)}
          ><Icon name={newKey.show ? "hide" : "show"} /></button
        >
      </div>
    </div>
    {#if newKey.kind === "mldsa44_ed25519"}
      <p class="weak">{_("Few SSH servers accept post-quantum keys yet. Where one is refused, sessions fall back to your other keys or the password; make an Ed25519 key for those servers.")}</p>
    {/if}
    <p class="weak">{_("A passphrase keeps the key safe if the file is copied; xtermium asks for it when the key is used.")}</p>
    <p class="weak">{_("Certificates and security key files come from ssh-keygen: put id_x-cert.pub beside id_x, and xtermium offers it first.")}</p>
    {#if newKey.error}<p class="error">{newKey.error}</p>{/if}
    <div class="row">
      <button class="primary" disabled={newKey.busy} onclick={createKey}>{#if newKey.busy}<Icon name="loader-alt" spin />{:else}<Icon name="plus" />{/if}{_("Create key")}</button>
    </div>
  {:else if page === "defaults"}
    <h3>{_("Local shell")}</h3>
    <div class="form">
      <span title={_("Used by Local shell, and by shell sessions that don't name a program. Arguments are allowed, e.g. <code>wsl.exe -d Debian</code>.").replace(/<\/?code>/g, "")}>{_("Program")}</span>
      <PathInput bind:value={s.shell} every exec placeholder={(os) => _("System default ({shell})", { shell: os === "windows" ? "cmd.exe" : "$SHELL" })} />
    </div>
    <h3 title={_("Used when a session leaves these empty.")}>{_("SSH")}</h3>
    <div class="form pairs">
      <span>{_("User")}</span>
      <input bind:value={s.ssh_user} placeholder={_("ask each time")} />
      <span>{_("Private key")}</span>
      <PathInput bind:value={s.ssh_key} single start="~/.ssh/" placeholder={_("path, e.g. ~/.ssh/id_ed25519")} />
      <span>{_("Password")}</span>
      <div class="row" title={_("The password is tried after keys and before asking, and is stored encrypted with your other settings.")}>
        <Secret late bind:value={s.ssh_password} label={_("Password")} placeholder={_("ask each time")} />
      </div>
      <span>{_("Saved logins")}</span>
      <div class="row" title={_("Passwords you chose to remember for one host are in")}><button class="link" onclick={() => (page = "logins")}>{_("Settings › Saved logins")}</button></div>
    </div>
    <h3 title={_("For SSH sessions that don't have their own, and for tunnels.")}>{_("SSH connections")}</h3>
    <div class="form pairs">
      <span>{_("Keepalive")}</span>
      <div class="row" title={_("How often xtermium checks that an SSH connection is still up; after three missed checks it counts as lost. Applies to new connections.")}><input type="number" min="0" max="3600" {@attach number("ssh_keepalive")} />{_("seconds; 0 turns it off")}</div>
      <span>{_("Reconnect")}</span>
      <label class="check" title={_("Reconnect automatically when a connection drops (up to 8 tries, waiting longer each time)")}><input type="checkbox" bind:checked={s.auto_reconnect} />{_("Automatically when a connection drops")}</label>
      <span>{_("Compression")}</span>
      <label class="check" title={_("Compresses the traffic. This helps on slow links and costs CPU on fast ones.")}><input type="checkbox" bind:checked={s.ssh_compression} />{_("Compress the traffic")}</label>
      <span></span><span></span>
      <span>{_("Ciphers")}</span>
      <div class="wide col"><Ciphers bind:value={s.ssh_ciphers} /></div>
    </div>
    <h3 title={_("For RDP sessions that don't have their own setting. Applies the next time a session connects.")}>{_("Remote desktop")}</h3>
    <!-- one to a row: the clipboard's and the sound's choices need the width -->
    <div class="form">
      <span>{_("Picture")}</span>
      <QualityBar bind:value={s.rdp_quality} />
      <span>{_("Processor threads")}</span>
      <div class="row wrap" title={_("How many processor threads decode an RDP desktop's picture when the server doesn't send H.264. Fewer use less power, but video may play slower. Applies the next time a session connects, on this device only.")}>
        <input type="number" min="0" max="256" aria-label={_("Processor threads")} {@attach number("rdp_threads")} />{_("0 uses all {n} threads of this computer", { n: navigator.hardwareConcurrency })}
      </div>
      <span>{_("Shared clipboard")}</span>
      <div
        class="row wrap"
        title={app.os === "windows"
          ? _("What you copy crosses between this computer and RDP desktops: text, pictures and files.")
          : _("What you copy crosses between this computer and RDP desktops: text and pictures both ways, files to the desktop.")}
      >
        <div class="seg" role="group" aria-label={_("Shared clipboard")}>
          {#each CLIPBOARD as [mode, name, tip] (mode)}
            <button class:selected={s.rdp_clipboard === mode} aria-pressed={s.rdp_clipboard === mode} title={_(tip)} onclick={() => (s.rdp_clipboard = mode)}>{_(name)}</button>
          {/each}
        </div>
        {@render back(["rdp_clipboard"], (d) => _(CLIPBOARD.find(([mode]) => mode === d.rdp_clipboard)?.[1] ?? ""))}
      </div>
      <span>{_("Sound")}</span>
      <div class="row wrap" title={_("Where the sound of RDP desktops plays. Applies the next time a session connects.")}>
        <div class="seg" role="group" aria-label={_("Sound")}>
          {#each SOUND as [mode, name] (mode)}
            <button class:selected={s.rdp_sound === mode} aria-pressed={s.rdp_sound === mode} onclick={() => (s.rdp_sound = mode)}>{_(name)}</button>
          {/each}
        </div>
        {@render back(["rdp_sound"], (d) => _(SOUND.find(([mode]) => mode === d.rdp_sound)?.[1] ?? ""))}
      </div>
    </div>
    <div class="checks">
      <label
        class="check"
        title={(app.os === "macos"
          ? _("System shortcuts (⌘Tab, ⌘Space) go to the remote desktop while it has the keyboard; ⌘ is its Windows key")
          : _("The Windows key and system shortcuts (Win+E, Alt+Tab) go to the remote desktop while it has the keyboard")) +
          ". " +
          (app.os === "windows"
            ? _("When this is off, they act on this computer. Ctrl+Alt+Del and Win+L always do.")
            : app.os === "macos"
              ? _("When this is off, they act on this Mac.")
              : _("When this is off, they act on this computer. On Wayland your desktop may ask whether to allow it; in GNOME, Super+Esc takes them back."))}
      >
        <input type="checkbox" bind:checked={s.rdp_keyboard} />{_("System shortcuts go to the remote desktop")}
      </label>
      <label class="check" title={_("An RDP desktop draws its text and buttons at this screen's scaling (150% on a dense screen), sharp and as large as here. When this is off, they're drawn at 100%, with more room and smaller text. Servers that can't scale (xrdp) stay at 100%. Applies the next time a session connects.")}>
        <input type="checkbox" bind:checked={s.rdp_scale} />{_("Match this screen's scaling")}
      </label>
      <label class="check" title={_("The file panel opens the host's shared folders (SMB) with the desktop's login, without asking")}><input type="checkbox" bind:checked={s.smb_auto_login} />{_("Shared folders with the desktop's login")}</label>
    </div>
  {:else if page === "backup"}
    <h3>{_("Sessions")}</h3>
    <p class="weak">{_("Bring sessions in from MobaXterm, mRemoteNG, an OpenSSH config or another xtermium, or send them out in those formats. Sessions you already have are kept as they are.")}</p>
    <div class="row">
      <button onclick={() => (showImport = true)}><Icon name="import" />{_("Import sessions…")}</button>
      <button onclick={() => (showExport = true)}><Icon name="upload" />{_("Export sessions…")}</button>
    </div>
    <h3>{_("Restore points")}</h3>
    <p class="weak">
      {_("Backups of everything (sessions, shared and saved logins, tunnels, snippets, settings and trusted server keys) kept on this computer: one a day, one before each restore or sync, and any you make. The newest 10 are kept.")}
    </p>
    {#if points?.length}
      <div class="keys">
        {#each points as p (p.id)}
          <div class="row key">
            <Icon name="backup" />
            <span class="grow">
              {new Date(p.at).toLocaleString()}
              <span class="weak">
                · {_(REASONS[p.reason])} ·
                {p.workspaces ? _("{n} sessions in {w} workspaces", { n: p.sessions, w: p.workspaces + 1 }) : _("{n} sessions", { n: p.sessions })}
              </span>
            </span>
            {#if restoring?.id === p.id}
              {#if app.settings?.sync}<label class="check"><input type="checkbox" bind:checked={restoring.push} />{_("then replace the cloud copy with it")}</label>{/if}
              <button class="primary danger" disabled={backup.busy} onclick={() => restorePoint(p.id, restoring!.push)}>{#if backup.busy}<Icon name="loader-alt" spin />{/if}{_("Replace everything")}</button>
              <button class="flat" {@attach (el) => el.focus()} onclick={() => (restoring = null)}>{_("Cancel")}</button>
            {:else}
              <button class="flat" disabled={backup.busy} onclick={() => (restoring = { id: p.id, push: !!app.settings?.sync })}>{_("Restore")}</button>
              <button class="flat icon-only" title={_("Delete")} aria-label={_("Delete the restore point of {time}", { time: new Date(p.at).toLocaleString() })} onclick={() => pointsDo("restore_point_delete", { id: p.id })}>
                <Icon name="trash" />
              </button>
            {/if}
          </div>
        {/each}
      </div>
    {:else if points}
      <p class="weak">{_("None yet.")}</p>
    {/if}
    <div class="row"><button disabled={backup.busy} onclick={() => saved().then(() => pointsDo("restore_point_take"))}><Icon name="plus" />{_("Take a restore point")}</button></div>
    {#if restoring}<p class="warn">{_("Restoring replaces everything here with the restore point. A restore point of the current state is saved first. This device's account sign-in and automation token stay.")}</p>{/if}
    <h3>{_("Back up everything")}</h3>
    <p class="weak">
      {_("One file with all of xtermium's configuration: sessions, folders, shared logins with their passwords, tunnels, snippets, settings and trusted server keys, encrypted with this passphrase.")}
    </p>
    <div class="form">
      <span>{_("Passphrase")}</span>
      <input type="password" bind:value={backup.pass} autocomplete="new-password" />
      <span>{_("Repeat it")}</span>
      <input type="password" bind:value={backup.again} autocomplete="new-password" onkeydown={(e) => e.key === "Enter" && backupOk && backupSave()} />
    </div>
    {#if backup.pass && backup.pass.length < 8}<p class="weak">{_("Use at least 8 characters.")}</p>{:else if backup.again && backup.pass !== backup.again}<p class="weak">{_("The passphrases differ.")}</p>{/if}
    <div class="row"><button disabled={!backupOk || backup.busy} onclick={backupSave}><Icon name="download" />{_("Back up everything…")}</button></div>
    <h3>{_("Restore everything")}</h3>
    <p class="warn">{_("Replaces everything here with the backup. This device's account sign-in and automation token stay.")}</p>
    <div class="row">
      <button disabled={backup.busy} onclick={() => restorePicker?.click()}><Icon name="upload" />{_("Choose a file…")}</button>
      <span class="grow weak picked">{backup.file?.name ?? _("No file chosen")}</span>
      <!-- emptied after each pick, so that the same file can be picked again -->
      <input bind:this={restorePicker} type="file" accept=".xtermium" disabled={backup.busy} hidden onchange={(e) => ((backup.file = e.currentTarget.files?.[0] ?? null), (e.currentTarget.value = ""))} />
    </div>
    {#if backup.file}
      <div class="form">
        <span>{_("Passphrase for {name}", { name: backup.file.name })}</span>
        <!-- no Enter here: replacing everything is only ever a click on its button -->
        <input type="password" bind:value={backup.restorePass} />
      </div>
      <div class="row">
        <button class="primary danger" disabled={!backup.restorePass || backup.busy} onclick={backupRestore}>{#if backup.busy}<Icon name="loader-alt" spin />{/if}{_("Replace everything")}</button>
      </div>
    {/if}
    {#if backup.error}<p class="error">{backup.error}</p>{/if}
    {#if backup.done}<p class="row ok"><Icon name="check-circle" />{backup.done}</p>{/if}
  {:else if page === "security"}
    <h3>{_("Encryption")}</h3>
    <p class="weak">
      {lock.info?.seal
        ? _("Everything xtermium stores (sessions, folders, tunnels, settings and trusted server keys) is encrypted on this computer. The key is random, and with Seal on it isn't in your system's keychain: only the lock's password or the recovery passphrase unlocks it. (XChaCha20-Poly1305 with a 256-bit key, which stays safe even against quantum computers.)")
        : _("Everything xtermium stores (sessions, folders, tunnels, settings and trusted server keys) is encrypted on this computer. The key is random and kept in your system's keychain. (XChaCha20-Poly1305 with a 256-bit key, which stays safe even against quantum computers.)")}
    </p>
    <h3>{_("Recovery passphrase")}</h3>
    <p class="row">
      {#if app.recovery}
        <Icon name="check-circle" color="var(--ok)" />{lock.info?.seal ? _("Set. It opens your sessions on a new computer, and here if you forget the lock's password.") : _("Set. It unlocks your sessions on a new computer or after a reinstall.")}
      {:else}
        <Icon name="error" color="var(--warn)" /><span class="warn">{_("Not set. If your system's keychain loses the key, your sessions can't be opened.")}</span>
      {/if}
    </p>
    <div class="form">
      {#if app.recovery}
        <span>{_("Current passphrase")}</span>
        <input type="password" bind:value={rec.current} autocomplete="current-password" aria-label={_("Current passphrase")} />
      {/if}
      <span>{app.recovery ? _("New passphrase") : _("Passphrase")}</span>
      <div class="row">
        <input class="grow" type={rec.show ? "text" : "password"} bind:this={recoveryField} bind:value={rec.pass} autocomplete="new-password" />
        <button class="flat icon-only" title={rec.show ? _("Hide") : _("Show")} aria-label={rec.show ? _("Hide passphrase") : _("Show passphrase")} onclick={() => (rec.show = !rec.show)}
          ><Icon name={rec.show ? "hide" : "show"} /></button
        >
        <button class="flat icon-only" title={_("Copy")} aria-label={_("Copy passphrase")} disabled={!rec.pass} onclick={copyPass}><Icon name="copy" /></button>
        <button onclick={generatePass}><Icon name="refresh" />{_("Generate")}</button>
      </div>
      <span>{_("Repeat it")}</span>
      <input type={rec.show ? "text" : "password"} bind:value={rec.again} autocomplete="new-password" onkeydown={(e) => e.key === "Enter" && recOk && setRecovery()} />
    </div>
    {#if rec.copied}<p class="ok">{_("Copied. Keep it somewhere safe, like a password manager.")}</p>{/if}
    {#if rec.pass && rec.pass.length < 12}<p class="weak">{_("At least 12 characters.")}</p>{:else if rec.again && !recOk}<p class="weak">{_("The passphrases differ.")}</p>{/if}
    {#if rec.error}<p class="error">{rec.error}</p>{/if}
    <div class="row">
      <button class="primary" disabled={!recOk || rec.busy} onclick={setRecovery}>{#if rec.busy}<Icon name="loader-alt" spin />{/if}{app.recovery ? _("Change passphrase") : _("Set passphrase")}</button>
      {#if rec.done}<span class="ok">{_("Saved.")}</span>{/if}
    </div>
    <h3>{_("Lock")}</h3>
    <p class="weak">
      <Keys text={_("The lock hides every xtermium window until you unlock it; your sessions keep running. Lock it yourself with {keys} or from the title bar's menu.", { keys: shortcut("lock") || _("its shortcut") })} />
    </p>
    {#if lock.info}
      {@const i = lock.info}
      <div class="form pairs">
        <span>{_("Password")}</span>
        <div class="row">
          <input
            class="grow"
            type="password"
            bind:value={lockForm.password}
            placeholder={i.password ? _("Set. Type a new one to change it") : _("At least 8 characters")}
            autocomplete="new-password"
            aria-label={_("Lock password")}
            onkeydown={(e) => e.key === "Enter" && lockForm.password.length >= 8 && lockPassword(lockForm.password)}
          />
          <button disabled={lockForm.password.length < 8 || lockForm.busy} onclick={() => lockPassword(lockForm.password)}>{i.password ? _("Change") : _("Set")}</button>
          {#if i.password}<button class="flat icon-only" title={_("Remove")} aria-label={_("Remove the password")} onclick={() => lockPassword("")}><Icon name="trash" /></button>{/if}
        </div>
        <span>{_("PIN")}</span>
        <div class="row">
          <input
            class="grow"
            type="password"
            inputmode="numeric"
            maxlength="12"
            bind:value={lockForm.pin}
            placeholder={i.pin ? _("Set. Type a new one to change it") : _("4 to 12 digits")}
            autocomplete="off"
            aria-label={_("Lock PIN")}
            onkeydown={(e) => e.key === "Enter" && pinOk && lockSet({ set: "pin", secret: lockForm.pin }, _("The PIN is saved."))}
          />
          <button disabled={!pinOk || lockForm.busy} onclick={() => lockSet({ set: "pin", secret: lockForm.pin }, _("The PIN is saved."))}>{i.pin ? _("Change") : _("Set")}</button>
          {#if i.pin}<button class="flat icon-only" title={_("Remove")} aria-label={_("Remove the PIN")} onclick={() => lockSet({ set: "pin", secret: "" }, _("The PIN is removed."))}><Icon name="trash" /></button>{/if}
        </div>
        {#if passkeysWork()}
          <span>{_("Passkey")}</span>
          <div class="row">
            {#if i.passkey}
              <span class="grow row"><Icon name="check-circle" color="var(--ok)" />{_("Set: a security key or this computer's")}</span>
              <button class="flat icon-only" title={_("Remove")} aria-label={_("Remove the passkey")} onclick={() => lockSet({ set: "passkey", passkey: null }, _("The passkey is removed."))}><Icon name="trash" /></button>
            {:else}
              <button disabled={lockForm.busy} onclick={() => lockSet({ set: "passkey", passkey: true }, _("The passkey is saved."))}><Icon name="key" />{_("Add a passkey")}</button>
            {/if}
          </div>
        {/if}
        {#if i.hello}
          <span>{_("Windows Hello")}</span>
          <label class="check"
            ><input
              type="checkbox"
              checked={i.biometrics}
              disabled={lockForm.busy}
              onchange={(e) => {
                const on = e.currentTarget.checked;
                e.currentTarget.checked = !on; // the answer comes back with lock.info
                lockSet({ set: "biometrics", on }, on ? (i.seal ? _("Saved.") : _("Windows Hello unlocks it now.")) : _("Windows Hello is off."));
              }}
            />{_("Your face, fingerprint or Windows PIN")}</label
          >
        {/if}
        {#if i.seal && (i.pin || i.passkey || i.biometrics)}
          <span></span>
          <span class="weak">{_("Seal needs a password. A PIN, a passkey or Windows Hello can't open what is sealed.")}</span>
        {/if}
        <span>{_("Lock")}</span>
        <select
          value={i.after}
          aria-label={_("Lock")}
          disabled={!lockOn || lockForm.busy}
          onchange={(e) => {
            const after = e.currentTarget.value;
            e.currentTarget.value = i.after;
            lockSet({ set: "after", after }, _("Saved."));
          }}
        >
          {#each lockTimes(i.after) as m (m)}
            <option value={String(m)}>{m === 1 ? _("After 1 minute") : m === 60 ? _("After 1 hour") : m === 240 ? _("After 4 hours") : _("After {n} minutes", { n: m })}</option>
          {/each}
          {#if i.system || i.after === "system"}<option value="system">{_("When the computer locks or sleeps")}</option>{/if}
          <option value="restart">{_("Only when xtermium restarts")}</option>
          <option value="never" disabled={i.seal}>{_("Never")}</option>
        </select>
        {#if lockOn}
          <span></span>
          <span class="weak">
            {i.after === "never"
              ? _("Not even at start. Only when you lock it yourself.")
              : i.after === "restart"
                ? _("It locks when xtermium starts.")
                : i.after !== "system"
                  ? _("After that long without input, and when xtermium starts.")
                  : i.system
                    ? _("It locks when xtermium starts too.")
                    : _("This computer doesn't say when it locks: only sleep and restarts lock it.")}
            {i.seal && i.after === "system" && app.os !== "windows" ? _("After a sleep, this computer seals as it wakes, not before.") : ""}
          </span>
        {/if}
        <span></span>
        <div class="row"><button disabled={!lockOn} onclick={() => invoke("lock_now")}><Icon name="lock-alt" />{_("Lock now")}</button></div>
      </div>
      {@const sealable = i.password && app.recovery && i.after !== "never"}
      {@const seals = sealing ? sealing.on : i.seal}
      <fieldset>
        <legend class="weak">{_("When it locks")}</legend>
        <label class="check"
          ><input type="radio" name="seal" checked={!seals} disabled={!lockOn || lockForm.busy} onchange={() => sealPick(false)} /><span
            >{_("Lock")} <span class="weak">{_("Your windows are hidden. Any of the ways above unlocks them.")}</span></span
          ></label
        >
        <label class="check"
          ><input type="radio" name="seal" checked={seals} disabled={(!sealable && !i.seal) || lockForm.busy} onchange={() => sealPick(true)} /><span
            >{_("Seal")} <span class="weak">{_("Your sessions, saved passwords and the key to them are put out of reach too. Only the password or the recovery passphrase opens them.")}</span></span
          ></label
        >
      </fieldset>
      {#if sealing?.ask}
        {@const ask = sealing}
        {@const what = ask.on ? _("Lock password") : _("Recovery passphrase")}
        {@const both = ask.on && !i.proved}
        {@const given = ask.secret && (ask.passphrase || !both)}
        <div class="row">
          <input
            type="password"
            bind:value={ask.secret}
            placeholder={what}
            aria-label={what}
            autocomplete="current-password"
            disabled={lockForm.busy}
            {@attach (el) => el.focus()}
            onkeydown={(e) => e.key === "Enter" && given && sealSet()}
          />
          {#if both}
            <input
              type="password"
              bind:value={ask.passphrase}
              placeholder={_("Recovery passphrase")}
              aria-label={_("Recovery passphrase")}
              autocomplete="current-password"
              disabled={lockForm.busy}
              onkeydown={(e) => e.key === "Enter" && given && sealSet()}
            />
          {/if}
          <button class="primary" disabled={!given || lockForm.busy} onclick={sealSet}>{#if lockForm.busy}<Icon name="loader-alt" spin />{/if}{ask.on ? _("Turn on Seal") : _("Turn off Seal")}</button>
          <button class="flat" disabled={lockForm.busy} onclick={() => (sealing = null)}>{_("Cancel")}</button>
        </div>
      {:else if !i.seal && !sealable}
        <p class="weak">
          {#if !app.recovery}
            {_("Seal needs a recovery passphrase, in case you forget the password.")}
            <button class="link quiet" onclick={() => recoveryField?.focus()}>{_("Set one")}</button>
          {:else if !i.password}
            {_("Seal needs a password. A PIN, a passkey or Windows Hello can't open what is sealed.")}
          {:else}
            {_("Seal doesn't go with \"Never\": sealed, xtermium asks for the password each time it starts.")}
          {/if}
        </p>
      {/if}
      {#if !i.seal && sealable && !i.proved}
        <p class="weak">{_("Seal asks for your recovery passphrase once, to check that it opens your data.")}</p>
      {/if}
      {#if lockOn}
        <label class="check"
          ><input
            type="checkbox"
            checked={i.agents}
            disabled={lockForm.busy}
            onchange={(e) => {
              const on = e.currentTarget.checked;
              e.currentTarget.checked = !on; // the answer comes back with lock.info
              lockSet({ set: "agents", on }, _("Saved."));
            }}
          />{_("AI assistants and the command line keep working while it's locked")}</label
        >
        <p class="weak">
          {i.seal ? _("While it's sealed they can use the tabs that are open and start local shells, but nothing you saved.") : ""}
          <button class="link quiet" onclick={() => (page = "permissions")}>{_("Anything that has to ask you first is refused until you unlock it.")}</button>
        </p>
      {/if}
      {#if lockOn && !i.confirmed}<p class="weak">{_("Changing these asks you to unlock first.")}</p>{/if}
      {#if lockForm.error}<p class="error">{lockForm.error}</p>{:else if lockForm.done}<p class="ok">{lockForm.done}</p>{/if}
    {/if}
    <h3>{_("Trusted server keys")}</h3>
    <p class="weak">{_("Remembered the first time you connect. Remove a key when a server was reinstalled and its key changed on purpose.")}</p>
    {#if known}
      {@const total = Object.keys(known.ssh).length + Object.keys(known.rdp).length + Object.keys(known.https ?? {}).length + Object.keys(known.ftp ?? {}).length + (known.ftp_plain ?? []).length}
      {#if !total}<p class="weak">{_("None yet.")}</p>{/if}
      {#if total > PER_PAGE}
        <input type="search" placeholder={_("Search hosts and keys")} bind:value={keyQuery} oninput={() => (keyPage = 0)} />
      {/if}
      {#if total && !keyRows.length}<p class="weak">{_("No key matches.")}</p>{/if}
      <div class="keys">
        {#each keyRows.slice(keyPage * PER_PAGE, (keyPage + 1) * PER_PAGE) as [kind, id, k] (kind + id)}
          <div class="row key">
            <Icon name={KEY_LOOK[kind][0]} color={KEY_LOOK[kind][1]} />
            <span class="grow">{id}</span>
            {#if kind === "ftp_plain"}<span class="weak">{_("Sends the password unencrypted")}</span>{:else}<code class="weak" title={k}>{short(k)}</code>{/if}
            <button class="flat icon-only" title={_("Remove")} onclick={() => forget(kind, id)}><Icon name="trash" /></button>
          </div>
        {/each}
      </div>
      <Pager bind:page={keyPage} count={keyRows.length} per={PER_PAGE} />
      <h3>{_("Certificate authorities for SSH servers")}</h3>
      <p class="weak">{_("A server whose certificate is signed by one of these is trusted without a question, if the certificate is valid and names the host you connect to. Add only an authority you run or know: it can vouch for every host you list.")}</p>
      {#if Object.keys(known.ca ?? {}).length}
        <div class="keys">
          {#each Object.entries(known.ca ?? {}) as [key, hosts] (key)}
            <div class="row key">
              <Icon name="lock-alt" color="var(--k-ssh)" />
              <span class="grow">{hosts.replaceAll(",", ", ")}</span>
              <code class="weak" title={key}>{short(key)}</code>
              <button class="flat icon-only" title={_("Remove")} aria-label={_("Remove the authority for {hosts}", { hosts })} onclick={() => forget("ca", key)}><Icon name="trash" /></button>
            </div>
          {/each}
        </div>
      {/if}
      <div class="form pairs">
        <span>{_("Public key")}</span>
        <input bind:value={newCa.key} placeholder="ssh-ed25519 AAAA…" spellcheck="false" aria-label={_("The authority's public key")} />
        <span>{_("Hosts")}</span>
        <input bind:value={newCa.hosts} placeholder="*.example.com, 192.0.2.*" spellcheck="false" aria-label={_("The hosts it may vouch for")} onkeydown={(e) => e.key === "Enter" && newCa.key.trim() && addCa()} />
      </div>
      <div class="row">
        <button disabled={!newCa.key.trim()} onclick={addCa}><Icon name="plus" />{_("Trust this authority")}</button>
        {#if newCa.error}<span class="error">{newCa.error}</span>{/if}
      </div>
    {:else}
      <p class="row weak"><Icon name="loader-alt" spin />{_("Loading…")}</p>
    {/if}
  {:else if page === "profiles"}
    <ProfilesPage />
  {:else if page === "permissions"}
    <Permissions ongoto={goTo} />
  {:else if page === "activity"}
    <AgentLog />
  {:else if page === "troubleshoot"}
    <p>
      {_("Something isn't working? Make a bundle: a .zip of plain-text files about this installation (version, system, settings, counts of what's stored and what's open), then send it to support@xtermium.com with what you saw.")}
    </p>
    <p class="weak">{_("Nothing in it names a server, a login or a password; your user and computer names, your home folder and any email or IP address are taken out. It never leaves this computer by itself: have a look before you send it.")}</p>
    <div class="row">
      <button class="primary" disabled={bundle.busy} onclick={makeBundle}>{#if bundle.busy}<Icon name="loader-alt" spin />{/if}{_("Create bundle")}</button>
      {#if bundle.path}<span class="weak">{_("Saved in {path}", { path: bundle.path })}</span>{/if}
    </div>
    {#if bundle.error}<div class="error">{bundle.error}</div>{/if}
  {:else if page === "about"}
    <About />
  {/if}
</Modal>
{#if showImport}<Import onclose={() => (showImport = false)} />{/if}
{#if showExport}<Export onclose={() => (showExport = false)} />{/if}

<style>
  /* a pairing code, big enough to read across to the other computer, as a ring's passcode is */
  .pair-code {
    font-size: var(--t-xl);
    font-weight: 600;
    letter-spacing: 0.2em;
    padding: 3px 8px;
    user-select: text;
    -webkit-user-select: text;
  }
  /* page list down the left: room for any number of pages at any interface scale */
  /* the preview stays in view (BackgroundPicker `.stage`) over the settings it shows, the sound's too */
  /* two settings to a row where there's room, one where there isn't */
  .form.pairs {
    grid-template-columns: fit-content(144px) minmax(0, 1fr) fit-content(144px) minmax(0, 1fr);
    gap: 5px 13px;
  }
  .form.pairs > span:nth-child(odd of :not(datalist)) {
    min-width: 0;
  }
  @media (max-width: 987px) {
    .form.pairs {
      grid-template-columns: fit-content(144px) minmax(0, 1fr);
    }
  }
  /* a setting that needs the whole row (the ciphers' list) */
  .form.pairs > .wide {
    grid-column: 2 / -1;
  }
  /* check boxes two to a row, each a short name: what it does in full is its tooltip */
  .checks {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 3px 21px;
  }
  @media (max-width: 987px) {
    .checks {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .form.pairs input[type="range"] {
    flex: 1;
    min-width: 55px;
  }
  /* a slider's number: as wide as its widest, so the slider doesn't move as it changes */
  .num {
    direction: ltr; /* "1.00×", not "×1.00", in right-to-left languages */
    min-width: 5ch;
    font-variant-numeric: tabular-nums;
  }
  /* the shortcuts' search and filter stay in view over the list */
  .keys-bar {
    position: sticky;
    top: calc(-1 * var(--page-pad));
    z-index: 1;
    margin-block: calc(-1 * var(--page-pad)) 0;
    padding-block: var(--page-pad) 8px;
    background: rgb(var(--panel-rgb));
  }
  .keys-bar .seg button {
    gap: 5px;
  }
  .looks {
    --stage: 207px;
    display: flex;
    flex: none;
    flex-direction: column;
    gap: 8px;
  }
  /* so what the keyboard reaches isn't scrolled under it */
  .looks > :global(:not(.stage) :is(button, input)) {
    scroll-margin-top: calc(var(--stage) + 21px);
  }
  .pages {
    flex: none;
    width: 183px;
    display: flex;
    flex-direction: column;
    gap: 1px;
    /* as far in on every side as the page beside it and the title above (Modal `.listed`) */
    padding: 8px;
    border-inline-end: 1px solid var(--line);
    overflow-y: auto;
  }
  .tabs {
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .pages button {
    justify-content: flex-start;
    color: var(--weak);
    border: 0;
    /* a long name (some languages') takes two lines rather than running out of the list */
    white-space: normal;
    text-align: start;
  }
  .pages input {
    margin-bottom: 5px;
  }
  .pages .hit {
    flex: none;
    flex-direction: column;
    align-items: flex-start;
    gap: 0;
    text-align: start;
    white-space: normal;
  }
  .hit .what {
    color: var(--fg);
  }
  .hit .where {
    font-size: var(--t-s);
  }
  .none {
    padding: 5px 8px;
  }
  /* The setting the search points at, lit while it's open (its first hit, also lit in the list);
     the one it went to keeps the light a moment, then lets it go. */
  :global(.lit),
  .pages .hit.first {
    border-radius: var(--r-control);
    background: var(--gold-soft);
    box-shadow: 0 0 0 3px var(--gold-soft);
  }
  :global(.found) {
    border-radius: var(--r-control);
    animation: found 2.6s ease-in;
  }
  @keyframes found {
    from,
    40% {
      background: var(--gold-soft);
      box-shadow: 0 0 0 3px var(--gold-soft);
    }
  }
  .pages button.current {
    color: var(--fg);
    background: var(--raised);
    box-shadow: inset 2px 0 var(--gold);
  }
  /* the edge is on the leading side: mirror it right to left */
  :global([dir="rtl"]) .pages button.current {
    box-shadow: inset -2px 0 var(--gold);
  }
  /* two choices, each with what it does after its name */
  fieldset {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    max-width: 70ch;
    margin: 0;
    padding: 0;
    border: 0;
  }
  legend {
    padding: 0;
    margin-block-end: 5px;
  }
  fieldset .check {
    align-items: flex-start;
  }
  fieldset .check .weak {
    display: block;
  }
  h3 {
    margin-top: 5px;
  }
  h3:first-child {
    margin-top: 0;
  }
  /* Settings is read down a long column of rows: they sit a gap apart (5px, not the 8px of a
     dialog's few fields), so a page shows more of itself at once */
  .form {
    row-gap: var(--gap);
  }
  p {
    margin: 0;
    max-width: 70ch;
  }
  /* a folder's path beside its button gives way to it: the whole of it is its tooltip */
  code.grow {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .foot {
    margin-top: 8px;
  }
  /* a control's height in a row's: a slider's row stays as dense with the button as without it */
  .back {
    margin-block: calc((var(--row) - var(--control)) / 2);
  }
  .same {
    visibility: hidden;
  }
  .col {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  /* the icon in use, at the size of the fields beside it */
  .app-icon {
    width: var(--control);
  }
  .col p {
    margin: 0;
  }
  .snippet {
    /* The page is a fixed-height column: without this it squeezes the snippet to two lines. */
    flex-shrink: 0;
    margin: 0;
    padding: 8px 13px;
    border-radius: var(--r-control);
    background: rgba(var(--deep-rgb), 1);
    font-size: var(--t-s);
    overflow-x: auto;
    user-select: text;
  }
  .commands {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr) max-content max-content;
    gap: 5px 8px;
    align-items: center;
  }
  .commands > span {
    color: var(--weak);
  }
  .snippet.one {
    padding: 5px 8px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .shortcuts {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--line);
  }
  .shortcut {
    padding: 2px 5px 2px 8px;
    border-bottom: 1px solid var(--line);
  }
  .shortcut .grow {
    display: flex;
    flex-direction: column;
  }
  .note {
    font-size: var(--t-s);
  }
  .chord {
    min-width: 150px;
    justify-content: flex-end;
  }
  /* the key cap fits in the row's control height */
  .chord kbd {
    margin-block: -3px;
  }
  .picked {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .keys {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--line);
  }
  /* rows the same height with or without buttons */
  .key {
    min-height: calc(var(--control) + 8px);
    padding: 5px 5px 5px 8px;
    border-bottom: 1px solid var(--line);
  }
  .key code {
    font-size: var(--t-s);
  }
  /* a key's strength badge beside its name: green post-quantum, amber weak, red crackable */
  .strength {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    margin-left: 5px;
    padding: 0 5px;
    border-radius: var(--r-control);
    font-size: var(--t-s);
    line-height: 16px;
    vertical-align: 1px;
    --tone: var(--ok);
    color: var(--tone);
    background: color-mix(in srgb, var(--tone) 14%, transparent);
  }
  .strength.warn {
    --tone: var(--warn);
  }
  .strength.bad {
    --tone: var(--error);
  }
  .ssh-key {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .cert {
    display: flex;
    flex-direction: column;
    gap: 1px;
    font-size: var(--t-s);
  }
  .public {
    margin: 0;
    padding: 5px 8px;
    font-size: var(--t-s);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
    border-radius: var(--r-control);
    background: rgba(var(--deep-rgb), 1);
  }
  .fingerprint {
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: var(--t-s);
    user-select: text;
  }
  /* the room Rename and Delete take in the other rows, so the buttons line up */
  .slot {
    flex: none;
    width: calc(var(--icon) + 2 * var(--gap) + 2px); /* an icon button: icon, padding, border */
  }

  .rules {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  .rule input[type="color"] {
    flex: none;
    width: var(--control);
    height: var(--control);
    padding: 2px;
  }
  .rule-error {
    margin-inline-start: calc(var(--control) + var(--gap)); /* under the pattern */
    font-size: var(--t-s);
  }
  .pager {
    justify-content: space-between;
    padding-top: 5px;
  }
  /* a control's height, so its row stays as dense as the others */
  .preview {
    /* its ring's z-index (app.css .outline) stays inside it: under the sticky preview when it scrolls by */
    isolation: isolate;
    display: flex;
    align-items: center;
    height: var(--control);
    padding: 0 8px;
    font: var(--t) var(--mono);
    border-radius: var(--r-control);
    background: rgba(var(--deep-rgb), 1);
  }
  /* `still` is set by offscreenStill, out of Svelte's sight */
  .preview:global(.still)::after {
    animation-play-state: paused;
  }
</style>
