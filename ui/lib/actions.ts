// App actions: what keyboard shortcuts and the command palette can do. App.svelte runs them.
// Users rebind them in Settings > Shortcuts; only changes are stored (settings.shortcuts).

export type Os = "windows" | "macos" | "linux";

/** This computer's system, from the webview's user agent (WKWebView says Macintosh, WebKitGTK X11
 *  or Linux, WebView2 Windows); known before `boot`, and in every window. Elsewhere (tests): Windows. */
export const OS: Os = ((ua: string) => (/Macintosh|Mac OS X/.test(ua) ? "macos" : /Linux|X11/.test(ua) ? "linux" : "windows"))(globalThis.navigator?.userAgent ?? "");

/** Where a drop from the system is, in the page's pixels (a mouse event's clientX and clientY). Only
 *  WebView2 tells physical pixels; WebKit (macOS, Linux) tells logical ones, which only the interface
 *  zoom scales. */
export function dropPoint(at: { x: number; y: number }, zoom = 1, os = OS, dpr = devicePixelRatio): [number, number] {
  const k = os === "windows" ? dpr : zoom;
  return [at.x / k, at.y / k];
}

/** `keys` is the default on Windows; `mac` and `linux` replace it there when the usual keys differ.
 *  macOS keeps Ctrl for the terminal and gives the app ⌘, as its terminals do (⌘T, ⌘W, ⌘1…), with
 *  ⌥ (Option) left alone: shells move by word with it. Linux keeps Windows' keys except where the
 *  desktop takes them (GTK's Ctrl+Shift+U starts typing a Unicode character). */
export type Action = { id: string; label: string; keys: string; mac?: string; linux?: string };

const tabs: Action[] = Array.from({ length: 9 }, (_, i) => ({ id: `tab-${i + 1}`, label: `Go to tab ${i + 1}`, keys: `Alt+${i + 1}`, mac: `Meta+${i + 1}` }));

export const ACTIONS: Action[] = [
  { id: "palette", label: "Command palette", keys: "Ctrl+Shift+P", mac: "Shift+Meta+P" },
  { id: "find", label: "Find a session", keys: "Ctrl+Shift+O", mac: "Shift+Meta+O" },
  { id: "find-text", label: "Find in terminal", keys: "Ctrl+Shift+F", mac: "Meta+F" },
  { id: "new-window", label: "New window", keys: "Ctrl+Shift+M", mac: "Shift+Meta+N" },
  { id: "new-session", label: "New session", keys: "Ctrl+Shift+N", mac: "Meta+N" },
  { id: "local-shell", label: "Open a local shell", keys: "Ctrl+Shift+T", mac: "Meta+T" },
  { id: "close-tab", label: "Close tab", keys: "Ctrl+Shift+W", mac: "Meta+W" },
  { id: "reopen-tab", label: "Reopen closed tab", keys: "Ctrl+Shift+Z", mac: "Shift+Meta+T" },
  { id: "reconnect", label: "Reconnect tab", keys: "Ctrl+Shift+R", mac: "Shift+Meta+R" },
  { id: "duplicate-tab", label: "Duplicate tab", keys: "Ctrl+Shift+D", mac: "Shift+Meta+D" },
  { id: "detach-tab", label: "Move tab to a new window", keys: "" },
  { id: "pin-tab", label: "Pin or unpin the tab in its pane", keys: "" },
  { id: "next-tab", label: "Next tab", keys: "Ctrl+Tab" },
  { id: "prev-tab", label: "Previous tab", keys: "Ctrl+Shift+Tab" },
  ...tabs,
  { id: "next-pane", label: "Focus the next pane", keys: "F6" },
  { id: "focus-left", label: "Focus the pane to the left", keys: "Alt+ArrowLeft", mac: "Alt+Meta+ArrowLeft" },
  { id: "focus-right", label: "Focus the pane to the right", keys: "Alt+ArrowRight", mac: "Alt+Meta+ArrowRight" },
  { id: "focus-up", label: "Focus the pane above", keys: "Alt+ArrowUp", mac: "Alt+Meta+ArrowUp" },
  { id: "focus-down", label: "Focus the pane below", keys: "Alt+ArrowDown", mac: "Alt+Meta+ArrowDown" },
  { id: "move-left", label: "Swap the pane with the one to the left", keys: "Ctrl+Shift+ArrowLeft", mac: "Shift+Meta+ArrowLeft" },
  { id: "move-right", label: "Swap the pane with the one to the right", keys: "Ctrl+Shift+ArrowRight", mac: "Shift+Meta+ArrowRight" },
  { id: "move-up", label: "Swap the pane with the one above", keys: "Ctrl+Shift+ArrowUp", mac: "Shift+Meta+ArrowUp" },
  { id: "move-down", label: "Swap the pane with the one below", keys: "Ctrl+Shift+ArrowDown", mac: "Shift+Meta+ArrowDown" },
  { id: "edge-left", label: "Move the pane's edge left", keys: "Alt+Shift+ArrowLeft", mac: "Ctrl+Meta+ArrowLeft" },
  { id: "edge-right", label: "Move the pane's edge right", keys: "Alt+Shift+ArrowRight", mac: "Ctrl+Meta+ArrowRight" },
  { id: "edge-up", label: "Move the pane's edge up", keys: "Alt+Shift+ArrowUp", mac: "Ctrl+Meta+ArrowUp" },
  { id: "edge-down", label: "Move the pane's edge down", keys: "Alt+Shift+ArrowDown", mac: "Ctrl+Meta+ArrowDown" },
  // Windows Terminal's way of splitting. Ctrl+Shift+- is also how Ctrl+_ is typed (undo in shells and Emacs).
  { id: "split-right", label: "Split the pane to the right", keys: "Ctrl+Shift++", mac: "Shift+Meta++" },
  { id: "split-down", label: "Split the pane down", keys: "Ctrl+Shift+-", mac: "Shift+Meta+-" },
  { id: "layout-single", label: "Layout: single", keys: "" },
  { id: "layout-columns", label: "Layout: side by side", keys: "" },
  { id: "layout-rows", label: "Layout: stacked", keys: "" },
  { id: "layout-grid", label: "Layout: 2 × 2 grid", keys: "" },
  { id: "layout-tiles", label: "Layout: tiles", keys: "" },
  { id: "layout-dynamic", label: "Layout: dynamic", keys: "" },
  { id: "toggle-sidebar", label: "Show or hide the activity bar and sessions", keys: "Ctrl+Shift+B", mac: "Shift+Meta+B" },
  { id: "collapse-sidebar", label: "Show or hide the sessions", keys: "Ctrl+Shift+L", mac: "Shift+Meta+L" },
  { id: "toggle-files", label: "Show or hide the file panel", keys: "Ctrl+Shift+E", mac: "Shift+Meta+E" },
  { id: "toggle-status", label: "Show or hide the status bar", keys: "" },
  { id: "toggle-broadcast", label: "Turn broadcast on or off", keys: "Ctrl+Shift+A", mac: "Shift+Meta+A" },
  // No keys on macOS: ⇧⌘Q logs out of the Mac and ⌃⌘Q locks its screen.
  { id: "last-workspace", label: "Switch to the last workspace", keys: "Ctrl+Shift+Q", mac: "" },
  { id: "prev-workspace", label: "Previous workspace", keys: "Ctrl+Shift+PageUp", mac: "Shift+Meta+PageUp" },
  { id: "next-workspace", label: "Next workspace", keys: "Ctrl+Shift+PageDown", mac: "Shift+Meta+PageDown" },
  { id: "tunnels", label: "Tunnels", keys: "Ctrl+Shift+U", mac: "Shift+Meta+U", linux: "Ctrl+Shift+Y" },
  { id: "ports", label: "Ports of this server", keys: "" },
  { id: "snippets", label: "Snippets", keys: "Ctrl+Shift+S", mac: "Shift+Meta+S" },
  { id: "coop", label: "Terminal Co-op", keys: "Ctrl+Shift+G", mac: "Shift+Meta+G" },
  { id: "send-files", label: "Send files to a person", keys: "" },
  { id: "receive-files", label: "Receive files from a person", keys: "" },
  { id: "sync", label: "Sync the account now", keys: "Ctrl+Shift+J", mac: "Shift+Meta+J" },
  { id: "credentials", label: "Shared logins", keys: "" },
  { id: "getting-started", label: "Getting started", keys: "" },
  { id: "import", label: "Import sessions", keys: "" },
  { id: "export", label: "Export all sessions", keys: "" },
  { id: "settings", label: "Settings", keys: "Ctrl+,", mac: "Meta+," },
  { id: "font-bigger", label: "Larger terminal font", keys: "Ctrl+=", mac: "Meta+=" },
  { id: "font-smaller", label: "Smaller terminal font", keys: "Ctrl+-", mac: "Meta+-" },
  { id: "font-reset", label: "Default terminal font size", keys: "Ctrl+0", mac: "Meta+0" },
  { id: "wheel-zoom-tab", label: "Zoom the tab's text with the mouse wheel", keys: "Ctrl+Wheel", mac: "Meta+Wheel" },
  { id: "wheel-zoom-all", label: "Zoom every terminal's text with the mouse wheel", keys: "" },
  { id: "theme", label: "Switch between light and dark", keys: "" },
  { id: "lock", label: "Lock xtermium", keys: "Ctrl+Shift+K", mac: "Shift+Meta+K" },
];

/** Chords the terminal itself uses; binding one to an action takes it away from the terminal. */
export const TERMINAL_KEYS: Record<string, string> = {
  "Ctrl+Shift+C": "copy",
  "Ctrl+Shift+V": "paste",
  "Meta+C": "copy",
  "Meta+V": "paste",
  "Shift+Insert": "paste",
  "Shift+PageUp": "scroll back",
  "Shift+PageDown": "scroll forward",
};

const MODIFIERS = new Set(["Control", "Shift", "Alt", "Meta", "AltGraph", "CapsLock"]);

/** The plus and minus keys by their key codes, which are theirs on every keyboard layout, whatever Shift
 *  makes of them ("+", "*", "_"…). */
const SIGNED: Record<number, string> = { 187: "+", 189: "-" };

/** The chord a key press makes, like "Ctrl+Shift+P"; "" for a lone modifier. Letters and digits
 *  go by physical key, so Shift or the keyboard layout don't change them; plus and minus neither, with Shift. */
export function chord(e: KeyboardEvent): string {
  if (MODIFIERS.has(e.key)) return "";
  const key = e.code.startsWith("Key")
    ? e.code.slice(3)
    : e.code.startsWith("Digit")
      ? e.code.slice(5)
      : e.shiftKey && SIGNED[e.keyCode]
        ? SIGNED[e.keyCode]
        : e.key === " "
          ? "Space"
          : e.key.length === 1
            ? e.key.toUpperCase()
            : e.key;
  return [...modifiers(e), key].filter(Boolean).join("+");
}

/** Whether a key press with Ctrl or Alt held types its character instead of being a chord: AltGr, which
 *  Windows reports as Ctrl+Alt. On a Mac that is Option when it gives a sign (⌥L is "@" on a German keyboard,
 *  ⌥7 "|"): the ones shells need are only there. With a letter Option stays Alt (⌥B: a word back). */
export const altGr = (e: KeyboardEvent, os: Os = OS) =>
  e.getModifierState("AltGraph") || (os === "windows" && e.ctrlKey && e.altKey && e.key.length === 1) || optionSign(e, os);

/** A Mac's Option with a key that gives an ASCII sign. */
export const optionSign = (e: KeyboardEvent, os: Os = OS) => os === "macos" && e.altKey && !e.ctrlKey && !e.metaKey && /^[!-/:-@[-`{-~]$/.test(e.key);

/** The modifiers held during an event, in the order chords name them. */
const modifiers = (e: KeyboardEvent | WheelEvent) => [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Meta"].filter(Boolean) as string[];

/** The chord a turn of the mouse wheel makes, like "Ctrl+Shift+Wheel"; "" without a modifier, so a
 *  plain wheel (which scrolls) can never be bound. */
export function wheelChord(e: WheelEvent): string {
  const held = modifiers(e);
  return held.length ? [...held, "Wheel"].join("+") : "";
}

/** The actions the mouse wheel runs: their chord ends in "Wheel", not in a key, so no key press
 *  runs them (not in `bindings()`, not in the command palette). */
export const isWheel = (id: string) => id.startsWith("wheel-");

/** Which font zoom a wheel turn asks for, by the chords of the two wheel actions with the user's
 *  changes applied: this tab's text, every terminal's, or neither (the wheel scrolls). */
export function wheelAction(e: WheelEvent, overrides: Record<string, string>): "tab" | "all" | null {
  const c = wheelChord(e);
  if (!c) return null;
  return c === keysOf("wheel-zoom-tab", overrides) ? "tab" : c === keysOf("wheel-zoom-all", overrides) ? "all" : null;
}

/** A tab's font zoom `by` points further (0: back to none), within the limits of Ctrl+= and Ctrl+-. */
export const zoomed = (zoom: number, by: number) => (by ? Math.max(-8, Math.min(24, zoom + by)) : 0);

/** Whether the interface may run here: xtermium's own windows (wins.rs: `main`, more of them, `win-<n>`, and detached tabs' `tab-<id>`), never framed. */
export const ownWindow = (label: string, framed: boolean) => !framed && (label === "main" || /^(win|tab)-/.test(label));

/** An action's chord before any change of yours: its own for macOS or Linux where those differ. */
export const defaultKeys = (a: Action | undefined, os: Os = OS) => (a ? ((os === "macos" ? a.mac : os === "linux" ? a.linux : undefined) ?? a.keys) : "");

/** The chord bound to an action, with the user's changes applied. One recorded as "Ctrl+Shift+_"
 *  (before `SIGNED`) is the minus key's. */
export const keysOf = (id: string, overrides: Record<string, string>, os: Os = OS) =>
  overrides[id]?.replace(/(Shift\+(?:Meta\+)?)_$/, "$1-") ?? defaultKeys(ACTIONS.find((a) => a.id === id), os);

/** Apple's signs for the modifiers (in its order, ⌃⌥⇧⌘, which chord() keeps too) and the arrows. */
const SIGNS: Record<string, string> = { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Meta: "⌘", ArrowLeft: "←", ArrowRight: "→", ArrowUp: "↑", ArrowDown: "↓" };

/** A chord as this system writes it: "⇧⌘P" on macOS, as stored ("Ctrl+Shift+P") elsewhere, bar the arrows,
 *  which are signs everywhere ("Alt+↓"). */
export function shown(keys: string, os: Os = OS): string {
  const m = /^((?:(?:Ctrl|Alt|Shift|Meta)\+)*)(.+)$/.exec(keys);
  if (os !== "macos" || !m) return keys.replace(/Arrow\w+$/, (k) => SIGNS[k] ?? k);
  return [...m[1].split("+").filter(Boolean), m[2]].map((p) => SIGNS[p] ?? p).join("");
}

/** Chord → action, for every bound action. */
export function bindings(overrides: Record<string, string>, os: Os = OS): Map<string, string> {
  const m = new Map<string, string>();
  for (const a of ACTIONS) {
    const k = keysOf(a.id, overrides, os);
    if (k && !m.has(k) && !isWheel(a.id)) m.set(k, a.id);
  }
  return m;
}

/** How well `query` matches `text`: every word must appear in order (fuzzily); higher is better,
 *  -1 for no match. Consecutive letters and word starts score more. */
export function score(query: string, text: string): number {
  const t = text.toLowerCase();
  let total = 0;
  for (const word of query.toLowerCase().split(/\s+/).filter(Boolean)) {
    // The walk is greedy, so it starts wherever the first letter is, not only at its first place:
    // "SMDatabase" in "Acme/SMDatabase" has an s in the folder, from where a walk leads nowhere.
    const first = [...word][0];
    let best = -1;
    for (let at = t.indexOf(first); at >= 0; at = t.indexOf(first, at + 1)) {
      best = Math.max(best, walk(t, word, at));
    }
    if (best < 0) return -1;
    total += best;
  }
  return total - t.length / 100;
}

/** One greedy walk of `word` through `t` from `start`, where its first letter is; -1 when it doesn't fit. */
function walk(t: string, word: string, start: number): number {
  let [from, last, s] = [start, -2, 0];
  for (const c of word) {
    const j = t.indexOf(c, from);
    if (j < 0) return -1;
    s += j === last + 1 ? 3 : j === 0 || " /-_.@:".includes(t[j - 1]) ? 2 : 1;
    [last, from] = [j, j + 1];
  }
  // letters scattered across the text ("web" in "sho-w or hid-e the status b-ar") aren't a hit:
  // the word has to sit in a stretch about its own length, as an abbreviation does ("prd" in "prod")
  return last - start + 1 > word.length * 2 + 2 ? -1 : s;
}

/** The command palette's filters: what its query searches when one is picked. */
export type Filter = "sessions" | "snippets" | "tunnels" | "workspaces" | "hosts";

/** The palette's hits for `q`, best first: every item without a filter; with one, only the items
 *  in it. Hosts are searched by address alone (the hint), so "10.0" doesn't also find a name.
 *  `tags`: searched but not shown (a session's folders' tags). */
export function find<T extends { label: string; hint: string; tags?: string; in?: Filter[] }>(items: T[], q: string, filter: Filter | null): T[] {
  const pool = filter ? items.filter((it) => it.in?.includes(filter)) : items;
  if (!q) return pool;
  return pool
    .map((it) => [it, score(q, filter === "hosts" ? it.hint : `${it.label} ${it.hint} ${it.tags ?? ""}`), +(score(q, it.label) >= 0)] as const)
    .filter(([, s]) => s >= 0)
    // What is named beats what only mentions it: a saved layout names its sessions in the hint.
    .sort((a, b) => b[2] - a[2] || b[1] - a[1])
    .map(([it]) => it);
}

/** Where an address leads. `sftp`, `ftp` and `s3` open a File transfer tab: `start` is the folder its server's column
 *  opens in, and an S3 address's `bucket` is all it names (its `host` is empty). */
export type Address = { type: "ssh" | "rdp" | "telnet" | "vnc" | "sftp" | "ftp" | "s3"; host: string; port: number; user: string; bucket?: string; start?: string };

/** Each protocol's usual port; a bare `host:port` with one of these picks the protocol. */
const PORTS: Record<"ssh" | "rdp" | "telnet" | "vnc", number> = { ssh: 22, rdp: 3389, telnet: 23, vnc: 5900 };
/** The File transfer ways' usual ports. Only their words pick them: `host:21` stays an SSH address, as it was. */
const FILES_PORTS = { sftp: 22, ftp: 21, s3: 443 };

/** Whether `q` is a File transfer address with a password in it (`ftp://me:pw@host`): never taken, the password is
 *  asked for. Fails closed as src/automation.rs `holds_password`: a ':' before the last '@' is one, whatever it holds. */
export function passwordIn(q: string): boolean {
  const m = /^(?:sftp|ftp|s3)(?::\/\/|\s+)/i.exec(q.trim());
  if (!m) return false;
  const after = q.trim().slice(m[0].length);
  const at = after.lastIndexOf("@");
  return at >= 0 && after.slice(0, at).includes(":");
}

/** How an address reads in the palette and names its tab: `user@host:port`, and a File transfer one as it was typed, without its default port or folder. */
export function addressLabel(a: Address): string {
  if (a.type === "s3") return `s3://${a.bucket}`;
  const user = a.user ? a.user + "@" : "";
  if (a.type === "sftp" || a.type === "ftp") return `${a.type}://${user}${a.host}${a.port === FILES_PORTS[a.type] ? "" : ":" + a.port}`;
  return `${user}${a.host}:${a.port}`;
}

/** `sftp://me@host:2222/folder`, `ftp://host`, `s3://bucket/prefix` (or `sftp host`), as a File transfer address. */
function filesAddress(q: string): Address | null {
  const m = /^(sftp|ftp|s3)(?:\s+|:\/\/)(?:([^@\s/:]+)@)?(\[[0-9a-fA-F:.]+\]|[A-Za-z0-9._-]+)(?::(\d{1,5}))?(\/\S*)?$/i.exec(q.trim());
  if (!m) return null;
  const type = m[1].toLowerCase() as "sftp" | "ftp" | "s3";
  const port = m[4] ? +m[4] : FILES_PORTS[type];
  if (!port || port > 65535) return null;
  const start = m[5] === "/" ? "" : (m[5] ?? "");
  // A bucket is a name, never a user, a port or a host to reach.
  if (type === "s3") return m[2] || m[4] ? null : { type, host: "", port, user: "", bucket: m[3].toLowerCase(), start };
  return { type, host: m[3].replace(/^\[|\]$/g, ""), port, user: m[2] ?? "", start };
}

/** Quick connect: "ssh me@host:2222", "rdp://192.0.2.19", "telnet switch1", "me@host" or
 *  "vnc host:5901", "host:3389" → where to connect. Null when the query isn't an address: a bare word like
 *  "prod" is a search. */
export function quickConnect(q: string): Address | null {
  // A word of the File transfer ways is theirs alone: "s3://key@bucket" is no SSH login named "s3://key".
  if (/^(?:sftp|ftp|s3)(?:\s|:\/\/)/i.test(q.trim())) return passwordIn(q) ? null : filesAddress(q);
  const m = /^(?:(ssh|rdp|telnet|vnc)(?:\s+|:\/\/))?((?:[^@\s]+@)?(?:\[[0-9a-fA-F:.]+\]|[A-Za-z0-9._-]+)(?::\d{1,5})?)$/i.exec(q.trim());
  if (!m) return null;
  const proto = m[1]?.toLowerCase() as keyof typeof PORTS | undefined;
  const at = m[2].lastIndexOf("@");
  const user = at >= 0 ? m[2].slice(0, at) : "";
  let rest = m[2].slice(at + 1);
  let port = 0;
  const p = /^(\[.*\]|[^:]+):(\d+)$/.exec(rest);
  if (p) [rest, port] = [p[1], +p[2]];
  const host = rest.replace(/^\[|\]$/g, "");
  if (!proto && !user && !port && !/[.:]/.test(host)) return null;
  if (port > 65535) return null;
  const type = proto ?? ((Object.keys(PORTS) as (keyof typeof PORTS)[]).find((t) => PORTS[t] === port) || "ssh");
  return { type, host, port: port || PORTS[type], user };
}

const PLACEHOLDER = /\{\{\s*([^{}]+?)\s*\}\}/g;

/** A snippet's `{{name}}` placeholders, each once, in order of appearance. */
export const placeholders = (text: string) => [...new Set([...text.matchAll(PLACEHOLDER)].map((m) => m[1]))];

/** A snippet's text with its placeholders filled in. */
export const fill = (text: string, values: Record<string, string>) => text.replace(PLACEHOLDER, (_, k: string) => values[k] ?? "");

/** How `n` tiled panes sit, as panes per row: about as many columns as rows, and rows that come
 *  out short share their width (7 → 3, 2, 2). */
export function tileRows(n: number): number[] {
  const rows = Math.ceil(n / Math.ceil(Math.sqrt(n)));
  const base = Math.floor(n / rows);
  const extra = n % rows; // the first `extra` rows hold one more
  return Array.from({ length: rows }, (_, r) => base + (r < extra ? 1 : 0));
}

/** Panes' sizes as fractions: each row's height, and each pane's width within its row. */
export type Sizes = { rows: number[]; cols: number[][] };

/** Every row and every pane in a row the same size. */
export const even = (shape: number[]): Sizes => ({ rows: shape.map(() => 1 / shape.length), cols: shape.map((n) => Array(n).fill(1 / n)) });

/** Pane `i` (left to right, top to bottom) of rows holding `shape[r]` panes each, as
 *  [left, top, width, height] in percent. */
export function cell(shape: number[], sizes: Sizes, i: number): [number, number, number, number] {
  let row = 0;
  while (i >= shape[row]) i -= shape[row++];
  const sum = (a: number[], n: number) => a.slice(0, n).reduce((x, y) => x + y, 0) * 100;
  return [sum(sizes.cols[row], i), sum(sizes.rows, row), sizes.cols[row][i] * 100, sizes.rows[row] * 100];
}

/** Moves the line between `list[at - 1]` and `list[at]` by `by` (a fraction): one grows, the
 *  other shrinks, neither below a tenth. */
export function nudge(list: number[], at: number, by: number): number[] {
  const out = [...list];
  const both = out[at - 1] + out[at];
  out[at - 1] = Math.min(both - 0.1, Math.max(0.1, out[at - 1] + by));
  out[at] = both - out[at - 1];
  return out;
}

/** Pane `i` of `n` tiled to fill the area, as [left, top, width, height] in percent. */
export const tile = (n: number, i: number) => cell(tileRows(n), even(tileRows(n)), i);

/** Direction of each move-* action (swap the focused pane with its neighbour), as [x, y]. */
export const MOVES: Record<string, [number, number]> = { "move-left": [-1, 0], "move-right": [1, 0], "move-up": [0, -1], "move-down": [0, 1] };

/** Direction of each edge-* action (move the focused pane's edge), as [x, y]. */
export const EDGES: Record<string, [number, number]> = { "edge-left": [-1, 0], "edge-right": [1, 0], "edge-up": [0, -1], "edge-down": [0, 1] };

/**
 * Pane `pane` with an edge it shares with a neighbour moved by `dx`, a fraction of the area
 * across, or `dy` down: its right (lower) edge if it has one, else its left (upper) one, so the
 * line between panes goes the way of the arrow, as in Windows Terminal. Null when it has no
 * neighbour that way across or down.
 */
export function resize(shape: number[], sizes: Sizes, pane: number, dx: number, dy: number): Sizes | null {
  let row = 0;
  let i = pane;
  while (i >= shape[row]) i -= shape[row++];
  /** The line after item `at` of `n`, or before it for the last one, moved by `d`. */
  const shift = (list: number[], at: number, n: number, d: number) => nudge(list, at < n - 1 ? at + 1 : at, d);
  const out = structuredClone(sizes);
  if (dx && shape[row] > 1) out.cols[row] = shift(sizes.cols[row], i, shape[row], dx);
  else if (dy && shape.length > 1) out.rows = shift(sizes.rows, row, shape.length, dy);
  else return null;
  return out;
}

/** Direction of each focus-* action, as [x, y]. */
export const DIRECTIONS: Record<string, [number, number]> = { "focus-left": [-1, 0], "focus-right": [1, 0], "focus-up": [0, -1], "focus-down": [0, 1] };

/** The pane next to pane `from` in direction [dx, dy], from their rectangles (tile() order);
 *  -1 at the edge. Only a pane past `from`'s edge on that side and level with some of it counts;
 *  the nearest one wins, and the one most in line with `from` on a tie. */
export function neighbour(rects: [number, number, number, number][], from: number, [dx, dy]: [number, number]): number {
  const mid = ([l, t, w, h]: number[]) => [l + w / 2, t + h / 2];
  const [x, y] = mid(rects[from]);
  let [best, least] = [-1, Infinity];
  rects.forEach((r, i) => {
    const [cx, cy] = mid(r);
    const along = (cx - x) * dx + (cy - y) * dy;
    const [l, t, w, h] = rects[from];
    const past = dx ? (dx > 0 ? r[0] - l - w : l - r[0] - r[2]) : dy > 0 ? r[1] - t - h : t - r[1] - r[3];
    const level = dx ? Math.min(t + h, r[1] + r[3]) - Math.max(t, r[1]) : Math.min(l + w, r[0] + r[2]) - Math.max(l, r[0]);
    if (i === from || past < -0.5 || level < 0.5) return;
    const d = along + 2 * Math.abs(dx ? cy - y : cx - x);
    if (d < least) [best, least] = [i, d];
  });
  return best;
}

/** The layout once a tab closed and `tabs` are left: side by side and stacked need two and the grid
 *  four, and with fewer `fallback` takes over. The others take any number, none included, and stay. */
export function layoutAfterClose<L extends string>(layout: L, tabs: number, fallback: L): L {
  const needs: Record<string, number> = { columns: 2, rows: 2, grid: 4 };
  return tabs < (needs[layout] ?? 0) ? fallback : layout;
}

/** Broadcast's tiles: the panes for the ticked tabs `keys`. Panes already there keep their
 *  places, an unticked tab's pane goes, a newly ticked tab's comes last; with none ticked one
 *  empty pane is left. */
export function follow(panes: (number | null)[], keys: number[]): (number | null)[] {
  const next = [...panes.filter((p): p is number => p !== null && keys.includes(p)), ...keys.filter((k) => !panes.includes(k))];
  return next.length ? next : [null];
}

/** The pane with the keyboard once panes went or changed: the one that shows tab `was` still, wherever
 *  it is by now, else the one in place `at`, or the last. */
export function stays(panes: (number | null)[], was: number | null | undefined, at: number): number {
  const i = was == null ? -1 : panes.indexOf(was);
  return i >= 0 ? i : Math.max(0, Math.min(at, panes.length - 1));
}
