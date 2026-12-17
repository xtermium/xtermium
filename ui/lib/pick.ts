// Picking rows of a long list by name, as file managers do (Files.svelte): a click picks one,
// Ctrl adds or takes one away, Shift picks from the last plain one to here. Names, not places, so
// the pick outlives a refresh that puts rows elsewhere.

export type Picked = {
  chosen: ReadonlySet<string>;
  /** Where a Shift range starts: the row picked last without Shift. */
  anchor: string | null;
  /** The row the keyboard is on. */
  cursor: string | null;
};
export const NONE: Picked = { chosen: new Set(), anchor: null, cursor: null };

export function pick(names: string[], was: Picked, to: string, how: { add?: boolean; range?: boolean } = {}): Picked {
  const [a, b] = [names.indexOf(was.anchor ?? ""), names.indexOf(to)];
  if (how.range && a >= 0) {
    const run = names.slice(Math.min(a, b), Math.max(a, b) + 1);
    return { chosen: new Set(how.add ? [...was.chosen, ...run] : run), anchor: was.anchor, cursor: to };
  }
  const chosen = new Set(how.add ? was.chosen : []);
  if (!how.add || !chosen.delete(to)) chosen.add(to);
  return { chosen, anchor: to, cursor: to };
}

/** The row a key goes to from `from`, `page` rows at a time for Page Up and Down; null: not such a key. */
export function step(names: string[], from: string | null, key: string, page: number): string | null {
  const [at, end] = [names.indexOf(from ?? ""), names.length - 1];
  const to = { ArrowDown: at + 1, ArrowUp: at < 0 ? end : at - 1, Home: 0, End: end, PageDown: at + page, PageUp: at - page }[key];
  return to === undefined || end < 0 ? null : names[Math.max(0, Math.min(end, to))];
}

/** The pick with what's gone from the list dropped from it. */
export function keep(names: string[], was: Picked): Picked {
  const there = new Set(names);
  const or = (n: string | null) => (n !== null && there.has(n) ? n : null);
  return { chosen: new Set([...was.chosen].filter((n) => there.has(n))), anchor: or(was.anchor), cursor: or(was.cursor) };
}

/** Puts an edited thing back in its list: where it is by now, as another window, a sync or an
 *  assistant may have moved or deleted it while it was open (then it goes on the end). `is` knows
 *  it; null for a new one. Its place. */
export function putBack<T>(list: T[], thing: T, is: ((t: T) => boolean) | null): number {
  const at = is ? list.findIndex(is) : -1;
  if (at < 0) return list.push(thing) - 1;
  list[at] = thing;
  return at;
}
