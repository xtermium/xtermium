// App-wide state, loaded from the backend at start.

import { invoke } from "@tauri-apps/api/core";
import { keysOf, shown } from "./actions";
import { listen, type EventCallback } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { memberColor } from "./coop";
import { COLORS, KIND_COLOR, kindIcon, OWNER_COLOR, SEALED, system, type Background, type CoopClick, type CoopControl, type CoopCursor, type CoopEvent, type CoopSelection, type CoopRemote, type CoopRing, type SendView, type Session, type Scheme, type SealEvent, type Settings, type Store, type WorkspaceInfo, type Workspaces } from "./api";
import type { TabGroup } from "./groups";
import { _, setLanguage } from "./i18n.svelte";
import { shrinkIcon } from "./images";
import { oneAtATime } from "./serial";
import { same, takeSaved } from "./store";

export const app = $state({
  store: { session: [], tunnel: [], folder: [], snippet: [], credential: [], layout: [], agent_prompt: "", id: "", color: "" } as Store,
  /** Workspaces besides the default one (""), and the one in use. */
  workspaces: [] as string[],
  /** Every workspace with its id and colour, the default one first. The one in use is `store`:
   *  its colour there is the fresher one. */
  workspaceList: [] as WorkspaceInfo[],
  workspace: "",
  /** The Settings window is open (Settings.svelte `openSettings` opens it on a page). */
  showSettings: false,
  /** The shared logins window is open (any editor can open it). */
  showCredentials: false,
  /** The sign-in dialog is open (SignIn.svelte). */
  signIn: false,
  /** The Terminal Co-op dialog is open (Coop.svelte). */
  showCoop: false,
  /** The Send and receive files window (Send.svelte), and what it was opened for. */
  showSend: false as false | "send" | "receive",
  /** Files and folders being sent to or received from another person (the `send` event, src/send.rs). */
  sends: [] as SendView[],
  /** Starting a send: how many are being looked through, and why the last one didn't start. */
  sending: { busy: 0, error: "" },
  /** Terminal Co-op as the backend last said (the `coop` event, src/coop.rs): the ring you are in, your
   *  tabs it shares (their ids), the tabs shared with you, where the others' pointers are, what
   *  they have selected, who drives each shared desktop and who asks to. */
  coop: {
    ring: null as CoopRing | null,
    shared: [] as number[],
    remote: [] as CoopRemote[],
    cursors: [] as CoopCursor[],
    selections: [] as CoopSelection[],
    control: [] as CoopControl[],
    wants: [] as CoopControl[],
    typing: [] as CoopControl[],
    /** The ring's clicks of the last second (CoopCursors.svelte draws them as they come). */
    clicks: [] as CoopClick[],
  },
  settings: null as Settings | null,
  schemes: [] as Scheme[],
  ciphers: [] as string[],
  version: "",
  os: "",
  /** One-line message for the user (errors, import results). */
  status: "",
  /** The Settings page a status message names, shown as a link while that message is up. */
  statusLink: null as { text: string; page: string } | null,
  /** Some(recoverable) while stored data waits for the recovery passphrase. */
  locked: null as boolean | null,
  recovery: false,
  unkept: false,
  /** Cloud sync: running now; when it last worked; why it didn't; waiting for the recovery passphrase. */
  sync: {
    busy: false,
    last: null as Date | null,
    error: "",
    join: false,
    /** Both sides changed: the person picks one (App.svelte asks). */
    conflict: null as SyncConflict | null,
    /** The recovery passphrase of a join waiting on that choice (memory only). */
    pass: "",
    /** Who is signed in and whether the account has Pro, as the server last said (`loadAccount`). */
    account: null as Account | null,
    /** The server refused the last upload for want of Pro: the account menu offers it. */
    needsPro: false,
    /** The account's storage, bytes used and allowed, as the server last said. */
    quota: null as { used: number; total: number } | null,
  },
});

// Terminal Co-op: the whole picture arrives whenever any of it changes, pointers up to 20 times a
// second, so only the parts that differ are assigned and the rest of the interface isn't redrawn.
function takeCoop(p: CoopEvent) {
  const next = {
    ring: p.ring ?? null,
    shared: p.shared ?? [],
    remote: p.remote ?? [],
    cursors: p.cursors ?? [],
    selections: p.selections ?? [],
    control: p.control ?? [],
    wants: p.wants ?? [],
    typing: p.typing ?? [],
  };
  const same = (k: keyof typeof next) => JSON.stringify(app.coop[k]) === JSON.stringify(next[k]);
  Object.assign(app.coop, Object.fromEntries(Object.entries(next).filter(([k]) => !same(k as keyof typeof next))));
}

/** Listens for what the backend sends to this window alone (`listen` hears what's sent to any). */
export const mine = <T>(event: string, run: EventCallback<T>) => getCurrentWebview().listen<T>(event, run);

/** The window xtermium started with: it reopens the tabs, starts the tunnels and syncs at the start. */
export const first = getCurrentWebview().label === "main";
/** xtermium's windows with tabs (src/wins.rs): how many show, and whether this one leads: it does
 *  what must be done once, like opening the tabs a ring shares. */
export const wins = $state({ shown: 1, leads: first });
const takeWins = (w: { lead: string; shown: number }) => Object.assign(wins, { shown: w.shown, leads: w.lead === getCurrentWebview().label });
listen<{ lead: string; shown: number }>("windows", ({ payload }) => takeWins(payload));
invoke<{ lead: string; shown: number }>("windows_state").then(takeWins).catch(() => {});

/** Everyone in the ring hears who drives a shared desktop, as it changes: a toast on each window, so
 *  nobody wonders why their clicks do nothing, or whose pointer that is. The desktop's own banner
 *  (Rdp.svelte) says the standing state. */
/** This window's own editor tabs, by number (TextFile.svelte): what `sayControl` calls a file. */
export const fileTabs = new Set<number>();
function sayControl(before: CoopControl[], wanted: CoopControl[]) {
  const ring = app.coop.ring;
  // Between your own computers nobody asks or is told: the desktops are yours on both.
  if (!ring || ring.reach) return;
  const me = ring.members.find((m) => m.you)?.id ?? "";
  const owner = ring.members.find((m) => m.owner);
  const nameOf = (id: string) => ring.members.find((m) => m.id === id)?.name ?? _("Someone");
  const held = (list: CoopControl[], tab: number) => list.find((c) => c.tab === tab)?.user_id ?? "";
  const file = (tab: number) => fileTabs.has(tab) || app.coop.remote.some((r) => r.id === tab && r.kind === "file");
  const tabs = new Set([...before, ...app.coop.control].map((c) => c.tab));
  for (const tab of tabs) {
    const [was, now] = [held(before, tab), held(app.coop.control, tab)];
    if (was === now) continue;
    const f = file(tab);
    if (now === me) toast(f ? _("You have control of the shared file.") : _("You have control of the shared desktop."));
    else if (now) toast(f ? _("{name} has control of the shared file.", { name: nameOf(now) }) : _("{name} has control of the shared desktop.", { name: nameOf(now) }));
    else if (ring.owner) toast(f ? _("You have control of the shared file again.") : _("You have control of the shared desktop again."));
    else {
      const name = owner?.name ?? _("The owner");
      toast(f ? _("{name} has control of the shared file again.", { name }) : _("{name} has control of the shared desktop again.", { name }));
    }
  }
  // The owner hears each new ask; a guest hears when theirs was turned down (it went without control following).
  for (const w of app.coop.wants) {
    if (ring.owner && !wanted.some((b) => b.tab === w.tab && b.user_id === w.user_id)) {
      const name = nameOf(w.user_id);
      toast(file(w.tab) ? _("{name} asks for control of the shared file.", { name }) : _("{name} asks for control of the shared desktop.", { name }));
    }
  }
  for (const w of wanted) {
    const kept = app.coop.wants.some((n) => n.tab === w.tab && n.user_id === w.user_id);
    if (!ring.owner && !kept && held(app.coop.control, w.tab) !== me && app.coop.remote.some((r) => r.id === w.tab)) toast(file(w.tab) ? _("The owner kept control of the file.") : _("The owner kept control of the desktop."));
  }
}
let heard = false;
/** This computer is standing by for your other ones (Settings › Account and sync), which is not
 *  being in a ring: the Co-op dialog and the tabs' menus go on as if there were none. */
export const standingBy = () => !!app.coop.ring?.reach && app.coop.ring.owner;

// The owner's ring ends when they have been away (coop.rs `idle_watch`). Windows and macOS say when
// the computer last had input; elsewhere every window of xtermium's tells the backend of its own, at
// most once a minute. (A detached tab's window doesn't know its system and says so on all of them.)
let activeAt = 0;
function active() {
  if (!app.coop.ring?.owner || app.os === "windows" || app.os === "macos" || Date.now() - activeAt < 60_000) return;
  activeAt = Date.now();
  invoke("coop_active");
}
addEventListener("pointermove", active, true);
addEventListener("keydown", active, true);

/** What changed about the people, said once: a computer of yours opening this one's tabs or
 *  leaving, and the owner switching you between watching and typing. */
function sayPeople(was: CoopRing | null) {
  const ring = app.coop.ring;
  if (!ring || !was || was.id !== ring.id) return;
  if (standingBy()) {
    const guests = (r: CoopRing) => r.members.filter((m) => !m.owner);
    for (const m of guests(ring)) if (!guests(was).some((w) => w.id === m.id)) toast(_("{name} opened this computer's tabs.", { name: m.name }));
    for (const w of guests(was)) if (!guests(ring).some((m) => m.id === w.id)) toast(_("{name} disconnected.", { name: w.name }));
    return;
  }
  const mine = (r: CoopRing) => !!r.members.find((m) => m.you)?.view_only;
  if (mine(ring) !== mine(was)) toast(mine(ring) ? _("The owner set you to watch: what you type no longer reaches the shared tabs.") : _("The owner lets you type in the shared tabs."));
}
listen<CoopEvent>("coop", ({ payload: p }) => {
  heard = true;
  const was = app.coop.ring;
  const [control, wants] = [app.coop.control, app.coop.wants];
  takeCoop(p);
  if (!wins.leads) return; // said once, not by each window
  sayControl(control, wants);
  sayPeople(was);
  // Said once, as the ring goes; later events that still carry the reason don't repeat it. The backend's
  // own sentence says why best; these are for when it sent none.
  if (!p.ended || !was) return;
  toast(
    p.message ||
      (p.ended === "pro"
        ? _("Your ring ended because your account no longer has Pro.")
        : p.ended === "kicked"
          ? _("The owner removed you from the ring.")
          : _("The ring ended.")),
    // A connection that broke while nobody looked (a laptop asleep) is still said when they are back.
    p.ended === "lost" ? { label: _("OK"), run() {} } : undefined,
    p.ended === "lost",
  );
});
/** How long a click stays drawn, in milliseconds. */
export const CLICK_SHOWN = 1000;
// A click in the ring: kept for the moment the overlays draw it, then dropped.
listen<Omit<CoopClick, "at">>("coop-click", ({ payload: c }) => {
  const fresh = () => app.coop.clicks.filter((k) => performance.now() - k.at < CLICK_SHOWN);
  app.coop.clicks = [...fresh(), { ...c, at: performance.now() }];
  setTimeout(() => (app.coop.clicks = fresh()), CLICK_SHOWN + 100);
});
// A window that starts or reloads while a ring is up learns of it here; an event that got in first is newer.
invoke<CoopEvent>("coop_state")
  .then((p) => heard || takeCoop(p))
  .catch(() => {});

/** Nothing more happens to it: all that is left is to take it off the list. (A sender whose person
 *  was turned down can still give a new passcode.) */
export const sendOver = (t: SendView) => t.state === "done" || t.state === "cancelled" || t.state === "ended" || (t.state === "declined" && t.role === "receive");

/** The list as the backend now has it. What needs the person, or ended while the window was closed, is said once. */
/** The notes about a transfer that waits for a yes, by its id: gone once it was answered. */
const sendAsks = new Map<string, number>();
function takeSends(list: SendView[]) {
  const was = app.sends;
  app.sends = list;
  for (const [id, note] of sendAsks) {
    if (list.some((t) => t.id === id && (t.state === "asked" || t.state === "offered"))) continue;
    dismiss(note);
    sendAsks.delete(id);
  }
  if (!wins.leads || app.showSend) return;
  const show = { label: _("Show"), run: () => void (app.showSend = "send") };
  for (const t of list) {
    const before = was.find((w) => w.id === t.id);
    if (!before || before.state === t.state) continue;
    const name = t.peer || _("Someone");
    if (t.role === "send" && t.state === "asked") sendAsks.set(t.id, toast(_("{name} wants to receive your files.", { name }), show, true));
    else if (t.role === "receive" && t.state === "offered") sendAsks.set(t.id, toast(_("{name} wants to send you files.", { name }), show, true));
    else if (t.state === "done" && t.failures) toast(t.role === "send" ? _("Not everything reached {name}.", { name }) : _("Not everything from {name} arrived.", { name }), show);
    else if (t.state === "done") toast(t.role === "send" ? _("Files sent to {name}.", { name }) : _("Files received from {name}.", { name }), show);
    else if (t.state === "paused" && t.message) toast(_(t.message), show);
  }
}
listen<SendView[]>("send", ({ payload }) => takeSends(payload));
invoke<SendView[]>("send_list")
  .then((list) => void (app.sends.length || (app.sends = list)))
  .catch(() => {});

/** Starts sending these files and folders of this computer, in the window that shows the passcode. */
export async function sendFiles(paths: string[]) {
  if (!paths.length) return;
  app.showSend = "send";
  app.sending.error = "";
  app.sending.busy++;
  try {
    await invoke("send_start", { paths });
  } catch (e) {
    app.sending.error = String(e);
  } finally {
    app.sending.busy--;
  }
}

/** Tabs to reopen, with the names they were given, handed over once by boot(). */
let restore: [Session, string, string | undefined, string | undefined][] = [];
export const takeRestore = () => restore.splice(0);
/** The groups the reopened tabs were in. */
export let restoredGroups: TabGroup[] = [];

/** Fields an older or empty store leaves out. */
function filled(s: Store): Store {
  s.folder ??= [];
  s.snippet ??= [];
  s.credential ??= [];
  s.layout ??= [];
  s.agent_prompt ??= "";
  s.id ??= "";
  s.color ??= "";
  return s;
}

/** The page has let go of the sessions (`letGo`), or never had them: what `app.store` holds is no data, and
 *  saving it would leave nothing of theirs. Over only when a whole store is put in its place. */
let emptied = false;

/** Takes the sessions, and all that goes with them, from this page while xtermium is sealed. The workspace's id
 *  stays: the open tabs are in it, so their panes do too. */
function letGo() {
  emptied = true;
  // (`settings-changed` brings these back, before the page may save: store.ts `takeSettings`.)
  if (app.settings) Object.assign(app.settings, { open_in: {}, agent_grants: [] });
  Object.assign(app, { workspaces: [], workspaceList: [], store: filled({ session: [], tunnel: [], id: app.store.id } as unknown as Store) });
}

// Another window or automation (Settings > MCP) changed the sessions: show them as stored.
mine<Store>("store", ({ payload: s }) => ((app.store = filled(s)), (emptied = false)));

/** The colour a ring member wears everywhere, the same on every computer (coop.ts `memberColor`). */
export const coopColor = (id: string) => {
  const at = memberColor(id, app.coop.ring?.members ?? [], COLORS.length);
  return at < 0 ? OWNER_COLOR : COLORS[at];
};

/** The id of the workspace that was in use before this one.
 *  ponytail: this run only, so there is none right after a start; keep it in Settings if that's missed. */
let before = "";

/** Back to the workspace in use before this one, so the same keys go to and fro between two. */
export async function lastWorkspace() {
  const to = app.workspaceList.find((w) => w.id === before);
  if (!to) return void (app.status = _("No other workspace has been in use since xtermium started."));
  await workspaceOp({ op: "switch", name: to.name });
}

/** To the workspace after this one in the picker's order (`by` 1) or before it (-1), around the ends. */
export async function stepWorkspace(by: number) {
  const list = app.workspaceList;
  if (list.length < 2) return void (app.status = _("There is no other workspace to switch to."));
  const at = list.findIndex((w) => w.id === app.store.id);
  await workspaceOp({ op: "switch", name: list[(at + by + list.length) % list.length].name });
}

/** Takes a workspace switch's (or sync's) answer: the workspaces and the data of the one in use. */
export function useWorkspaces(w: Workspaces) {
  const switched = !!app.store.id && w.store.id !== app.store.id;
  if (switched) before = app.store.id;
  Object.assign(app, { workspaces: w.workspaces, workspaceList: w.workspace_list, workspace: w.workspace, store: filled(w.store) });
  emptied = false;
  // Every way of switching ends here (the keys, the title bar's picker, the palette, automation),
  // so this is where it is said. One note at a time: stepping through workspaces shows the last.
  if (!switched) return;
  dismiss(switchNote);
  switchNote = toast(_("Workspace: {name}", { name: w.workspace || _("Default") }));
}
/** The note of the last workspace switch (`useWorkspaces`). */
let switchNote = 0;
// Another window or automation switched workspaces: every window shows the one in use.
mine<Workspaces>("workspaces", ({ payload }) => useWorkspaces(payload));

/** Switches, adds, renames, deletes, clones or syncs workspaces (src/main.rs `workspace`). */
export async function workspaceOp(
  op: { op: "switch" | "add" | "delete" | "clone"; name: string } | { op: "rename"; name: string; to: string } | { op: "sync"; from: string; to: string },
) {
  useWorkspaces(await invoke<Workspaces>("workspace", { op }));
}

/** Stores the sessions. One save at a time, so they reach the backend (which stores off its main
 *  thread) in order; edits made during one are stored together right after it. */
export const saveStore = oneAtATime(async () => {
  if (emptied) return;
  try {
    // The backend cleans what it stores (no control characters, valid ports, tidy folders).
    const workspace = app.workspace;
    const sent = $state.snapshot(app.store) as Store;
    const stored = filled(await invoke<Store>("save_store", { store: sent, workspace }));
    // The cleaned copy comes back, unless something changed meanwhile, which taking this older
    // copy would undo (the next save cleans it). Switched meanwhile: it was stored in the
    // workspace it came from. Usually only the sessions edited differ (dated by the backend): those
    // alone are taken, so the rest of the sidebar isn't drawn again.
    if (emptied || workspace !== app.workspace || takeSaved(app.store.session, sent, stored)) return;
    if (same($state.snapshot(app.store), sent)) app.store = stored;
  } catch (e) {
    app.status = _("save failed: {error}", { error: String(e) });
  }
});

/** One side of a sync conflict (src/sync.rs `Side`). */
export type SyncSide = { at: number | null; device: string; os: string; ip: string; location: string; sessions: number; tunnels: number; keys: number };
/** The signed-in account (src/sync.rs `Account`). */
export type Account = { email: string; name: string | null; image: string | null; pro: { active: boolean; plan: string | null; until: number | null } };
/** Why nothing synced, when the app acts on it rather than only showing it (src/sync.rs `Trouble`). */
type Trouble = { kind: "signed_out" } | { kind: "needs_pro"; message: string } | { kind: "later"; after: number };
/** Both sides of a conflict, and why the cloud's isn't taken without asking (src/sync.rs `doubt`). */
type SyncConflict = { local: SyncSide; remote: SyncSide; warning: "recovery" | "stale" | null };
type SyncReply = { join: boolean; conflict: SyncConflict | null; pulled: boolean; pushed: boolean; quota: { used: number; total: number } | null; trouble: Trouble | null; settings: Settings | null } & Workspaces;

/** Where Pro is bought: the page signs the person in first, so the purchase lands on the account. */
export const CHECKOUT = "https://account.xtermium.com/checkout/monthly";
/** The account page: name, picture, linked sign-ins, devices. */
export const ACCOUNT = "https://account.xtermium.com/account";

/** A sync the server put off (`later`): tried again on its own, waiting twice as long each time
 *  from 30 s up to 30 min, for a day. "Sync now" or a success starts over. */
const RETRY = { first: 30, max: 1800, giveUp: 86_400_000 };
const retry = { wait: 0, since: 0, timer: 0 as ReturnType<typeof setTimeout> | 0 };

/**
 * Syncs with the cloud: at start and when asked, never on its own otherwise except to retry a
 * server that was away. `passphrase` joins this device to the account's data; `choice` settles
 * the conflict the last sync reported. True when the server answered and took the passphrase
 * (a conflict counts); false when nothing was done.
 */
export function syncNow(passphrase?: string, choice?: "local" | "remote") {
  clearTimeout(retry.timer);
  Object.assign(retry, { wait: 0, since: 0 });
  return attempt(passphrase, choice);
}

/** Sealing ended a sync, or kept one from starting: it goes on once xtermium is unlocked. */
let syncDue = false;

async function attempt(passphrase?: string, choice?: "local" | "remote") {
  const sync = app.sync;
  if (lock.sealed) return (syncDue = true), false;
  if (!app.settings?.sync || app.locked !== null || sync.busy) return false;
  sync.busy = true;
  try {
    const r = await invoke<SyncReply>("sync_now", { passphrase: passphrase ?? null, choice: choice ?? null });
    [sync.error, sync.conflict] = ["", r.conflict];
    // A server that's away says nothing about joining: the passphrase form stays.
    if (!r.trouble) sync.join = r.join;
    sync.quota = r.quota ?? sync.quota;
    // A join that conflicts needs the passphrase again with the choice.
    sync.pass = r.conflict ? (passphrase ?? "") : "";
    if (r.trouble) {
      troubled(r.trouble);
      return false;
    }
    sync.needsPro = false;
    if (r.join || r.conflict) return !r.join;
    if (r.pulled) useWorkspaces(r);
    // Settings or backgrounds that came from the cloud (the other windows got the `settings` event).
    if (r.settings) {
      if (r.settings.language !== app.settings?.language) setLanguage(r.settings.language);
      app.settings = r.settings;
    }
    sync.last = new Date();
    return true;
  } catch (e) {
    if (String(e).includes(SEALED)) return (syncDue = true), false;
    sync.error = String(e);
    // Wrong passphrase: keep asking for it.
    if (passphrase) throw e;
    return false;
  } finally {
    sync.busy = false;
  }
}

function troubled(t: Trouble) {
  const sync = app.sync;
  if (t.kind === "signed_out") {
    signOut();
    sync.error = _("Signed out: sign in again to sync.");
  } else if (t.kind === "needs_pro") {
    [sync.needsPro, sync.error] = [true, t.message];
    // Pro has ended: this device stops showing it at once (the remembered flag holds offline and at
    // start-up), then the account's own answer fills in the rest. The data here is untouched.
    app.settings!.sync_pro = false;
    if (sync.account) sync.account.pro.active = false;
    loadAccount();
  } else {
    const now = Date.now();
    retry.since ||= now;
    if (now - retry.since > RETRY.giveUp) return void (sync.error = _("Sync keeps failing: try again later."));
    retry.wait = Math.min(Math.max(retry.wait * 2, RETRY.first, t.after), RETRY.max);
    // Jitter, so every device of an outage doesn't come back in the same second.
    const wait = retry.wait * (0.8 + Math.random() * 0.4);
    retry.timer = setTimeout(() => attempt(), wait * 1000);
    sync.error = _("The sync server can't be reached. Trying again in a while; everything here keeps working.");
  }
}

/** Asks the server who is signed in and whether the account has Pro; keeps what it last said on a
 *  failure. Pro is also remembered in the settings, so it holds at start-up and offline. */
export async function loadAccount() {
  const token = app.settings?.sync_token;
  if (!token) return;
  const account = await invoke<Account>("account_info", { token }).catch(() => null);
  if (!account) return;
  app.sync.account = account;
  app.settings!.sync_pro = !!account.pro.active;
}

/** Opens the subscription's portal (cancel, change the card, invoices) in the browser. */
export async function openPortal() {
  const url = await invoke<string>("account_portal", { token: app.settings!.sync_token });
  await invoke("open_url", { url });
}

/** Signs out of the sync account, which turns sync off; this device keeps its data. `everywhere`
 *  ends every session of the account, on every device. */
export function signOut(everywhere = false) {
  const s = app.settings!;
  const token = s.sync_token;
  Object.assign(s, { sync: false, sync_token: "", sync_email: "", sync_pro: false });
  Object.assign(app.sync, { last: null, error: "", join: false, conflict: null, pass: "", quota: null, account: null, needsPro: false });
  clearTimeout(retry.timer);
  // The server forgets the token too, if it can be reached; here it's gone either way.
  if (token) invoke("account_sign_out", { token, everywhere }).catch(() => {});
}

/** Folder paths related to `path`: itself and everything below it. */
export const inside = (p: string, path: string) => p === path || p.startsWith(path + "/");

/** The stored folders by path: looked up for every session and folder the sidebar draws or searches. */
const folders = $derived(new Map(app.store.folder.map((f) => [f.path, f])));
export const folderAt = (path: string) => folders.get(path);

/** The colour a folder shows: its own, else the nearest parent's; "" for none. */
export function folderColor(path: string): string {
  for (let p = path; p; p = p.split("/").slice(0, -1).join("/")) {
    const c = folderAt(p)?.color;
    if (c) return c;
  }
  return "";
}

/** The tags a folder carries, its parents' first: what a session inside it is (prod, lab…). */
export function folderTags(path: string): string[] {
  const tags: string[] = [];
  for (let p = path; p; p = p.split("/").slice(0, -1).join("/")) {
    for (const t of folderAt(p)?.tags ?? []) if (!tags.includes(t)) tags.unshift(t);
  }
  return tags;
}

/** How a session looks in the sidebar and tab strip: its icon, always in its kind's colour (the
 *  cable colour says what kind of connection it is), and `tint`, the colour it or its folder is
 *  marked with ("" for none), which goes on its name and tab line instead. */
export const lookOf = (s: Session) => ({
  icon: s.icon || kindIcon(s.kind),
  color: KIND_COLOR[s.kind.type],
  tint: s.color || folderColor(s.folder),
  still: !!s.still,
});

/** Which saved session a tab is of: its folder and name (a reload or sync makes new objects). */
export const sessionKey = (s: Session) => `${s.folder}\n${s.name}`;

/** Which saved session a tab is of, for the sidebar's marks: the session's own id, the same
 *  through a rename or a move ("" for one never saved). */
export const sessionId = (s: Session) => s.id ?? "";

/** The window's background picture (a `data:` URL) or shader source, as Settings set it. */
export const backdrop = $state({ data: "" });
let backdropKey = "";
/** Fetches the window's background when it changed (Backdrop.svelte calls it; once per change):
 *  `of` is whose it is, "" every workspace's or a workspace's id (api.ts `backgroundOf`). */
export function loadBackdrop(of: string, b: Background) {
  const key = `${of} ${b.stamp}`;
  if (key === backdropKey) return;
  backdropKey = key;
  if (!b.kind) return void (backdrop.data = "");
  invoke<string>("background_get", { workspace: of }).then((d) => key === backdropKey && (backdrop.data = d));
}

/** Addresses whose icon was asked for since the app started: one try each. */
const askedIcons = new Set<string>();

/**
 * A saved website session without an icon of its own gets the site's (its favicon), in the
 * background. Called when one is saved or opened; sites behind an SSH gateway are skipped.
 */
export function siteIcon(s: Session) {
  const k = s.kind;
  if (k.type !== "browser" || s.icon || askedIcons.has(k.url)) return;
  const [key, url] = [sessionKey(s), k.url];
  const saved = () => app.store.session.find((x) => sessionKey(x) === key && x.kind.type === "browser" && x.kind.url === url && !x.icon);
  if (!saved() || app.store.credential.find((c) => c.id === k.credential)?.gateway) return;
  askedIcons.add(url);
  invoke<string>("fetch_favicon", { url })
    .then(shrinkIcon)
    .then((icon) => {
      const s = saved();
      if (!s) return;
      s.icon = icon;
      saveStore();
    })
    .catch(() => {}); // no icon: the kind's stays
}

/** Loads (or reloads, after unlocking) everything from the backend. False while xtermium is sealed: then there
 *  is nothing to load yet but what the lock screen needs, and it's to be called again once `opened`. */
export async function boot(): Promise<boolean> {
  const b = await invoke<import("./api").Boot>("boot");
  await setLanguage(b.settings.language);
  lock.sealed = b.sealed;
  if (b.sealed) {
    emptied = true;
    system.os = b.os;
    lock.locked = true;
    Object.assign(app, { settings: b.settings, version: b.version, os: b.os, recovery: b.recovery });
    loadLock().catch(() => {});
    return false;
  }
  restore = b.tabs.map((s, i) => [s, b.labels[i] ?? "", b.tab_workspaces[i], b.tab_grouped[i]]);
  restoredGroups = b.tab_groups;
  useWorkspaces(b);
  system.os = b.os;
  Object.assign(app, {
    settings: b.settings,
    schemes: b.schemes,
    ciphers: b.ciphers,
    version: b.version,
    os: b.os,
    status: "",
    locked: b.locked,
    recovery: b.recovery,
    unkept: b.unkept,
  });
  // What went wrong at the start (sessions that couldn't be read) waits to be read, whole.
  if (b.notice) toast(b.notice, { label: _("OK"), run: () => {} }, true);
  lock.locked = b.lock;
  loadLock().catch(() => {});
  if (!b.locked) {
    if (first) syncNow();
    // Whether Pro is still on, before anything shows it: `sync_pro` is only what the server said last time.
    loadAccount();
  }
  return true;
}

// ---- the lock (src/lock.rs): a lock screen over every window until it's you ----

/** The ways to unlock that are set (never their secrets), and the lock's state. `passkey`: its
 *  credential id and relying party. `seal`: locking seals, and `sealed`: it is now, when only the password or the
 *  recovery passphrase opens it (`at_start`: and it hasn't been open since it started). `recovery`: there is one,
 *  which Seal needs, and `proved`: it is known to open the data. `trouble`: why it's locked but couldn't be sealed, or
 *  "". `agents`: AI assistants go on while locked. */
export type LockInfo = { password: boolean; pin: boolean; passkey: [string, string] | null; biometrics: boolean; seal: boolean; sealed: boolean; trouble: string; at_start: boolean; recovery: boolean; proved: boolean; agents: boolean; after: string; system: boolean; locked: boolean; confirmed: boolean; hello: boolean };
export const lock = $state({
  /** The lock screen covers this window: from boot, then the `lock` event. */
  locked: false,
  /** xtermium is sealed: this page has no sessions, and saves nothing (from boot, then the `seal` event). */
  sealed: false,
  info: null as LockInfo | null,
  /** Settings asked to confirm it's you before the lock changes: called with the answer. */
  confirm: null as ((ok: boolean) => void) | null,
});
export async function loadLock() {
  lock.info = await invoke<LockInfo>("lock_info");
  lock.locked = lock.info.locked;
}
listen<boolean>("lock", ({ payload }) => {
  lock.locked = payload;
  // Locked while Settings was asking who it is: the screen is the lock's now, and that question is over.
  if (payload) lock.confirm?.(false);
  else {
    if (lock.info?.trouble) toast(_("xtermium was locked but couldn't be sealed: {why}", { why: lock.info.trouble }), { label: _("OK"), run: () => {} }, true);
    if (syncDue) syncNow(void (syncDue = false));
  }
  loadLock();
});
/** Who waits for xtermium to be open again (`opened`). */
let waiting: (() => void)[] = [];
listen<SealEvent>("seal", ({ payload: { state, notice } }) => {
  if (state === "sealing") return; // App.svelte sends what it held back
  lock.sealed = state === "sealed";
  if (lock.sealed) letGo();
  else {
    for (const go of waiting.splice(0)) go();
    // What was refused meanwhile isn't any more.
    if (app.status.includes(SEALED)) app.status = "";
    if (notice) toast(notice, { label: _("OK"), run: () => {} }, true);
  }
  loadLock();
});
/** Settles once xtermium isn't sealed. */
export async function opened() {
  // (Asked after the wait began, so that an opening in between isn't missed.)
  const open = new Promise<void>((go) => waiting.push(go));
  await loadLock();
  if (lock.info?.sealed) await open;
}
/** Starts what a new tab runs. One that was on its way as xtermium was sealed starts once it's open. */
export async function startTab<T>(command: string, args: Record<string, unknown>): Promise<T> {
  for (;;) {
    try {
      return await invoke<T>(command, args);
    } catch (e) {
      if (!String(e).includes(SEALED)) throw e;
    }
    await opened();
  }
}
/** Unlocks while unlocked, before the lock's settings change: true once it's you. */
export const confirmIt = () => new Promise<boolean>((done) => (lock.confirm = (ok) => ((lock.confirm = null), done(ok))));
// Input here starts the lock's idle time over, said once a minute at most (on Windows and macOS
// the backend asks the system; this is for Linux).
let saidActive = 0;
for (const kind of ["keydown", "pointerdown", "wheel"])
  addEventListener(
    kind,
    () => {
      if (Date.now() - saidActive < 60_000) return;
      saidActive = Date.now();
      invoke("lock_activity").catch(() => {});
    },
    { capture: true, passive: true },
  );

/** Short notes that show at the bottom of the window for a moment ("Copied to clipboard"). One
 *  with an `action` (Undo, Reopen) carries its button and stays long enough to reach it. */
export type ToastAction = { label: string; run: () => void };
export const toasts = $state<{ id: number; text: string; action?: ToastAction }[]>([]);
let toastId = 0;
/** Ticks a getting-started step that has no state to show it by (Guide.svelte `STEPS`). */
export function guideDone(id: string) {
  const s = app.settings;
  if (s?.guide && !s.guide_done.includes(id)) s.guide_done.push(id);
}
/** When each note showing goes away by itself, by its id. */
const toastTimers = new Map<number, ReturnType<typeof setTimeout>>();
/** The most notes shown at once: the oldest leaves for a newer one. */
const TOASTS = 3;
/** Returns the note's id, for `dismiss` to take it away early. With `stay` it waits for its button. A note said again while it still
 *  shows (a key held down, a shortcut pressed over and over) stays the one note and starts its
 *  time over, so the same sentence never piles up. */
export function toast(text: string, action?: ToastAction, stay = false) {
  const same = toasts.find((t) => t.text === text);
  const id = same?.id ?? ++toastId;
  if (same) same.action = action;
  else toasts.push({ id, text, action });
  while (toasts.length > TOASTS) dismiss(toasts[0].id);
  clearTimeout(toastTimers.get(id));
  if (stay) return id;
  toastTimers.set(
    id,
    setTimeout(() => dismiss(id), action ? 8000 : 2400),
  );
  return id;
}
export function dismiss(id: number) {
  clearTimeout(toastTimers.get(id));
  toastTimers.delete(id);
  const at = toasts.findIndex((t) => t.id === id);
  if (at >= 0) toasts.splice(at, 1);
}

/** Copies `text` to the clipboard, and says so. */
export async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    toast(_("Copied to clipboard"));
  } catch (e) {
    app.status = String(e);
  }
}

/** Has the backend copy a saved password (its mark), or a text with the token's place in it: the page
 *  never has either. Asks to unlock first where there is a lock. */
export async function copySecret(text: string) {
  await loadLock();
  if (!lock.info?.confirmed && !(await confirmIt())) return;
  await invoke("secret_copy", { text }).then(() => toast(_("Copied to clipboard")), failed);
}

/** What a command's refusal says goes in the status bar: `.catch(failed)`. */
export const failed = (e: unknown) => void (app.status = String(e));

/** A status message that names a Settings page, with a link to it. */
export function tell(text: string, page: string) {
  app.status = text;
  app.statusLink = { text, page };
}

/** The keys an action is bound to, with your changes (Settings › Shortcuts), as this system
 *  writes them ("⇧⌘S" on macOS); "" for none. */
export const shortcut = (action: string) => shown(keysOf(action, app.settings?.shortcuts ?? {}));

/** A tooltip with the action's shortcut after it: "Snippets (Ctrl+Shift+S)", "Snippets (⇧⌘S)". tooltip.ts draws
 *  that ending as key caps. */
export function tip(text: string, action: string): string {
  const keys = shortcut(action);
  return keys ? `${text} (${keys})` : text;
}

/** A desktop notification, when Settings › General allows them. */
export function notify(title: string, body: string) {
  if (app.settings?.notifications) invoke("notify", { title, body }).catch(() => {});
}
