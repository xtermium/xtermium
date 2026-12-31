// Context menus (`.menu`): `{@attach menu(close, x, y)}` opens one at the pointer, moved back
// inside the window if it would spill over an edge. The keyboard goes to its first item; arrow
// keys, Home and End move; Escape or Tab closes it and gives the keyboard back.
import type { Attachment } from "svelte/attachments";
import { keepScroll, leave } from "./motion";

/** Moves a layer floating over everything (a dialog, a menu) to the end of the page while it's
 *  open. Left inside the sidebar, whose stacking it would share (the sidebar isolates its
 *  background), it would paint under the panes. Moving drops the keyboard: it goes back where
 *  it was inside. Closed, it fades out on its own (motion.ts `leave`). */
export function portal(el: HTMLElement) {
  const had = el.contains(document.activeElement) ? (document.activeElement as HTMLElement) : null;
  document.body.append(el);
  had?.focus({ preventScroll: true });
  keepScroll(el);
  // Svelte takes away only the nodes where it put them.
  return () => leave(el);
}

/** Puts a menu or panel at `x`, `y`, moved back inside the window if it would spill over an edge. */
function placeAt(el: HTMLElement, x: number, y: number) {
  Object.assign(el.style, { left: `${x}px`, top: `${y}px` });
  const r = el.getBoundingClientRect();
  const m = 4; // clear of the window's edge
  // Right to left, the menu opens leftwards of x (app.css moves it by its width). Whether that shift is in
  // `r` depends on the entrance animation (it replaces the shift while it runs, and reduced motion has none),
  // so the box is worked out from its layout width instead, which no animation touches.
  const left = document.documentElement.dir === "rtl" ? x - el.offsetWidth : x;
  const dx = Math.max(0, left + el.offsetWidth - innerWidth + m) - Math.max(0, m - left);
  const dy = Math.max(0, r.bottom - innerHeight + m) - Math.max(0, m - r.top);
  Object.assign(el.style, { left: `${x - dx}px`, top: `${y - dy}px` });
}

/** A small panel of controls at `x`, `y` (ColorPick.svelte; it wears `.menu`, so a dialog under it leaves
 *  it the keyboard). Unlike a menu it stays open while it's used: the arrows are its sliders', Tab goes
 *  round inside, and Escape closes it alone and gives the keyboard back. */
export function panel(close: () => void, x: number, y: number): Attachment<HTMLElement> {
  return (el) => {
    const back = document.activeElement;
    const unportal = portal(el);
    placeAt(el, x, y);
    const all = () => [...el.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)")];
    (el.querySelector<HTMLElement>("[aria-pressed=true]") ?? all()[0])?.focus({ preventScroll: true });
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" && e.key !== "Tab") return;
      e.stopPropagation();
      if (e.key === "Escape") return (e.preventDefault(), close());
      const items = all();
      const edge = e.shiftKey ? items[0] : items.at(-1);
      if (document.activeElement === edge) (e.preventDefault(), (e.shiftKey ? items.at(-1) : items[0])?.focus());
    };
    el.addEventListener("keydown", key);
    return () => {
      el.removeEventListener("keydown", key);
      const at = document.activeElement;
      if ((!at || at === document.body || el.contains(at)) && back instanceof HTMLElement && back.isConnected) back.focus({ preventScroll: true });
      unportal();
    };
  };
}

/** Without `x`, `y` the menu places itself (above its button, say) and only takes the keys. */
export function menu(close: () => void, x?: number, y?: number): Attachment<HTMLElement> {
  return (el) => {
    const back = document.activeElement;
    const unportal = portal(el);
    if (x !== undefined && y !== undefined) placeAt(el, x, y);
    const items = () => [...el.querySelectorAll<HTMLElement>("button:not(:disabled)")];
    el.tabIndex = -1;
    // Read as a menu, its items numbered: what holds anything else (the colours, a name) stays as it is.
    if (!el.hasAttribute("role") && !el.querySelector("input, select, textarea")) {
      el.setAttribute("role", "menu");
      for (const b of el.querySelectorAll("button:not([role])")) b.setAttribute("role", "menuitem");
    }
    (items()[0] ?? el).focus({ preventScroll: true });
    const key = (e: KeyboardEvent) => {
      const all = items();
      const at = all.indexOf(document.activeElement as HTMLElement);
      const to = { ArrowDown: at + 1, ArrowUp: (at < 0 ? 0 : at) - 1 + all.length, Home: 0, End: all.length - 1 }[e.key];
      if (to !== undefined) {
        e.preventDefault();
        all[to % all.length]?.focus();
      } else if (e.key === "Enter" && !e.isComposing && e.keyCode !== 229 && (e.target as Element).matches?.("input[type=search]")) {
        // What was searched for: the first one found, right after the field. (Not at the Enter that ends an
        // input method's word, and not an item that is there whatever is searched for.)
        e.preventDefault();
        const next = (e.target as Element).nextElementSibling;
        (next?.matches("button") ? (next as HTMLElement) : next?.querySelector<HTMLElement>("button"))?.click();
      } else if (e.key === "Escape" || e.key === "Tab") {
        e.stopPropagation();
        if (e.key === "Escape") e.preventDefault();
        close();
      }
    };
    // The item picked acts from where the keyboard was, so a dialog it opens gives it back there.
    // (A click in its search field picks nothing.)
    const pick = (e: Event) => !(e.target as Element).closest?.("input") && back instanceof HTMLElement && back.isConnected && back.focus({ preventScroll: true });
    el.addEventListener("keydown", key);
    el.addEventListener("click", pick, true);
    return () => {
      el.removeEventListener("keydown", key);
      el.removeEventListener("click", pick, true);
      // The keyboard goes back unless the item picked moved it on (to a dialog, say).
      const at = document.activeElement;
      if ((!at || at === document.body || el.contains(at)) && back instanceof HTMLElement && back.isConnected) back.focus({ preventScroll: true });
      unportal();
    };
  };
}
