<script lang="ts">
  import { tick, untrack } from "svelte";
  import { fade } from "svelte/transition";
  import { cubicIn } from "svelte/easing";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { bindings, cell, chord, DIRECTIONS, EDGES, even, fill as fillIn, follow, layoutAfterClose, MOVES, neighbour, nudge, resize as resized, placeholders, stays, tile, tileRows, zoomed, type Filter, type Sizes, altGr } from "./lib/actions";
  import { arrange, dropPart, GROUP_ICON, groupAt, newGroup, type TabGroup } from "./lib/groups";
  import { AGENT_DOES, broadcasts, COLORS, copyName, ENGINES, here, isDesktop, joinsBroadcast, marked, MCP_TOOLS, newId, newSession, openUrl, seeThrough, shape as shapeUi, SKILL_TOOLS, sshSessions, type AgentAnswer, type AgentQuestion, type CoopRemote, type Meta, type Portable, type SavedLayout, type Session, type Snippet, type Update } from "./lib/api";
  import Guide, { guideRows, type Step } from "./lib/Guide.svelte";
  import Logo from "./lib/Logo.svelte";
  import Account from "./lib/Account.svelte";
  import AgentAsk from "./lib/AgentAsk.svelte";
  import { calm, popupOpens, questionKey } from "./lib/unasked";
  import { backgroundOf } from "./lib/backdrop";
  import Coop from "./lib/Coop.svelte";
  import Send from "./lib/Send.svelte";
  import Export from "./lib/Export.svelte";
  import Icon, { iconFile, sessionIcon } from "./lib/Icon.svelte";
  import Import from "./lib/Import.svelte";
  import Modal from "./lib/Modal.svelte";
  import { menu } from "./lib/menu";
  import Palette from "./lib/Palette.svelte";
  import Rdp from "./lib/Rdp.svelte";
  import SessionEditor from "./lib/SessionEditor.svelte";
  import SessionIcon from "./lib/SessionIcon.svelte";
  import Settings, { openSettings } from "./lib/Settings.svelte";
  import LockScreen from "./lib/LockScreen.svelte";
  import Files from "./lib/Files.svelte";
  import Containers from "./lib/Containers.svelte";
  import { freeName, placeFor } from "./lib/containers";
  import FilesTab from "./lib/FilesTab.svelte";
  import HandoffEdit from "./lib/HandoffEdit.svelte";
  import Handoffs from "./lib/Handoffs.svelte";
  import Keys from "./lib/Keys.svelte";
  import History from "./lib/History.svelte";
  import Sidebar from "./lib/Sidebar.svelte";
  import SignIn from "./lib/SignIn.svelte";
  import Snippets from "./lib/Snippets.svelte";
  import Credentials from "./lib/Credentials.svelte";
  import StatusBar from "./lib/StatusBar.svelte";
  import { _, N_, setLanguage } from "./lib/i18n.svelte";
  import { shareBlock, sharesAgain } from "./lib/coop";
  import { app, failed, boot, dismiss, first, guideDone, lastWorkspace, lock, lookOf, mine, notify, restoredGroups, saveStore, sendOver, shortcut, standingBy, stepWorkspace, tell, tip, toast, toasts, sessionId, sessionKey, siteIcon, syncNow, takeRestore, wins, workspaceOp, type SyncSide } from "./lib/state.svelte";
  import { TOKEN } from "./lib/store";
  import Terminal, { IGNORED } from "./lib/Terminal.svelte";
  import Appearance from "./lib/Appearance.svelte";
  import TitleBar from "./lib/TitleBar.svelte";
  import { agentDoes, agents } from "./lib/agents.svelte";
  import { DIALOG, glide, MENU, still } from "./lib/motion";
  import { newProfile } from "./lib/ProfilesPage.svelte";
  import { loadProfiles, openProfile, profiles } from "./lib/profiles.svelte";
  import { detachable, together } from "./lib/shell";
  import * as Tree from "./lib/split";
  import WorkspacePicker from "./lib/WorkspacePicker.svelte";
  import Tunnels from "./lib/Tunnels.svelte";
  import Ports from "./lib/Ports.svelte";
  import { forwardedSession, portCount } from "./lib/forwards.svelte";
  import TextFile from "./lib/TextFile.svelte";
  import Web from "./lib/Web.svelte";

  /** `connected`: a desktop's picture is showing (status bar). `label`, `color`: what the tab was
   *  renamed to and coloured in the tab strip, over its title and its session's colour. */
  type Tab = {
    key: number;
    session: Session;
    id: number;
    title: string;
    alive: boolean;
    /** Ticked for broadcast: typed into, and shown while broadcast tiles the tabs. */
    broadcast: boolean;
    /** Opened (or connected again) for an assistant or a script: its remembered ports stay closed. */
    assistant?: boolean;
    /** The id of the workspace it was opened in (`app.store.id`): whose saved session it is (the
     *  sidebar's marks), and where it shows when the strip keeps to the workspace in use. */
    workspace: string;
    connected?: boolean;
    /** A Local file tab with changes that aren't saved: closing it asks. */
    unsaved?: boolean;
    /** A File transfer tab with transfers that run or wait (how many), and the file name of the one
     *  that is writing straight over a file that was there ("" when none): closing or connecting again asks. */
    working?: number;
    over?: string;
    label?: string;
    color?: string;
    /** The tab group it's in, by id. */
    group?: string;
    /** Running in the background: off the strip and the panes, listed under Tasks. */
    background?: boolean;
    /** Points added to its font size (Ctrl+= and Ctrl+- zoom one tab). */
    zoom?: number;
    /** Shown in a window of its own (Detached.svelte), listed under Tasks. */
    detached?: boolean;
    /** Its backend tab, still running, to show again instead of opening a new one. */
    attach?: number;
    /** Closed, and running on out of sight until this moment (ms since 1970), when `closeTimer`
     *  ends it: time to take a mistaken close back (Settings › General). */
    closed?: number;
    closeTimer?: number;
    /** Terminals: the shell's folder (Meta). */
    cwd?: string;
    /** Terminals: the output is being saved to a file (Meta). */
    logging?: boolean;
    /** A website's pop-up or new-tab link, from a tab the ring shares: shared too, once it has started. */
    share?: boolean;
    /** An editor tab that shows this text and no file (a container's details): read only, never reopened with the tabs. */
    shown?: string;
  };
  /** "tiles": a pane for every ticked tab, sized to fit however many there are (broadcast ticks them all).
   *  "dynamic": panes split in two on demand (split.ts, `split`). */
  type Layout = "single" | "columns" | "rows" | "grid" | "tiles" | "dynamic";
  type Prompt = { id: number; title: string; text: string; input: boolean | null; answer: string; remember: boolean; yes?: string | null; no?: string | null; /** The checkbox's words, when the backend says the answer can be kept. */ keep?: string | null };

  /** Words the backend's questions bring (button labels, a checkbox's words): kept here so they are translated. */
  const ASKED = [N_("Connect unencrypted"), N_("Remember the secret key"), N_("FTP password"), N_("FTP user"), N_("Secret key")];

  /** The layouts to pick from, and their columns and rows. */
  const GRID: Record<Exclude<Layout, "tiles" | "dynamic">, [number, number]> = { single: [1, 1], columns: [2, 1], rows: [1, 2], grid: [2, 2] };
  const LAYOUTS: [Layout, string][] = [
    ["single", N_("Single")],
    ["columns", N_("Side by side")],
    ["rows", N_("Stacked")],
    ["grid", N_("2 × 2 grid")],
    ["tiles", N_("Tiles: tick the tabs to show side by side")],
    ["dynamic", N_("Dynamic: split the pane you're in, to the right or down")],
  ];

  let ready = $state(false);
  let tabs = $state<Tab[]>([]);
  let layout = $state<Layout>("single");
  /** Tab key shown in each pane. */
  let panes = $state<(number | null)[]>([null]);
  /** How the dynamic layout is split; its leaves are `panes`, in order. */
  let tree = $state.raw<Tree.Split>(null);
  /** Pane that has the keyboard. */
  let focus = $state(0);
  /** A pane edge is being dragged: the focus ring follows it at once instead of gliding. */
  let sizing = $state(false);
  let broadcasting = $state(false);
  let showFiles = $state(false);
  /** What the panel beside an AI agent tab shows. */
  let agentPanel = $state<"history" | "handoffs">("history");
  let showTunnels = $state(false);
  /** The tunnel, or snippet, whose form its dialog opens on (the palette's Edit); null for the list. */
  let editTunnel = $state<number | null>(null);
  let editSnippet = $state<number | null>(null);
  let showImport = $state(false);
  let showExport = $state(false);
  let showPalette = $state(false);
  let palette = $state<ReturnType<typeof Palette>>();
  /** The filter the palette opens on: Sessions when it's opened to find one. */
  let paletteFilter = $state<Filter | null>(null);
  let showSnippets = $state(false);
  /** A snippet waiting for its placeholders' values. */
  let asking = $state<{ snippet: Snippet; values: Record<string, string> } | null>(null);
  /** Broadcast was asked for with fewer than two terminals open. */
  let broadcastAlone = $state(false);
  /** The activity bar and the sidebar (Settings › Appearance, `toggle-sidebar`). */
  const showSidebar = $derived(app.settings?.sidebars !== false);
  // With both hidden a message has no place of its own: it comes up as a toast.
  $effect(() => {
    const text = app.status;
    if (!text || untrack(() => showSidebar)) return;
    const page = untrack(() => (app.statusLink?.text === text ? app.statusLink.page : ""));
    untrack(() => toast(text, page ? { label: _("Show"), run: () => openSettings(page) } : undefined));
  });
  /** A tab waiting for "close it anyway?". */
  let closing = $state<Tab | null>(null);
  /** Local file tabs with unsaved changes that were asked to close (or, `again`, to open their file
   *  again): asked about one after the other, the first here. */
  let discarding = $state<{ t: Tab; again: boolean }[]>([]);
  const askDiscard = (t: Tab, again = false) => void (discarding.some((x) => x.t.key === t.key) || discarding.push({ t, again }));
  /** File transfer tabs asked to close or to connect again while transfers run in them: asked about one
   *  after the other, the first here. */
  type Stopping = { t: Tab; again: boolean; /** What ran when it was asked: a transfer that ends meanwhile doesn't change the question. */ n: number; over: string };
  let stopping = $state<Stopping[]>([]);
  const askStop = (t: Tab, again: boolean) => void (stopping.some((x) => x.t.key === t.key) || stopping.push({ t, again, n: t.working ?? 0, over: t.over ?? "" }));
  /** Asks for a File transfer tab in its own window (closed from Tasks): what runs is the backend's to say. */
  async function askDetached(t: Tab) {
    const [n, over] = await invoke<[number, string]>("files_working", { id: t.id });
    if (n) stopping.some((x) => x.t.key === t.key) || stopping.push({ t, again: false, n, over });
    else close(t.key, true);
  }
  /** The answer for one: stopped, then closed or connected again; or let be. */
  function stopFor(s: Stopping, yes: boolean) {
    stopping = stopping.filter((x) => x.t.key !== s.t.key);
    if (!yes) return refocus();
    if (s.again) reconnect(s.t.key, true);
    else close(s.t.key, true);
  }
  /** What the question says of the transfers: the one that overwrites first, else how many there are. */
  function workingText(list: { n: number; over: string }[]) {
    const n = list.reduce((a, t) => a + t.n, 0);
    const over = list.find((t) => t.over)?.over;
    if (over) return _("{name} is being written straight over a file that was already there. If it stops now, that file stays half written and its old contents are gone.", { name: over });
    return n === 1 ? _("A transfer is still running. It stops if you go on.") : _("{n} transfers are running or waiting. They stop if you go on.", { n });
  }
  /** The answer for one: saved first, or not, then closed or its file read again; or kept. */
  async function discard({ t, again }: { t: Tab; again: boolean }, how: "save" | "lose" | "keep") {
    const go = how === "lose" || (how === "save" && !!(await files[t.key]?.save()));
    if (!go && how === "save") show(t.key); // its bar says why it couldn't be saved
    discarding = discarding.filter((x) => x.t.key !== t.key);
    if (go && again) {
      t.unsaved = false;
      reconnect(t.key);
    } else if (go) close(t.key, true);
    if (how === "keep") refocus();
  }
  /** This window was asked to close, or xtermium to quit (`exit`), with unsaved editor tabs in it
   *  (src/wins.rs, `quit`): asked about before they'd be lost. `error`: a save that failed. */
  let leaving = $state<{ exit: boolean; sending: number; error: string } | null>(null);
  // (A tab closed without saving, still in its seconds of grace, isn't asked about again.)
  const unsavedTabs = $derived(tabs.filter((t) => t.unsaved && !t.closed));
  /** File transfer tabs with transfers that run: quitting stops them (`unsaved_go` does). */
  const workingTabs = $derived(tabs.filter((t) => t.working && !t.closed));
  mine<{ exit: boolean }>("unsaved-close", async ({ payload }) => {
    // Tabs in their own windows: what runs there is the backend's to say.
    for (const t of tabs.filter((t) => t.detached && !t.closed && t.id && t.session.kind.type === "files")) {
      const [working, over] = await invoke<[number, string]>("files_working", { id: t.id });
      update(t.key, { working, over });
    }
    // Files being sent to or received from another person: quitting stops them for now.
    const sending = payload.exit ? await invoke<number>("send_running") : 0;
    if (unsavedTabs.length || workingTabs.length || sending) leaving = { exit: payload.exit, sending, error: "" };
    else invoke("unsaved_go", { exit: payload.exit });
  });
  /** Saves every unsaved editor tab, then goes on with the close; a save that fails stops it. */
  async function leave(saving: boolean) {
    const l = leaving;
    if (!l) return;
    if (saving) {
      for (const t of unsavedTabs) {
        if (!(await files[t.key]?.save())) return void (l.error = _("{name} couldn't be saved.", { name: titleOf(t) }));
      }
    }
    leaving = null;
    invoke("unsaved_go", { exit: l.exit });
  }
  /** Not after all, by the button or by Escape: what other windows answered to the same quit is void too. */
  function keepEditing() {
    leaving = null;
    invoke("unsaved_keep");
    refocus();
  }
  /** Local file tabs' editors, by tab key (`save` before a close). */
  const files: Record<number, TextFile> = $state({});
  /** A Local file tab's file was chosen or saved under another name: the tab keeps it, and so does
   *  the saved session it was opened from, so the next click goes straight to the file. */
  /** The open tab a server's file is read over: the one it was opened from (Edit in a file
   *  browser), or one of the saved session its settings name. None: a file of this computer, or
   *  that tab isn't open. */
  function fileVia(t: Tab): Tab | undefined {
    const k = t.session.kind;
    if (k.type !== "file") return;
    if (k.on) return tabs.find((x) => x.id === k.on);
    return k.session ? tabs.find((x) => x.id && !x.closed && x.session.id === k.session && x.session.kind.type !== "file") : undefined;
  }
  /** The saved session a File session's file is on, when its settings name one. */
  const fileHost = (t: Tab) => (t.session.kind.type === "file" && t.session.kind.session ? app.store.session.find((s) => s.id === (t.session.kind as { session?: string }).session) : undefined);
  /** Whose file it is, for the editor's bar; "" for a file of this computer. */
  function fileOn(t: Tab) {
    const k = t.session.kind;
    if (k.type !== "file" || !(k.on || k.session)) return "";
    const from = fileVia(t);
    return from ? titleOf(from) : (fileHost(t)?.name ?? _("a closed tab"));
  }
  function filePath(t: Tab, path: string) {
    if (t.session.kind.type !== "file") return;
    // A server's file saved under another name is a file of this computer from then on. The tab gets a
    // session object of its own: it can share the saved one's, which is compared and stored below.
    t.session = { ...$state.snapshot(t.session), kind: { type: "file", path } };
    if (!t.session.name) t.title = path.split(/[\\/]/).pop() ?? path;
    const saved = t.workspace === app.store.id ? app.store.session.find((s) => s.id === t.session.id) : undefined;
    // (A file on a server saved as a copy here leaves its saved session as it is.)
    if (saved?.kind.type === "file" && !saved.kind.session && saved.kind.path !== path) {
      saved.kind.path = path;
      saveStore();
    }
  }
  let editor = $state<{ session: Session; index: number | null } | null>(null);
  let prompts = $state<Prompt[]>([]);
  let systemDark = $state(matchMedia("(prefers-color-scheme: dark)").matches);
  /** Terminal views by tab key, for commands that act on the focused one. */
  const views: Record<number, Terminal | undefined> = $state({});
  /** Remote desktop views by tab key (detaching one releases it). */
  const desks: Record<number, Rdp | undefined> = $state({});
  /** Website and console views by tab key (one moving to another window is let go of). */
  const pages: Record<number, Web | undefined> = $state({});
  /** File transfer tabs' views, by tab key (`release` before a move to another window). */
  const transfers: Record<number, FilesTab | undefined> = $state({});
  /** Containers places' views, by tab key (`release` before a move to another window). */
  const places: Record<number, Containers | undefined> = $state({});
  let nextKey = 1;

  boot().then(() => {
    ready = true;
    applyCustomCss();
    groups = restoredGroups;
    for (const [s, label, workspace, group] of takeRestore()) {
      const key = open(s);
      if (key !== undefined && group) update(key, { group });
      if (key !== undefined && label) update(key, { label });
      if (key !== undefined && workspace !== undefined) update(key, { workspace });
    }
    // The pane goes to the last tab reopened in this workspace, not to one the strip leaves out.
    settle();
    for (const t of first ? app.store.tunnel.filter((t) => t.autostart) : [])
      invoke("tunnel_start", { name: t.name }).catch((e) => (app.status = `${t.name}: ${e}`));
    // Sessions and tabs can be sent here from now on (src/wins.rs).
    Promise.all([opens, takes]).then(() => invoke("window_ready"));
  });
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", (e) => (systemDark = e.matches));
  listen<Omit<Prompt, "answer" | "remember"> & { remember?: string | null }>("prompt", (e) => {
    const { remember: keep, ...rest } = e.payload;
    prompts.push({ ...rest, keep, answer: "", remember: false });
  });
  // Its tab closed (or its tunnel stopped) first: nobody waits for the answer.
  listen<number>("prompt-gone", ({ payload: id }) => {
    const at = prompts.findIndex((p) => p.id === id);
    if (at >= 0) prompts.splice(at, 1);
  });
  // An assistant or script asks first (src/agent_guard.rs): one question at a time, the oldest. The
  // ones already waiting when this window starts are fetched.
  let asks = $state<AgentQuestion[]>([]);
  const addAsk = (q: AgentQuestion) => void (asks.some((a) => a.id === q.id) || asks.push(q));
  listen<AgentQuestion>("agent-ask", ({ payload: q }) => {
    addAsk(q);
    // Every window shows the question; one of them sends the notification, when none is in front.
    if (wins.leads) invoke<boolean>("windows_focused").then((here) => here || notify(_("An assistant is waiting for your answer"), `${_(q.who)}: ${_(AGENT_DOES[q.tool] ?? q.tool)}`));
  }).then(() => invoke<AgentQuestion[]>("agent_questions").then((l) => l.forEach(addAsk)));
  const dropAsk = (id: number) => (asks = asks.filter((a) => a.id !== id));
  listen<number>("agent-ask-gone", ({ payload: id }) => dropAsk(id));
  function answerAsk(id: number, answer: AgentAnswer) {
    invoke("agent_answer", { id, answer }).catch(failed);
    dropAsk(id);
  }
  // boot() loads the language before the first draw; this follows changes in Settings.
  $effect(() => void (ready && setLanguage(app.settings?.language ?? "")));

  // ---- appearance: theme, scale, translucency; settings are saved as they change ----
  const dark = $derived(app.settings?.theme === "Dark" || (app.settings?.theme === "System" && systemDark));
  $effect(() => {
    const s = app.settings;
    if (!s) return;
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    seeThrough(s, backgroundOf(s, app.store.id).b);
    accent(s.accent);
    shapeUi(s);
  });
  // Apart, so dragging the opacity slider or the accent picker doesn't call the backend each step.
  $effect(() => void (app.settings && getCurrentWebview().setZoom(app.settings.ui_scale).catch(() => {})));
  $effect(() => void (app.settings && invoke("set_dark", { dark }).catch(failed)));
  /** A custom accent replaces the gold everywhere on dark. On the light theme it does what the
   *  amber does there: text and lines stay in ink, and the colour itself is the fill, the wash and
   *  the marks (`light-dark()` follows the theme's color-scheme, app.css). Text on it is black or
   *  white, whichever reads. */
  function accent(c: string) {
    const root = document.documentElement.style;
    for (const v of ["--gold", "--gold-ink", "--gold-soft", "--gold-fill", "--gold-fill-ink"]) root.removeProperty(v);
    if (!c) return;
    const [r, g, b] = [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16) / 255);
    const light = 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5;
    root.setProperty("--gold", `light-dark(#141414, ${c})`);
    root.setProperty("--gold-ink", `light-dark(#fff, ${light ? "#111" : "#fff"})`);
    root.setProperty("--gold-soft", `light-dark(color-mix(in srgb, ${c} 22%, transparent), color-mix(in srgb, ${c} 14%, transparent))`);
    // fills and marks take the colour itself in both themes
    root.setProperty("--gold-fill", c);
    root.setProperty("--gold-fill-ink", light ? "#111" : "#fff");
  }
  /** Another account signed in on this computer, so its pairings were dropped (src/coop.rs `known_key`): said
   *  until someone answers, and again at the next start or unlock if nobody did. */
  async function pairingsDropped() {
    if (!wins.leads || app.locked !== null || lock.locked || !(await invoke<boolean>("reach_was_reset").catch(() => false))) return;
    const run = () => void invoke("reach_reset_seen").catch(failed);
    toast(_("This computer is signed in to another account now, so its paired computers were removed. Pair them again to use them with this account."), { label: _("OK"), run }, true);
  }
  $effect(() => void (app.settings && app.locked === null && !lock.locked && untrack(pairingsDropped)));
  listen("reach-reset", pairingsDropped);

  let saveTimer = 0;
  let loaded = false;
  /** The settings as last stored, by this window or another: they are to be shown, not stored again. */
  let taken = "";
  mine<string>("settings-trouble", ({ payload }) => failed(payload));
  mine<NonNullable<typeof app.settings>>("settings-changed", ({ payload }) => {
    // What was changed here in the last moment, not stored yet, is kept over the other window's.
    const [mine, was] = [$state.snapshot(app.settings) as Record<string, unknown>, taken ? JSON.parse(taken) : null];
    taken = JSON.stringify(payload);
    const kept = was ? Object.keys(payload).filter((k) => JSON.stringify(mine[k]) !== JSON.stringify(was[k])) : [];
    app.settings = Object.assign(payload, Object.fromEntries(kept.map((k) => [k, mine[k]])));
  });
  $effect(() => {
    const settings = $state.snapshot(app.settings);
    if (!settings) return;
    const now = JSON.stringify(settings);
    if (!loaded) return void ([loaded, taken] = [true, now]); // just loaded: nothing to save
    clearTimeout(saveTimer);
    if (now === taken) return;
    saveTimer = setTimeout(() => {
      taken = now;
      invoke<NonNullable<typeof app.settings>>("save_settings", { settings }).then((stored) => {
        // What the backend made something else of comes back: a number out of its range, a switch the
        // system refused, and a password typed here, of which only its mark stays (src/shown.rs). Not other
        // text: it may still be being typed.
        const [s, sent, now] = [app.settings, settings, stored].map((x) => x as unknown as Record<string, unknown>);
        for (const k of Object.keys(now)) {
          const secret = ["ssh_password", "sync_token", "automation_token"].includes(k);
          if (!s || !(secret || typeof now[k] === "number" || typeof now[k] === "boolean") || s[k] !== sent[k] || s[k] === now[k]) continue;
          s[k] = now[k];
          const was = JSON.parse(taken);
          if (was[k] === sent[k]) taken = JSON.stringify({ ...was, [k]: now[k] });
        }
      }, failed);
    }, 150);
  });
  // Open tabs are remembered (Settings > General > Reopen tabs).
  let tabsTimer = 0;
  $effect(() => {
    if (!ready) return;
    // A tab's colour goes with its session; the name it was given beside it.
    // (Not a server's file open in an editor tab: the connection it came over is another tab's.)
    const kept = app.settings?.restore_tabs ? tabs.filter((t) => !coopTab(t) && !t.closed && t.shown === undefined && !(t.session.kind.type === "file" && t.session.kind.on && !t.session.kind.session)) : [];
    const list = kept.map((t) => {
      return { ...$state.snapshot(t.session), color: t.color ?? t.session.color };
    });
    const labels = kept.map((t) => t.label ?? "");
    const workspaces = kept.map((t) => t.workspace);
    const grouped = kept.map((t) => t.group ?? "");
    const groupsNow = $state.snapshot(groups);
    clearTimeout(tabsTimer);
    tabsTimer = setTimeout(() => invoke("save_tabs", { tabs: list, labels, workspaces, grouped, groups: groupsNow }).catch(failed), 300);
  });

  // Broadcast outlines animate as one: every outline animation starts at the same moment, so
  // panes lit at different times still pulse together.
  $effect(() => {
    void [broadcasting, app.settings?.broadcast_outline, app.settings?.broadcast_focus, app.settings?.focus_outline, ringed, tabs.map((t) => t.broadcast), panes.slice()];
    tick().then(() => {
      for (const a of document.getAnimations())
        if (a instanceof CSSAnimation && a.animationName.startsWith("outline-")) a.startTime = 0;
    });
  });

  // ---- tabs and panes ----
  /** The tabs in the strip: all but the background and detached ones. */
  const strip = $derived(tabs.filter((t) => !t.background && !t.detached && !t.closed && inWorkspace(t)));
  // ---- tab groups (groups.ts): a header in the strip, its tabs after it ----
  let groups = $state<TabGroup[]>([]);
  const groupOf = (t: Tab) => groups.find((g) => g.id === t.group);
  /** The tabs the strip draws: not those of a folded group. */
  const seen = $derived(strip.filter((t) => !groupOf(t)?.shut));
  /** The strip as drawn: each group's header before its tabs. */
  const entries = $derived.by(() => {
    const out: ({ id: string; g: TabGroup; t?: undefined } | { id: string; t: Tab; g?: undefined })[] = [];
    const led = new Set<string>();
    for (const t of strip) {
      const g = groupOf(t);
      if (g && !led.has(g.id)) (led.add(g.id), out.push({ id: g.id, g }));
      if (!g?.shut) out.push({ id: `t${t.key}`, t });
    }
    return out;
  });
  const inGroup = (g: TabGroup) => strip.filter((t) => t.group === g.id);
  /** Puts the tabs in order and lets go of groups with none left. */
  function regroup() {
    tabs = arrange(tabs);
    groups = groups.filter((g) => tabs.some((t) => t.group === g.id));
  }
  // A group goes with its last tab, however that went.
  $effect(() => {
    const used = new Set(tabs.map((t) => t.group));
    untrack(() => ready && groups.some((g) => !used.has(g.id)) && (groups = groups.filter((g) => used.has(g.id))));
  });
  /** A new group of these tabs, where the first of them is. */
  function group(keys: number[]) {
    const g = newGroup(groups, crypto.randomUUID());
    groups.push(g);
    for (const t of tabs) if (keys.includes(t.key)) t.group = g.id;
    regroup();
  }
  /** Puts a tab at the end of a group; null takes it out, to right after it. */
  function setGroup(key: number, g: TabGroup | null) {
    const t = tabs.find((t) => t.key === key);
    if (!t) return;
    const old = t.group;
    const last = tabs.filter((x) => x !== t && x.group === (g?.id ?? old)).at(-1);
    t.group = g?.id;
    if (last) {
      tabs.splice(tabs.indexOf(t), 1);
      tabs.splice(tabs.indexOf(last) + 1, 0, t);
    }
    regroup();
  }
  function ungroup(g: TabGroup) {
    for (const t of tabs) if (t.group === g.id) t.group = undefined;
    regroup();
  }
  /** Closes a group's tabs, as "Close other tabs" does: no question for each, and a way back. */
  const closeGroup = (g: TabGroup) => closeAll(inGroup(g));
  /** A header's right-click menu, and the group whose name, colour and icon are being changed. */
  let groupMenu = $state<{ x: number; y: number; id: string } | null>(null);
  let editGroup = $state<TabGroup | null>(null);
  function saveGroup() {
    const ed = editGroup;
    const g = groups.find((g) => g.id === ed?.id);
    if (ed && g) Object.assign(g, { ...$state.snapshot(ed), name: ed.name.trim() || g.name });
    editGroup = null;
    tick().then(refocus);
  }

  /** Background and detached tabs, and closed ones while they can still be reopened, as Tasks lists them. */
  const tasks = $derived(tabs.filter((t) => t.background || t.detached || t.closed));
  const count = (l: Layout) => (l === "tiles" ? Math.max(1, strip.length) : l === "dynamic" ? panes.length : GRID[l][0] * GRID[l][1]);
  const activeTab = $derived(tabs.find((t) => t.key === panes[focus]));
  /** This workspace's saved sessions with a tab, by `sessionId`: true while one of those tabs is up
   *  (the sidebar marks them). A tab opened in another workspace is another session, whatever its name. */
  const live = $derived(
    tabs
      .filter((t) => !coopTab(t) && !t.closed && t.workspace === app.store.id && sessionId(t.session))
      .reduce((m, t) => m.set(sessionId(t.session), !!m.get(sessionId(t.session)) || t.alive), new Map<string, boolean>()),
  );

  /** Opens a tab and returns its key; undefined if the session opened outside xtermium. A tab that
   *  a website tab the ring shares opened (`from`: a pop-up, a link for a new tab, whoever clicked
   *  it, the owner or a guest driving the page) is shared with the ring as well. */
  /** A menu that lists more rows than this (All tabs, the saved layouts) opens with a search field. */
  const MENU_SEARCH = 8;
  let menuQuery = $state("");
  const menuHas = (name: string) => name.toLowerCase().includes(menuQuery.trim().toLowerCase());
  /** The saved sessions of the workspace in use that were opened last on this device, five at most. */
  const recent = $derived(
    (app.settings?.recent ?? [])
      .map((id) => app.store.session.find((s) => s.id === id))
      .filter((s): s is Session => !!s)
      .slice(0, 5),
  );
  /** The SSH tab whose ports panel is open (Ports.svelte), and where it hangs. */
  let portsAt = $state<{ key: number; x: number; y: number } | null>(null);
  function togglePorts(key: number, button: HTMLElement) {
    const r = button.getBoundingClientRect();
    portsAt = portsAt?.key === key ? null : { key, x: document.documentElement.dir === "rtl" ? r.right : r.left, y: r.bottom + 5 };
  }
  /** A forwarded port in a website tab, or in the browser, as Settings says. */
  function openForwarded(url: string) {
    portsAt = null;
    open(forwardedSession(url));
  }

  /** Set while what an assistant or a script asked for is opening. */
  let forAssistant = false;
  function open(session: Session, from?: Tab): number | undefined {
    siteIcon(session);
    // A file on a server is read over that session's tab: it opens first when it isn't open.
    if (session.kind.type === "file" && session.kind.session) {
      const id = session.kind.session;
      const host = app.store.session.find((s) => s.id === id);
      if (host && !tabs.some((t) => !t.closed && t.session.id === id && t.session.kind.type !== "file")) open(host);
    }
    if (session.kind.type === "browser" && app.settings?.web === "External") {
      openUrl(session.kind.url).catch(failed);
      return;
    }
    if (session.kind.type === "shell") guideDone("shell"); // a saved one counts too
    const key = nextKey++;
    const share = sharesAgain(app.coop.ring, app.coop.shared, from?.id ?? 0);
    tabs.push({ key, session, id: 0, title: session.name, alive: true, broadcast: true, workspace: app.store.id, share, assistant: forAssistant });
    toPane(key);
    // A saved session opened: it leads the start screen's Recent list.
    const s = app.settings;
    if (s && session.id && s.recent[0] !== session.id && app.store.session.some((x) => x.id === session.id)) s.recent = [session.id, ...s.recent.filter((id) => id !== session.id)].slice(0, 20);
    if (session.kind.type === "agent") sayUnseen(session);
    return key;
  }

  /** An agent tab opened without servers or skills its tool learned of lately (they stay off until
   *  ticked): says which, with a way to choose. */
  async function sayUnseen(session: Session) {
    const k = session.kind as Session["kind"] & { type: "agent" };
    if (!k.mcp_known && !k.skills_known) return;
    const names = await invoke<string[]>("agent_unseen", { tool: k.tool, dir: here(k.dir), servers: k.mcp_known, skills: k.skills_known });
    const now = names.filter((n) => !k.mcp_off.includes(n) && !k.skills_off.includes(n));
    if (!now.length) return;
    const some = now.slice(0, 3).join(", ") + (now.length > 3 ? ` +${now.length - 3}` : "");
    toast(_("New and off in {name}: {list}", { name: session.name, list: some }), {
      label: _("Choose"),
      run: () => {
        const i = app.store.session.findIndex((s) => s.id === session.id);
        if (i >= 0) editor = { session: app.store.session[i], index: i };
      },
    });
  }

  /** Agent sessions from before new servers and skills stayed off: what their tools have today is
   *  what they know, so nothing on today goes off, and what comes later does. */
  async function knowAgents() {
    const id = app.store.id;
    const agent = (s: Session) => (s.kind.type === "agent" ? s.kind : null);
    const asked = new Map<string, Promise<string[]>>();
    const ask = (cmd: string, tool: string, dir: string) => {
      const key = JSON.stringify([cmd, tool, dir]);
      if (!asked.has(key)) asked.set(key, invoke<string[]>(cmd, { tool, dir }));
      return asked.get(key)!;
    };
    let changed = false;
    for (const sid of app.store.session.filter((s) => agent(s)).map((s) => s.id)) {
      const find = () => (app.store.id === id ? app.store.session.map((s) => (s.id === sid ? agent(s) : null)).find(Boolean) : null);
      const k = find();
      if (!k) continue;
      const servers = !k.mcp_known && MCP_TOOLS.includes(k.tool) ? await ask("agent_mcp_servers", k.tool, here(k.dir)) : null;
      const skills = !k.skills_known && SKILL_TOOLS.includes(k.tool) ? await ask("agent_skills", k.tool, here(k.dir)) : null;
      // The store may have been changed or switched meanwhile.
      const now = find();
      if (now && servers && !now.mcp_known) [now.mcp_known, changed] = [servers, true];
      if (now && skills && !now.skills_known) [now.skills_known, changed] = [skills, true];
    }
    if (changed && app.store.id === id) saveStore();
  }
  $effect(() => {
    void app.store.id;
    if (ready) untrack(() => knowAgents().catch((e) => console.error(e)));
  });

  // ---- Terminal Co-op (Coop.svelte): a tab for every tab the ring shares with you, opened and closed
  // as the `coop` event's list changes ----
  /** The number at its owner of the shared tab a tab shows; 0 for any other tab. */
  const coopTab = (t: Tab) => (t.session.kind.type === "coop" ? t.session.kind.tab : 0);
  /** The strip shows the tab: always, unless it keeps to the workspace in use (Settings › General);
   *  then the tabs opened in it, and the ring's, which belong to no workspace. */
  const inWorkspace = (t: Tab) => !app.settings?.tabs_by_workspace || t.workspace === app.store.id || !!coopTab(t) || t.key === pin?.key;
  const remoteName = (r: CoopRemote) => (r.owner_name ? `${r.owner_name}: ${r.title}` : r.title);
  /** Ring tabs closed by hand: they stay closed until their owner stops sharing them. */
  const hidden = new Set<number>();
  $effect(() => {
    const list = app.coop.remote;
    void wins.leads;
    untrack(() => syncRemote(list));
  });

  /** One window opens the ring's tabs, the leading one; each lets go of those that ended. */
  function syncRemote(list: CoopRemote[]) {
    const ids = new Set(list.map((r) => r.id));
    for (const id of hidden) if (!ids.has(id)) hidden.delete(id);
    for (const t of tabs.filter((t) => coopTab(t) && !ids.has(coopTab(t)))) {
      close(t.key, true);
      hidden.delete(coopTab(t));
    }
    for (const r of list) {
      const t = tabs.find((t) => coopTab(t) === r.id);
      if (t) {
        t.title = r.title;
        t.session.name = remoteName(r);
      } else if (wins.leads && !hidden.has(r.id)) openRemote(r);
    }
  }

  /** Opens a tab shared with you. It takes an empty pane if there is one, but never the keyboard: what
   *  you are typing must not land in someone else's terminal. */
  function openRemote(r: CoopRemote) {
    const key = nextKey++;
    const session = newSession("coop", "", remoteName(r));
    const shape = String(r.kind).toLowerCase();
    session.kind = { type: "coop", tab: r.id, picture: shape === "picture", file: shape === "file", owner: r.owner_name ?? "" };
    tabs.push({ key, session, id: 0, title: r.title, alive: true, broadcast: false, workspace: app.store.id });
    const free = panes.indexOf(null);
    if (layout !== "tiles" && free >= 0) panes[free] = key;
    // A computer of yours brings every tab it runs: they are in the strip, without a note each.
    if (app.coop.ring?.reach) return;
    toast(_("{name} shared {title}.", { name: r.owner_name || _("Someone"), title: r.title }), panes.includes(key) ? undefined : { label: _("Show"), run: () => show(key) });
  }

  /** The ring's owner puts a tab of theirs in front of everyone in it, or takes it back. */
  function share(t: Tab, on: boolean) {
    invoke("coop_share", { tab: t.id, on }).catch(failed);
  }
  /** Why a tab can't be shared, for the menu's tooltip; "" when it can. */
  function unshareable(t: Tab) {
    const why = shareBlock(t.session.kind, app.os);
    if (why === "site") return _("Website tabs can be shared on Windows only.");
    if (why === "files") return _("File transfer tabs can't be shared yet.");
    if (why === "list") return _("Containers lists can't be shared.");
    return "";
  }

  /** What the Co-op window can share: this window's tabs that have something to show.
   *  ponytail: tabs of other windows are only counted there; a list across windows would need the
   *  backend to name them. */
  const shareable = $derived(
    app.showCoop ? tabs.filter((t) => t.id && !t.closed && !t.background && !coopTab(t) && !unshareable(t)).map((t) => ({ id: t.id, name: titleOf(t), ...lookOf(t.session) })) : [],
  );
  /** A tab shared with you, picked in the Co-op window: brought on screen, opened again if you had closed it. */
  function showRemote(id: number) {
    app.showCoop = false;
    const r = app.coop.remote.find((r) => r.id === id);
    if (r && wins.leads && !tabs.some((t) => coopTab(t) === id)) (hidden.delete(id), openRemote(r));
    const t = tabs.find((t) => coopTab(t) === id);
    if (t) show(t.key);
    else toast(_("That tab is open in another window."));
  }

  /** A tab coming on screen: tiled, it gets a pane of its own; else an empty pane, if there is
   *  one, or the focused one. */
  function toPane(key: number) {
    // Broadcast's tiles are the ticked tabs: a new one is ticked, so its pane comes by itself.
    if (tiling) return void tick().then(() => ((focus = Math.max(0, panes.indexOf(key))), refocus()));
    if (pin) besidePin(key);
    else if (layout === "tiles") panes = [...panes.filter((p) => p !== null), key];
    else panes[panes.includes(null) ? panes.indexOf(null) : focus] = key;
    focus = panes.indexOf(key);
    homeward();
    tick().then(refocus);
  }

  // Automation (Settings > MCP) opens sessions here and gets the tab id once it exists.
  const automationOpens = new Map<number, number>(); // tab key → request
  // `session`: a saved one, a shell, a website or a typed address.
  const opens = mine<{ req: number; session: Session }>("automation-open", (e) => {
    forAssistant = true;
    const key = open(e.payload.session);
    forAssistant = false;
    if (key === undefined) invoke("automation_opened", { req: e.payload.req, id: 0 });
    else automationOpens.set(key, e.payload.req);
  });
  // "Open in xtermium" on a folder in File Explorer, while xtermium was running: a shell there.
  mine<Session>("open-here", (e) => open(e.payload));
  // A newer release is out (src/support.rs, Settings › About): a note, and a desktop notification.
  mine<Update>("update", (e) => {
    const u = e.payload;
    const text = _("xtermium {version} is out.", { version: u.version });
    toast(text, { label: _("Get it"), run: () => (u.keeper.by === "person" ? openUrl(u.download ?? u.page) : openSettings("about")) });
    notify(_("xtermium update"), text);
  });
  /** Commands to type into a shell once it's up (Settings › MCP "Run", the start screen's prompt), by tab key. */
  const typeWhenUp = new Map<number, string>();
  /** Opens a shell (`program`, or "" for Local shell's) and types `command` into it once it's up. */
  function runInShell(command: string, program: Portable = "") {
    const key = here(program) ? open({ ...newSession("shell", "", "local"), kind: { type: "shell", program } }) : localShell();
    if (key !== undefined && command) typeWhenUp.set(key, command);
    return key;
  }

  // ---- the start screen's prompt (Settings › General): with no tabs open, what you type shows
  // after `~/xtermium $`; Enter opens a shell (the one Settings › General names, else Local shell's)
  // and runs it there ----
  /** What has been typed at the prompt; null until a first character, and after Escape. */
  let draft = $state<string | null>(null);
  /** The shell Enter opened: its view stays unseen until the shell can take keys (`up`) and the
   *  welcome has gone (`clear`); only then does it fade in, so the two never blur into each other. */
  let arriving = $state<{ key: number; up: boolean; clear: boolean } | null>(null);
  /** The welcome's exit, in ms: faster than the terminal's 200 ms entrance (app.css motion rules),
   *  and accelerating away, so it never lingers half-faded like the window's stepped-back look. */
  const LEAVE = 120;
  // A tab opened some other way takes the prompt's text with it.
  $effect(() => void (strip.length && draft !== null && (draft = null)));

  /** A key no shortcut took. On the start screen, a character typed outside any field goes to the
   *  prompt; Backspace takes one back, Escape clears it, Enter runs it. */
  function quickKey(e: KeyboardEvent) {
    if (e.isComposing || IGNORED.has(e.key)) return;
    if (strip.length || app.settings?.quick_shell === false || document.querySelector(`${DIALOG}, ${MENU}`)) return;
    const el = e.target as HTMLElement;
    // A field takes its own typing, and the session list's goes to its search (Sidebar.svelte).
    if (el.closest?.("input, textarea, select, [contenteditable], .sessions")) return;
    const chord = (e.ctrlKey || e.altKey || e.metaKey) && !altGr(e);
    if (e.key.length === 1 && !chord) {
      // Space presses the button or row that has the keyboard.
      if (e.key === " " && draft === null && el !== document.body) return;
      draft = (draft ?? "") + e.key;
    } else if (draft === null || chord) return;
    else if (e.key === "Backspace") draft = draft.slice(0, -1);
    else if (e.key === "Escape") draft = null;
    else if (e.key === "Enter") {
      const command = draft.trim();
      draft = null;
      const key = runInShell(command, app.settings?.start_shell ?? "");
      if (key !== undefined) arriving = { key, up: false, clear: false };
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }

  /** A terminal's meta: the tab's state. A connection that dropped becomes a desktop notification
   *  (Settings › General). */
  function metaOf(t: Tab, m: Meta) {
    if (m.lost && t.alive && !coopTab(t)) notify(_("Connection lost"), titleOf(t));
    update(t.key, { alive: m.alive, title: m.title, cwd: m.cwd, logging: !!m.log });
  }

  /** Saves a picture of a tab in the screenshots folder and says where. A terminal's comes from
   *  its own canvas; a desktop's, website's or console's is taken by the backend. */
  function screenshot(t: Tab) {
    const png = views[t.key]?.shot();
    invoke<string>("tab_shot", { id: t.id, name: titleOf(t), png: png ?? null })
      .then((path) => toast(_("Screenshot saved: {path}", { path })))
      .catch(failed);
  }

  // custom.css in the data folder (README › Configuration) restyles the interface. It's applied
  // at start; one that changed since it was last kept is tried for 30 seconds and taken out
  // unless you keep it, so a stylesheet that hides the window can't lock you out.
  let customCss = $state<{ hash: string; left: number } | null>(null);
  let customTimer = 0;
  async function applyCustomCss() {
    const got = await invoke<[string, string] | null>("custom_css").catch(() => null);
    if (!got) return;
    const [css, hash] = got;
    const el = document.createElement("style");
    el.id = "custom-css";
    el.textContent = css;
    document.head.append(el);
    if (hash === app.settings?.custom_css) return;
    customCss = { hash, left: 30 };
    customTimer = setInterval(() => customCss && --customCss.left <= 0 && keepCustomCss(false), 1000);
  }
  function keepCustomCss(keep: boolean) {
    clearInterval(customTimer);
    if (keep && app.settings && customCss) app.settings.custom_css = customCss.hash;
    else document.getElementById("custom-css")?.remove();
    customCss = null;
    refocus();
  }
  listen<{ tab: number }>("automation-close", (e) => {
    const t = tabs.find((t) => t.id === e.payload.tab);
    if (t) close(t.key, true, true);
  });
  listen<{ tab: number }>("automation-focus", (e) => {
    const t = tabs.find((t) => t.id === e.payload.tab);
    if (t) show(t.key);
  });
  // Connect again: the tab gets a new id, which the request waits for like an open's.
  listen<{ req: number; tab: number }>("automation-reconnect", (e) => {
    const t = tabs.find((t) => t.id === e.payload.tab);
    if (!t) return; // another window's
    reconnect(t.key);
    t.assistant = true;
    automationOpens.set(t.key, e.payload.req);
  });
  // A website's pop-up opens as a tab of its own, with the same login (and SSH gateway).
  // One no click asked for is only offered: it must not take what is being typed (unasked.ts).
  listen<{ id: number; url: string; click: boolean | null }>("web-popup", (e) => {
    const tab = tabs.find((t) => t.id === e.payload.id);
    const from = tab?.session;
    if (!tab || from?.kind.type !== "browser") return;
    const { host } = new URL(e.payload.url);
    const popup = () => void (from.kind.type === "browser" && open({ ...$state.snapshot(from), name: host, kind: { ...$state.snapshot(from.kind), url: e.payload.url } }, tab));
    if (popupOpens(e.payload.click, panes[focus] === tab.key)) popup();
    else toast(_("{host} wants to open a page.", { host }), { label: _("Open"), run: popup });
  });

  /** A tab's backend is up: remember its id, and answer automation if it asked for this tab. */
  function started(key: number, id: number) {
    update(key, { id });
    const t = tabs.find((t) => t.key === key);
    // Connected again, it has a new number: the editor tabs whose file is read over it follow.
    const old = renumbered.get(key);
    renumbered.delete(key);
    if (old) for (const { session } of tabs) if (session.kind.type === "file" && session.kind.on === old) session.kind.on = id;
    // Its first run has the handoff note: opened again or duplicated, the tab starts without.
    if (t?.session.kind.type === "agent") delete t.session.kind.handoff;
    if (t?.share) {
      t.share = false;
      share(t, true);
    }
    if (arriving?.key === key) arriving.up = true;
    const command = typeWhenUp.get(key);
    if (command) {
      typeWhenUp.delete(key);
      // The shell reads it once it's up; the pty keeps it until then.
      setTimeout(() => invoke("term_text", { id, text: `${command}\n`, token: command.includes(TOKEN) }), 500);
    }
    const req = automationOpens.get(key);
    if (req !== undefined) {
      automationOpens.delete(key);
      invoke("automation_opened", { req, id });
    }
  }

  // ---- one tab can be pinned to its pane (its right-click menu): it stays there whatever the layout
  // becomes, the others open beside it, and the keyboard comes back to it after anything xtermium
  // does. A click on another pane, or the keys that move between panes, still go there. ----
  /** `at`: the pane it was pinned in; a layout with fewer has it in its last, until there are more again.
   *  ponytail: for this run only, as the panes themselves are. */
  let pin = $state<{ key: number; at: number } | null>(null);
  /** The pane of another tab that had the keyboard last. */
  let beside = 0;
  $effect(() => void (panes[focus] !== pin?.key && (beside = focus)));
  const pinned = (pane: number) => !!pin && panes[pane] === pin.key;
  function togglePin(key: number) {
    if (pin?.key === key) return void (pin = null);
    if (!panes.includes(key)) show(key);
    pin = { key, at: Math.max(0, panes.indexOf(key)) };
    homeward();
    tick().then(refocus);
  }
  /** The keyboard goes back to the pinned pane. */
  function homeward() {
    if (pin && !tiling) focus = Math.min(pin.at, panes.length - 1);
  }
  /** Puts a tab on screen where the pinned one isn't: the pane used last, a new one, or, with one pane
   *  only, side by side with it. */
  function besidePin(key: number) {
    if (layout === "tiles") return void (panes = [...panes.filter((p) => p !== null), key]);
    if (panes.length < 2) layout === "dynamic" ? addPane(0, false) : setLayout("columns");
    const others = panes.map((_, i) => i).filter((i) => !pinned(i) && i !== Math.min(pin!.at, panes.length - 1));
    const free = others.find((i) => panes[i] === null);
    if (!panes.includes(key)) panes[free ?? (others.includes(beside) ? beside : others[0])] = key;
  }
  // However the panes came to change, it has its place in them.
  $effect.pre(() => {
    void [pin, panes.slice(), strip.length];
    untrack(() => {
      if (!pin || tiling) return;
      if (!strip.some((t) => t.key === pin!.key)) return void (pin = null);
      const want = Math.min(pin.at, panes.length - 1);
      const is = panes.indexOf(pin.key);
      if (is === want) return;
      const out = panes[want];
      if (is >= 0) panes[is] = out;
      else if (out !== null && panes.includes(null)) panes[panes.indexOf(null)] = out;
      panes[want] = pin.key;
    });
  });

  /** Show a tab in the focused pane, or focus the pane already showing it; a background tab
   *  comes back to the strip. */
  function show(key: number) {
    const t = tabs.find((t) => t.key === key);
    if (t?.detached) return reattach(key);
    if (t?.closed) return reopen(key);
    // Brought back from Tasks, it joins the workspace in use: the strip may keep to that one.
    if (t?.background) update(key, { background: false, workspace: app.store.id });
    // A folded group opens for a tab of its own.
    const g = t && groupOf(t);
    if (g?.shut) g.shut = false;
    const p = panes.indexOf(key);
    if (p >= 0) focus = p;
    else if (!tiling && pinned(focus)) besidePin(key);
    else if (!tiling) panes[focus] = key;
    else if (t && joinsBroadcast(t.session.kind)) {
      // Broadcast's tiles are the ticked tabs: showing one ticks it, said aloud as it may have been left out on purpose.
      if (!t.broadcast) toast(_("Broadcast types into {name} again.", { name: titleOf(t) }));
      t.broadcast = true;
      return void tick().then(() => ((focus = Math.max(0, panes.indexOf(key))), refocus()));
    } else app.status = _("Broadcast shows only the tabs it types into. Turn it off, or pick another layout, to see this tab.");
    tick().then(refocus);
  }

  /** Put tabs that aren't visible into empty panes. */
  function fill() {
    if (tiling) return; // the ticked tabs, and no other
    const hidden = strip.map((t) => t.key).filter((k) => !panes.includes(k));
    panes = panes.map((p) => p ?? hidden.shift() ?? null);
  }

  /** The tab that had the keyboard stays on screen and keeps it. */
  function setLayout(l: Layout) {
    if (l !== "single" && l !== "dynamic") guideDone("split");
    const was = panes[focus];
    if (l === "dynamic") {
      // It starts as the layout that was there, less the panes with nothing in them.
      if (layout !== l) [tree, layout] = [Tree.fromRows($state.snapshot(current)), l];
      dropEmpty();
    } else {
      layout = l;
      const n = count(l);
      panes = Array.from({ length: n }, (_, i) => panes[i] ?? null);
      if (was != null && !panes.includes(was)) panes[n - 1] = was;
    }
    focus = Math.max(0, panes.indexOf(was ?? null));
    homeward();
    fill();
    tick().then(refocus);
  }

  // ---- the dynamic layout: the focused pane splits in two, to the right or down ----
  /** Splits pane `i` in halves; the new one, empty, is `i + 1`. */
  function addPane(i: number, down: boolean) {
    tree = Tree.divide(tree, i, down);
    panes = [...panes.slice(0, i + 1), null, ...panes.slice(i + 1)];
    if (pin && pin.at > i) pin.at++;
  }
  /** Takes pane `i` away: the pane it was split from gets its room, and the keyboard if it had that. */
  function dropPane(i: number) {
    if (panes.length < 2) return;
    if (focus === i) focus = Tree.heir(tree, i);
    else if (focus > i) focus--;
    tree = Tree.remove(tree, i);
    panes = panes.filter((_, n) => n !== i);
    if (pin && pin.at > i) pin.at--;
  }
  function dropEmpty() {
    for (let i = panes.length - 1; i >= 0; i--) if (panes[i] === null) dropPane(i);
  }
  /** The smallest a pane gets by splitting, in pixels either way: a few letters, or lines. */
  const PANE_MIN = 55;
  /** Splits a tab's pane (`t`, the focused one), from any layout. The new pane has the same session once
   *  more, or a local shell for what there can be only one of: a desktop, a page, a serial port, a file. */
  function split(down: boolean, t = activeTab) {
    if (!t) return void localShell();
    if (tiling) return void toast(_("Broadcast shows its tabs in tiles. Turn it off to split a pane."));
    if (!panes.includes(t.key)) show(t.key);
    const area = document.querySelector(".panes")?.getBoundingClientRect();
    const [, , w, h] = rect(panes.indexOf(t.key));
    if (area && (down ? area.height * h : area.width * w) / 200 < PANE_MIN) return void toast(_("This pane is too small to split."));
    setLayout("dynamic");
    const at = panes.indexOf(t.key);
    if (at < 0) return;
    guideDone("split");
    addPane(at, down);
    focus = at + 1;
    if (["ssh", "shell", "telnet", "winrm", "agent"].includes(t.session.kind.type)) duplicate(t);
    else localShell();
    dropEmpty();
  }

  /** A layout's button. Dynamic looks like nothing happened with one pane: it says how to split. */
  function pickLayout(l: Layout) {
    setLayout(l);
    const [right, down] = [shortcut("split-right"), shortcut("split-down")];
    if (l === "dynamic" && panes.length < 2 && right && down) toast(_("{right} splits the pane to the right, {down} splits it down.", { right, down }));
  }

  /** Tiled: a tab gets a pane of its own, or gives its pane back (the last one stays). */
  function toggleTile(key: number) {
    const was = panes[focus];
    const adding = !panes.includes(key);
    if (adding) panes = [...panes.filter((p) => p !== null), key];
    else if (panes.length > 1) panes = panes.filter((p) => p !== key);
    focus = Math.max(0, panes.indexOf(adding ? key : was));
    tick().then(refocus);
  }

  /** The note a close leaves, with its Reopen: one at a time, so closing tab after tab doesn't pile them up. */
  let closeNote = 0;
  function sayClosed(text: string, run: () => void) {
    dismiss(closeNote);
    closeNote = toast(text, { label: _("Reopen"), run });
  }

  /** A closed tab comes back as it was, its connection and what it showed kept: the one with
   *  `key`, or the one closed last. It joins the workspace in use, like a tab back from Tasks. */
  function reopen(key?: number) {
    const waiting = tabs.filter((t) => t.closed);
    const t = key === undefined ? waiting.sort((a, b) => b.closed! - a.closed!)[0] : waiting.find((t) => t.key === key);
    if (!t) return void toast(_("No closed tab is left to reopen."));
    clearTimeout(t.closeTimer);
    dismiss(closeNote);
    if (t.id && t.session.kind.type === "ssh") invoke("ports_hold", { id: t.id, on: false });
    Object.assign(t, { closed: undefined, closeTimer: undefined, workspace: app.store.id });
    toPane(t.key);
  }

  /** Close a tab; one still connected asks first (Settings > General), unless `force`. It runs on
   *  out of sight for a while (Settings › General, `close_grace`), listed under Tasks, so a close
   *  by mistake can be taken back; `now` ends it at once, as does closing it again from there.
   *  A remote desktop ends at once: nothing is lost with its connection (the desktop stays as it
   *  was on the server), and one kept running would hold a shared screen for those seconds. Its
   *  note's Reopen connects again. So does a File transfer tab with transfers that run: it was
   *  asked about, and one kept running for those seconds would go on writing over files. */
  function close(key: number, force = false, now = false) {
    const t = tabs.find((t) => t.key === key);
    const heir = nextTo(key);
    // Changes that aren't saved are asked about whatever the setting: closing would lose them.
    if (!force && t?.unsaved) return askDiscard(t);
    // Transfers that run stop with the tab, the usual question or not (the one writing over a file asks with care).
    if (!force && t?.working && !t.closed) return askStop(t, false);
    // A File transfer tab in a window of its own shows no transfers here: the backend says what runs.
    if (!force && t?.detached && !t.closed && t.id && t.session.kind.type === "files") return void askDetached(t);
    if (!force && t?.alive && app.settings?.confirm_close && !coopTab(t) && t.session.kind.type !== "file" && !(t.session.kind.type === "containers" && !t.session.kind.pin)) return void (closing = t);
    const grace = t && (isDesktop(t.session.kind) || t.working) ? 0 : (app.settings?.close_grace ?? 0) * 1000;
    if (t && !now && !grace && app.settings?.close_grace && !t.closed && !t.detached && !coopTab(t)) sayClosed(_("Closed {name}.", { name: titleOf(t) }), () => void openAgain(t));
    if (t && !now && grace && !t.closed && !t.detached && !coopTab(t)) {
      t.closed = Date.now() + grace;
      // Closed, it listens to nothing on this computer, though the connection is kept a while.
      if (t.id && t.session.kind.type === "ssh") invoke("ports_hold", { id: t.id, on: true });
      // By the tab, not its key: connecting again gives it a new one.
      t.closeTimer = setTimeout(() => close(t.key, true, true), grace);
      unpane(key, heir);
      sayClosed(_("Closed {name}.", { name: titleOf(t) }), () => reopen(t.key));
      // Its note offers Reopen: it goes when the tab does, if no later close replaced it.
      const note = closeNote;
      setTimeout(() => dismiss(note), grace);
      return;
    }
    clearTimeout(t?.closeTimer);
    // Off the strip (closed a while ago, in the background, in its own window) it left the panes long
    // ago: the keyboard stays where it is by now.
    const away = !!t && !!(t.closed || t.background || t.detached);
    // Its view isn't here to end it: this does, and closes its window.
    if (t?.detached) invoke("close_tab", { id: t.id });
    if (t && coopTab(t)) hidden.add(coopTab(t));
    tabs = tabs.filter((t) => t.key !== key);
    if (!away) unpane(key, heir);
  }

  /** The tab that takes a leaving one's place: the next in the strip, else the one before it, of those
   *  no pane shows. */
  function nextTo(key: number): number | null {
    const at = seen.findIndex((t) => t.key === key);
    const free = (l: Tab[]) => l.find((t) => !panes.includes(t.key))?.key;
    return at < 0 ? null : (free(seen.slice(at + 1)) ?? free(seen.slice(0, at).reverse()) ?? null);
  }

  /** A tab leaves the panes (closed, to the background, to its own window), and `heir` (`nextTo`, asked
   *  while the tab was in the strip) takes its place: tiled, its pane goes
   *  too (the last one stays, empty), and so it does in the dynamic layout. Side by side, stacked and the
   *  grid end when too few tabs are left for their panes (`fallback`); the others stay, with no tab too. */
  function unpane(key: number, heir: number | null = null) {
    const was = panes[focus];
    const to = tiling || !strip.some((t) => t.key === heir) ? null : heir;
    if (layout === "dynamic" && panes.length > 1) {
      if (panes.includes(key)) dropPane(panes.indexOf(key));
    } else panes = layout === "tiles" && strip.length ? panes.filter((p) => p !== key) : panes.map((p) => (p === key ? to : p));
    if (!panes.length) panes = [to]; // its tile was the only one: the tab that takes its place gets one
    focus = stays(panes, was, focus);
    if (broadcasting) untiled = fallback(untiled); // broadcast's tiles go back to a layout that fits too
    const next = fallback(layout);
    if (next !== layout) return setLayout(next);
    homeward();
    fill();
    tick().then(refocus);
  }

  /** The layout to be in with the tabs there are now, after one left (Settings › General says which takes over). */
  const fallback = (l: Layout) => layoutAfterClose<Layout>(l, strip.length, app.settings?.layout_fallback ?? "single");

  /** Close every tab in the strip but `key` (`right`: only those after it). */
  function closeOthers(key: number, right = false) {
    const from = strip.findIndex((t) => t.key === key);
    closeAll(strip.filter((t, i) => t.key !== key && (!right || i > from)));
  }

  /** Closes these tabs, picked by name from a menu. */
  function closeAll(gone: Tab[]) {
    // Changes that aren't saved are asked about here too: closing would lose them.
    const unsaved = gone.filter((t) => t.unsaved);
    const working = gone.filter((t) => !t.unsaved && t.working);
    gone = gone.filter((t) => !t.unsaved && !t.working);
    // Asked for by name from the menu: no "close it anyway?" for each one. What was still
    // connected is named afterwards, with a way to connect again.
    const live = gone.filter((t) => t.alive);
    for (const t of gone) close(t.key, true);
    // Reopen brings back the ones still running on; with no time kept for that, new connections.
    if (live.length)
      sayClosed(
        live.length === 1 ? _("Closed {name}, which was still connected.", { name: titleOf(live[0]) }) : _("Closed {n} tabs that were still connected.", { n: live.length }),
        () => live.forEach((t) => (tabs.includes(t) && t.closed ? reopen(t.key) : openAgain(t))),
      );
    unsaved.forEach((t) => askDiscard(t));
    working.forEach((t) => askStop(t, false));
  }

  // ---- more tabs than the strip shows: it scrolls (the wheel, Ctrl+Tab, Alt+1–9), fades at an end
  // with tabs past it, and All tabs lists every one. Its scrollbar stays hidden: a bar under 34px
  // of tabs would crowd them, so the fade says there's more instead.
  let tabsEl = $state<HTMLElement>();
  /** Whether tabs are hidden past the strip's start and end, in reading order. */
  let tabsOver = $state({ start: false, end: false });
  let allTabs = $state<{ x: number; y: number } | null>(null);
  function measureTabs() {
    const el = tabsEl;
    if (!el) return;
    const at = Math.abs(el.scrollLeft); // 0 down to negative, right to left
    const room = el.scrollWidth - el.clientWidth;
    const over = { start: at > 1, end: at < room - 1 };
    if (over.start !== tabsOver.start || over.end !== tabsOver.end) tabsOver = over;
  }
  // The strip's width and every tab's (titles change as shells run) can bring tabs in or out of view.
  $effect(() => {
    const el = tabsEl;
    void strip.length;
    if (!el) return;
    const ro = new ResizeObserver(measureTabs);
    ro.observe(el);
    for (const c of el.children) ro.observe(c);
    return () => ro.disconnect();
  });
  $effect(() => {
    if (allTabs && !strip.length) allTabs = null;
  });
  /** The arrow over a faded end: the strip glides a page that way (`way`: -1 toward the start, 1
   *  toward the end, in reading order). A page that would carry the tab in use out of view stops
   *  short, with it at the far side (clear of the arrow and fade there), so you see where you were
   *  before leaving it; the next click carries on past it. */
  function stepTabs(way: -1 | 1) {
    const el = tabsEl;
    if (!el) return;
    const rtl = document.documentElement.dir === "rtl";
    let by = Math.max(el.clientWidth - 2 * 55, 55);
    const a = el.querySelector<HTMLElement>(".tab.active");
    if (a) {
      const pad = parseFloat(getComputedStyle(el).scrollPaddingInlineStart) || 0;
      const v = el.getBoundingClientRect();
      const r = a.getBoundingClientRect();
      // Toward the end the tabs move toward the start, so the tab in use may go as far as the
      // start's padding; toward the start, as far as the end's.
      const toLeft = way > 0 !== rtl;
      const room = toLeft ? r.left - (v.left + pad) : v.right - pad - r.right;
      // Already at that side, or past it: a whole page, so the click always moves the strip.
      if (room >= 21) by = Math.min(by, room);
    }
    el.scrollBy({ left: way * (rtl ? -1 : 1) * by, behavior: still() ? "auto" : "smooth" });
  }

  // ---- background tasks: a tab off the strip and the panes, still running, listed under Tasks
  // and brought back into a tab from there (or the palette). One that ends there stays, to be read.
  let showTasks = $state<{ x: number; y: number } | null>(null);
  /** The time, each second while Tasks is open with a closed tab in it: its seconds left count down. */
  let clock = $state(Date.now());
  $effect(() => {
    if (!showTasks || !tasks.some((t) => t.closed)) return;
    clock = Date.now();
    const timer = setInterval(() => (clock = Date.now()), 1000);
    return () => clearInterval(timer);
  });
  function toBackground(key: number) {
    const t = tabs.find((t) => t.key === key);
    if (!t) return;
    const heir = nextTo(key);
    t.background = true; // out of the strip, so out of broadcast (`ticked`)
    unpane(key, heir);
  }

  /** Ctrl+Alt+Del on a remote desktop: this computer keeps the real one (Windows always does). */
  async function ctrlAltDel(id: number) {
    const keys = ["ControlLeft", "AltLeft", "Delete"];
    for (const [code, down] of [...keys.map((k) => [k, true] as const), ...keys.reverse().map((k) => [k, false] as const)]) await invoke("rdp_input", { id, ev: { t: "key", code, down } }).catch(() => {});
  }
  // ---- detached tabs: a terminal in a window of its own (Detached.svelte), its connection kept.
  // Closing that window, its menu's "Reattach", or Tasks here bring it back.
  async function detach(key: number) {
    const t = tabs.find((t) => t.key === key);
    if (!t) return;
    const k = t.session.kind;
    if (!t.id || !detachable(k)) return void (app.status = _("Only terminal, RDP, File transfer and Containers tabs can move to a window of their own."));
    const box = document.querySelector(`.view[data-pane="${panes.indexOf(key)}"]`)?.getBoundingClientRect();
    const scale = app.settings?.ui_scale ?? 1;
    // The new window has a title bar of its own over the view: the view keeps its size.
    const bar = document.querySelector<HTMLElement>(".titlebar")?.offsetHeight ?? 0;
    try {
      await invoke("detach_tab", {
        id: t.id,
        title: titleOf(t),
        state: { id: t.id, title: titleOf(t), zoom: t.zoom ?? 0, session: $state.snapshot(t.session) },
        width: (box?.width ?? 800) * scale,
        height: ((box?.height ?? 500) + bar) * scale,
      });
    } catch (e) {
      return void (app.status = String(e));
    }
    (views[key] ?? desks[key] ?? transfers[key] ?? places[key])?.release();
    const heir = nextTo(key);
    Object.assign(t, { detached: true, attach: t.id });
    unpane(key, heir);
  }

  /** Back from its window into a pane; it brings its font zoom along. */
  function reattach(key: number, zoom?: number) {
    const t = tabs.find((t) => t.key === key);
    if (!t?.detached) return;
    // It joins the workspace in use, like a tab back from Tasks: the strip may keep to that one.
    Object.assign(t, { detached: false, background: false, workspace: app.store.id }, zoom === undefined ? {} : { zoom });
    toPane(key);
  }
  listen<{ id: number; zoom?: number }>("reattach", (e) => {
    const t = tabs.find((t) => t.id === e.payload.id);
    if (t) reattach(t.key, e.payload.zoom);
  });
  // Automation opens a saved layout by name.
  mine<string>("automation-layout", (e) => {
    const l = app.store.layout.find((l) => l.name === e.payload);
    forAssistant = true;
    if (l) openLayout(l);
    forAssistant = false;
  });
  // Automation's detach and attach (src/automation.rs).
  listen<{ tab: number; on: boolean }>("automation-detach", (e) => {
    const t = tabs.find((t) => t.id === e.payload.tab);
    if (t) (e.payload.on ? detach : reattach)(t.key);
  });
  listen<{ tab: number; name: string | null; color: string | null; window: string | null; req?: number }>("automation-tab", async ({ payload: p }) => {
    const t = tabs.find((t) => t.id === p.tab);
    if (!t) return; // another window's
    if (p.name !== null) t.label = p.name.trim() || undefined;
    if (p.color !== null) t.color = p.color || undefined;
    // Asked to move, the assistant waits to hear whether it did (0: it was kept here).
    if (p.req === undefined) return;
    const moved = p.window === getCurrentWebview().label || (await give([t], p.window!));
    invoke("automation_opened", { req: p.req, id: moved ? p.tab : 0 });
  });
  listen<{ tabs: number[]; arrangement: Layout }>("automation-panes", ({ payload: p }) => {
    const keys = p.tabs.flatMap((id) => tabs.find((t) => t.id === id)?.key ?? []);
    if (!keys.length) return; // another window's
    if (broadcasting) toggleBroadcast();
    for (const k of keys) update(k, { background: false });
    setLayout(p.arrangement);
    panes = p.arrangement === "tiles" ? keys : panes.map((_, i) => keys[i] ?? null);
    focus = 0;
    homeward();
    fill();
    tick().then(refocus);
  });
  // A place in a window of its own opened a shell or logs, or details: they open here.
  listen<Session>("containers-open", (e) => void open(e.payload));
  listen<{ title: string; text: string }>("containers-details", ({ payload: p }) => showText(p.title, p.text));
  listen<Session>("containers-place", (e) => openPlace(e.payload));
  listen<{ session: Session; workspace: string }>("containers-pin", ({ payload: p }) => pinContainer(p.session, p.workspace));
  // R on an ended remote desktop in a window of its own.
  listen<number>("detached-reconnect", (e) => {
    const t = tabs.find((t) => t.id === e.payload);
    if (t) reconnect(t.key);
  });
  // Ended there, or closed from its menu.
  listen<number>("detached-close", (e) => {
    const t = tabs.find((t) => t.id === e.payload);
    if (t) close(t.key, true);
  });

  // ---- tabs going to another window, running on (src/wins.rs): one from its menu, or all of them as
  // this window closes ----
  type Given = { tabs: (Omit<Tab, "key" | "closeTimer" | "attach"> & { closeTimer?: undefined })[]; groups: TabGroup[]; hidden: number[]; closing: boolean };

  /** Lets go of these tabs and has window `to` ("": the other one used last) take them; false when
   *  none went. */
  async function give(list: Tab[], to: string, closing = false) {
    // One still starting has no number yet to be found by.
    // (A details tab never gets a number: it is the page's own text.)
    for (let i = 0; i < 40 && list.some((t) => !t.id && t.alive && !coopTab(t) && t.shown === undefined); i++) await new Promise((r) => setTimeout(r, 50));
    // All there are by now: one may have opened, or closed, meanwhile.
    list = closing ? [...tabs] : list.filter((t) => tabs.includes(t));
    // Editor tabs and the tabs their files are read over go together. Unsaved changes wouldn't make
    // the move: they and their tab stay until saved.
    if (!closing) {
      const { go, kept } = together(list, tabs, fileVia);
      if (kept) toast(_("Save {name} first: its changes wouldn't move with it.", { name: titleOf(kept) }));
      list = go;
      if (!list.length) return false;
    }
    const held = list.map((t) => views[t.key] ?? desks[t.key] ?? pages[t.key] ?? transfers[t.key] ?? places[t.key]);
    const web = list.filter((t) => t.id && ["browser", "kvm"].includes(t.session.kind.type)).map((t) => t.id);
    const given: Given = {
      tabs: list.map((t) => {
        const { key: _key, closeTimer: _timer, attach: _attach, ...rest } = $state.snapshot(t) as Tab;
        return { ...rest, group: closing ? rest.group : undefined };
      }),
      groups: closing ? $state.snapshot(groups) : [],
      hidden: closing ? [...hidden] : [],
      closing,
    };
    for (const v of held) v?.release();
    try {
      await invoke("tabs_give", { to, tabs: given, web, close: closing });
    } catch (e) {
      for (const v of held) v?.release(false);
      app.status = String(e);
      return false;
    }
    for (const t of list) clearTimeout(t.closeTimer);
    const gone = new Set(list.map((t) => t.key));
    tabs = tabs.filter((t) => !gone.has(t.key));
    for (const key of gone) unpane(key);
    return true;
  }
  mine<{ to: string }>("give-tabs", ({ payload }) => {
    if (broadcasting) toggleBroadcast();
    give(tabs, payload.to, true);
  });
  const takes = mine<Given>("take-tabs", ({ payload: p }) => {
    groups.push(...p.groups.filter((g) => !groups.some((x) => x.id === g.id)));
    for (const id of p.hidden) hidden.add(id);
    let last = 0;
    for (const s of p.tabs) {
      const key = (last = nextKey++);
      tabs.push({ ...s, key, attach: s.id || undefined });
      // Closed there a moment ago: it has the rest of its time here to be reopened.
      if (s.closed) tabs[tabs.length - 1].closeTimer = setTimeout(() => close(key, true, true), Math.max(0, s.closed - Date.now()));
    }
    regroup();
    if (!p.closing) return show(last);
    fill();
    tick().then(refocus);
    if (p.tabs.some((t) => !t.closed)) toast(_("The tabs of the window you closed are here."));
  });

  // ---- saved layouts: sessions opened together in a pane arrangement, one click (the tab bar's
  // Layouts menu, or the palette). Stored with the workspace's sessions.
  let layoutsMenu = $state<{ x: number; y: number } | null>(null);
  /** The profile this window belongs to and the others (Settings › Profiles); the title bar has them once there are two. */
  let profilesMenu = $state<{ x: number; y: number } | null>(null);
  const profile = $derived(profiles.list.length > 1 ? profiles.list.find((p) => p.id === profiles.current) : undefined);
  /** The name a layout is being saved under, while asking for it. */
  let naming = $state<string | null>(null);
  /** The tabs on screen, in tab-strip order: what a layout saves. */
  const onScreen = $derived(strip.filter((t) => panes.includes(t.key) && !coopTab(t)));

  /** What `at` says of a layout's tab that was in no pane (src/config.rs `OFF_SCREEN`). */
  const OFF_SCREEN = 255;
  /** What a layout saves: the tabs on screen, and every tab of the groups in the strip. */
  // (A details tab is no session to open again: its text has no file, so a layout leaves it out.)
  const laidOut = $derived(strip.filter((t) => (panes.includes(t.key) || t.group) && !coopTab(t) && t.shown === undefined));

  /** Saves the tabs on screen and the tab groups: their sessions in strip order, the pane each is
   *  in, their names, colours and groups, and the panes' sizes. */
  function saveLayout(name: string) {
    name = name.trim();
    if (!name || !onScreen.length) return;
    const l: SavedLayout = {
      name,
      arrangement: layout,
      pane: laidOut.map((t) => $state.snapshot(t.session)),
      at: laidOut.map((t) => (panes.includes(t.key) ? panes.indexOf(t.key) : OFF_SCREEN)),
      label: laidOut.map((t) => t.label ?? ""),
      color: laidOut.map((t) => t.color ?? ""),
      zoom: laidOut.map((t) => t.zoom ?? 0),
      in: laidOut.map((t) => t.group ?? ""),
      groups: $state.snapshot(groups.filter((g) => laidOut.some((t) => t.group === g.id))),
      ...(layout === "dynamic" ? { split: tree } : { sizes: $state.snapshot(current) }),
    };
    const at = app.store.layout.findIndex((x) => x.name === name);
    if (at >= 0) app.store.layout[at] = l;
    else app.store.layout.push(l);
    saveStore();
    naming = null;
    app.status = _("Layout {name} saved: {n} sessions.", { name, n: l.pane.length });
  }

  /** Opens each session in the pane it was in, in the layout's arrangement, its tab named as it
   *  was and the panes sized as they were; tabs already open stay open, out of the panes. A session
   *  saved since takes the place of the layout's copy. */
  function openLayout(l: SavedLayout) {
    layoutsMenu = null;
    setLayout(l.arrangement as Layout);
    if (layout === "dynamic") {
      // Without how it was split (it couldn't be read), the panes it had, tiled.
      tree = l.split ? Tree.read(l.split) : Tree.fromRows(even(tileRows(Math.max(1, l.at?.filter((a) => a !== OFF_SCREEN).length ?? l.pane.length))));
      panes = Array(Tree.leaves(tree)).fill(null);
    } else panes = layout === "tiles" ? [] : panes.map(() => null);
    focus = 0;
    // New groups each time: the layout may be open already.
    const made = new Map((l.groups ?? []).map((g) => [g.id, { ...$state.snapshot(g), id: crypto.randomUUID() as string }]));
    groups.push(...made.values());
    const keys = l.pane.map((s, i) => {
      const key = open(app.store.session.find((x) => sessionKey(x) === sessionKey(s)) ?? s);
      const t = tabs.find((t) => t.key === key);
      if (t) Object.assign(t, { label: l.label?.[i] || undefined, color: l.color?.[i] || undefined, zoom: l.zoom?.[i] || undefined, group: made.get(l.in?.[i] ?? "")?.id });
      return key;
    });
    regroup();
    // Each back in its own pane (open() filled them one after another); tiles have no places.
    const at = l.at;
    if (layout !== "tiles" && at?.length === keys.length) {
      panes = panes.map(() => null);
      keys.forEach((k, i) => k !== undefined && at[i] < panes.length && (panes[at[i]] = k));
      focus = Math.max(0, panes.findIndex((p) => p !== null));
    } else if (layout === "tiles" && at?.length === keys.length) {
      const tiled = keys.filter((k, i): k is number => k !== undefined && at[i] !== OFF_SCREEN);
      if (tiled.length) [panes, focus] = [tiled, 0];
    }
    // A pane whose session didn't open goes.
    if (layout === "dynamic") dropEmpty();
    // The saved sizes, if they fit this arrangement's shape.
    const s = l.sizes;
    if (s && s.rows.length === shape.length && s.cols.every((c, r) => c.length === shape[r])) sizes[shape.join()] = s;
  }

  /** Deletes a saved layout at once (one click on its bin), with Undo for a while, as a session's delete. */
  function deleteLayout(name: string) {
    const at = app.store.layout.findIndex((l) => l.name === name);
    if (at < 0) return;
    const [gone] = app.store.layout.splice(at, 1);
    saveStore();
    toast(_("Deleted {name}.", { name }), {
      label: _("Undo"),
      run: () => {
        app.store.layout.splice(Math.min(at, app.store.layout.length), 0, gone);
        saveStore();
      },
    });
  }

  // ---- workspaces: each with its own sessions, logins and tunnels (Settings > Workspaces) ----
  /** The title bar's workspace picker (WorkspacePicker.svelte), hung under the field, as wide as it. */
  let workspaceMenu = $state<{ x: number; y: number; w: number } | null>(null);
  /** Opens the picker under the field the chevron `e` came from; a second click closes it. */
  function toggleWorkspaces(e: MouseEvent) {
    e.stopPropagation();
    if (workspaceMenu) return void (workspaceMenu = null);
    const r = (e.currentTarget as HTMLElement).parentElement!.getBoundingClientRect();
    workspaceMenu = { x: document.documentElement.dir === "rtl" ? r.right : r.left, y: r.bottom + 3, w: r.width };
  }
  /** Opens a menu under the title bar's button `e` came from, from its leading edge (right to
   *  left a menu at x opens leftwards, app.css); a second click closes it. */
  const under = (e: MouseEvent, was: { x: number; y: number } | null) => {
    e.stopPropagation();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return was ? null : { x: document.documentElement.dir === "rtl" ? r.right : r.left, y: r.bottom + 3 };
  };

  // ---- dragging: a tab along the strip (its place) or onto a pane, a pane's status bar onto
  // another pane. Pointer events, not the page's drag and drop: the window takes dropped files for
  // the file panel (Files.svelte), and with that on the webview never delivers a drop.
  /** The tab being dragged; the pane under it, or the place in the strip it would go. */
  let dragging = $state<number | null>(null);
  let dropOn = $state<number | null>(null);
  let dropAt = $state<number | null>(null);
  /** The tab, or the group's header, the dragged tab would be grouped with; where the hint hangs. */
  let dropInto = $state<{ tab?: number; group?: string; x: number; y: number } | null>(null);
  /** The group being dragged by its header. */
  let draggingGroup = $state<string | null>(null);
  /** Over the strip's empty end: the tab goes last, and out of its group. */
  let dropFree = false;
  /** A drag just ended: the click it ends with isn't a click on the tab. */
  let dragged = false;

  /** Watches a press on a tab (`fromStrip`) or a status bar: once it moves, it's a drag. */
  function dragStart(e: PointerEvent, key: number | string, fromStrip: boolean) {
    /** A group's header is dragged by its id: it moves along the strip, with its tabs. */
    const header = typeof key === "string";
    if (e.button !== 0 || (e.target as HTMLElement).closest("input, .close")) return;
    const el = e.currentTarget as HTMLElement;
    const [x0, y0] = [e.clientX, e.clientY];
    dragged = false;
    const move = (m: PointerEvent) => {
      if (dragging === null && draggingGroup === null) {
        if (Math.hypot(m.clientX - x0, m.clientY - y0) < 6) return;
        // Held from here on, even over a website's view in another pane.
        el.setPointerCapture(m.pointerId);
        if (header) draggingGroup = key;
        else dragging = key;
        dragged = true;
      }
      const under = document.elementFromPoint(m.clientX, m.clientY);
      const pane = header ? null : under?.closest<HTMLElement>(".drop");
      dropOn = pane ? Number(pane.dataset.pane) : null;
      const row = fromStrip ? under?.closest(".tabs") : null;
      [dropInto, dropAt, dropFree] = [null, null, false];
      if (!row) return;
      // A tab's middle, or a group's header, groups the two; a tab's ends are the place before or
      // after it. Past the last one is the end.
      const el2 = under?.closest<HTMLElement>("[data-tab], [data-group]");
      const rtl = document.documentElement.dir === "rtl";
      if (!el2) return void ([dropAt, dropFree] = [strip.length, true]);
      const r = el2.getBoundingClientRect();
      const hint = { x: r.left + r.width / 2, y: r.bottom };
      const g = el2.dataset.group;
      if (g) {
        if (!header && strip.find((t) => t.key === key)?.group !== g) dropInto = { group: g, ...hint };
        else if (header && g !== key) dropAt = strip.findIndex((t) => t.group === g);
        return;
      }
      const at = strip.findIndex((t) => t.key === Number(el2.dataset.tab));
      const part = rtl ? dropPart(-m.clientX, -r.right, -r.left) : dropPart(m.clientX, r.left, r.right);
      if (strip[at].key === key) return;
      const mine = header ? undefined : strip.find((t) => t.key === key)?.group;
      // Within its own group a tab only changes places, and so does a whole group.
      if (!header && part === "into" && !(mine && strip[at].group === mine)) dropInto = { tab: strip[at].key, ...hint };
      else dropAt = part === "before" || (part === "into" && (m.clientX < hint.x) !== rtl) ? at : at + 1;
    };
    const end = (u: PointerEvent) => {
      removeEventListener("pointermove", move);
      removeEventListener("pointerup", end);
      removeEventListener("pointercancel", end);
      if (dragging !== null && u.type === "pointerup") {
        if (dropInto) joinTo(dragging, dropInto);
        else if (dropAt !== null) reorder(dragging, dropAt, dropFree);
        else if (dropOn !== null) drop(dragging, dropOn);
      }
      if (draggingGroup !== null && u.type === "pointerup" && dropAt !== null) moveGroup(draggingGroup, dropAt);
      [dragging, draggingGroup, dropOn, dropAt, dropInto] = [null, null, null, null, null];
      // The click comes right after the release, if at all.
      setTimeout(() => (dragged = false));
    };
    addEventListener("pointermove", move);
    addEventListener("pointerup", end);
    addEventListener("pointercancel", end);
  }

  /** The tab takes the pane; shown in another one, it swaps places with what was there. */
  function drop(key: number, pane: number) {
    // Nothing takes the pinned tab's place; dragged itself, it's pinned where it's put.
    if (pin?.key === key) pin.at = pane;
    else if (pinned(pane)) return void toast(_("That pane has the pinned tab."));
    const from = panes.indexOf(key);
    if (from >= 0) panes[from] = panes[pane];
    panes[pane] = key;
    focus = pane;
    tick().then(refocus);
  }

  /** Moves a tab to place `at` in the strip (counted before it moves): before the tab there. */
  function reorder(key: number, at: number, free = false) {
    const t = tabs.find((t) => t.key === key)!;
    const into = free ? undefined : groupAt(strip, key, at);
    const before = strip[at];
    if (before !== t) {
      tabs.splice(tabs.indexOf(t), 1);
      tabs.splice(before ? tabs.indexOf(before) : tabs.length, 0, t);
    }
    t.group = into;
    regroup();
    tick().then(refocus);
  }

  /** Drops a tab on another, or on a group's header: it joins that one's group, or the two make one. */
  function joinTo(key: number, on: { tab?: number; group?: string }) {
    const t = strip.find((t) => t.key === on.tab);
    const g = groups.find((g) => g.id === (on.group ?? t?.group));
    if (g) setGroup(key, g);
    else if (t) {
      // Beside the tab it was dropped on, which keeps its place.
      const d = tabs.find((t) => t.key === key)!;
      tabs.splice(tabs.indexOf(d), 1);
      tabs.splice(tabs.indexOf(t) + 1, 0, d);
      group([key, t.key]);
    }
    tick().then(refocus);
  }

  /** Moves a group, its tabs with it, to before `strip[at]`, or before the group that one is in. */
  function moveGroup(id: string, at: number) {
    let before: Tab | undefined = strip[at];
    if (before?.group === id) return;
    // Inside another group there is no place for it: past that one when it was dropped after its first tab.
    const g = before?.group;
    if (g && strip[at - 1]?.group === g) before = strip.slice(at).find((t) => t.group !== g);
    const moved = tabs.filter((t) => t.group === id);
    const rest = tabs.filter((t) => t.group !== id);
    rest.splice(before ? rest.indexOf(before) : rest.length, 0, ...moved);
    tabs = rest;
    tick().then(refocus);
  }

  // ---- renaming and colouring tabs: the strip's right-click menu, or a double-click ----
  let renaming = $state<number | null>(null);
  /** Takes the new name; empty goes back to the title the tab had. */
  function rename(t: Tab, name: string) {
    if (renaming !== t.key) return;
    t.label = name.trim() || undefined;
    renaming = null;
    tick().then(refocus);
  }
  /** A tab is called what you called it (renamed, or its session's name), so two shells or two
   *  servers never look alike; the title the shell or page sets is only the fallback. */
  const titleOf = (t: Tab) => t.label || t.session.name || t.title;
  /** Tooltip: the name, its folder, then the shell's or page's own title when it says more. */
  const tipOf = (t: Tab) => [titleOf(t), t.session.folder, t.title && t.title !== titleOf(t) ? t.title : ""].filter(Boolean).join("\n");

  // ---- the tray menu (src/tray.rs): every open tab, background ones marked, each with its icon ----
  mine<number>("tray-show", (e) => show(e.payload));
  /** A session's icon as a small PNG, as the tray menu takes it; drawn once per icon and colour. */
  const trayIcons = new Map<string, Promise<string>>();
  function trayIcon(icon: string, color: string): Promise<string> {
    const c = color.startsWith("var(") ? getComputedStyle(document.documentElement).getPropertyValue(color.slice(4, -1)).trim() : color;
    const k = `${icon}|${c}`;
    if (!trayIcons.has(k))
      trayIcons.set(
        k,
        (async () => {
          const img = new Image();
          img.src = icon.startsWith("data:") ? icon : "data:image/svg+xml;charset=utf-8," + encodeURIComponent(iconFile(sessionIcon(icon), c || "#8a96a3", 32));
          await img.decode();
          const canvas = document.createElement("canvas");
          canvas.width = canvas.height = 32;
          canvas.getContext("2d")!.drawImage(img, 0, 0, 32, 32);
          return canvas.toDataURL("image/png");
        })().catch(() => ""),
      );
    return trayIcons.get(k)!;
  }
  let trayTimer = 0;
  $effect(() => {
    // The icons are drawn only for a tray that shows; the list goes either way (automation's too, src/wins.rs).
    const shows = !!app.settings?.keep_running;
    const list = tabs.map((t) => ({ key: t.key, id: t.id, name: titleOf(t), label: t.label, background: !!t.background, look: lookOf(t.session) }));
    const labels = { open: _("Open"), window: _("New window"), tasks: _("Tasks"), none: _("No tasks"), background: _("background"), exit: _("Exit") };
    clearTimeout(trayTimer);
    trayTimer = setTimeout(async () => {
      // the icon in its kind's colour, as in the tab strip
      const tasks = await Promise.all(list.map(async ({ look, ...t }) => ({ ...t, icon: shows ? await trayIcon(look.icon, look.color) : "" })));
      invoke("tray_tasks", { tasks, labels }).catch(failed);
    }, 400);
  });

  /** The tab strip's right-click menu. */
  let tabMenu = $state<{ x: number; y: number; key: number } | null>(null);

  /** A tab's session opened again; a details tab brings its text, which is all there is of it. */
  function openAgain(t: Tab) {
    const key = open(t.session);
    if (key !== undefined && t.shown !== undefined) update(key, { shown: t.shown });
    return key;
  }

  /** The same session in a tab of its own, in the same group. */
  function duplicate(t: Tab) {
    const key = openAgain(t);
    const g = groupOf(t);
    if (g && key !== undefined) setGroup(key, g);
  }

  /** A text to read in a read-only editor tab that has no file (a container's details). */
  function showText(title: string, text: string) {
    const key = open({ ...newSession("file", "", title), kind: { type: "file", path: "" } });
    if (key !== undefined) update(key, { shown: text });
  }

  /** "Pin as a session" in a place's menu: `s` is saved (in the folder of the place's own session) and the person is told
   *  where it went, with a way to it. */
  function pinContainer(s: Session, workspace: string) {
    if (workspace !== app.store.id) return void toast(_("Another workspace is in use now. Switch back to save this session."));
    // (A window of its own for the place doesn't know the sessions: the name is settled here.)
    const saved = { ...s, id: newId(), name: freeName(s.name, s.folder, $state.snapshot(app.store.session), copyName) };
    app.store.session.push(saved);
    saveStore();
    // The row pulses where it is, or the sessions' button counts it and says so; with the sidebar open it also says it.
    added(app.store.session[app.store.session.length - 1], false);
    if (showSidebar && !app.settings?.sidebar_collapsed) toast(_("{name} is saved in your sessions.", { name: saved.name }), { label: _("Show"), run: () => pulseRows([sessionId(saved)]) });
  }

  /** The end of a pinned container's tab (its O key): the place it matches, which is the saved place of that engine,
   *  server, context and program, else one made from the pin's own fields. It opens beside the tab. */
  function openPlace(pin: Session, from?: Tab) {
    const k = pin.kind;
    if (k.type !== "containers" || !k.pin) return;
    const server = k.on ? sshSessions(app.store.session).find((o) => o.id === k.on)?.label : "";
    const engine = ENGINES.find(([e]) => e === k.engine)?.[1] ?? "";
    const place = placeFor($state.snapshot(pin), $state.snapshot(app.store.session), server ? _("{engine} on {server}", { engine, server }) : engine);
    if (from) openBeside(place, from);
    else open(place);
  }

  /** A tab opened from another's list (a container's shell): in the same group as it, beside it in the strip. */
  function openBeside(s: Session, from: Tab) {
    const key = open(s);
    const g = groupOf(from);
    if (g && key !== undefined) setGroup(key, g);
    // Right after it in the strip (a group's end is already there).
    const [t, at] = [tabs.find((t) => t.key === key), tabs.indexOf(from)];
    // (The place may be gone by now: the tab stays where it opened.)
    if (t && !g && at >= 0) {
      tabs.splice(tabs.indexOf(t), 1);
      tabs.splice(tabs.indexOf(from) + 1, 0, t);
    }
  }

  /** The number a tab had before it was connected again, by its new key, until it has another (`started`). */
  const renumbered = new Map<number, number>();
  /** Connect again: a new key remounts the tab's view, which drops the old connection. */
  function reconnect(key: number, force = false) {
    const t = tabs.find((t) => t.key === key);
    if (!t) return;
    // An editor tab would read its file again, over what was typed.
    if (t.unsaved) return askDiscard(t, true);
    // Transfers in a File transfer tab end with its connection.
    if (!force && t.working) return askStop(t, true);
    // In a window of its own there is no view here to drop the old connection: this does, the
    // window goes with it, and the tab comes back into a pane.
    if (t.detached) {
      invoke("close_tab", { id: t.id });
      reattach(key);
    }
    const k = nextKey++;
    const old = t.id || renumbered.get(key);
    if (old) renumbered.set(k, old);
    renumbered.delete(key);
    panes = panes.map((p) => (p === key ? k : p));
    if (pin?.key === key) pin.key = k;
    // Closing the old tab stops sharing it, so `started` shares the new one.
    const share = t.share || sharesAgain(app.coop.ring, app.coop.shared, t.id);
    Object.assign(t, { key: k, share, id: 0, alive: true, title: t.session.name, attach: undefined, assistant: false, working: 0, over: "" });
  }

  /** Shells, agents and SSH sessions open their folder in VS Code; an SSH session's on its host. */
  const inCode = (k: Session["kind"]) => k.type === "ssh" || k.type === "shell" || k.type === "agent";
  function openInCode(t: Tab) {
    invoke("open_in_code", { id: t.id, cwd: t.cwd ?? "" })
      .then(() => toast(_("Opening in VS Code…")))
      .catch(failed);
  }

  /** Show the next (or previous) tab after the focused one. */
  function cycle(by: number) {
    // Past folded groups, unless there is nothing else.
    const list = seen.length ? seen : strip;
    if (!list.length) return;
    const i = list.findIndex((t) => t.key === panes[focus]);
    show(list[(i + by + list.length) % list.length].key);
  }

  const update = (key: number, patch: Partial<Tab>) => {
    const t = tabs.find((t) => t.key === key);
    if (t) Object.assign(t, patch);
  };

  /** Panes per row, top to bottom. */
  const shape = $derived(layout === "tiles" || layout === "dynamic" ? tileRows(panes.length) : Array<number>(GRID[layout][1]).fill(GRID[layout][0]));
  /** Pane sizes dragged by hand, per shape (2 side by side, 2 × 2…); even until then. */
  let sizes = $state<Record<string, Sizes>>({});
  const current = $derived(sizes[shape.join()] ?? even(shape));

  /** Pane rectangle in percent: [left, top, width, height]. */
  const dynamic = $derived(Tree.rects(tree));
  const rect = (pane: number) => (layout === "dynamic" ? (dynamic[pane] ?? [0, 0, 100, 100]) : cell(shape, current, pane));

  /** Drags the line before row `row` (`col` -1) or before pane `col` of row `row`. */
  function resize(e: PointerEvent, row: number, col: number) {
    const [key, start] = [shape.join(), $state.snapshot(current)];
    drag(e, (x, y) => {
      const s = structuredClone(start);
      if (col < 0) s.rows = nudge(s.rows, row, y);
      else s.cols[row] = nudge(s.cols[row], col, x);
      sizes[key] = s;
    });
  }
  /** Drags a line of the dynamic layout. */
  function dragLine(e: PointerEvent, l: Tree.Line) {
    drag(e, (x, y) => (tree = Tree.put(tree, l.path, l.at + (100 * (l.down ? y : x)) / l.room[l.down ? 3 : 2])));
  }
  /** Follows the pointer from a press on a line until it's let go: `moved` gets how far it is from
   *  there, as fractions of the panes' area. */
  function drag(e: PointerEvent, moved: (x: number, y: number) => void) {
    const handle = e.currentTarget as HTMLElement;
    const area = handle.parentElement!.getBoundingClientRect();
    handle.setPointerCapture(e.pointerId);
    sizing = true;
    const move = (m: PointerEvent) => {
      if (!m.buttons) return end();
      moved((m.clientX - e.clientX) / area.width, (m.clientY - e.clientY) / area.height);
    };
    const end = () => {
      sizing = false;
      removeEventListener("pointermove", move);
      removeEventListener("pointerup", end);
      removeEventListener("pointercancel", end);
    };
    addEventListener("pointermove", move);
    addEventListener("pointerup", end);
    addEventListener("pointercancel", end);
  }
  // The focused pane's tab stays in view in the strip (it scrolls when the tabs don't fit), also
  // after its name grows or the strip narrows: the observer says each size once as it starts.
  $effect(() => {
    void panes[focus];
    let ro: ResizeObserver | undefined;
    let gone = false;
    tick().then(() => {
      const a = tabsEl?.querySelector(".tab.active");
      if (gone || !a) return;
      // Gliding, so with tabs of one name you still see which way the strip went.
      ro = new ResizeObserver(() => a.scrollIntoView({ block: "nearest", inline: "nearest", behavior: still() ? "auto" : "smooth" }));
      ro.observe(a);
      ro.observe(tabsEl!);
    });
    return () => ((gone = true), ro?.disconnect());
  });
  /** A view says it has the keyboard: its pane is the focused one. A hidden view (pane -1: a website's
   *  page can still report focus) takes nothing. */
  const take = (pane: number) => pane >= 0 && (focus = pane);

  /** The style of the focused pane's ring (Settings › Appearance; broadcast has a choice of its own),
   *  and whether it has one: a pane alone needs none. */
  const ring = $derived((broadcasting ? app.settings?.broadcast_focus : app.settings?.focus_outline) ?? "static");
  const ringed = $derived(panes.length > 1 && ring !== "off");
  const place = (pane: number) => {
    const [l, t, w, h] = rect(pane);
    // Half the panels' gap on every side (`--half`, `.panes`): a whole one between two panes.
    // Panes that meet lap over the next one by their line (`--seam`), so there is one, not two.
    const lap = (end: number) => (end < 99.9 ? " + var(--seam)" : "");
    return `left: calc(${l}% + var(--half)); top: calc(${t}% + var(--half)); width: calc(${w}% - 2 * var(--half)${lap(l + w)}); height: calc(${h}% - 2 * var(--half)${lap(t + h)})`;
  };

  // ---- dialogs ----
  const createSession = () => (editor = { session: newSession(), index: null });
  const localShell = () => open(newSession("shell", "", "local"));

  /** When a key last went into a terminal, a desktop or another pane. */
  let typedAt = 0;
  addEventListener("keydown", (e) => void ((e.target as Element).closest?.(".view") && (typedAt = Date.now())), true);
  /** A question of the backend's can come up on its own (a tunnel reconnecting to a changed key)
   *  under someone's typing: it waits as an assistant's does (unasked.ts). One with a field is
   *  mostly typed into at once, so it waits only when a pane was being typed into. */
  function hush(field: boolean) {
    if (field && Date.now() - typedAt > 1000) return;
    const keys = calm(field ? () => true : questionKey);
    addEventListener("keydown", keys.key, true);
    return () => (keys.stop(), removeEventListener("keydown", keys.key, true));
  }

  function answer(ok: boolean) {
    const p = prompts.shift()!;
    invoke("prompt_reply", { id: p.id, answer: ok ? [p.answer, p.remember] : null });
  }

  /** Give the keyboard back to the focused pane's terminal or remote desktop (an empty pane
   *  passes it to the first one showing a tab). */
  function refocus() {
    if (panes[focus] == null) focus = Math.max(0, panes.findIndex((p) => p !== null));
    // Once a dialog that just closed is gone: while one is up, the terminal hands keys to it.
    tick().then(() => document.querySelector<HTMLElement>(`.view[data-pane="${focus}"] :is(.sink, [tabindex])`)?.focus());
  }

  /** The focused tab, if it's a terminal that's up: snippets run there. */
  const snippetTarget = $derived(activeTab?.id && activeTab.alive && broadcasts(activeTab.session.kind) ? activeTab : undefined);

  /** Types a snippet into the focused terminal (broadcast passes it on); asks for its
   *  placeholders' values first. */
  function runSnippet(snippet: Snippet, values?: Record<string, string>) {
    const t = snippetTarget;
    if (!t)
      return void (app.status =
        activeTab && !activeTab.alive ? _("This tab's session has stopped: press R in it to start it again.") : _("Focus a terminal tab to run a snippet in it."));
    const names = placeholders(snippet.text);
    if (names.length && !values) return void (asking = { snippet, values: Object.fromEntries(names.map((n) => [n, ""])) });
    [showSnippets, asking] = [false, null];
    invoke("term_text", { id: t.id, text: fillIn(snippet.text, values ?? {}) + (snippet.run ? "\n" : "") });
    tick().then(refocus);
  }

  // ---- every field: control characters never get in, numbers stay in range ----
  // (The backend cleans what it stores too: src/clean.rs.)

  /** Runs before the field's own handlers, so bindings only ever see the cleaned text. */
  function cleanInput(e: Event) {
    const el = e.target;
    const multiline = el instanceof HTMLTextAreaElement;
    // The terminal's input sink carries keystrokes, not field text.
    if (!(el instanceof HTMLInputElement || multiline) || el.classList.contains("sink")) return;
    if (el instanceof HTMLInputElement && !["text", "password", "search", "url", "email"].includes(el.type)) return;
    const bad = multiline ? /[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g : /[\u0000-\u001f\u007f-\u009f]/g;
    const clean = el.value.replace(bad, "");
    if (clean !== el.value) {
      const at = Math.max(0, (el.selectionStart ?? clean.length) - (el.value.length - clean.length));
      el.value = clean;
      el.setSelectionRange(at, at);
    }
  }

  /** Number fields snap into their min and max once left (empty stays empty: some mean "default"). */
  function clampNumber(e: Event) {
    const el = e.target;
    if (!(el instanceof HTMLInputElement) || el.type !== "number" || el.value === "") return;
    const min = el.min === "" ? -Infinity : +el.min;
    const max = el.max === "" ? Infinity : +el.max;
    const v = el.valueAsNumber;
    const fixed = Number.isNaN(v) ? (Number.isFinite(min) ? min : 0) : Math.min(max, Math.max(min, v));
    if (fixed !== v) {
      el.value = String(fixed);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }
  }

  // ---- keyboard shortcuts and the command palette (actions.ts) ----
  const keymap = $derived(bindings(app.settings?.shortcuts ?? {}));

  const DIALOGS = new Set(["palette", "settings", "snippets", "tunnels", "credentials", "coop", "send-files", "receive-files"]);

  // A website with the keyboard hands xtermium's shortcuts back (src/web.rs, Windows).
  $effect(() => void (app.settings && invoke("web_shortcuts", { chords: [...keymap.keys()] })));
  mine<string>("web-key", ({ payload }) => {
    const id = keymap.get(payload);
    if (id && !document.querySelector(DIALOG)) run(id);
  });

  /** Runs before the terminal sees the key, so a bound chord never reaches it. */
  function keydown(e: KeyboardEvent) {
    if (!ready || app.locked !== null || lock.locked || (e.target as HTMLElement).closest?.("[data-record]")) return;
    const id = keymap.get(chord(e));
    if (!id) return quickKey(e);
    // In a text field (not the terminal's), arrows and the like edit the text: Ctrl+Shift+← there
    // selects a word rather than swapping panes.
    const field = e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement;
    if (field && !(e.target as HTMLElement).classList.contains("sink") && /^(Arrow|Home$|End$|Page)/.test(e.key)) return;
    // A dialog is open: only the shortcuts that open or close dialogs act, not ones that would
    // close or change tabs behind it.
    if (document.querySelector(DIALOG) && !DIALOGS.has(id)) return;
    // No pane that way: the keys stay the terminal's (Alt+arrows move by word in some shells).
    if ((DIRECTIONS[id] ?? MOVES[id]) && toward(DIRECTIONS[id] ?? MOVES[id]) < 0) return;
    // No pane that way to share an edge with: the keys stay the terminal's.
    if (EDGES[id] && !edgeMove(EDGES[id])) return;
    e.preventDefault();
    e.stopPropagation();
    run(id);
  }

  /** The tabs broadcast can reach: terminals, remote desktops and BMC consoles in the strip. */
  const reachable = $derived(strip.filter((t) => joinsBroadcast(t.session.kind)));
  /** Broadcast needs two or more of them. */
  const canBroadcast = $derived(reachable.length >= 2);
  /** The tabs broadcast types into: the ticked ones, whatever their kind, and no other. */
  const ticked = $derived(broadcasting ? reachable.filter((t) => t.broadcast) : []);
  /** Broadcast is on over the tiles: the panes are the ticked tabs, one each. */
  const tiling = $derived(broadcasting && layout === "tiles");
  // The backend types into exactly these: the whole list each time it changes (a tab's id is new
  // after a reconnect, and 0 until it's up).
  const tickedIds = $derived(ticked.map((t) => t.id).filter(Boolean).join());
  $effect(() => {
    invoke("set_broadcast", { ids: tickedIds ? tickedIds.split(",").map(Number) : [] });
  });
  // Ticking a tab shows its pane and unticking hides it, in the order they were ticked.
  const tickedKeys = $derived(ticked.map((t) => t.key).join());
  $effect(() => {
    if (!tiling) return;
    const keys = tickedKeys ? tickedKeys.split(",").map(Number) : [];
    untrack(() => {
      const was = panes[focus];
      panes = follow(panes, keys);
      focus = Math.max(0, panes.indexOf(was));
    });
  });
  // With fewer than two tabs left to type into, there is nothing to broadcast: it turns off.
  $effect(() => {
    if (broadcasting && !canBroadcast) untrack(toggleBroadcast);
  });
  /** Ticked tabs of more than one kind: terminals, remote desktops and consoles take keys differently. */
  const mixed = $derived(new Set(ticked.map((t) => (broadcasts(t.session.kind) ? "term" : t.session.kind.type === "kvm" ? "kvm" : "desktop"))).size > 1);
  $effect(() => {
    if (!broadcasting || !mixed) return;
    const said = (app.status = _(
      "Broadcast is typing into different kinds of tabs. Terminals, remote desktops and BMC consoles handle keys differently, so some keys may come out wrong. What you type in a BMC console isn't sent to the others.",
    ));
    // It goes once that's no longer so.
    return () => app.status === said && (app.status = "");
  });
  /** Tabs in the panes that have files to show (SFTP for SSH and VNC, the host's shares for RDP),
   *  in pane order. */
  const withFiles = $derived(
    panes
      .map((k) => tabs.find((t) => t.key === k))
      .filter((t): t is Tab => !!t?.id && t.alive && ["ssh", "rdp", "vnc"].includes(t.session.kind.type)),
  );
  /** File panels open at once, whatever the sessions (split panes, broadcast's tiles). */
  const MAX_FILES = 3;
  /** One file panel each, at most `MAX_FILES`: the focused pane's always among them, then the
   *  first others, shown in pane order. */
  /** A tab whose panel was picked by hand (the chips under the panels): shown as long as it's on screen. */
  let pickedFiles = $state<number | null>(null);
  const fileTabs = $derived.by(() => {
    const first = [panes[focus], pickedFiles].map((k) => withFiles.find((t) => t.key === k)).filter((t): t is Tab => !!t);
    const keep = first.concat(withFiles.filter((t) => !first.includes(t))).slice(0, MAX_FILES);
    return withFiles.filter((t) => keep.includes(t));
  });
  /** Files dropped or pasted on a VNC desktop: its file panel opens and uploads them over SFTP. */
  /** By the tab's key. */
  let brought = $state<Record<number, string[]>>({});
  function bringFiles(t: Tab, paths: string[]) {
    if (t.session.files === "off") return void (app.status = _("File transfer is off for this session: its settings turn it back on."));
    // More of them while the panel still signs in: they go together.
    brought[t.key] = [...new Set([...(brought[t.key] ?? []), ...paths])];
    [showFiles, pickedFiles] = [true, t.key];
  }
  /** The focused tab when it's an AI agent's: the panel shows its tool's past conversations instead of files. */
  const historyTab = $derived(activeTab?.session.kind.type === "agent" && activeTab.id && activeTab.alive ? activeTab : null);
  const canFiles = $derived(fileTabs.length > 0 || !!historyTab);
  /** A text tab is open (a terminal, not a desktop or a page): snippets are for those. */
  const hasText = $derived(strip.some((t) => broadcasts(t.session.kind)));

  /** The layout to go back to when broadcast stops tiling every tab. */
  let untiled: Layout = "single";
  /** The dynamic layout as it was then. */
  let unsplit: { tree: Tree.Split; panes: (number | null)[] } = { tree: null, panes: [] };

  /** Broadcast shows the tabs it types into at once, each in a pane of its own: the ticked ones. */
  function toggleBroadcast() {
    if (!broadcasting && !canBroadcast) return void (broadcastAlone = true); // from the keyboard: say why nothing happened
    broadcasting = !broadcasting;
    if (broadcasting) {
      guideDone("broadcast");
      untiled = layout;
      unsplit = { tree, panes: [...panes] };
      // The panes are the ticked tabs, in the strip's order to begin with; the effect above
      // keeps them so. Set in one go: a tab left without a pane for a moment would put its
      // terminal to sleep.
      const was = panes[focus];
      layout = "tiles";
      panes = follow([], ticked.map((t) => t.key));
      focus = Math.max(0, panes.indexOf(was));
    } else if (layout === "tiles") {
      // Back to the layout it started from; one that was tiled before shows every tab again.
      if (untiled === "tiles") panes = strip.length ? strip.map((t) => t.key) : [null];
      if (untiled === "dynamic" && strip.length > 1) {
        const was = panes[focus];
        layout = "dynamic";
        tree = unsplit.tree;
        panes = unsplit.panes.map((k) => (strip.some((t) => t.key === k) ? k : null));
        focus = Math.max(0, panes.indexOf(was));
      }
      setLayout(untiled);
    }
    tick().then(refocus);
  }

  // ---- the strip keeps to the workspace in use (Settings › General, or a tab's menu): tabs of
  // the other workspaces run on, out of the strip and the panes, until their workspace is back.
  /** Each workspace's panes as it was left, to find them again. */
  const left = new Map<string, { layout: Layout; tree: Tree.Split; panes: (number | null)[]; focus: number }>();
  let settledIn: string | undefined;
  /** The panes after the strip changed under them (a workspace switch, the setting, tabs reopened):
   *  what the workspace showed last, less the tabs the strip no longer has. */
  function settle() {
    if (broadcasting) toggleBroadcast();
    const here = app.store.id;
    if (here !== settledIn) {
      if (settledIn !== undefined) left.set(settledIn, { layout, tree, panes: [...panes], focus });
      settledIn = here;
      const back = app.settings?.tabs_by_workspace ? left.get(here) : undefined;
      if (back) [layout, tree, panes, focus] = [back.layout, back.tree, back.panes, back.focus];
    }
    const was = panes[focus];
    const keys = new Set(strip.map((t) => t.key));
    const kept = panes.map((p) => (p !== null && keys.has(p) ? p : null));
    panes = layout === "tiles" ? kept.filter((p) => p !== null) : kept;
    if (layout === "dynamic") dropEmpty();
    if (!panes.length) panes = [null];
    focus = stays(panes, was, focus);
    // Only a workspace with nothing to put side by side: a grid picked for three tabs is still wanted.
    if (strip.length <= 1 && fallback(layout) !== layout) return setLayout(fallback(layout));
    homeward();
    fill();
    tick().then(refocus);
  }
  /** The workspace in use, by itself: `app.store` is another object after a save, or a change made in
   *  another window or by an assistant, and none of those is a switch. */
  const storeId = $derived(app.store.id);
  $effect(() => {
    void [storeId, app.settings?.tabs_by_workspace];
    if (ready) untrack(settle);
  });
  // A tab of a workspace that's gone (deleted) joins the one in use, or no strip would show it.
  $effect(() => {
    const known = new Set(app.workspaceList.map((w) => w.id));
    const here = app.store.id;
    untrack(() => tabs.forEach((t) => known.has(t.workspace) || (t.workspace = here)));
  });

  /** The focused tab's font only (or `t`'s, for the wheel); Settings › Terminal sets everyone's size. */
  function zoom(by: number, t = activeTab) {
    if (t) t.zoom = zoomed(t.zoom ?? 0, by);
  }

  /** Everyone's font size, the one in Settings › Terminal (same range as its slider), by Ctrl+Shift+wheel. */
  function fontStep(by: number) {
    const s = app.settings;
    if (s) s.font_size = Math.max(8, Math.min(32, s.font_size + by));
  }
  // A detached tab's window turns the wheel for everyone's size too; the settings live here.
  mine<number>("font-step", (e) => fontStep(e.payload));

  /** Moves an edge of the focused pane [x, y] by the step in Settings › Terminal (actions.ts `resize`,
   *  split.ts `push`), once called; null if it has no neighbour that way. */
  function edgeMove([dx, dy]: [number, number]): (() => void) | null {
    const area = document.querySelector(".panes")?.getBoundingClientRect();
    if (!area?.width || panes.length < 2) return null;
    const step = app.settings?.pane_step ?? 21;
    const by: [number, number] = [(dx * step) / area.width, (dy * step) / area.height];
    if (layout === "dynamic") {
      const next = Tree.push(tree, focus, ...by);
      return next && (() => (tree = next));
    }
    const next = resized(shape, $state.snapshot(current), focus, ...by);
    return next && (() => (sizes[shape.join()] = next));
  }

  /** The pane next to the focused one in a direction, -1 if none. */
  const toward = (d: [number, number]) => neighbour(panes.map((_, i) => rect(i)), focus, d);

  function run(id: string) {
    const t = activeTab;
    if (DIRECTIONS[id]) {
      const p = toward(DIRECTIONS[id]);
      if (p < 0) return;
      focus = p;
      tick().then(refocus);
      return;
    }
    if (MOVES[id]) {
      // The focused tab and the one in the pane that way trade places; the focus goes along.
      const p = toward(MOVES[id]);
      if (p < 0 || pinned(p)) return;
      if (pin && pinned(focus)) pin.at = p;
      [panes[focus], panes[p]] = [panes[p], panes[focus]];
      focus = p;
      tick().then(refocus);
      return;
    }
    if (EDGES[id]) {
      edgeMove(EDGES[id])?.();
      return;
    }
    const n = /^tab-(\d)$/.exec(id);
    if (n) return void (seen[+n[1] - 1] && show(seen[+n[1] - 1].key));
    if (id.startsWith("layout-")) return setLayout(id.slice(7) as Layout);
    switch (id) {
      case "palette":
        paletteFilter = null;
        // pressed again: closed as Escape closes it, the keyboard back where it was
        if (showPalette) return void palette?.leave();
        showPalette = true;
        guideDone("palette");
        break;
      case "getting-started":
        openGuide();
        break;
      case "find":
        paletteFilter = "sessions";
        showPalette = true;
        guideDone("palette");
        break;
      case "find-text":
        if (t) (views[t.key] ?? files[t.key])?.find();
        break;
      case "new-window":
        invoke("window_new").catch(failed);
        break;
      case "new-session":
        createSession();
        break;
      case "local-shell":
        localShell();
        break;
      case "close-tab":
        if (t) close(t.key);
        break;
      case "reopen-tab":
        reopen();
        break;
      case "prev-workspace":
      case "next-workspace":
        stepWorkspace(id === "next-workspace" ? 1 : -1).catch(failed);
        break;
      case "reconnect":
        if (t && !coopTab(t)) reconnect(t.key);
        break;
      case "split-right":
      case "split-down":
        return split(id === "split-down");
      case "duplicate-tab":
        if (t && !coopTab(t)) duplicate(t);
        break;
      case "detach-tab":
        if (t) detach(t.key);
        break;
      case "pin-tab":
        if (t) togglePin(t.key);
        break;
      case "next-tab":
        cycle(1);
        break;
      case "prev-tab":
        cycle(-1);
        break;
      case "next-pane":
        focus = (focus + 1) % panes.length;
        tick().then(refocus);
        break;
      case "toggle-sidebar":
        app.settings!.sidebars = !app.settings!.sidebars;
        keysToSidebar(app.settings!.sidebars && !app.settings!.sidebar_collapsed);
        break;
      case "collapse-sidebar":
        // A hidden sidebar comes back open.
        app.settings!.sidebar_collapsed = showSidebar && !app.settings!.sidebar_collapsed;
        app.settings!.sidebars = true;
        keysToSidebar(!app.settings!.sidebar_collapsed);
        break;
      case "toggle-files":
        showFiles = !showFiles;
        break;
      case "toggle-status":
        app.settings!.status_bar = !app.settings!.status_bar;
        break;
      case "toggle-broadcast":
        toggleBroadcast();
        break;
      case "tunnels":
        showTunnels = !showTunnels;
        break;
      case "ports":
        document.querySelector<HTMLElement>(".tab.active .ports-button")?.click();
        break;
      case "last-workspace":
        lastWorkspace().catch(failed);
        break;
      case "snippets":
        showSnippets = !showSnippets;
        break;
      case "credentials":
        app.showCredentials = !app.showCredentials;
        break;
      case "coop":
        app.showCoop = !app.showCoop;
        break;
      case "send-files":
        app.showSend = "send";
        break;
      case "receive-files":
        app.showSend = "receive";
        break;
      case "sync":
        if (app.settings?.sync_token) syncNow().catch((e) => (app.status = _("Sync: {error}", { error: String(e) })));
        else tell(_("Sign in first: Settings › Account and sync."), "sync");
        break;
      case "import":
        showImport = true;
        break;
      case "export":
        showExport = true;
        break;
      case "settings":
        app.showSettings = !app.showSettings;
        break;
      case "lock":
        invoke<boolean>("lock_now").then((locked) => locked || tell(_("Set a way to unlock first: Settings › Security."), "security"));
        break;
      case "font-bigger":
        zoom(1);
        break;
      case "font-smaller":
        zoom(-1);
        break;
      case "font-reset":
        zoom(0);
        break;
      case "theme":
        app.settings!.theme = dark ? "Light" : "Dark";
        break;
    }
  }

  // ---- locked: stored data waits for the recovery passphrase ----
  let unlockPass = $state("");
  let unlockError = $state("");
  let unlocking = $state(false);
  let confirmStartOver = $state(false);

  async function unlock() {
    [unlocking, unlockError] = [true, ""];
    try {
      await invoke("unlock", { passphrase: unlockPass });
      unlockPass = "";
      await boot();
    } catch (e) {
      unlockError = String(e);
    }
    unlocking = false;
  }

  async function startOver() {
    await invoke("start_over");
    await boot();
  }

  function resizeSidebar(e: PointerEvent) {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const r = el.previousElementSibling!.getBoundingClientRect();
    // Right to left, the sidebar is on the right.
    const rtl = document.documentElement.dir === "rtl";
    const move = (m: PointerEvent) => {
      app.settings!.sidebar_width = Math.round(Math.max(180, Math.min(600, rtl ? r.right - m.clientX : m.clientX - r.left)));
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", () => el.removeEventListener("pointermove", move), { once: true });
  }

  /** Shows the sessions beside the activity bar. */
  function expandSidebar() {
    app.settings!.sidebars = true;
    app.settings!.sidebar_collapsed = false;
    keysToSidebar(true);
  }

  /** The sessions just showed (`shown`): the keyboard goes to their search field, to type a name and
   *  press Enter; or they just went: it goes back to the pane it was in. */
  function keysToSidebar(shown: boolean) {
    if (!shown) return refocus();
    tick().then(() => document.querySelector<HTMLElement>('.rack input[type="search"], .rack button')?.focus());
  }

  /** New sessions saved while the sidebar was hidden, not yet seen: a count on the activity bar's
   *  Sessions, as a code editor badges a view with news. Showing the sessions clears it. */
  let unseen = $state(0);
  /** The new sessions behind the count, then, once the sidebar shows, the rows that pulse there
   *  (Sidebar `arrived`) until the pulse is over. By `sessionId` (given as the session is made,
   *  `newSession`): the store can be read afresh after a save, and indexes move. */
  let waiting: string[] = [];
  let arrived = $state.raw<string[]>([]);
  let arrivedTimer = 0;
  function pulseRows(list: string[]) {
    clearTimeout(arrivedTimer);
    arrived = [...new Set([...arrived, ...list])];
    // two pulses of 1.2s (Sidebar `.arrived`), and a little over
    arrivedTimer = setTimeout(() => (arrived = []), 2600);
  }
  $effect(() => {
    if (!(showSidebar && !app.settings?.sidebar_collapsed) || !unseen) return;
    untrack(() => pulseRows(waiting));
    [unseen, waiting] = [0, []];
  });
  // Another workspace: the sessions counted aren't the ones on show.
  $effect(() => {
    void storeId;
    untrack(() => ([unseen, waiting, arrived] = [0, [], []]));
  });
  /** A new session was saved (SessionEditor `onadded`). With the sidebar showing, its row pulses
   *  there; hidden, the Sessions button counts it (the count pulses as it grows, and the rows
   *  pulse once the sidebar shows) and, unless its tab is opening anyway, a toast says where it
   *  went and offers to show it. */
  function added(s: Session, opening: boolean) {
    if (showSidebar && !app.settings?.sidebar_collapsed) return pulseRows([sessionId(s)]);
    waiting.push(sessionId(s));
    unseen++;
    if (!opening) toast(_("{name} is saved in your sessions.", { name: s.name }), { label: _("Show"), run: expandSidebar });
  }

  /** Double-click on the handle: the sidebar opens out just wide enough for the rows on show (a
   *  closed folder's sessions don't count), measured as they are drawn: the list's edge to the
   *  name, the name's whole text, what follows it (a folder's tags and count), and a little air. */
  async function fitSidebar() {
    app.settings!.sidebar_collapsed = false;
    await tick();
    const rack = document.querySelector<HTMLElement>(".rack");
    const list = rack?.querySelector<HTMLElement>(".list");
    if (!rack || !list) return;
    const rtl = document.documentElement.dir === "rtl";
    const edge = list.getBoundingClientRect();
    const c = document.createElement("canvas").getContext("2d")!;
    const rows = [...list.querySelectorAll<HTMLElement>(".item")];
    // Rows out of view aren't laid out (Sidebar.svelte `content-visibility`): for the measure they are.
    for (const row of rows) row.style.contentVisibility = "visible";
    let w = 0;
    for (const row of rows) {
      const name = row.querySelector<HTMLElement>(".name");
      if (!name) continue;
      c.font = getComputedStyle(name).font;
      const r = name.getBoundingClientRect();
      const before = rtl ? edge.right - r.right : r.left - edge.left;
      let after = 5; // the row's end padding
      for (let el = name.nextElementSibling; el; el = el.nextElementSibling) after += (el as HTMLElement).offsetWidth + 5;
      w = Math.max(w, before + c.measureText(name.textContent ?? "").width + after);
    }
    for (const row of rows) row.style.contentVisibility = "";
    // What the sidebar puts around the list (its padding, a scroll bar if there is one), and air.
    w += rack.getBoundingClientRect().width - list.clientWidth + 13;
    app.settings!.sidebar_width = Math.round(Math.max(180, Math.min(600, w)));
  }

  /** A getting-started step, done for real: panes and broadcast open two local shells to show on. */
  async function guideStep(step: Step) {
    const two = async () => {
      for (let n = tabs.filter((t) => joinsBroadcast(t.session.kind)).length; n < 2; n++) localShell();
      await tick();
    };
    switch (step) {
      case "shell":
        return void localShell();
      case "session":
        return createSession();
      case "palette":
        return run("palette");
      case "split":
        await two();
        return setLayout("columns");
      case "tunnel":
        return void (showTunnels = true);
      case "broadcast":
        await two();
        return toggleBroadcast();
      case "lock":
        return openSettings("security");
      case "sync":
        return openSettings("sync");
    }
  }

  // ---- Getting started while tabs hide the start screen ----
  /** The list's popover: from the tab bar's progress button, the palette or a tick's toast,
   *  hanging under the tab bar by its inline-end edge (both from the window's edges). */
  let guidePop = $state<{ end: number; top: number } | null>(null);
  /** The tab bar's progress button, which the popover hangs from. */
  let guideButton = $state<HTMLElement>();
  const guide = $derived(app.settings?.guide ? guideRows() : []);
  const guideDoneCount = $derived(guide.filter((r) => r.done).length);
  /** The progress button shows while the list is on, unfinished and out of sight behind tabs. */
  const guideAway = $derived(strip.length > 0 && guideDoneCount < guide.length);

  /** Shows the list: on the start screen it's there already; with tabs, in the popover. Turns
   *  the list back on if it was hidden (the palette's "Getting started" is how you ask). */
  async function openGuide() {
    if (!app.settings) return;
    app.settings.guide = true;
    if (!strip.length) return void (guidePop = null);
    await tick(); // the progress button, if the list was hidden until now
    const rtl = document.documentElement.dir === "rtl";
    // Under the progress button, its end lined up with the button's; with every step done there is
    // no button (the palette still opens the list), so under the tab bar's tools.
    const at = guideButton ?? document.querySelector<HTMLElement>(".strip .tools");
    const r = at?.getBoundingClientRect();
    if (!r || !r.height) guidePop = { end: 13, top: 89 };
    else guidePop = { end: Math.max(5, rtl ? r.left : innerWidth - r.right), top: r.bottom + 5 };
    // After the palette or a dialog that opened it has handed the keyboard back (`refocus`).
    const step = (sel: string) => document.querySelector<HTMLElement>(`.guide-pop ${sel}`);
    setTimeout(() => (step(".open .go") ?? step(".step"))?.focus(), 0);
  }
  function closeGuide() {
    guidePop = null;
    // The keyboard goes back where it was; if that's gone (the palette), to the focused pane.
    tick().then(() => document.activeElement === document.body && refocus());
  }

  // Hidden (its own Hide) or the last tab closed (the start screen has it): the popover goes, and
  // doesn't come back by itself when the list or a tab does.
  $effect(() => {
    if (guidePop && (!app.settings?.guide || !strip.length)) guidePop = null;
  });

  /** Where each step stood when last told, so a step that ticks says so, once. */
  const guideSeen = new Map<Step, boolean>();
  /** The workspace the steps were last read in. */
  let guideWorkspace: string | undefined;
  // A step done away from the list (most of them open a tab, which hides the start screen) brings
  // a toast naming it and the next one, with Show. Not on the list's own screen, where the tick is
  // seen, nor for steps only now known (the lock's state arrives after the window opens), nor on a
  // workspace switch: one with saved sessions ticks "Save your first server", but nobody did that.
  $effect(() => {
    const rows = app.settings ? guideRows() : [];
    const switched = guideWorkspace !== undefined && guideWorkspace !== app.workspace;
    guideWorkspace = app.workspace;
    let ticked: Step | undefined;
    for (const r of rows) {
      if (!r.known) continue;
      if (guideSeen.get(r.id) === false && r.done) ticked ??= r.id;
      guideSeen.set(r.id, r.done);
    }
    if (!ticked || switched || !app.settings?.guide || !strip.length || guidePop) return;
    const done = rows.find((r) => r.id === ticked)!.title;
    const next = rows.find((r) => !r.done)?.title;
    untrack(() => toast(next ? _("Done: {done}. Next: {next}.", { done, next }) : _("Getting started is all done."), { label: _("Show"), run: openGuide }));
  });

  /** The progress button pulses for a moment the first time it shows on this device (the start
   *  screen just went behind a tab), so the eye finds where the list went; after that the Done
   *  toast says so. `guide_done` remembers it as `pill-seen`, and Start over clears it with the
   *  steps. Not under reduced motion (app.css stops animations). */
  let guideNudge = $state(false);
  let nudgeTimer = 0;
  function nudgeGuide() {
    guideNudge = false;
    clearTimeout(nudgeTimer);
    // off, then on again a moment later: a pulse already running starts over
    nudgeTimer = setTimeout(() => {
      guideNudge = true;
      nudgeTimer = setTimeout(() => (guideNudge = false), 2600);
    }, 21);
  }
  let wasAway = false;
  $effect(() => {
    const away = guideAway;
    if (away && !wasAway)
      untrack(() => {
        if (app.settings?.guide_done.includes("pill-seen")) return;
        guideDone("pill-seen");
        nudgeGuide();
      });
    wasAway = away;
  });

  /** Every level of every session's folder: Prod/Web counts Prod as well. */
  const folders = $derived(new Set(app.store.session.flatMap((s) => s.folder.split("/").filter(Boolean).map((_, i, p) => p.slice(0, i + 1).join("/")))).size);
</script>

{#snippet syncSide(title: string, s: SyncSide, cloud: boolean)}
  <div class="side">
    <h3>{title}</h3>
    <dl>
      <dt>{_("Last changed")}</dt><dd>{s.at ? new Date(s.at * 1000).toLocaleString() : _("unknown")}</dd>
      <dt>{_("Device")}</dt><dd>{s.device || _("unknown")}</dd>
      <dt>{_("System")}</dt><dd>{s.os || _("unknown")}</dd>
      <dt>{cloud ? _("Uploaded from") : _("Address")}</dt>
      <dd>{cloud ? `${s.ip || _("unknown")}${s.location ? ` (${s.location})` : ""}` : _("this computer")}</dd>
      <dt>{_("Holds")}</dt><dd>{_("{sessions} sessions, {tunnels} tunnels, {keys} trusted keys", { sessions: s.sessions, tunnels: s.tunnels, keys: s.keys })}</dd>
    </dl>
  </div>
{/snippet}

{#snippet layoutGlyph(l: Layout)}
  <!-- Tiles and dynamic: drawn with three panes. -->
  {@const [cols, rows] = l === "tiles" || l === "dynamic" ? [1, 1] : GRID[l]}
  {@const cells = l === "tiles" ? [0, 1, 2].map((i) => tile(3, i)) : l === "dynamic" ? Tree.rects(Tree.divide(Tree.divide(null, 0, false), 1, true)) : Array.from({ length: cols * rows }, (_, i): [number, number, number, number] => [(i % cols) * (100 / cols), Math.floor(i / cols) * (100 / rows), 100 / cols, 100 / rows])}
  <svg width="21" height="17" viewBox="0 0 20 16" aria-hidden="true">
    {#each cells as [x, y, w, h], i (i)}
      <rect
        x={1 + x * 0.18 + (w < 100 ? 0.75 : 0)}
        y={1 + y * 0.14 + (h < 100 ? 0.75 : 0)}
        width={w * 0.18 - (w < 100 ? 1.5 : 0)}
        height={h * 0.14 - (h < 100 ? 1.5 : 0)}
        rx="1.5"
        fill="none"
        stroke="currentColor"
        stroke-width="1.5"
      />
    {/each}
  </svg>
{/snippet}

<!-- A menu item's shortcut, at its end. -->
{#snippet keys(action: string)}
  {@const k = shortcut(action)}
  {#if k}<span class="keys"><kbd>{k}</kbd></span>{/if}
{/snippet}


<svelte:window
  onkeydowncapture={keydown}
  oninputcapture={cleanInput}
  onchangecapture={clampNumber}
  onclick={() => ([tabMenu, groupMenu, showTasks, layoutsMenu, profilesMenu, workspaceMenu, allTabs] = [null, null, null, null, null, null, null])}
  onpointerdown={(e) => guidePop && !(e.target as Element).closest?.(".guide-pop, .guide-button") && closeGuide()}
/>

{#if ready}
  <!-- inert while locked: Tab from the lock screen mustn't reach the activity bar's tools behind it -->
  <div class="app" inert={app.locked !== null || lock.locked}>
    {#if showSidebar}
      {@const sessions = !app.settings?.sidebar_collapsed}
      {@const label = unseen ? _("Sessions: {n} new", { n: unseen }) : _("Sessions")}
      <!-- The activity bar, as in a code editor: on the window down its edge, under the mark. New
           session first, in amber (the bar's one call to act); Sessions shows or hides the sidebar
           beside it; then a local shell; at the foot the account, Co-op and Settings. Tunnels,
           saved layouts and Lock are in the title bar. -->
      <nav class="activity" aria-label={_("Sidebar")}>
        <button class="primary icon-only new" onclick={() => run("new-session")} title={tip(_("New session"), "new-session")} aria-label={_("New session")}><Icon name="plus" size={18} /></button>
        <button class="flat icon-only" class:on={sessions} onclick={() => run("collapse-sidebar")} title={tip(label, "collapse-sidebar")} aria-label={label} aria-expanded={sessions}>
          <Icon name="layers" size={21} />
          <!-- keyed by the count, so each new one starts the pulse over -->
          {#if unseen}{#key unseen}<span class="badge" aria-hidden="true">{unseen}</span>{/key}{/if}
        </button>
        <button class="flat icon-only" onclick={localShell} title={tip(_("Open a local shell"), "local-shell")} aria-label={_("Open a local shell")}><Icon name="terminal" size={21} /></button>
        <div class="grow"></div>
        <!-- The sidebar shows messages; with it hidden, they wait behind this. -->
        {#if app.status && !sessions}
          <button class="flat icon-only" onclick={() => expandSidebar()} title={app.status} aria-label={app.status}><Icon name="info-circle" size={21} /></button>
        {/if}
        <!-- The account on top, then Co-op, then Settings (About is a page there) at the very foot,
             as a code editor stacks Accounts over Manage -->
        <Account onsettings={() => openSettings("sync")} />
        <!-- Sends and receives, counted quietly: here only while the list holds one. -->
        {#if app.sends.length}
          {@const going = app.sends.filter((t) => !sendOver(t)).length}
          {@const said = going ? _("Send and receive files: {n} going", { n: going }) : _("Send and receive files")}
          <button class="flat icon-only" class:on={!!app.showSend} onclick={() => (app.showSend = app.showSend ? false : "send")} title={said} aria-label={said}>
            <Icon name="send" size={21} />
            {#if going}<span class="badge" aria-hidden="true">{going}</span>{/if}
          </button>
        {/if}
        {#if app.coop.ring || (app.settings?.sync_token && (app.settings.coop_button || app.settings.sync_pro))}
          <button class="flat icon-only" class:on={!!app.coop.ring && (!standingBy() || app.coop.ring.members.length > 1)} onclick={() => run("coop")} title={tip(_("Terminal Co-op"), "coop")} aria-label={_("Terminal Co-op")}><Icon name="group" size={21} /></button>
        {/if}
        <button class="flat icon-only" class:on={app.showSettings} onclick={() => (app.showSettings = !app.showSettings)} title={tip(_("Settings"), "settings")} aria-label={_("Settings")}><Icon name="cog" size={21} /></button>
      </nav>
    {/if}
    {#if showSidebar && !app.settings?.sidebar_collapsed}
      <!-- a narrow window shows it narrower; the width you set is kept -->
      <aside class="rack" style:width="min({app.settings?.sidebar_width ?? 280}px, max(33vw, 100vw - 720px))">
        <Sidebar {live} {arrived} current={activeTab && !coopTab(activeTab) && activeTab.workspace === app.store.id ? sessionId(activeTab.session) : ""} onopen={open} onedit={(session, index) => (editor = { session, index })} onimport={() => (showImport = true)} />
        {#if app.status}
          <div class="status row" role="status">
            {#if app.statusLink?.text === app.status}
              {@const page = app.statusLink.page}
              <button class="link quiet grow" title={app.status} onclick={() => openSettings(page)}>{app.status}</button>
            {:else}
              <span class="grow" title={app.status}>{app.status}</span>
            {/if}
            <button class="flat icon-only" title={_("Dismiss")} onclick={() => (app.status = "")}><Icon name="x" size={16} /></button>
          </div>
        {/if}
      </aside>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="splitter" onpointerdown={resizeSidebar} ondblclick={fitSidebar} title={_("Drag to resize; double-click to fit the names")}></div>
    {/if}

    <main class="center">
      <div class="strip">
        <!-- The arrows lie over the faded ends and take every click there: what shows of a tab
             past the edge is mostly its X, so a click meant to go back would close it. -->
        <div class="tabs-wrap">
        {#if tabsOver.start}
          <button class="flat icon-only tabs-step start" tabindex="-1" title={_("Earlier tabs")} aria-label={_("Earlier tabs")} onclick={() => stepTabs(-1)}
            ><Icon name="chevron-right" size={15} /></button
          >
        {/if}
        {#if tabsOver.end}
          <button class="flat icon-only tabs-step end" tabindex="-1" title={_("Later tabs")} aria-label={_("Later tabs")} onclick={() => stepTabs(1)}
            ><Icon name="chevron-right" size={15} /></button
          >
        {/if}
        <div
          class="tabs"
          class:over-start={tabsOver.start}
          class:over-end={tabsOver.end}
          bind:this={tabsEl}
          {@attach glide((el) => el.dataset.tab ?? el.dataset.group)}
          onscroll={measureTabs}
          onwheel={(e) => !e.deltaX && (e.currentTarget.scrollLeft += e.deltaY)}
        >
          {#each entries as en, ei (en.id)}
            {#if en.g}
              {@const g = en.g}
              {@const n = inGroup(g).length}
              {@const at = strip.findIndex((t) => t.group === g.id)}
              <!-- a group's header: folds and opens it, drags it, and takes tabs dropped on it -->
              <button
                class="flat tab-group"
                class:shut={g.shut}
                class:end={g.shut || entries[ei + 1]?.t?.group !== g.id}
                class:active={g.shut && activeTab?.group === g.id}
                class:lifted={draggingGroup === g.id}
                class:join={dropInto?.group === g.id}
                class:before={draggingGroup !== null && dropAt === at}
                data-group={g.id}
                style:--g={g.color || "var(--weak)"}
                aria-expanded={!g.shut}
                aria-label={_("Group {name}: {n} tabs", { name: g.name, n })}
                title={g.shut ? inGroup(g).map(titleOf).join("\n") : g.name}
                onpointerdown={(e) => dragStart(e, g.id, true)}
                onclick={() => !dragged && (g.shut = !g.shut)}
                oncontextmenu={(e) => {
                  e.preventDefault();
                  groupMenu = { x: e.clientX, y: e.clientY, id: g.id };
                }}
              >
                <SessionIcon icon={g.icon || GROUP_ICON} size={15} /><span class="title">{g.name}</span>{#if g.shut}<span class="count">{n}</span>{/if}
              </button>
            {:else}
            {@const t = en.t!}
            {@const i = strip.indexOf(t)}
            {@const look = lookOf(t.session)}
            {@const g = groupOf(t)}
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
            <div
              class="tab"
              class:grouped={!!g}
              class:end={!!g && entries[ei + 1]?.t?.group !== g.id}
              class:join={dropInto?.tab === t.key}
              data-tab={t.key}
              style:--g={g?.color || "var(--gold-fill)"}
              class:active={t.key === panes[focus]}
              class:visible={panes.includes(t.key)}
              class:dead={!t.alive}
              class:lifted={dragging === t.key}
              class:before={dropAt === i}
              class:after={dropAt === strip.length && t === seen.at(-1)}
              style:--kind={t.alive ? look.color : "var(--warn)"}
              style:--tint={(t.alive && (t.color || look.tint)) || null}
              onpointerdown={(e) => renaming !== t.key && dragStart(e, t.key, true)}
              onclickcapture={(e) => dragged && e.stopPropagation()}
            >
              {#if broadcasting && joinsBroadcast(t.session.kind)}
                <input
                  type="checkbox"
                  title={_("Include in broadcast")}
                  aria-label={`${_("Include in broadcast")}: ${titleOf(t)}`}
                  checked={t.broadcast}
                  onchange={(e) => {
                    t.broadcast = (e.target as HTMLInputElement).checked;
                    tick().then(refocus);
                  }}
                />
              {:else if layout === "tiles" && !broadcasting && strip.length > 1}
                {@const shown = panes.includes(t.key)}
                <input type="checkbox" title={_("Show in the tiles")} aria-label={`${_("Show in the tiles")}: ${titleOf(t)}`} checked={shown} disabled={shown && panes.length === 1} onchange={() => toggleTile(t.key)} />
              {/if}
              {#if renaming === t.key}
                <input
                  class="rename"
                  value={titleOf(t)}
                  aria-label={_("Tab name")}
                  {@attach (el) => (el.focus(), el.select())}
                  onkeydown={(e) => {
                    if (e.key === "Enter") (e.preventDefault(), rename(t, e.currentTarget.value));
                    if (e.key === "Escape") (e.stopPropagation(), (renaming = null), tick().then(refocus));
                  }}
                  onblur={(e) => rename(t, e.currentTarget.value)}
                />
              {:else}
                <button
                  class="flat label"
                  aria-current={t.key === panes[focus] ? "true" : undefined}
                  onclick={() => show(t.key)}
                  ondblclick={() => (renaming = t.key)}
                  onauxclick={(e) => e.button === 1 && close(t.key)}
                  oncontextmenu={(e) => {
                    e.preventDefault();
                    tabMenu = { x: e.clientX, y: e.clientY, key: t.key };
                  }}
                  title={tipOf(t)}
                >
                  {#if t.alive}<SessionIcon icon={look.icon} size={15} still={look.still} />{:else}<span class="ended" role="img" title={_("Disconnected")} aria-label={_("Disconnected")}><Icon name="error" size={15} /></span>{/if}
                  <span class="title" class:tinted={t.alive && !!(t.color || look.tint)}>{titleOf(t)}</span>
                  {#if t.unsaved}<span class="unsaved" role="img" title={_("Not saved")} aria-label={_("Not saved")}></span>{/if}
                  {#if t.logging}<span class="logging" role="img" title={_("Its output is being saved to a file")} aria-label={_("Its output is being saved to a file")}><Icon name="file" size={13} /></span>{/if}
                  {#if t.id && agents[t.id]}{@const w = agents[t.id]}{@const what = _("{who}: {does}", { who: w.who, does: agentDoes(w.tool) })}<span class="agent" class:busy={w.busy || w.typing} role="img" title={what} aria-label={what}><Icon name="bot" size={14} /></span>{/if}
                  {#if pin?.key === t.key}<span class="pinned" role="img" title={_("Pinned in its pane")} aria-label={_("Pinned in its pane")}><Icon name="pin" size={13} /></span>{/if}
                  {#if t.id && app.coop.shared.includes(t.id)}{@const how = standingBy() ? _("Open on another computer of yours") : _("Shared with the ring")}<span class="shared" role="img" title={how} aria-label={how}></span>{/if}
                </button>
              {/if}
              <!-- an SSH tab's server ports: shown on the focused tab and on any with ports open; every
                   SSH tab keeps the button's room, so the tabs hold still as the focus moves -->
              {#if t.session.kind.type === "ssh" && t.id}
                {@const n = portCount(t.id)}
                {@const label = n ? _("Ports on {name}: {n} open", { name: titleOf(t), n }) : _("Ports on {name}", { name: titleOf(t) })}
                <button class="flat icon-only ports-button" class:idle={t.key !== panes[focus] && !n} class:open={portsAt?.key === t.key} title={label} aria-label={label} aria-haspopup="dialog" aria-expanded={portsAt?.key === t.key} onclick={(e) => togglePorts(t.key, e.currentTarget)}
                  ><Icon name="transfer-alt" size={15} />{#if n}<span class="count">{n}</span>{/if}</button
                >
              {/if}
              <button class="flat icon-only close" title={tip(_("Close"), "close-tab")} aria-label={_("Close {name}", { name: titleOf(t) })} onclick={() => close(t.key)}><Icon name="x" size={15} /></button>
            </div>
            {/if}
          {/each}
        </div>
        </div>
        <!-- the tools act on tabs, so they come as the tabs do: files with a tab that has some, snippets with a terminal tab, broadcast with two tabs -->
        <div class="tools row">
          <!-- every tab in a list, while some don't fit: first, right by the tabs it stands for -->
          {#if tabsOver.start || tabsOver.end}
            {@const label = _("All tabs ({n})", { n: strip.length })}
            <button
              class="flat icon-only"
              class:on={!!allTabs}
              title={label}
              aria-label={label}
              aria-expanded={!!allTabs}
              onclick={(e) => {
                e.stopPropagation();
                const r = e.currentTarget.getBoundingClientRect();
                // hung from the button's end: its right edge, or its left one right to left
                const rtl = document.documentElement.dir === "rtl";
                allTabs = allTabs ? null : { x: rtl ? r.left : r.right, y: r.bottom + 5 };
              }}><Icon name="chevron-down" /></button
            >
          {/if}
          <!-- Getting started's progress while tabs hide the start screen: a ring, the name and
               "3/8", opening the list in a popover under it. First, so it reads before the tools. -->
          {#if guideAway}
            {@const label = _("Getting started: {n} of {total} done", { n: guideDoneCount, total: guide.length })}
            <button
              bind:this={guideButton}
              class="guide-button"
              class:open={!!guidePop}
              class:nudge={guideNudge}
              title={label}
              aria-label={label}
              aria-expanded={!!guidePop}
              onclick={() => (guidePop ? closeGuide() : openGuide())}
            >
              <svg class="steps-ring" viewBox="0 0 16 16" aria-hidden="true">
                <circle cx="8" cy="8" r="6.5" pathLength="100" />
                <circle class="fill" cx="8" cy="8" r="6.5" pathLength="100" stroke-dasharray="{(guideDoneCount / guide.length) * 100} 100" />
              </svg>
              <span>{_("Getting started")}</span><span class="count">{guideDoneCount}/{guide.length}</span>
            </button>
          {/if}
          {#if tasks.length}
            <button
              class="flat tasks"
              class:on={showTasks}
              title={_("Tasks: tabs running in the background")}
              onclick={(e) => {
                e.stopPropagation();
                const r = e.currentTarget.getBoundingClientRect();
                showTasks = showTasks ? null : { x: r.right, y: r.bottom + 4 };
              }}><Icon name="layers" />{tasks.length}</button
            >
          {/if}
          <!-- Find and the file panel show while there is something for them: text to search, files or past sessions. -->
          {#if activeTab && (views[activeTab.key] || files[activeTab.key])}
            <button
              class="flat icon-only"
              title={tip(files[activeTab.key] ? _("Find in the file") : _("Find in terminal: search its text and scrollback"), "find-text")}
              aria-label={files[activeTab.key] ? _("Find in the file") : _("Find in terminal")}
              onclick={() => run("find-text")}><Icon name="search" /></button
            >
          {/if}
          {#if canFiles}
            <button
              class="flat icon-only"
              class:on={showFiles}
              title={tip(
                historyTab
                  ? _("Session history and handoffs: this agent's past conversations in its folder, and the notes agents left there")
                  : _("File Browser: files of the SSH and VNC (SFTP) and RDP (shared folders) sessions on screen"),
                "toggle-files",
              )}
              aria-label={historyTab ? _("Session history and handoffs") : _("File Browser")}
              onclick={() => (showFiles = !showFiles)}><Icon name="folder-open" /></button
            >
          {/if}
          {#if hasText}
            <button class="flat icon-only" class:on={showSnippets} title={tip(_("Snippets: saved commands to type into the terminal"), "snippets")} aria-label={_("Snippets")} onclick={() => (showSnippets = !showSnippets)}>
              <Icon name="play" />
            </button>
          {/if}
          {#if strip.length > 1}
            <button
              class="flat icon-only"
              class:on={broadcasting}
              disabled={!canBroadcast}
              title={tip(
                canBroadcast
                  ? _("Broadcast: type into every ticked tab at once (terminals, remote desktops, BMC consoles)")
                  : _("Broadcast: open two or more terminal, remote desktop or BMC console tabs first"),
                "toggle-broadcast",
              )}
              aria-label={_("Broadcast")}
              onclick={toggleBroadcast}
            >
              <Icon name="broadcast" />
            </button>
          {/if}
        </div>
      </div>

      <!-- Under the tab bar: the panes, and beside them the file browsers and an agent's past sessions. -->
      <div class="work">
      <div class="panes" class:broadcasting class:sizing class:steady={app.settings?.focus_animated === false}>
        {#if !strip.length}
          {@const link = /^https?:\/\//.test(app.settings?.logo_link ?? "") ? app.settings!.logo_link : ""}
          <div class="dashboard" out:fade={{ duration: arriving && !still() ? LEAVE : 0, easing: cubicIn }} onoutroend={() => arriving && (arriving.clear = true)}>
            <div class="cell intro">
              <!-- one column, its parts starting on one line: the prompt, the logo, the words -->
              <div class="col">
              <p class="prompt" dir="ltr" aria-hidden={draft === null}>~/xtermium <b>$</b> {#if draft}<span class="typed">{draft}</span>{/if}<i class="cursor"></i></p>
              {#if link}
                <button class="flat logo" title={link} aria-label={_("Open {url}", { url: link })} onclick={() => openUrl(link).catch(failed)}><Logo /></button>
              {:else}
                <div class="logo"><Logo /></div>
              {/if}
              <!-- with nothing saved yet, the getting-started list says it, as its second step -->
              {#if app.store.session.length || !app.settings?.guide}
              <p class="weak">
                {#if app.store.session.length}
                  {@const counts = { sessions: app.store.session.length, folders, tunnels: app.store.tunnel.length }}
                  {counts.sessions === 1
                    ? _("1 saved session.")
                    : folders > 1
                      ? _("{sessions} saved sessions in {folders} folders.", counts)
                      : _("{sessions} saved sessions.", counts)}
                  {#if counts.tunnels === 1}{_("1 tunnel.")}{:else if counts.tunnels}{_("{tunnels} tunnels.", counts)}{/if}
                  {app.settings?.single_click_open ? _("Click a session in the sidebar to connect.") : _("Double-click a session in the sidebar to connect.")}
                {:else}
                  {_("No saved sessions yet. Create one, or import them from MobaXterm or your ~/.ssh/config.")}
                {/if}
              </p>
              {/if}
              <p class="weak">
                {#if app.settings?.quick_shell !== false}<Keys bare text={_("Type a command and press Enter to run it in a shell.")} />{/if}
                {_("Keyboard shortcuts are listed, and can be changed, in")}
                <button class="link" onclick={() => openSettings("shortcuts")}>{_("Settings › Shortcuts")}</button>
              </p>
            </div>
            </div>
            <!-- beside it: the first steps, or once they're put away the ways to start -->
            <div class="cell intro">
              {#if app.settings?.guide}
                <Guide inset onstep={guideStep} onimport={() => (showImport = true)} />
              {:else}
                <div class="starts">
                  <button class="flat" onclick={localShell} style:--kind="var(--k-shell)" title={_("A terminal on this computer")}>
                    <span class="glyph"><Icon name="terminal" size={16} /></span>{_("Open a local shell")}
                  </button>
                  <button class="flat" onclick={createSession} style:--kind="var(--weak)" title={_("SSH, RDP, serial port or website")}>
                    <span class="glyph"><Icon name="plus" size={16} /></span>{_("New session")}
                  </button>
                  <button class="flat" onclick={() => (showImport = true)} style:--kind="var(--weak)" title={_("From MobaXterm, ~/.ssh/config or an xtermium export")}>
                    <span class="glyph"><Icon name="import" size={16} /></span>{_("Import sessions")}
                  </button>
                  <button class="flat" onclick={() => (showTunnels = true)} style:--kind="var(--weak)" title={_("Forward ports over SSH")}>
                    <span class="glyph"><Icon name="transfer-alt" size={16} /></span>{_("Tunnels")}
                  </button>
                </div>
                {#if recent.length}
                  <h3 class="weak">{_("Recent")}</h3>
                  <div class="starts">
                    {#each recent as r (r.id)}
                      {@const look = lookOf(r)}
                      <button class="flat" onclick={() => open(r)} style:--kind={look.color} title={r.folder || undefined}>
                        <span class="glyph"><SessionIcon icon={look.icon} size={16} still={look.still} /></span><span class="grow title">{r.name}</span>
                      </button>
                    {/each}
                  </div>
                {/if}
              {/if}
            </div>
          </div>
        {:else}
          {#each panes as p, i (i)}
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
            <div class="pane" class:empty={p === null} style={place(i)} onpointerdown={() => (focus = i)}>
              {#if p === null}<span class="weak">{_("Empty pane. Click it, then pick a tab.")}</span>{/if}
            </div>
          {/each}
          {#if ringed && focus < panes.length}
            <div
              class="ring outline"
              data-outline={ring}
              style={place(focus)}
              style:--oc={(broadcasting ? app.settings?.broadcast_focus_color : app.settings?.focus_color) || null}
              style:--oa={broadcasting ? app.settings?.broadcast_focus_opacity : app.settings?.focus_opacity}
            ></div>
          {/if}
        {/if}
          <!-- Every tab stays mounted (its canvas and connection live on); panes only position them. -->
          {#each tabs.filter((t) => !t.detached) as t (t.key)}
            {@const pane = panes.indexOf(t.key)}
            {@const lit = broadcasting && t.broadcast && joinsBroadcast(t.session.kind)}
            {@const drawn = lit && app.settings?.broadcast_outline !== "off"}
            <!-- Terminals, desktops and pages run left to right in any interface language. -->
            <div
              class="view"
              dir="ltr"
              class:outline={drawn}
              class:ringed
              data-outline={drawn ? app.settings?.broadcast_outline : null}
              style:--oc={app.settings?.broadcast_outline_color || null}
              style:--oa={app.settings?.broadcast_outline_opacity}
              data-pane={pane}
              class:unseen={arriving?.key === t.key}
              class:arrive={arriving?.key === t.key && arriving.up && arriving.clear}
              onanimationend={(e) => e.target === e.currentTarget && e.animationName === "fade-in" && (arriving = null)}
              style={pane >= 0 ? place(pane) : "display: none"}
            >
              <div class="body">
              <!-- A tab of the ring's: someone else's, on the frames the ring sends, with no session of ours behind it (`onid` never comes). -->
              {#if t.session.kind.type === "coop"}
                {@const k = t.session.kind}
                {@const r = app.coop.remote.find((r) => r.id === k.tab)}
                {#if k.file}
                  <TextFile session={t.session} remote={k.tab} active={pane === focus} where={k.owner} onid={() => {}} onpath={() => {}} onunsaved={() => {}} onfocus={() => take(pane)} />
                {:else if k.picture}
                  <Rdp
                    bind:this={desks[t.key]}
                    session={t.session}
                    remote={k.tab}
                    active={pane === focus}
                    onid={() => {}}
                    onmeta={(m: Meta) => update(t.key, { alive: m.alive })}
                    onconnected={(connected) => update(t.key, { connected })}
                    onfocus={() => take(pane)}
                    onexit={() => close(t.key, true, true)}
                  />
                {:else}
                  <Terminal
                    bind:this={views[t.key]}
                    session={t.session}
                    remote={k.tab}
                    size={r ? [r.cols, r.rows] : undefined}
                    zoom={t.zoom}
                    active={pane === focus}
                    visible={pane >= 0}
                    onzoom={(scope, by) => (scope === "tab" ? zoom(by, t) : fontStep(by))}
                    onid={() => {}}
                    onmeta={(m) => metaOf(t, m)}
                    onfocus={() => take(pane)}
                    onexit={() => close(t.key, true, true)}
                  />
                {/if}
              {:else if isDesktop(t.session.kind)}
                <Rdp
                  bind:this={desks[t.key]}
                  session={t.session}
                  attach={t.attach}
                  agent={agents[t.id]}
                  shared={t.id && app.coop.shared.includes(t.id) ? t.id : 0}
                  active={pane === focus}
                  onid={(id) => started(t.key, id)}
                  onmeta={(m: Meta) => update(t.key, { alive: m.alive })}
                  onconnected={(connected) => update(t.key, { connected })}
                  onfocus={() => take(pane)}
                  onexit={() => close(t.key, true, true)}
                  onfiles={(paths) => bringFiles(t, paths)}
                />
              {:else if t.session.kind.type === "file"}
                <TextFile
                  bind:this={files[t.key]}
                  session={t.session}
                  active={pane === focus}
                  where={fileOn(t)}
                  via={fileVia(t)?.id ?? null}
                  needs={(t.session.kind.on || t.session.kind.session) && !fileVia(t) ? fileOn(t) : ""}
                  onhost={() => {
                    const host = fileHost(t);
                    if (host) open(host);
                    else toast(_("That session isn't saved any more."));
                  }}
                  onid={(id) => started(t.key, id)}
                  given={t.shown}
                  onpath={(path) => filePath(t, path)}
                  onunsaved={(unsaved) => update(t.key, { unsaved })}
                  onfocus={() => take(pane)}
                />
              {:else if t.session.kind.type === "files"}
                <FilesTab
                  bind:this={transfers[t.key]}
                  session={t.session}
                  attach={t.attach}
                  active={pane === focus}
                  onid={(id) => started(t.key, id)}
                  onbusy={(working, over) => update(t.key, { working, over })}
                  onfocus={() => take(pane)}
                  onedit={(path, on) => open({ ...newSession("file", "", path.split(/[\\/]/).pop() || path), kind: on === null ? { type: "file", path } : { type: "file", path, on } })}
                />
              {:else if t.session.kind.type === "containers" && !t.session.kind.pin}
                <Containers
                  bind:this={places[t.key]}
                  session={t.session}
                  attach={t.attach}
                  visible={pane >= 0 && !t.closed && !t.background}
                  onid={(id) => started(t.key, id)}
                  onfocus={() => take(pane)}
                  onopen={(s) => openBeside(s, t)}
                  ondetails={showText}
                  onpin={(s) => pinContainer(s, t.workspace)}
                  onsettings={() => {
                    const i = app.store.session.findIndex((s) => s.id === t.session.id);
                    if (i >= 0) editor = { session: app.store.session[i], index: i };
                    else toast(_("That session isn't saved any more."));
                  }}
                />
              {:else if t.session.kind.type === "browser" || t.session.kind.type === "kvm"}
                <Web
                  bind:this={pages[t.key]}
                  session={t.session}
                  attach={t.attach}
                  agent={agents[t.id]}
                  active={pane === focus}
                  visible={pane >= 0}
                  shared={t.id && app.coop.shared.includes(t.id) ? t.id : 0}
                  onid={(id) => started(t.key, id)}
                  ontitle={(title) => update(t.key, { title })}
                  onfocus={() => take(pane)}
                />
              {:else}
                <Terminal
                  bind:this={views[t.key]}
                  session={t.session}
                  zoom={t.zoom}
                  attach={t.attach}
                  assistant={t.assistant}
                  agent={agents[t.id]}
                  shared={t.id && app.coop.shared.includes(t.id) ? t.id : 0}
                  active={pane === focus}
                  visible={pane >= 0}
                  onid={(id) => started(t.key, id)}
                  onmeta={(m) => metaOf(t, m)}
                  onfocus={() => take(pane)}
                  onexit={(ended) => !(ended && t.background) && close(t.key, true, true)}
                  onplace={t.session.kind.type === "containers" && t.session.kind.pin ? () => openPlace(t.session, t) : undefined}
                  onzoom={(scope, by) => (scope === "tab" ? zoom(by, t) : fontStep(by))}
                />
              {/if}
              </div>
              <!-- More than six panes: they need the room more than their status. -->
              {#if app.settings?.status_bar && panes.length <= 6}
                <!-- The status bar is the pane's handle: drag it onto another pane. -->
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <div
                  class="handle"
                  class:movable={panes.length > 1}
                  title={panes.length > 1 ? _("Drag onto another pane to move this tab there") : null}
                  onpointerdown={(e) => panes.length > 1 && dragStart(e, t.key, false)}
                >
                  <StatusBar tab={t} broadcast={lit} visible={pane >= 0} />
                </div>
              {/if}
            </div>
          {/each}
        <!-- Lines between panes, in the gap: drag to resize, double-click to even them out. -->
        {#if strip.length && layout === "dynamic"}
          {#each Tree.lines(tree) as l (l.path)}
            {@const [left, top, width, height] = l.room}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div
              class="sizer {l.down ? 'rows' : 'cols'}"
              style={l.down ? `top: ${top + height * l.at}%; left: ${left}%; right: ${100 - left - width}%` : `left: ${left + width * l.at}%; top: ${top}%; height: ${height}%`}
              onpointerdown={(e) => dragLine(e, l)}
              ondblclick={() => (tree = Tree.put(tree, l.path, 0.5))}
            ></div>
          {/each}
        {:else if strip.length && panes.length > 1}
          {#each shape as across, r (r)}
            {@const first = shape.slice(0, r).reduce((a, b) => a + b, 0)}
            {@const [, top, , height] = rect(first)}
            {#if r > 0}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="sizer rows" style="top: {top}%" onpointerdown={(e) => resize(e, r, -1)} ondblclick={() => delete sizes[shape.join()]}></div>
            {/if}
            {#each { length: across - 1 }, c}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div
                class="sizer cols"
                style="left: {rect(first + c + 1)[0]}%; top: {top}%; height: {height}%"
                onpointerdown={(e) => resize(e, r, c + 1)}
                ondblclick={() => delete sizes[shape.join()]}
              ></div>
            {/each}
          {/each}
        {/if}
        <!-- While a tab is dragged, every pane is a place to drop it (website views step aside). -->
        {#if dragging !== null && panes.length > 1}
          <div class="drops">
            {#each panes as p, i (i)}
              {@const there = tabs.find((t) => t.key === p)}
              <div class="drop" class:over={dropOn === i} style={place(i)} data-pane={i} role="region" aria-label={_("Pane {n}", { n: i + 1 })}>
                <span>{p === dragging ? _("Here now") : there ? titleOf(there) : _("Empty pane")}</span>
              </div>
            {/each}
          </div>
        {/if}
      </div>

    {#if showFiles && (fileTabs.length || historyTab)}
      <aside class="files">
        {#if historyTab}
          {#snippet head()}
            <div class="seg" role="group" aria-label={_("Show")}>
              <button class:selected={agentPanel === "history"} aria-pressed={agentPanel === "history"} onclick={() => (agentPanel = "history")}>{_("Session history")}</button>
              <button class:selected={agentPanel === "handoffs"} aria-pressed={agentPanel === "handoffs"} onclick={() => (agentPanel = "handoffs")}>{_("Handoffs")}</button>
            </div>
          {/snippet}
          {#if agentPanel === "handoffs"}
            <Handoffs session={historyTab.session} {head} onopen={(s) => open(s)} />
          {:else}
            <History session={historyTab.session} title={titleOf(historyTab)} {head} onresume={(s) => open(s)} />
          {/if}
        {/if}
        {#each fileTabs as t (t.key)}
          {@const k = t.session.kind}
          <!-- Named and coloured as its tab is (renamed, recoloured), following the shell's folder. -->
          <Files
            tab={t.id}
            session={{ ...t.session, name: titleOf(t), color: t.color ?? t.session.color }}
            cwd={t.cwd ?? ""}
            bring={brought[t.key] ?? null}
            onbrought={() => delete brought[t.key]}
            rdp={k.type === "rdp" ? { host: k.host, user: k.user, connected: !!t.connected } : null}
            onedit={(path) => open({ ...newSession("file", "", path.split("/").pop() || path), kind: { type: "file", path, on: t.id } })}
          />
        {/each}
        {#if withFiles.length > fileTabs.length}
          <!-- More tabs with files than panels: a chip each; the shown ones are lit, a click shows another's. -->
          <div class="row wrap chips" role="group" aria-label={_("File browsers")}>
            {#each withFiles as t (t.key)}
              <button class="flat chip" class:on={fileTabs.includes(t)} title={_("Show the files of {name}", { name: titleOf(t) })} onclick={() => (pickedFiles = t.key)}>
                <SessionIcon icon={lookOf(t.session).icon} color={lookOf(t.session).color} size={13} still />{titleOf(t)}
              </button>
            {/each}
          </div>
        {/if}
      </aside>
    {/if}
      </div>
    </main>
  </div>

  {#if tabMenu}
    {@const k = tabMenu.key}
    {@const t = tabs.find((t) => t.key === k)}
    <div class="menu" {@attach menu(() => (tabMenu = null), tabMenu.x, tabMenu.y)}>
      <button onclick={() => (renaming = k)}><Icon name="edit" />{_("Rename tab")}</button>
      <div class="row tint" role="group" aria-label={_("Tab colour")}>
        <button class="swatch" role="menuitemradio" aria-checked={!t?.color} class:selected={!t?.color} title={_("Default")} aria-label={_("Default colour")} style:--c={t && (lookOf(t.session).tint || lookOf(t.session).color)} onclick={() => t && (t.color = undefined)}></button>
        {#each COLORS as c (c)}
          <button class="swatch" role="menuitemradio" aria-checked={t?.color === c} class:selected={t?.color === c} title={c} aria-label={_("Colour {c}", { c })} style:--c={c} onclick={() => t && (t.color = c)}></button>
        {/each}
      </div>
      <button disabled={!t || !!coopTab(t)} onclick={() => reconnect(k)}><Icon name="refresh" />{_("Reconnect tab")}{@render keys("reconnect")}</button>
      <button disabled={!t || !!coopTab(t)} onclick={() => t && duplicate(t)}><Icon name="copy" />{_("Duplicate tab")}{@render keys("duplicate-tab")}</button>
      <button disabled={!t || tiling} onclick={() => t && split(false, t)}><span class="icon split">{@render layoutGlyph("columns")}</span>{_("Split right")}{@render keys("split-right")}</button>
      <button disabled={!t || tiling} onclick={() => t && split(true, t)}><span class="icon split">{@render layoutGlyph("rows")}</span>{_("Split down")}{@render keys("split-down")}</button>
      <button disabled={!t || !detachable(t.session.kind)} onclick={() => detach(k)}><Icon name="log-out" />{_("Move to a new window")}{@render keys("detach-tab")}</button>
      {#if t && wins.shown > 1 && !coopTab(t)}<button onclick={() => give([t], "")}><Icon name="log-out" />{_("Move to the other window")}</button>{/if}
      {#if t && isDesktop(t.session.kind)}
        <button disabled={!t.id || !!coopTab(t)} title={_("Also Ctrl+Alt+End while the desktop has the keyboard")} onclick={() => ctrlAltDel(t.id)}><Icon name="lock-alt" />{_("Send Ctrl+Alt+Del")}</button>
      {/if}
      {#if t && views[k] && !coopTab(t)}
        <button class="sep" disabled={!t.id} onclick={() => invoke("term_log", { id: t.id, on: !t.logging }).catch(failed)}><Icon name="file" />{t.logging ? _("Stop logging") : _("Start logging")}</button>
        <button
          disabled={!t.id}
          onclick={() =>
            invoke<string | null>("save_output", { id: t.id })
              .then((path) => path && toast(_("Saved: {path}", { path })))
              .catch(failed)}>{_("Save the screen and scrollback…")}</button
        >
      {/if}
      {#if t && (views[k] || ((desks[k] || pages[k]) && !coopTab(t)))}
        <button class:sep={!views[k] || !!coopTab(t)} disabled={!t.id} onclick={() => screenshot(t)}><Icon name="monitor" />{_("Take a screenshot")}</button>
      {/if}
      <!-- Only the ring's owner shares: your own tabs, and not the kinds that can't be (the tooltip says why). -->
      {#if t && app.coop.ring?.owner && !standingBy() && !coopTab(t)}
        {@const on = app.coop.shared.includes(t.id)}
        {@const why = unshareable(t)}
        <button disabled={!t.id || (!on && !!why)} title={why || null} onclick={() => share(t, !on)}><Icon name="group" />{on ? _("Stop sharing") : _("Share with the ring")}</button>
      {/if}
      {#if t && inCode(t.session.kind)}
        <button
          disabled={!t.id}
          title={t.cwd ||
            (t.session.kind.type === "ssh"
              ? _("The shell doesn't report its folder, so your home folder on the host opens.")
              : _("The shell doesn't report its folder, so the tab's starting folder opens."))}
          onclick={() => openInCode(t)}><Icon name="folder-open" />{_("Open the folder in VS Code")}</button
        >
      {/if}
      <button class="sep" role="menuitemcheckbox" aria-checked={pin?.key === k} disabled={!t || tiling} onclick={() => togglePin(k)}><Icon name="pin" />{pin?.key === k ? _("Unpin from its pane") : _("Pin in its pane")}{@render keys("pin-tab")}</button>
      <button class="sep" onclick={() => group([k])}><Icon name="folder-plus" />{_("New group")}</button>
      {#each groups.filter((g) => g.id !== t?.group && inGroup(g).length) as g (g.id)}
        <button onclick={() => setGroup(k, g)}><SessionIcon icon={g.icon || GROUP_ICON} color={g.color} size={18} />{_("Move to {name}", { name: g.name })}</button>
      {/each}
      {#if t?.group}<button onclick={() => setGroup(k, null)}>{_("Take out of the group")}</button>{/if}
      <button class="sep" onclick={() => toBackground(k)}><Icon name="layers" />{_("Run in the background")}</button>
      {#if app.workspaces.length && app.settings}
        {@const s = app.settings}
        <button class="sep" role="menuitemcheckbox" aria-checked={s.tabs_by_workspace} onclick={() => (s.tabs_by_workspace = !s.tabs_by_workspace)}>
          {#if s.tabs_by_workspace}<Icon name="check" />{/if}{_("Only this workspace's tabs")}
        </button>
      {/if}
      <button class="sep" onclick={() => close(k)}><Icon name="x" />{_("Close tab")}{@render keys("close-tab")}</button>
      <button disabled={strip.length < 2} onclick={() => closeOthers(k)}>{_("Close other tabs")}</button>
      <button disabled={strip.at(-1)?.key === k} onclick={() => closeOthers(k, true)}>{_("Close tabs to the right")}</button>
    </div>
  {/if}
  {#if groupMenu}
    {@const g = groups.find((g) => g.id === groupMenu!.id)}
    {#if g}
      <div class="menu" {@attach menu(() => (groupMenu = null), groupMenu.x, groupMenu.y)}>
        <button onclick={() => (editGroup = $state.snapshot(g))}><Icon name="edit" />{_("Name, colour and icon…")}</button>
        <button onclick={() => (g.shut = !g.shut)}><Icon name={g.shut ? "folder-open" : "folder"} />{g.shut ? _("Unfold the group") : _("Fold the group")}</button>
        <button onclick={() => ungroup(g)}>{_("Ungroup")}</button>
        <button class="sep" onclick={() => closeGroup(g)}><Icon name="x" />{_("Close the group's tabs")}</button>
      </div>
    {/if}
  {/if}
  {#if editGroup}
    {@const ed = editGroup}
    <Modal title={_("Tab group")} width={610} onclose={() => ((editGroup = null), refocus())}>
      <div class="form">
        <span>{_("Name")}</span>
        <input bind:value={ed.name} maxlength="40" {@attach (el) => (el.focus(), el.select())} onkeydown={(e) => e.key === "Enter" && (e.preventDefault(), saveGroup())} />
        <Appearance bind:color={ed.color} bind:icon={ed.icon} fallbackIcon={GROUP_ICON} fallbackColor="var(--weak)" />
      </div>
      <div class="row">
        <button class="primary" onclick={saveGroup}>{_("Save")}</button>
        <button onclick={() => ((editGroup = null), refocus())}>{_("Cancel")}</button>
      </div>
    </Modal>
  {/if}
  {#if dropInto}
    {@const t = strip.find((t) => t.key === dropInto!.tab)}
    {@const g = groups.find((g) => g.id === (dropInto!.group ?? t?.group))}
    <!-- what letting go does, under the tab it's about -->
    <div class="join-hint" aria-hidden="true" style:left="{dropInto.x}px" style:top="{dropInto.y}px">{g ? _("Add to {name}", { name: g.name }) : _("New group with {name}", { name: t ? titleOf(t) : "" })}</div>
  {/if}
  {#if workspaceMenu}
    <WorkspacePicker x={workspaceMenu.x} y={workspaceMenu.y} width={workspaceMenu.w} onclose={() => ((workspaceMenu = null), refocus())} />
  {/if}
  {#if layoutsMenu}
    <div class="menu tasks-list under" {@attach menu(() => ((layoutsMenu = null), (menuQuery = "")), layoutsMenu.x, layoutsMenu.y)}>
      {#if app.store.layout.length > MENU_SEARCH}
        <input type="search" placeholder={_("Search layouts")} aria-label={_("Search layouts")} bind:value={menuQuery} onclick={(e) => e.stopPropagation()} {@attach (el) => el.focus()} />
      {/if}
      {#each app.store.layout.filter((l) => menuHas(l.name)) as l (l.name)}
        <div class="row task">
          <button class="grow" title={l.pane.map((s) => s.name).join(", ")} onclick={() => openLayout(l)}>
            <Icon name="grid-alt" /><span class="grow title">{l.name}</span><span class="weak">{l.pane.length}</span>
          </button>
          <button class="icon-only" title={_("Delete")} aria-label={_("Delete {name}", { name: l.name })} onclick={(e) => (e.stopPropagation(), deleteLayout(l.name))}><Icon name="trash" size={15} /></button>
        </div>
      {:else}
        <p class="weak none">{_("No saved layouts yet. Put sessions in panes, then save them as one.")}</p>
      {/each}
      <button disabled={!onScreen.length} onclick={() => ((naming = ""), (layoutsMenu = null))}><Icon name="plus" />{_("Save the panes as a layout…")}</button>
    </div>
  {/if}
  {#if profilesMenu}
    <div class="menu tasks-list under" {@attach menu(() => (profilesMenu = null), profilesMenu.x, profilesMenu.y)}>
      {#each profiles.list as p (p.id)}
        {@const here = p.id === profiles.current}
        <button aria-current={here ? "true" : undefined} disabled={p.missing} title={p.missing ? _("Its folder isn't there") : undefined} onclick={() => here || openProfile(p.id)}>
          <Icon name={here ? "check" : "identity"} color={marked(p.color)} /><span class="grow title">{p.name}</span>{#if p.open && !here}<span class="weak">{_("open")}</span>{/if}
        </button>
      {/each}
      <button class="sep" onclick={newProfile}><Icon name="plus" />{_("New profile…")}</button>
      <button onclick={() => openSettings("profiles")}><Icon name="cog" />{_("Manage profiles…")}</button>
    </div>
  {/if}
  {#if naming !== null}
    <Modal title={_("Save layout")} width={377} onclose={() => ((naming = null), refocus())}>
      <p class="weak">{_("{n} sessions: the ones on screen and those in tab groups, with their panes, sizes, names, colours and groups. Opening the layout puts each back where it was.", { n: laidOut.length })}</p>
      <input
        bind:value={naming}
        list="layout-names"
        maxlength="60"
        placeholder={_("e.g. Prod web tier")}
        aria-label={_("Layout name")}
        {@attach (el) => el.focus()}
        onkeydown={(e) => e.key === "Enter" && (e.preventDefault(), saveLayout(naming ?? ""))}
      />
      <datalist id="layout-names">{#each app.store.layout as l (l.name)}<option value={l.name}></option>{/each}</datalist>
      {#if app.store.layout.some((l) => l.name === naming?.trim())}<p class="weak">{_("Saving replaces the layout with this name.")}</p>{/if}
      <div class="row">
        <button class="primary" disabled={!naming?.trim()} onclick={() => saveLayout(naming ?? "")}>{_("Save")}</button>
        <button onclick={() => ((naming = null), refocus())}>{_("Cancel")}</button>
      </div>
    </Modal>
  {/if}
  {#if allTabs && strip.length}
    <!-- The keyboard starts in the search field when there are many, else on the tab in use, so the arrows step
         from where you are. -->
    <div
      class="menu tasks-list all-tabs"
      aria-label={_("All tabs")}
      {@attach menu(() => ((allTabs = null), (menuQuery = "")), allTabs.x, allTabs.y)}
      {@attach (el) => (el.querySelector(".current")?.scrollIntoView({ block: "nearest" }), el.querySelector<HTMLElement>("input, .current")?.focus({ preventScroll: true }))}
    >
      {#if strip.length > MENU_SEARCH}
        <input type="search" placeholder={_("Search tabs")} aria-label={_("Search tabs")} bind:value={menuQuery} onclick={(e) => e.stopPropagation()} />
      {/if}
      {#each strip.filter((t) => menuHas(titleOf(t))) as t (t.key)}
        {@const look = lookOf(t.session)}
        <button
          class:current={t.key === panes[focus]}
          aria-current={t.key === panes[focus] ? "true" : undefined}
          style:--kind={t.alive ? look.color : "var(--warn)"}
          title={tipOf(t)}
          onclick={() => ((allTabs = null), (menuQuery = ""), show(t.key))}
        >
          {#if t.alive}<SessionIcon icon={look.icon} size={15} still={look.still} />{:else}<Icon name="error" size={15} />{/if}
          <span class="grow title">{titleOf(t)}</span>
        </button>
      {/each}
    </div>
  {/if}
  {#if showTasks && tasks.length}
    <div class="menu tasks-list" {@attach menu(() => (showTasks = null), showTasks.x, showTasks.y)}>
      {#each tasks as t (t.key)}
        {@const look = lookOf(t.session)}
        <div class="row task" style:--kind={look.color}>
          <button class="grow" title={_("Bring back into a tab")} onclick={() => show(t.key)}>
            <SessionIcon icon={look.icon} size={15} /><span class="grow title">{titleOf(t)}</span>
            <span class="weak">
              {t.closed ? _("closed, ends in {n} s", { n: Math.max(0, Math.ceil((t.closed - clock) / 1000)) }) : t.detached ? _("in its own window") : t.alive ? _("running") : _("done")}
            </span>
          </button>
          <!-- a closed one was asked about already: this ends it now -->
          <button class="icon-only" title={_("Close")} aria-label={_("Close")} onclick={() => close(t.key, !!t.closed)}><Icon name="x" size={15} /></button>
        </div>
      {/each}
    </div>
  {/if}
  {#if app.unkept && app.locked === null && !lock.locked}
    <!-- Not a note, which the next ones push away: nobody would miss it until everything was gone. -->
    <Modal title={_("Your sessions won't open next time")} width={377} onclose={() => (app.unkept = false)}>
      <p>{_("xtermium encrypts what you save, and this computer has nowhere to keep the key: its keychain isn't available. Set a recovery passphrase now. Without one, what you save can't be read again after xtermium closes.")}</p>
      <div class="row">
        <button class="primary" {@attach (el) => el.focus()} onclick={() => ((app.unkept = false), openSettings("security"))}>{_("Set a passphrase")}</button>
        <button onclick={() => (app.unkept = false)}>{_("Not now")}</button>
      </div>
    </Modal>
  {/if}
  {#if editor}<SessionEditor session={editor.session} index={editor.index} onclose={() => (editor = null)} onconnect={open} onadded={added} />{/if}
  {#if portsAt && app.locked === null && !lock.locked}
    {@const t = tabs.find((t) => t.key === portsAt!.key)}
    {#if t && t.id && !t.closed}
      {#key t.id}<Ports tab={t.id} name={titleOf(t)} x={portsAt.x} y={portsAt.y} onclose={() => (portsAt = null)} onopen={openForwarded} />{/key}
    {/if}
  {/if}
  {#if showTunnels}<Tunnels start={editTunnel} onclose={() => ([showTunnels, editTunnel] = [false, null])} />{/if}
  <HandoffEdit />
  {#if app.showSettings}<Settings onclose={() => (app.showSettings = false)} onrun={runInShell} />{/if}
  {#if customCss}
    <Modal title={_("custom.css changed")} width={377} onclose={() => keepCustomCss(false)}>
      <p>{_("Your custom.css isn't the one you kept. It's on now: keep this look?")}</p>
      <p class="weak">{_("Without an answer it comes off in {s} s.", { s: customCss.left })}</p>
      <div class="row">
        <button class="primary" onclick={() => keepCustomCss(true)}>{_("Keep it")}</button>
        <button {@attach (el) => el.focus()} onclick={() => keepCustomCss(false)}>{_("Take it off")}</button>
      </div>
    </Modal>
  {/if}
  {#if showImport}<Import onclose={() => (showImport = false)} />{/if}
  {#if showExport}<Export onclose={() => (showExport = false)} />{/if}
  {#if broadcastAlone}
    <Modal title={_("Broadcast")} width={377} onclose={() => ((broadcastAlone = false), refocus())}>
      <p class="note">
        {_("Broadcast sends what you type to every open terminal at once. It needs at least two terminals: open them first, then turn it on.")}
      </p>
      <div class="row"><button class="primary" {@attach (el) => el.focus()} onclick={() => ((broadcastAlone = false), refocus())}>{_("OK")}</button></div>
    </Modal>
  {/if}
  {#if app.sync.conflict}
    {@const c = app.sync.conflict}
    {@const resolve = (choice: "local" | "remote") => {
      const pass = app.sync.pass || undefined;
      app.sync.conflict = null;
      syncNow(pass, choice).catch((e) => (app.status = _("Sync: {error}", { error: String(e) })));
    }}
    <Modal title={_("Sync conflict")} width={610} onclose={() => (app.sync.conflict = null)}>
      <p class="note">
        {_("Your sessions changed both on this device and in the cloud since they were last in sync. Choose which copy to keep: the other one is replaced, nothing is merged.")}
      </p>
      <div class="sides">
        {@render syncSide(_("This device"), c.local, false)}
        {@render syncSide(_("Cloud"), c.remote, true)}
      </div>
      <div class="row">
        <button class="primary" {@attach (el) => el.focus()} onclick={() => resolve("local")}>{_("Keep this device's copy")}</button>
        <button onclick={() => resolve("remote")}>{_("Use the cloud copy")}</button>
        <button class="flat" onclick={() => (app.sync.conflict = null)}>{_("Decide later")}</button>
      </div>
      <p class="weak">{_("Deciding later leaves both as they are; the next sync asks again.")} {_("Using the cloud copy keeps a restore point of this device's first.")}</p>
    </Modal>
  {/if}
  {#if showPalette}
    <Palette
      bind:this={palette}
      start={paletteFilter}
      tabs={tabs.map((t) => ({ ...t, title: titleOf(t), session: t.color ? { ...t.session, color: t.color } : t.session }))}
      onaction={run}
      onsnippet={runSnippet}
      onlayout={openLayout}
      ontunneledit={(i) => ([editTunnel, showTunnels] = [i, true])}
      onsnippetedit={(i) => ([editSnippet, showSnippets] = [i, true])}
      onopen={open}
      onshow={show}
      onclose={() => {
        showPalette = false;
        refocus();
      }}
    />
  {/if}
  {#if guidePop && app.settings?.guide && strip.length}
    <!-- Getting started away from the start screen. A `.menu`, so website views step aside for it
         and it takes the keys (Escape or Tab closes it); a step picked closes it, then is done. -->
    <div
      class="menu guide-pop"
      style:inset-inline-end="{guidePop.end}px"
      style:top="{guidePop.top}px"
      {@attach menu(closeGuide)}
    >
      <Guide
        inset
        onstep={(s) => {
          closeGuide();
          guideStep(s);
        }}
        onimport={() => {
          closeGuide();
          showImport = true;
        }}
      />
    </div>
  {/if}
  {#if showSnippets}
    <Snippets start={editSnippet} target={snippetTarget ? titleOf(snippetTarget) : ""} broadcast={broadcasting} onrun={(s) => runSnippet(s)} onclose={() => (([showSnippets, editSnippet] = [false, null]), refocus())} />
  {/if}
  {#if app.signIn}<SignIn />{/if}
  {#if app.showCredentials}<Credentials onclose={() => (app.showCredentials = false)} />{/if}
  {#if app.showSend}<Send intent={app.showSend} onclose={() => ((app.showSend = false), refocus())} />{/if}
  {#if app.showCoop}<Coop tabs={shareable} onshow={showRemote} onclose={() => ((app.showCoop = false), refocus())} />{/if}
  {#if asking}
    {@const a = asking}
    {@const names = Object.keys(a.values)}
    <Modal title={_("Run {name}", { name: a.snippet.name })} width={377} onclose={() => ((asking = null), refocus())}>
      <!-- Each Enter here and in the dialogs below stops at its field: the keyboard is back in the
           terminal before the key's keypress, which would land there (and run a snippet that isn't meant to). -->
      <div class="form">
        {#each names as n, i (n)}
          <span>{n}</span>
          <input
            bind:value={a.values[n]}
            {@attach (el) => void (i === 0 && el.focus())}
            onkeydown={(e) => e.key === "Enter" && i === names.length - 1 && (e.preventDefault(), runSnippet(a.snippet, $state.snapshot(a.values)))}
          />
        {/each}
      </div>
      <code class="preview">{fillIn(a.snippet.text, a.values)}</code>
      <div class="row">
        <button class="primary" onclick={() => runSnippet(a.snippet, $state.snapshot(a.values))}><Icon name="play" />{_("Run")}</button>
        <button onclick={() => ((asking = null), refocus())}>{_("Cancel")}</button>
      </div>
    </Modal>
  {/if}
  {#if leaving}
    {@const l = leaving}
    <Modal title={l.exit ? _("Quit xtermium?") : _("Close this window?")} width={377} onclose={keepEditing}>
      {#if unsavedTabs.length}<p>{_("These files have changes that aren't saved: {names}", { names: unsavedTabs.map(titleOf).join(", ") })}</p>{/if}
      {#if workingTabs.length}<p>{workingText(workingTabs.map((t) => ({ n: t.working ?? 0, over: t.over ?? "" })))}</p>{/if}
      {#if l.sending}<p>{_("Files are being sent or received ({n}). Quitting stops them until you open xtermium again.", { n: l.sending })}</p>{/if}
      {#if l.error}<p class="error" role="alert">{l.error}</p>{/if}
      {#if unsavedTabs.length}
        <div class="row wrap">
          <button class="primary" onclick={() => leave(true)}>{l.exit ? _("Save all and quit") : _("Save all and close")}</button>
          <button class="danger" onclick={() => leave(false)}>{l.exit ? _("Quit without saving") : _("Close without saving")}</button>
          <button {@attach (el) => el.focus()} onclick={keepEditing}>{_("Keep editing")}</button>
        </div>
      {:else}
        <!-- Enter lets the transfers be when one is written over a file that was there: that can't be undone. -->
        {@const over = workingTabs.some((t) => t.over)}
        <div class="row">
          <button class="primary danger" {@attach (el) => void (!over && el.focus())} onclick={() => leave(false)}>{workingTabs.length ? _("Stop anyway") : _("Quit anyway")}</button>
          <button {@attach (el) => void (over && el.focus())} onclick={keepEditing}>{over ? _("Let it finish") : _("Cancel")}</button>
        </div>
      {/if}
    </Modal>
  {/if}
  {#if discarding.length}
    {@const d = discarding[0]}
    {@const t = d.t}
    <Modal title={d.again ? _("Reconnect {name}?", { name: titleOf(t) }) : _("Close {name}?", { name: titleOf(t) })} width={377} onclose={() => discard(d, "keep")}>
      <p>{d.again ? _("Its changes aren't saved. Reading the file again loses them.") : _("Its changes aren't saved. Closing the tab loses them.")}</p>
      <!-- Drawn anew for each tab, so the keyboard starts on Keep editing every time. -->
      {#key t.key}
        <div class="row">
          <button class="primary" onclick={() => discard(d, "save")}>{d.again ? _("Save and reconnect") : _("Save and close")}</button>
          <button class="danger" onclick={() => discard(d, "lose")}>{d.again ? _("Reconnect without saving") : _("Close without saving")}</button>
          <button data-enter {@attach (el) => el.focus()} onclick={() => discard(d, "keep")}>{_("Keep editing")}</button>
        </div>
      {/key}
    </Modal>
  {/if}
  {#if stopping.length}
    {@const s = stopping[0]}
    {@const over = !!s.over}
    <Modal title={s.again ? _("Reconnect {name}?", { name: titleOf(s.t) }) : _("Close {name}?", { name: titleOf(s.t) })} width={377} onclose={() => stopFor(s, false)}>
      <p>{workingText([s])}</p>
      <!-- Drawn anew for each tab, so the keyboard starts on the right button every time. -->
      {#key s.t.key}
        <div class="row">
          <!-- Enter lets it be when that can't be undone (a file written over); else it does the obvious thing, as Close tab does. -->
          <button class="primary danger" {@attach (el) => void (!over && el.focus())} onclick={() => stopFor(s, true)}>{over ? _("Stop anyway") : s.again ? _("Reconnect tab") : _("Close tab")}</button>
          <button {@attach (el) => void (over && el.focus())} onclick={() => stopFor(s, false)}>{over ? _("Let it finish") : _("Cancel")}</button>
        </div>
      {/key}
    </Modal>
  {/if}
  {#if closing}
    {@const t = closing}
    <Modal title={_("Close {name}?", { name: titleOf(t) })} width={377} onclose={() => ((closing = null), refocus())}>
      <p>{_("The session is still running. Closing the tab stops it, and ends it forcefully if it hasn't stopped after a few seconds.")}</p>
      <div class="row">
        <button class="primary danger" {@attach (el) => el.focus()} onclick={() => (close(t.key, true), (closing = null))}>{_("Close tab")}</button>
        <button onclick={() => ((closing = null), refocus())}>{_("Cancel")}</button>
      </div>
      <p class="weak"><button class="link quiet" onclick={() => openSettings("general")}>{_("Settings › General turns this question off.")}</button></p>
    </Modal>
  {/if}
  {#if app.locked !== null}
    <Modal title={_("Unlock your sessions")} width={377}>
      {#if app.locked}
        <p>{_("Your sessions and settings are encrypted, and this computer's keychain doesn't hold the key. Enter your recovery passphrase to unlock them.")}</p>
        <input type="password" bind:value={unlockPass} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && unlockPass && unlock()} />
        {#if unlockError}<p class="error">{unlockError}</p>{/if}
        <div class="row">
          <button class="primary" disabled={!unlockPass || unlocking} onclick={unlock}>{#if unlocking}<Icon name="loader-alt" spin />{/if}{_("Unlock")}</button>
        </div>
      {:else}
        <p>{_("Your sessions and settings are encrypted, but the key is missing from this computer's keychain and no recovery passphrase was set. They can't be opened.")}</p>
      {/if}
      <details bind:open={confirmStartOver}>
        <summary class="weak">{_("Start over without them")}</summary>
        <p>{_("The unreadable files are kept next to the new ones (ending in .unreadable), so a backup of the key could still open them later.")}</p>
        <div class="row"><button onclick={startOver}><Icon name="trash" />{_("Start over")}</button></div>
      </details>
    </Modal>
  {/if}
  {#if asks.length && !lock.locked}
    {#key asks[0].id}<AgentAsk q={asks[0]} onanswer={(a) => answerAsk(asks[0].id, a)} />{/key}
  {/if}
  {#if prompts.length}
    {@const p = prompts[0]}
    <!-- The backend's questions are in English; their titles are known words. -->
    <!-- Escape (or ×) answers no: Cancel, or Reject for a host key. -->
    <Modal title={_(p.title)} width={377} onclose={() => answer(false)}>
      <!-- Drawn anew for each question, so its field or button takes the keyboard, and nothing typed for one answers the next. -->
      {#key p.id}
      <!-- A fingerprint is compared character by character: in the mono, on a line of its own. -->
      {@const lines = p.text.split("\n")}
      <div class="prompt" {@attach () => untrack(() => hush(p.input !== null))}>
        {#each lines as line, i (i)}<div>{#if line.startsWith("SHA256:") || lines[i - 1]?.endsWith("SHA256:")}<code>{line}</code>{:else}{line || " "}{/if}</div>{/each}
      </div>
      {#if p.input !== null}
        <input type={p.input ? "password" : "text"} bind:value={p.answer} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && (e.preventDefault(), answer(true))} />
        {#if p.input && p.keep}
          <label class="check"><input type="checkbox" bind:checked={p.remember} />{_(p.keep)}</label>
        {:else if p.input && p.title === "Password"}
          <label class="check"><input type="checkbox" bind:checked={p.remember} />{_("Remember the password")}</label>
        {/if}
        <div class="row"><button class="primary" onclick={() => answer(true)}>{_("Continue")}</button><button onclick={() => answer(false)}>{_("Cancel")}</button></div>
      {:else if p.title === "Touch your security key"}
        <!-- Nothing to answer here, only on the key (fido.rs): it closes by itself once touched. -->
        <div class="row"><Icon name="loader-alt" spin /><span class="weak grow">{_("Waiting for the security key…")}</span><button onclick={() => answer(false)}>{_("Cancel")}</button></div>
      {:else if p.yes && p.no}
        <!-- A question that sets its own buttons is one where yes costs something: Enter takes the no. -->
        <div class="row"><button data-enter {@attach (el) => el.focus()} onclick={() => answer(false)}>{_(p.no)}</button><button onclick={() => answer(true)}>{_(p.yes)}</button></div>
      {:else}
        <!-- Enter trusts a host, server or BMC seen for the first time, as ssh's "yes" does (the
             owner's call), and the new key of one that changed, whose question shows the old and
             the new fingerprint to compare first (ssh.rs, rdp.rs, kvm). -->
        <div class="row"><button class="primary" data-enter {@attach (el) => el.focus()} onclick={() => answer(true)}>{_("Trust")}</button><button onclick={() => answer(false)}>{_("Reject")}</button></div>
      {/if}
      {/key}
    </Modal>
  {/if}
{/if}

<!-- The bar's centre says where the keyboard goes, the focused tab, and opens the palette, which goes anywhere else. Locked, it says nothing. -->
<TitleBar newWindow={lock.locked ? undefined : () => void invoke("window_new").catch(failed)}>
  <!-- The centre: what has the keyboard (a way into the palette), and the workspace's picker. Locked, nothing. -->
  {#if ready && app.locked === null && !lock.locked}
    {@const ws = _("Workspace: {name}", { name: app.workspace || _("Default") })}
    <div class="finder">
      <!-- Lock, once a way to unlock is set, just before the field: it acts on the whole window, as
           the field does. The other tools are on the activity bar under the mark. -->
      {#if lock.info && (lock.info.password || lock.info.pin || lock.info.passkey || lock.info.biometrics)}
        <button class="flat icon-only bar-tool lock-now" tabindex="-1" onclick={() => run("lock")} title={tip(_("Lock xtermium"), "lock")} aria-label={_("Lock xtermium")}><Icon name="lock-alt" size={18} /></button>
      {/if}
      <div class="field" class:tinted-field={!!app.store.color} style:--ws={app.store.color || null}>
        <button class="flat where" tabindex="-1" title={tip(_("Command palette"), "palette")} onclick={() => run("palette")}>
          {#if activeTab}
            {@const look = lookOf(activeTab.session)}
            {#if activeTab.alive}<SessionIcon icon={look.icon} color={look.color} size={16} still />{:else}<Icon name="error" size={16} color="var(--warn)" />{/if}
            <span class="name">{titleOf(activeTab)}</span>
            <!-- the shell's or page's own title, when it says more than the name -->
            {#if activeTab.title && activeTab.title !== titleOf(activeTab)}<span>{activeTab.title}</span>{/if}
          {:else}
            <span>{_("Type a command, a session, or user@host to connect")}</span>
          {/if}
        </button>
        <button class="flat workspace" class:on={!!workspaceMenu} tabindex="-1" aria-haspopup="dialog" aria-expanded={!!workspaceMenu} title={ws} aria-label={ws} onclick={toggleWorkspaces}>
          <span class="ws-name">{app.workspace || _("Default")}</span><Icon name="chevron-down" size={18} />
        </button>
      </div>
    </div>
  {/if}
  <!-- Beside the mark: what reaches past any one session, tunnels and the saved layouts. -->
  {#snippet start()}
    {#if ready && app.locked === null && !lock.locked}
      <button class="flat icon-only bar-tool" tabindex="-1" class:on={showTunnels} onclick={() => (showTunnels = !showTunnels)} title={tip(_("SSH tunnels"), "tunnels")} aria-label={_("SSH tunnels")}><Icon name="transfer-alt" size={18} /></button>
      <button class="flat icon-only bar-tool" tabindex="-1" class:on={!!layoutsMenu} onclick={(e) => (layoutsMenu = under(e, layoutsMenu))} title={_("Saved layouts: sessions opened together in panes")} aria-label={_("Saved layouts")} aria-haspopup="menu" aria-expanded={!!layoutsMenu}><Icon name="grid-alt" size={18} /></button>
      {#if profile}
        {@const name = _("Profile: {name}", { name: profile.name })}
        <button class="flat profile" tabindex="-1" class:on={!!profilesMenu} onclick={(e) => (loadProfiles(), (profilesMenu = under(e, profilesMenu)))} title={name} aria-label={name} aria-haspopup="menu" aria-expanded={!!profilesMenu}>
          <Icon name="identity" color={marked(profile.color)} size={18} /><span class="ws-name">{profile.name}</span><Icon name="chevron-down" size={18} />
        </button>
      {/if}
    {/if}
  {/snippet}
  {#snippet end()}
    {#if ready && app.locked === null && !lock.locked}
      <div class="layouts" role="group" aria-label={_("Layout")}>
        {#each LAYOUTS as [l, name] (l)}
          <button class="flat icon-only bar-tool" tabindex="-1" class:on={layout === l} title={tip(l === "dynamic" ? `${_(name)} (${[shortcut("split-right"), shortcut("split-down")].filter(Boolean).join(", ")})`.replace(" ()", "") : _(name), `layout-${l}`)} aria-label={_(name)} aria-pressed={layout === l} onclick={() => pickLayout(l)}>{@render layoutGlyph(l)}</button>
        {/each}
      </div>
    {/if}
  {/snippet}
</TitleBar>
<LockScreen />

<div class="toasts" aria-live="polite">
  <!-- gone a little faster than it came -->
  {#each toasts as t (t.id)}
    <div class="toast" out:fade={{ duration: still() ? 0 : 100 }}>
      <span><Keys text={t.text} /></span>
      {#if t.action}{@const act = t.action}<button class="link" onclick={() => (dismiss(t.id), act.run())}>{act.label}</button>{/if}
    </div>
  {/each}
</div>

<style>
  /* Rounded panels floating on the window, like a modern code editor: the sidebar, the tab bar,
     each pane under it, and the file panel beside the panes, the window's dark showing between them. Nothing boxes
     the tab bar and its panes in. The activity bar sits on the window itself, beside them, as the
     title bar does above. The splitter is the gap between the sidebar and the tabs. */
  .app {
    /* Merged, the panels' outer lines fall just outside the window: the window's edge is theirs. */
    height: calc(100% + var(--seam));
    margin-inline: calc(-1 * var(--seam));
    display: flex;
    padding: 0 var(--panel-gap) var(--panel-gap); /* the title bar is the room above */
  }
  .rack,
  .strip,
  .files {
    border: 1px solid var(--line);
    border-radius: var(--r-window);
    overflow: hidden;
  }

  /* ---- the session rack (sidebar) ---- */
  /* A panel like the tabs' beside it, a gap from the activity bar on the window, in the work
     area's own colour (`bg`, as the terminals and the start screen), so the two read as one. */
  /* the sidebar, and the file panel, come in from their side of the window */
  .rack {
    --in: -13px;
  }
  .files {
    --in: 13px;
  }
  .rack,
  .files {
    animation: panel-in var(--glide) var(--ease-out);
  }
  :global([dir="rtl"]) .rack {
    --in: 13px;
  }
  :global([dir="rtl"]) .files {
    --in: -13px;
  }
  @keyframes panel-in {
    from {
      opacity: 0;
      translate: var(--in) 0;
    }
  }
  .rack {
    flex: none;
    display: flex;
    flex-direction: column;
    position: relative;
    min-width: 0;
    background: rgba(var(--bg-rgb), var(--chrome-alpha));
  }
  .status {
    gap: var(--gap);
    margin: 0 5px 5px;
    padding: 2px;
    padding-inline-start: 8px;
    border-radius: var(--r-control);
    background: rgba(var(--deep-rgb), 1);
    font-size: var(--t-s);
    color: var(--weak);
    /* a message arriving at the foot of the sidebar: noticed, without a jolt */
    animation: fade-in var(--move) var(--ease-out);
  }
  /* a warning wraps, so all of it is read without a pointer */
  .status :is(span, .link) {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 8;
    line-clamp: 8;
    min-width: 0;
    overflow: hidden;
    overflow-wrap: anywhere;
    text-align: start;
  }
  /* ---- the activity bar: the window's tools in a column down its edge, as in a code editor ---- */
  /* On the window, no panel, like the title bar above it. As wide as its 26px buttons, so it stands
     the panels' gap from the window's edge and from the sidebar, as the panels do from each other;
     the mark above is as wide and as far in (TitleBar.svelte), so the buttons centre under it. */
  .activity {
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    width: var(--control);
    /* the first button level with the tab strip, inside the panels' 1px edge; a gap from them */
    padding-block: 1px 2px;
    margin-inline: calc(var(--rim) - var(--panel-gap) + var(--seam)) var(--rim);
  }
  /* Rows as tall as the tab strip, the icons stepping back like the bar's until pointed at; no
     slab under the pointer. The one that's showing (Sessions open, a menu up) is in full ink with
     an amber mark at the bar's edge: you are here. */
  .activity :global(button) {
    position: relative;
    width: 100%;
    height: var(--bar);
    min-height: 0;
    padding: 0;
    justify-content: center;
    border: 0;
    border-radius: var(--r-control);
  }
  .activity :global(button:not(.primary)) {
    background: none;
    color: var(--weak);
  }
  .activity :global(button:not(.primary):hover:not(:disabled)) {
    background: none;
    color: var(--fg);
  }
  /* what's showing wears the amber, its icon as the mark beside it and the + above: you are here.
     The fill's amber on both themes (the text accent `--gold` deepens to bronze on light). */
  .activity :global(button.on),
  .activity :global(button.on:hover:not(:disabled)) {
    background: none;
    color: var(--gold-fill);
  }
  /* on light the amber icon is 1.8:1 on white, under the 3:1 a graphic asks: it takes the ink, as
     Lock does in the title bar, and the amber mark at the edge still says where you are */
  :global(:root[data-theme="light"]) .activity :global(button.on),
  :global(:root[data-theme="light"]) .activity :global(button.on:hover:not(:disabled)) {
    color: var(--fg);
  }
  /* New session, the bar's one call to act: the primary button's amber fill and dark glyph
     (app.css, hover and the light theme included), a control-sized square centred in its row */
  .activity .new {
    align-self: center;
    width: var(--control);
    height: var(--control);
    margin-block: calc((var(--bar) - var(--control)) / 2);
  }
  /* new sessions not yet seen: a count on the icon's trailing foot, in the primary's amber, a
     little out past the bar's edge into the gap so it covers less of the icon */
  .activity .badge {
    position: absolute;
    inset-block-end: 3px;
    inset-inline-end: -3px;
    min-width: 13px;
    height: 13px;
    padding: 0 3px;
    border-radius: var(--r-window); /* over half its 13px: a pill */
    background: var(--gold-fill);
    color: var(--gold-fill-ink);
    font-size: var(--t-s);
    font-weight: 600;
    line-height: 13px;
    text-align: center;
    font-variant-numeric: tabular-nums;
    /* each new count: a ring widens out of it and fades, three times, as the progress button's
       first showing does (`guide-nudge`), so a glance at the bar finds it; none under reduced motion,
       where the count alone says it */
    animation: guide-nudge 1.2s var(--ease-out) 3;
  }
  /* the mark at the window's own edge, out in the gap, as a code editor has it */
  .activity :global(button.on)::before {
    content: "";
    position: absolute;
    inset-block: 8px;
    inset-inline-start: calc(-1 * var(--rim));
    width: 2px;
    background: var(--gold-fill);
  }
  /* Getting started's progress at the tab bar's end: a ring filling with the steps done, the
     name and the count, on an amber wash with an amber edge (the accent as a fill, as a picked
     button wears it) so it stands out from the quiet tools beside it: it's where the list went. */
  .tools .guide-button {
    flex: none;
    gap: var(--gap);
    padding: 2px 8px 2px 5px;
    border: 1px solid var(--picked-line);
    background: var(--gold-soft);
    color: var(--fg);
    font-size: var(--t-s);
    font-weight: 500;
  }
  .tools .guide-button:hover:not(:disabled),
  .tools .guide-button.open {
    background: var(--picked);
    color: var(--fg);
  }
  .guide-button .count {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  /* a ring widening out of its edge and fading, twice */
  .guide-button.nudge {
    animation: guide-nudge 1.2s var(--ease-out) 2;
  }
  @keyframes guide-nudge {
    from {
      box-shadow: 0 0 0 0 color-mix(in srgb, var(--gold-fill) 70%, transparent);
    }
    to {
      box-shadow: 0 0 0 8px transparent;
    }
  }
  .steps-ring {
    flex: none;
    width: 16px;
    height: 16px;
    rotate: -90deg;
    fill: none;
    /* the track, what's left to do: a hairline's `--line` vanished on the amber wash */
    stroke: color-mix(in srgb, var(--weak) 55%, transparent);
    stroke-width: 2;
  }
  .steps-ring .fill {
    stroke: var(--gold-fill);
    stroke-linecap: round;
  }
  /* the list away from the start screen, hanging from the tab bar's end over the panes */
  .guide-pop {
    width: min(377px, calc(100vw - 2 * 13px));
    max-height: calc(100vh - var(--titlebar) - var(--bar) - 3 * 13px);
    overflow: auto;
    padding: 0;
  }
  /* placed by its end already: not moved back by its width, as a menu at the pointer is (app.css) */
  :global([dir="rtl"]) .guide-pop {
    translate: none;
  }
  .rack :global(.on) {
    color: var(--gold);
  }
  .splitter {
    position: relative;
    z-index: 2;
    width: var(--panel-gap);
    margin-inline-end: calc(-1 * var(--seam));
    flex: none;
    cursor: col-resize;
  }
  /* as wide as the gap, and where that is too thin to grab, 5px about the line */
  .splitter::before {
    content: "";
    position: absolute;
    inset-block: 0;
    inset-inline: min(0px, calc((var(--panel-gap) - 5px) / 2));
  }
  /* ---- the title bar: the mark with tunnels and saved layouts, Lock and the field in the centre, the layouts at the end ---- */
  /* the bar's own tools step back like its text until pointed at */
  .bar-tool:not(.on, :hover) {
    color: inherit;
  }
  /* every control in the bar is a square as tall as the field, so the row shares one top and
     bottom edge */
  .bar-tool {
    width: var(--control);
    height: var(--control);
    min-height: 0;
    padding: 0;
    justify-content: center;
  }
  /* the field: never so wide that no bar is left to drag the window by */
  .finder {
    position: relative;
    display: flex;
    align-items: center;
    gap: 3px;
    min-width: 0;
  }
  .field {
    display: flex;
    align-items: stretch;
    width: clamp(233px, 38vw, 610px);
    min-width: 0;
    height: var(--control);
    border: 1px solid var(--field-line);
    border-radius: var(--r-control);
    /* The second layer over the bar's ground, as a panel is: solid, it stood out as a slab on a
       see-through window or over a background, on dark as on light. Its text is ink (`--bar-ink`). */
    background: rgba(var(--deep-rgb), var(--chrome-alpha));
    overflow: hidden;
  }
  .field:hover {
    border-color: color-mix(in srgb, var(--fg) 25%, var(--field-line));
  }
  /* the focused tab, its type's icon and its name, centred; a way into the palette */
  .where {
    flex: 1;
    min-width: 0;
    min-height: 0;
    justify-content: center;
    padding: 0 8px;
    border: 0;
    border-radius: 0;
    color: inherit;
  }
  .where:hover {
    color: var(--fg);
  }
  .where span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .where .name {
    flex: none;
    max-width: 233px;
    color: var(--fg);
    font-weight: 500;
  }
  /* the name and its icon are one thing; what the shell says of itself stands a little off */
  .where .name + span {
    margin-inline-start: 3px;
  }
  /* the workspace in use and its menu, at the field's end behind a line; a long name gives way */
  .workspace {
    flex: none;
    max-width: 144px;
    min-height: 0;
    gap: 3px;
    padding: 0 3px 0 8px;
    color: inherit;
    border: 0;
    border-inline-start: 1px solid var(--line);
    border-radius: 0;
    justify-content: center;
  }
  /* the profile this window belongs to, beside the tools: only its icon wears its colour */
  .profile {
    max-width: 144px;
    height: var(--control);
    min-height: 0;
    gap: 3px;
    padding: 0 3px 0 5px;
    margin-inline-start: 5px;
  }
  .profile:not(.on, :hover) {
    color: inherit;
  }
  /* a narrow window: the field needs the room more than the profile's name (its tooltip and menu
     have it) or the tools' gaps */
  @media (max-width: 754px) {
    .profile {
      width: var(--control);
      margin-inline-start: 0;
      padding: 0;
      justify-content: center;
    }
    .profile .ws-name,
    .profile .ws-name + :global(.icon) {
      display: none;
    }
    .layouts {
      gap: 0;
    }
  }
  .ws-name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  :global([dir="rtl"]) .workspace {
    padding: 0 8px 0 3px;
  }
  /* The workspace in use wears its colour here (the picker sets it): the field's edge, a faint
     wash and its arrow, so two workspaces aren't taken for each other at a glance. */
  .tinted-field {
    border-color: color-mix(in srgb, var(--ws) 55%, var(--field-line));
    background: color-mix(in srgb, var(--ws) 13%, rgba(var(--deep-rgb), var(--chrome-alpha)));
  }
  .tinted-field .workspace {
    border-inline-start-color: color-mix(in srgb, var(--ws) 34%, var(--line));
    color: var(--ws);
  }
  /* a layout's drawing as a menu item's icon, as wide as the others */
  .split {
    display: inline-flex;
    flex: none;
    width: var(--icon);
    justify-content: center;
  }
  .split :global(svg) {
    flex: none;
    width: var(--icon);
  }
  .layouts {
    display: flex;
    gap: 3px;
  }
  /* Lock, flat like the bar's other tools: a 26px square, its 18px glyph centred so the hover's
     slab sits on it. It hangs 8px before the field's leading edge rather than taking room in the
     row, so the field stays centred on the window whether or not a lock is set. */
  .lock-now {
    position: absolute;
    inset-inline-end: calc(100% + 8px);
    width: var(--control);
    padding-inline: 0;
    justify-content: center;
  }
  /* in amber on dark, the accent's fill (the activity bar's + is that amber as a fill), and in the
     text's black on light, where the amber is too faint on white; at rest and under the pointer */
  .lock-now,
  .lock-now.bar-tool:not(.on, :hover) {
    color: var(--gold-fill);
  }
  :global(:root[data-theme="light"]) .lock-now,
  :global(:root[data-theme="light"]) .lock-now.bar-tool:not(.on, :hover) {
    color: var(--fg);
  }

  /* ---- tabs and view tools share one strip ---- */
  .center {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  /* editor-style tab bar, a panel of its own over the panes: flat 34px tabs split by lines, inside
     its 1px edge */
  .strip {
    position: relative;
    display: flex;
    align-items: stretch;
    gap: 8px;
    height: calc(var(--bar) + 2px);
    flex: none;
    background: rgba(var(--panel-rgb), var(--chrome-alpha));
  }
  /* the tabs and the arrows over their ends. At an end with tabs past it the tabs are hidden under
     the arrow (`--edge`, its width) and fade in over `--fade` after it; a tab scrolled into view
     stops clear of both. */
  .tabs-wrap {
    --edge: var(--control);
    --fade: 21px;
    position: relative;
    flex: 1;
    min-width: 0;
    display: flex;
    container-type: inline-size;
  }
  .tabs {
    flex: 1;
    min-width: 0;
    display: flex;
    /* no room round a tab: each fills the strip's height, the first starts at its edge, and two touch */
    align-items: stretch;
    overflow-x: auto;
    scrollbar-width: none;
    --hide-start: 0px;
    --fade-start: 0px;
    --hide-end: 0px;
    --fade-end: 0px;
    --toward: right;
    scroll-padding-inline: calc(var(--edge) + var(--fade));
  }
  :global([dir="rtl"]) .tabs {
    --toward: left;
  }
  /* tabs past an end: hidden under its arrow, then fading in, so the strip reads as going on */
  .tabs.over-start {
    --hide-start: var(--edge);
    --fade-start: var(--fade);
  }
  .tabs.over-end {
    --hide-end: var(--edge);
    --fade-end: var(--fade);
  }
  .tabs-step {
    position: absolute;
    z-index: 1;
    top: 0;
    bottom: 0;
    /* over the fade too, which shows a tab's X: a click there goes this way, it closes nothing */
    width: calc(var(--edge) + var(--fade));
    padding: 0;
    border-radius: 0;
    color: var(--fg);
  }
  /* the chevron in the outer part, over the hidden tabs; the faded ones show through the rest */
  .tabs-step.start {
    inset-inline-start: 0;
    padding-inline-end: var(--fade);
  }
  .tabs-step.end {
    inset-inline-end: 0;
    padding-inline-start: var(--fade);
  }
  .tabs-step:hover:not(:disabled) {
    background: none;
    color: var(--gold);
  }
  /* one chevron, pointing the way it goes: turned around for the start, and both in right to left */
  .tabs-step.start :global(.icon),
  :global([dir="rtl"]) .tabs-step.end :global(.icon) {
    transform: scaleX(-1);
  }
  :global([dir="rtl"]) .tabs-step.start :global(.icon) {
    transform: none;
  }
  .tabs:is(.over-start, .over-end) {
    mask-image: linear-gradient(
      to var(--toward),
      transparent var(--hide-start),
      #000 calc(var(--hide-start) + var(--fade-start)),
      #000 calc(100% - var(--hide-end) - var(--fade-end)),
      transparent calc(100% - var(--hide-end))
    );
  }
  /* A tab is a rounded chip, a little apart from the next: its corners follow the panes' (Settings ›
     Appearance, never rounder than a control's room allows). The focused one is filled; one shown in
     a pane is in `fg`, the rest step back. No accent line: a group's colour is the only line here. */
  .tab {
    position: relative;
    display: flex;
    align-items: center;
    padding: 0 3px;
    border: 1px solid transparent;
    border-radius: min(var(--r-window), 8px);
    color: var(--weak);
    flex: none;
  }
  /* a strip narrower than the tab in use: its name gives way, so its Close stays clear of both arrows */
  .tab.active {
    max-width: calc(100cqw - 2 * (var(--edge) + var(--fade)));
  }
  .tab.active .label {
    min-width: 0;
  }
  /* too narrow for both arrows and a tab between them: the tab in use has the whole strip, and the
     others are reached by the wheel and All tabs */
  @container (width < 233px) {
    .tabs-step {
      display: none;
    }
    .tabs:is(.over-start, .over-end) {
      mask-image: none;
    }
    .tabs {
      scroll-padding-inline: 0;
    }
    .tab.active {
      max-width: 100cqw;
    }
  }
  .tab:hover {
    background: var(--raised);
  }
  .tab.visible {
    color: var(--fg);
  }
  .tab.active {
    color: var(--fg);
    background: var(--hover);
    border-color: var(--line);
  }
  .tab:not(.visible) .label :global(.icon) {
    opacity: var(--dim);
  }
  .tab.dead .label {
    color: var(--warn);
  }
  .tab .label {
    padding: 0 5px;
    min-height: var(--control);
    color: inherit;
  }
  .tab .label:hover:not(:disabled) {
    background: transparent;
  }
  /* the icon in its kind's colour, as in the sidebar; a mark (the tab's own colour, its session's or
     folder's) is on the name (app.css `.tinted`), quieter on a tab no pane shows */
  .tab .label :global(.icon) {
    color: var(--kind);
  }
  .tab:not(.visible) .title.tinted {
    color: color-mix(in oklab, oklab(from var(--tint) clamp(var(--tint-lo), l, var(--tint-hi)) a b) 65%, var(--weak));
  }
  .tab .title {
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* an assistant or script at work in the tab, seen from any other: it breathes while it's at it */
  .tab .agent {
    display: inline-flex;
    animation: fade-in var(--move) var(--ease-out);
  }
  .tab .agent :global(.icon) {
    color: var(--k-agent);
    opacity: 1;
  }
  .tab .agent.busy :global(.icon) {
    animation: working 1.2s ease-in-out infinite;
  }
  @keyframes working {
    50% {
      opacity: 0.35;
    }
  }
  /* the pinned tab's pin, in the accent, as a thing that's on */
  .tab .pinned {
    display: inline-flex;
  }
  .tab .pinned :global(.icon) {
    color: var(--gold-fill);
    opacity: 1;
  }
  :global(:root[data-theme="light"]) .tab .pinned :global(.icon) {
    color: var(--fg);
  }
  /* a tab shared with the ring wears a small ring after its name */
  .tab .shared {
    flex: none;
    width: 8px;
    height: 8px;
    border: 2px solid var(--ok);
    border-radius: 50%;
  }
  /* changes not saved: a status dot after the name */
  /* a tab whose output is being saved wears a sheet in the error hue: a shape of its own, the
     unsaved dot beside it being a dot */
  .tab .logging,
  .tab .ended {
    display: inline-flex;
  }
  .tab .logging :global(.icon) {
    color: var(--error);
    opacity: 1;
  }
  .tab .unsaved {
    flex: none;
    width: 7px;
    height: 7px;
    margin-inline-end: 5px;
    border-radius: 50%;
    background: var(--fg);
  }
  .tab.lifted {
    opacity: var(--dim);
  }
  /* A tab group, as browsers draw one: its name on a chip in the group's colour, then one bar of
     that colour under the chip and every tab of the group, across the gaps between them (`.end` is
     the group's last). Folded, the bar is under the chip alone. */
  .tab-group {
    position: relative;
    flex: none;
    gap: 5px;
    height: auto;
    padding: 0 8px;
    border: 0;
    border-radius: min(var(--r-window), 8px);
    background: color-mix(in srgb, var(--g) 21%, transparent);
    color: oklab(from var(--g) clamp(var(--tint-lo), l, var(--tint-hi)) a b);
    font-weight: 600;
    touch-action: none;
  }
  .tab-group:hover:not(:disabled) {
    background: color-mix(in srgb, var(--g) 34%, transparent);
    color: oklab(from var(--g) clamp(var(--tint-lo), l, var(--tint-hi)) a b);
  }
  .tab-group .title {
    max-width: 144px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tab-group .count {
    min-width: 13px;
    padding: 0 3px;
    border-radius: var(--r-control);
    background: color-mix(in srgb, var(--g) 34%, transparent);
    font-size: var(--t-s);
  }
  /* folded over the tab in use: filled as that tab would be */
  .tab-group.active {
    background: color-mix(in srgb, var(--g) 34%, var(--hover));
  }
  .tab-group.lifted {
    opacity: var(--dim);
  }
  .tab-group::before,
  .tab.grouped::before {
    content: "";
    position: absolute;
    inset-inline: -1px;
    /* at the strip's foot, on the tab's own edge */
    bottom: -1px;
    height: 2px;
    background: var(--g);
  }
  .tab-group.end::before,
  .tab.grouped.end::before {
    inset-inline-end: -1px;
  }
  /* A tab held over another's middle, or over a header: the two light up as one, in the group's
     colour, before anything is let go. */
  .tab,
  .tab-group {
    transition:
      background-color var(--move) var(--ease-out),
      box-shadow var(--move) var(--ease-out),
      opacity var(--move);
  }
  .tab.join,
  .tab-group.join {
    background: color-mix(in srgb, var(--g) 21%, transparent);
    box-shadow: inset 0 0 0 2px var(--g);
    color: var(--fg);
  }
  .join-hint {
    position: fixed;
    z-index: 30;
    transform: translateX(-50%);
    margin-top: 5px;
    padding: 3px 8px;
    border: 1px solid var(--float-line);
    border-radius: var(--r-control);
    background: rgba(var(--panel-rgb), var(--float-alpha));
    box-shadow: var(--shadow-menu);
    font-size: var(--t-s);
    white-space: nowrap;
    pointer-events: none;
    animation: fade-in var(--move) var(--ease-out);
  }
  /* where a dragged tab would go: a bar at this tab's start (or the last one's end) */
  .tab-group.before::after,
  .tab.before::after,
  .tab.after::after {
    content: "";
    position: absolute;
    top: 5px;
    bottom: 5px;
    width: 2px;
    background: var(--gold);
  }
  .tab-group.before::after,
  .tab.before::after {
    inset-inline-start: -3px;
  }
  .tab.after::after {
    inset-inline-end: -3px;
  }
  .rename {
    width: 160px;
    height: var(--control);
    margin: 0 2px;
  }
  .tab .close,
  .tab .ports-button {
    min-height: var(--row);
    padding: 2px;
    opacity: var(--dim);
  }
  .tab .close:hover,
  .tab .ports-button:is(:hover, .open) {
    opacity: 1;
  }
  .tab .ports-button {
    gap: 2px;
  }
  .tab .ports-button.idle {
    visibility: hidden;
  }
  /* its room is never a hole under the pointer or the keyboard */
  .tab:is(:hover, :focus-within) .ports-button.idle {
    visibility: visible;
  }
  .tab .ports-button.open {
    background: var(--picked-flat);
    color: var(--gold);
  }
  /* with ports open it says how many, and stands out as a thing that's on */
  .tab .ports-button:has(.count) {
    opacity: 1;
  }
  .tab .ports-button .count {
    font-size: var(--t-s);
    font-variant-numeric: tabular-nums;
  }
  .tools {
    gap: 2px;
    padding: 0 5px;
  }
  .tools button {
    color: var(--weak);
  }
  .tools button.on {
    color: var(--gold);
  }

  /* ---- panes ---- */
  /* Each pane is a panel of its own, floating like the tab bar above it, the window's dark
     between them. A pane keeps half the gap clear on every side (`place`), so two panes stand a
     whole gap apart; the area reaches half a gap out past the tab bar's sides and the window's
     foot, and starts half a gap under the bar, so the outer panes line up with it. */
  .work {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .panes {
    --half: calc(var(--panel-gap) / 2);
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    margin: calc(var(--half) - var(--seam)) calc(-1 * var(--half)) calc(-1 * var(--half));
  }
  .pane {
    position: absolute;
    display: grid;
    place-items: center;
    border-radius: var(--r-window);
  }
  .pane.empty {
    border: 1px dashed var(--line);
  }
  /* The focused pane's ring, outside the tile, in the gap: clear of the broadcast outline drawn
     inside terminals, and of desktops and website views, which draw over the tile itself. One
     ring for every pane, so moving the focus glides it over and shows which way it went. It is drawn
     as the broadcast outlines are, in the style and colour picked for it (app.css `.outline`). */
  .ring {
    --oc: var(--gold-fill);
    position: absolute;
    z-index: 2;
    pointer-events: none;
    border-radius: var(--r-window);
    transition-property: left, top, width, height;
    transition-duration: var(--glide);
    transition-timing-function: var(--ease-out);
  }
  .ring::after {
    inset: calc(-1 * 2px);
    border-radius: calc(min(2 * var(--r-window), var(--r-window) + 2px)); /* square stays square */
  }
  /* panels this near leave it no room outside: it goes just inside the pane's edge (website views
     step in from it, Web.svelte `place`) */
  :global(:root[data-snug]) .ring::after {
    inset: 0;
    border-radius: var(--r-window);
  }
  /* it follows a dragged edge at once, and never glides when set to Static (Settings › Appearance) */
  :is(.sizing, .steady) .ring {
    transition: none;
  }
  /* Broadcast outlines the terminals too, in a colour that may be the ring's, right inside the
     tile's edge: next to it the ring read as one thick band. The ring is dashed instead, in the
     window's own foreground colour, so the pane with the keyboard stands apart from the outlined
     ones, unless another style or colour was picked (Settings › Appearance). It stays where the ring
     is: stepped out further, the window's edge cut it off at the sides and the bottom. */
  .broadcasting .ring {
    --oc: var(--broadcast-focus);
  }
  :global(:root[data-snug]) .broadcasting .ring::after {
    inset: 3px;
    border-radius: calc(max(0px, var(--r-window) - 3px));
  }
  /* the lines between panes: as wide as the gap, never too thin to grab, above the panes */
  .sizer {
    --grip: max(5px, var(--panel-gap));
    position: absolute;
    z-index: 2;
  }
  .sizer.rows {
    left: 0;
    right: 0;
    height: var(--grip);
    margin-top: calc(var(--grip) / -2);
    cursor: row-resize;
  }
  .sizer.cols {
    width: var(--grip);
    margin-left: calc(var(--grip) / -2);
    cursor: col-resize;
  }
  .sizer {
    transition: background-color var(--move);
  }
  .sizer:hover {
    background: color-mix(in srgb, var(--gold-fill) 45%, transparent);
  }
  /* one file panel per session on screen, stacked */
  .files {
    width: 340px;
    flex: none;
    display: flex;
    flex-direction: column;
    min-height: 0;
    /* under the tab bar, a gap from it and from the panes, as the panes are from each other */
    margin-block-start: calc(var(--panel-gap) - var(--seam));
    margin-inline-start: calc(var(--panel-gap) - var(--seam));
    background: rgba(var(--panel-rgb), var(--chrome-alpha));
  }
  /* one chip per tab with files when there are more than panels, under them */
  .files .chips {
    flex: none;
    gap: 3px;
    padding: 5px 8px;
    border-top: 1px solid var(--line);
  }
  .files .chip {
    height: var(--row);
    padding: 0 5px;
    font-size: var(--t-s);
    color: var(--weak);
  }
  .files .chip.on {
    color: var(--fg);
    background: var(--raised);
  }
  .view {
    /* A pane changing places glides there, so you see which went where; its size changes at once, as
       each step of it would be a resize for the shell in it. One coming into view fades up. */
    transition:
      left var(--glide) var(--ease-out),
      top var(--glide) var(--ease-out),
      opacity var(--move) var(--ease-out);
    position: absolute;
    z-index: 1;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--line);
    border-radius: var(--r-window);
    overflow: hidden;
  }
  .sizing .view {
    transition: none;
  }
  @starting-style {
    .view {
      opacity: 0.4;
    }
  }
  .handle {
    flex: none;
  }
  .handle.movable {
    cursor: grab;
  }
  /* drop zones over the panes while a tab is dragged */
  .drops {
    position: absolute;
    inset: 0;
    z-index: 3;
  }
  .drop {
    position: absolute;
    display: grid;
    place-items: center;
    border: 2px dashed var(--line);
    border-radius: var(--r-window);
    background: rgba(var(--bg-rgb), 0.55);
    color: var(--weak);
    transition: background var(--quick), border-color var(--quick);
  }
  .drop span {
    pointer-events: none;
    max-width: 80%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .drop.over {
    border-color: var(--gold);
    background: var(--gold-soft);
    color: var(--fg);
  }
  /* the tab's terminal or desktop, above its own status bar */
  .view > .body {
    position: relative;
    flex: 1;
    min-height: 0;
  }

  /* ---- toasts: a moment's note at the bottom, over everything ---- */
  .toasts {
    position: fixed;
    inset-inline: 0;
    bottom: var(--bar);
    z-index: 60;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--gap);
    pointer-events: none;
  }
  .toast {
    max-width: min(610px, 100% - 34px);
    padding: 5px 13px;
    border: 1px solid var(--float-line);
    border-radius: var(--r-menu);
    background: rgba(var(--panel-rgb), var(--float-alpha));
    box-shadow: var(--shadow-menu);
    animation: float-in var(--move) var(--ease-out);
  }
  /* one with a button (Undo) takes the pointer */
  .toast:has(button) {
    display: flex;
    gap: 13px;
    pointer-events: auto;
  }

  /* ---- start screen ---- */
  /* The welcome sits on the golden section: the room above it and below it go 1 : φ. */
  /* The start screen: one panel cut in two cells by a hairline, no cards in it. The welcome in one,
     what to do first in the other; under each other, across a line, where the pane is narrow. */
  .dashboard {
    position: absolute;
    inset: var(--half);
    border: 1px solid var(--line);
    border-radius: var(--r-window);
    background: rgba(var(--bg-rgb), var(--chrome-alpha));
    overflow: auto;
    container-type: inline-size;
    display: grid;
    /* two cells side by side, one over the other where they'd be under 377px each */
    grid-template-columns: repeat(auto-fit, minmax(min(377px, 100%), 1fr));
    align-content: safe center;
  }
  .cell {
    min-width: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 13px;
    padding: 34px;
  }
  /* no wider than reads well (a dialog's 610) */
  .cell > :global(*) {
    width: min(610px, 100%);
  }
  /* The welcome is as wide as its widest part and stands towards the middle, so the prompt, the
     logo and the words start on one line and the two cells read as one group. */
  .cell > .col {
    display: flex;
    flex-direction: column;
    gap: 13px;
    width: fit-content;
    max-width: min(610px, 100%);
    margin-inline-start: auto;
  }
  /* stacked, both start from one edge */
  @container (max-width: 754px) {
    .cell > .col {
      margin-inline-start: 0;
    }
  }
  .intro p {
    margin: 0;
    max-width: 62ch;
    text-wrap: pretty; /* no last line of one word */
  }
  /* the website's prompt, waiting for you: the amber sigil and a block cursor (only the start
     screen's: a host-key question is a `.prompt` too, and must read as text, not as muted mono) */
  .intro .prompt {
    align-self: start; /* a shell reads left to right in every language: its line keeps to the start side */
    font-family: var(--mono);
    color: var(--weak);
  }
  .intro .prompt b {
    font-weight: 500;
    color: var(--gold);
  }
  /* what you have typed, as the shell will get it (spaces and all) */
  .intro .prompt .typed {
    color: var(--fg);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .cursor {
    display: inline-block;
    width: 0.6em;
    height: 1.2em;
    vertical-align: text-bottom;
    background: var(--gold-fill);
    animation: blink 1.1s steps(1) infinite;
  }
  @keyframes blink {
    50% {
      opacity: 0;
    }
  }
  .logo {
    width: min(377px, 100%);
    margin-block-end: 8px;
    animation: float-in var(--glide) var(--ease-out) both;
  }
  /* with a link under it (Settings › Appearance) the logo is a button, looking the same */
  button.logo {
    display: block;
    min-height: 0;
    padding: 0;
    border: 0;
    border-radius: 0;
    background: none;
  }
  button.logo:hover {
    opacity: 0.85;
  }
  /* A shell opened by typing on the start screen stays unseen until it can take keys and the
     welcome has gone, then fades in (`arriving`, the quick shell above). */
  .view.unseen {
    opacity: 0;
  }
  .view.arrive {
    opacity: 1;
    animation: fade-in var(--glide) var(--ease-out);
  }
  /* the ways to start, side by side */
  /* the ways to start, a plain list: rows split by hairlines, no boxes */
  .starts {
    display: flex;
    flex-direction: column;
  }
  .starts button {
    justify-content: flex-start;
    gap: 8px;
    padding: 8px 5px;
    border: 0;
    border-radius: 0;
  }
  .starts button + button {
    border-top: 1px solid var(--line);
  }
  /* a recent session's name starts beside its icon, as the ways to start do */
  .starts .title {
    overflow: hidden;
    text-align: start;
    text-overflow: ellipsis;
  }
  .tools .tasks {
    gap: var(--gap);
    padding: 2px 5px;
    font-variant-numeric: tabular-nums;
  }
  /* hangs from the Tasks button's end */
  .tasks-list {
    min-width: 260px;
    translate: -100% 0;
  }
  /* a long menu's search, over its rows */
  .tasks-list input[type="search"] {
    margin-bottom: 3px;
  }
  /* the saved layouts' menu hangs under its title bar button (`under`): from its start edge,
     leftwards right to left as any menu at a point does (app.css) */
  .tasks-list.under {
    translate: none;
  }
  :global([dir="rtl"]) .tasks-list.under {
    translate: -100% 0;
  }
  .tasks-list .task {
    gap: 2px;
  }
  /* every open tab: as long as the window allows, then it scrolls */
  .all-tabs {
    max-width: min(377px, calc(100vw - 2 * 13px));
    max-height: calc(100vh - var(--titlebar) - var(--bar) - 3 * 13px);
    overflow-y: auto;
    /* a row the arrows reach isn't left under the search field */
    scroll-padding-top: calc(var(--control) + 5px);
  }
  /* the search field stays in sight, however far down the tab in use is */
  .all-tabs input[type="search"] {
    position: sticky;
    top: 0;
    z-index: 1;
    flex: none;
  }
  /* right to left it starts at the button's left edge and opens over the tabs, not moved back by
     its width as the list above and a menu at the pointer are (app.css) */
  :global([dir="rtl"]) .all-tabs {
    translate: none;
  }
  .all-tabs button {
    flex: none;
    gap: var(--gap);
  }
  .all-tabs button :global(.icon) {
    color: var(--kind);
  }
  /* the tab in use is current, as the rack's row is: lifted, amber at its edge */
  .all-tabs button.current {
    background: var(--raised);
    color: var(--fg);
    box-shadow: inset 2px 0 0 var(--gold);
  }
  :global([dir="rtl"]) .all-tabs button.current {
    box-shadow: inset -2px 0 0 var(--gold);
  }
  .tasks-list .task :global(.icon) {
    color: var(--kind);
  }
  .tasks-list .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    text-align: start;
  }

  /* A dialog's paragraphs are blocks of its body, set apart by its 8px gap as in every other
     dialog; the browser's own 13px margins doubled the room around them. */
  p {
    margin: 0;
  }
  .tasks-list .none {
    margin: 5px 8px;
  }
  .sides {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    padding: 8px 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
  }
  .side dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 5px 8px;
    margin: 0;
  }
  .side dt {
    color: var(--weak);
  }
  .side dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  div.prompt {
    user-select: text;
    word-break: break-word;
  }
  /* a SHA-256 fingerprint in base64 fits the narrow dialog's line at the label size */
  div.prompt code {
    font-size: var(--t-s);
  }
  .preview {
    display: block;
    padding: 5px 8px;
    font-family: var(--mono);
    font-size: var(--t-s);
    white-space: pre-wrap;
    word-break: break-all;
    background: rgba(var(--deep-rgb), 0.6);
    border: 1px solid var(--line);
    border-radius: var(--r-control);
  }
</style>
