// Memory the backend and this page both see, for a remote desktop's big frames (src/pane.rs, WebView2
// alone): the buffers of a token come as an event, three of them, each once.

type Host = { addEventListener(type: "sharedbufferreceived", f: (e: { additionalData: unknown; getBuffer(): ArrayBuffer }) => void): void; releaseBuffer(b: ArrayBuffer): void };
const host = (globalThis as { chrome?: { webview?: Host } }).chrome?.webview;

const SLOTS = 3;
/** The word that says whose turn a slot is, and padding (src/pane.rs `HEAD`). */
const HEAD = 8;

const sets = new Map<number, ArrayBuffer[]>();
const waiting = new Map<number, () => void>();

host?.addEventListener?.("sharedbufferreceived", (e) => {
  const about = e.additionalData as { desktop?: number; slot?: number } | null;
  if (!about?.desktop || about.slot === undefined) return;
  const set = sets.get(about.desktop) ?? [];
  set[about.slot] = e.getBuffer();
  sets.set(about.desktop, set);
  if (Object.keys(set).length === SLOTS) waiting.get(about.desktop)?.();
});

/** Once this page has all the buffers of `token`. */
export const received = (token: number) =>
  new Promise<void>((done) => {
    if (Object.keys(sets.get(token) ?? []).length === SLOTS) return done();
    waiting.set(token, () => (waiting.delete(token), done()));
  });

/** `use` gets the areas in slot `slot`, `length` bytes; then the slot is the backend's again. */
export function areasIn(token: number, slot: number, length: number, use: (areas: Uint8Array) => void) {
  const b = sets.get(token)?.[slot];
  if (!b) return;
  try {
    use(new Uint8Array(b, HEAD, length));
  } finally {
    new Uint32Array(b, 0, 1)[0] = 0;
  }
}

/** No frame comes in these buffers any more. */
export function letGo(token: number) {
  waiting.delete(token);
  for (const b of sets.get(token) ?? []) if (b) host?.releaseBuffer(b);
  sets.delete(token);
}
