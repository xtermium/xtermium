// The Dynamic layout: panes split in two on demand, right or down, as often as there is room. The
// window is a tree: a leaf (null) is a pane, a split holds two parts and where the line between
// them is. The leaves from left to right (first part before second) are App.svelte's `panes`.
import type { Sizes } from "./actions";

/** `down`: `b` is below `a`, else to its right. `at`: `a`'s share of the room. */
export type Split = null | { down: boolean; at: number; a: Split; b: Split };
/** [left, top, width, height] in percent of the area. */
export type Rect = [number, number, number, number];
/** A line between two parts: its split by the turns taken from the top ("ab": a, then b), and that split's room. */
export type Line = { path: string; down: boolean; at: number; room: Rect };

const halves = (s: NonNullable<Split>, [l, t, w, h]: Rect): [Rect, Rect] =>
  s.down ? [[l, t, w, h * s.at], [l, t + h * s.at, w, h * (1 - s.at)]] : [[l, t, w * s.at, h], [l + w * s.at, t, w * (1 - s.at), h]];

/** Every pane's rectangle, in order. */
export function rects(s: Split, room: Rect = [0, 0, 100, 100]): Rect[] {
  if (!s) return [room];
  const [a, b] = halves(s, room);
  return [...rects(s.a, a), ...rects(s.b, b)];
}

/** Every line, to draw and drag. */
export function lines(s: Split, room: Rect = [0, 0, 100, 100], path = ""): Line[] {
  if (!s) return [];
  const [a, b] = halves(s, room);
  return [{ path, down: s.down, at: s.at, room }, ...lines(s.a, a, path + "a"), ...lines(s.b, b, path + "b")];
}

export const leaves = (s: Split): number => (s ? leaves(s.a) + leaves(s.b) : 1);

/** Pane `i`'s path from the top. */
function pathTo(s: Split, i: number): string {
  if (!s) return "";
  const n = leaves(s.a);
  return i < n ? "a" + pathTo(s.a, i) : "b" + pathTo(s.b, i - n);
}

/** The tree with what is at `path` changed by `f`. */
function change(s: Split, path: string, f: (s: Split) => Split): Split {
  if (!path || !s) return f(s);
  return path[0] === "a" ? { ...s, a: change(s.a, path.slice(1), f) } : { ...s, b: change(s.b, path.slice(1), f) };
}

/** Pane `i` split in halves: it keeps the first, and the new pane is `i + 1`. */
export const divide = (s: Split, i: number, down: boolean): Split => change(s, pathTo(s, i), () => ({ down, at: 0.5, a: null, b: null }));

/** Without pane `i`: the other part of its split takes the room. The last pane stays. */
export function remove(s: Split, i: number): Split {
  const path = pathTo(s, i);
  return path ? change(s, path.slice(0, -1), (p) => (path.endsWith("a") ? p!.b : p!.a)) : s;
}

/** The line at `path` put at `at`, a tenth from either end at the least. */
export const put = (s: Split, path: string, at: number): Split => change(s, path, (p) => p && { ...p, at: Math.min(0.9, Math.max(0.1, at)) });

/** An edge of pane `i` moved by `dx`, a fraction of the area across, or `dy` down: its right (lower)
 *  edge if it has one, else its left (upper) one, as in the other layouts (actions.ts `resize`). Null
 *  when it has neither. */
export function push(s: Split, i: number, dx: number, dy: number): Split | null {
  const path = pathTo(s, i);
  const across = lines(s).filter((l) => l.down === !dx && path.startsWith(l.path));
  // The nearest split that has the pane in its first part; else the nearest that has it in its second.
  const l = across.filter((l) => path[l.path.length] === "a").at(-1) ?? across.at(-1);
  if (!l) return null;
  return put(s, l.path, l.at + ((dx || dy) * 100) / l.room[l.down ? 3 : 2]);
}

/** The tree for panes in rows, `shape[r]` in each, sized as they are: what Dynamic starts from. */
export function fromRows(sizes: Sizes): Split {
  const line = (list: number[], down: boolean, part: (i: number) => Split, i = 0): Split => {
    if (i === list.length - 1) return part(i);
    return { down, at: list[i] / list.slice(i).reduce((a, b) => a + b, 0), a: part(i), b: line(list, down, part, i + 1) };
  };
  return line(sizes.rows, true, (r) => line(sizes.cols[r], false, () => null));
}

/** A tree as it was saved: the backend leaves panes out (src/config.rs `Split`), and has checked the rest. */
export const read = (s?: Partial<NonNullable<Split>> | null): Split => (s ? { down: !!s.down, at: s.at ?? 0.5, a: read(s.a), b: read(s.b) } : null);

/** The pane that has the keyboard once pane `i` is gone, by its place after that: the nearest of those that took its room. */
export const heir = (s: Split, i: number): number => (pathTo(s, i).endsWith("b") ? i - 1 : i);
