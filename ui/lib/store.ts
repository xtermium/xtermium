// Taking back a store the backend cleaned (state.svelte.ts `saveStore`).
import type { Session, Store } from "./api";

/** Whether two plain values hold the same, whatever order their fields come in; a field left
 *  undefined is as good as none. */
export function same(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b || Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a) && a.length !== (b as unknown[]).length) return false;
  const [x, y] = [a as Record<string, unknown>, b as Record<string, unknown>];
  return Object.keys({ ...x, ...y }).every((k) => same(x[k], y[k]));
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
