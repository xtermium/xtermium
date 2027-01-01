// Taking back a store the backend cleaned (state.svelte.ts `saveStore`).
import type { FilesHow, Session, Store } from "./api";

/** A port the backend can store: a whole number from 1 to 65535. An emptied number box binds null. */
export const portOk = (port: number | null) => Number.isInteger(port) && port! >= 1 && port! <= 65535;

/** The port a File transfer session takes on another way: that way's usual one, unless a port of
 *  the person's own is set. One that can't be saved goes too: S3 hides the box it is in. */
export function howPort(port: number, how: FilesHow): number {
  return !portOk(port) || [21, 22, 443, 990].includes(port) ? { sftp: 22, s3: 443, ftp: 21 }[how] : port;
}

/** Whether a saved password's field holds its mark: one is set, and only the backend has it
 *  (src/shown.rs). */
export const isMark = (secret: string) => secret.startsWith("\u0001");
/** Where the backend puts the automation token in a text made here (src/shown.rs `with_token`). */
export const TOKEN = "{{xtermium-token}}";

/** Whether two plain values hold the same, whatever order their fields come in; a field left
 *  undefined is as good as none. */
export function same(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b || Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a) && a.length !== (b as unknown[]).length) return false;
  const [x, y] = [a as Record<string, unknown>, b as Record<string, unknown>];
  return Object.keys({ ...x, ...y }).every((k) => same(x[k], y[k]));
}

/** What the settings list of sessions and folders. A page lets go of it while xtermium is sealed (state.svelte.ts `letGo`). */
export const LET_GO = ["open_in", "agent_grants"];

/** The settings as stored (`now`), but for what the page (`mine`) changed since it last had them (`was`), which is
 *  kept over them. What it let go of (`gone`) it didn't change. */
export function takeSettings<T extends object>(now: T, mine: T, was: T | null, gone: string[]): T {
  const [m, w] = [mine as Record<string, unknown>, was as Record<string, unknown> | null];
  const kept = w ? Object.keys(now).filter((k) => !gone.includes(k) && JSON.stringify(m[k]) !== JSON.stringify(w[k])) : [];
  return Object.assign(now, Object.fromEntries(kept.map((k) => [k, m[k]])));
}

/** Puts the sessions the backend changed (`stored`, what became of `sent`) in the list on screen,
 *  `live`, each by its id, and only where nobody changed it since it was sent. False, with nothing
 *  done, when more than sessions differ: then the whole store is to be taken. */
export function takeSaved(live: Session[], sent: Store, stored: Store): boolean {
  const [was, now] = [sent.session, stored.session];
  if (was.length !== now.length || was.some((s, i) => !s.id || s.id !== now[i].id)) return false;
  if (!same({ ...sent, session: 0 }, { ...stored, session: 0 })) return false;
  was.forEach((s, i) => {
    if (same(s, now[i])) return;
    // Its place is the same unless the list changed meanwhile.
    const at = live[i]?.id === s.id ? i : live.findIndex((l) => l.id === s.id);
    if (at >= 0 && same(live[at], s)) live[at] = now[i];
  });
  return true;
}
