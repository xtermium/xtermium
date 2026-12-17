// Motion that CSS alone can't do (app.css has the rest: `--quick`, `--move`, `--glide`): something
// leaving the page, and things in a row going to their new places. None of it holds anything up:
// what leaves is out of reach at once (`inert`), and a row is in its new order before it glides.

const less = matchMedia("(prefers-reduced-motion: reduce)");
/** Less motion is asked for, by the system or in Settings › Appearance (api.ts `shape`): nothing moves. */
export const still = () => less.matches || document.documentElement.hasAttribute("data-still");

/** A dialog that is up: not one on its way out, which takes no keys any more. */
export const DIALOG = ".backdrop:not([data-leaving])";
/** The same for a menu. */
export const MENU = ".menu:not([data-leaving])";

const EASE = "cubic-bezier(0.16, 1, 0.3, 1)"; // app.css `--ease-out`
const token = (name: string) => parseFloat(getComputedStyle(document.documentElement).getPropertyValue(name)) * 1000;

/** Where the boxes inside were scrolled to: taking them off the page forgets it. */
const tops = new WeakMap<Element, number>();
/** Remembers it for `el`, which will `leave`. */
export function keepScroll(el: HTMLElement) {
  el.addEventListener("scroll", (e) => tops.set(e.target as Element, (e.target as Element).scrollTop), { capture: true, passive: true });
}

/** Takes a layer (a dialog, a menu) off the page, fading: an exit, so faster than its arrival. */
export function leave(el: HTMLElement) {
  if (still() || document.hidden) return el.remove();
  el.inert = true;
  el.dataset.leaving = "";
  const parts = [el, ...el.children] as HTMLElement[];
  for (const p of parts) p.style.animation = "none"; // put back on the page, its arrival would play again
  if (!el.isConnected) {
    document.body.append(el);
    for (const box of el.querySelectorAll("*")) if (tops.has(box)) box.scrollTop = tops.get(box)!;
  }
  const time = { duration: token("--quick"), easing: "ease-in", fill: "forwards" } as const;
  el.animate({ opacity: 0 }, time);
  if (el.matches(".backdrop")) el.firstElementChild?.animate({ translate: "0 3px" }, time);
  // By the clock, not the animation's end: a window hidden meanwhile would keep it.
  setTimeout(() => el.remove(), time.duration);
}

/** The children of a row (tabs) glide to their places when one comes, goes or changes places; a new
 *  one fades in where it stands. Each is known by `id`. */
export function glide(id: (el: HTMLElement) => string | undefined) {
  return (row: HTMLElement) => {
    const at = new Map<string, number>();
    const places = () => [...(row.children as Iterable<HTMLElement>)].flatMap((el) => (id(el) === undefined ? [] : [[el, id(el)!, el.offsetLeft] as const]));
    const note = () => {
      at.clear();
      for (const [, key, left] of places()) at.set(key, left);
    };
    const moved = new MutationObserver(() => {
      const first = !at.size;
      if (!first && !still())
        for (const [el, key, left] of places()) {
          const was = at.get(key);
          const time = { duration: token("--glide"), easing: EASE };
          if (was === undefined) el.animate({ opacity: [0, 1] }, time);
          else if (was !== left) el.animate({ translate: [`${was - left}px 0`, "0 0"] }, time);
        }
      note();
      watch();
    });
    // A tab's title changes as its shell runs, and shifts the ones after it: they just go along.
    const sized = new ResizeObserver(note);
    const watch = () => {
      sized.disconnect();
      for (const el of row.children) sized.observe(el);
    };
    note();
    watch();
    moved.observe(row, { childList: true });
    return () => (moved.disconnect(), sized.disconnect());
  };
}

/** What's in `el` is new there (another page of Settings, an opened folder's rows): it settles in,
 *  from `from` pixels below its place. */
export function settle(el: HTMLElement | undefined | null, from = 5) {
  if (el && !still()) el.animate({ opacity: [0, 1], translate: [`0 ${from}px`, "0 0"] }, { duration: token("--move"), easing: EASE });
}
