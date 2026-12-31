// What App.svelte and Web.svelte decide about tabs and views, apart from the page so it can be tested.
import type { Kind } from "./api";

/** Terminals, RDP desktops, File transfer tabs and Containers places move to a window of their own
 *  (Detached.svelte has a view for these); VNC, websites, consoles, Co-op and editor tabs don't. */
export const detachable = (k: Kind) => !["vnc", "browser", "kvm", "coop", "file"].includes(k.type);

/** What goes when the tabs in `list` move to the other window, of `all` in this one. An editor tab
 *  and the tab its file is read over (`via`) go together: apart, it can't be saved. An unsaved one
 *  wouldn't keep its changes, so it stays, with that tab; `kept` names it. */
export function together<T extends { unsaved?: boolean; closed?: number }>(list: T[], all: T[], via: (t: T) => T | undefined): { go: T[]; kept?: T } {
  const root = (t: T) => via(t) ?? t;
  const roots = new Set(list.map(root));
  const group = all.filter((t) => roots.has(root(t)));
  const unsaved = group.filter((t) => t.unsaved && !t.closed);
  const held = new Set(unsaved.map(root));
  // Those asked for come last: the window that takes them shows the last.
  const go = [...group.filter((t) => !list.includes(t)), ...group.filter((t) => list.includes(t))].filter((t) => !held.has(root(t)));
  return { go, kept: unsaved[0] };
}

type Box = { left: number; top: number; right: number; bottom: number };

/** How far down a native view in `area` may reach: above every toast that would be over it, since
 *  the view is drawn over the page. */
export const above = (area: Box, toasts: Box[]) =>
  Math.min(area.bottom, ...toasts.filter((t) => t.left < area.right && t.right > area.left && t.top < area.bottom && t.bottom > area.top).map((t) => t.top));
