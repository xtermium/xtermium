// Tooltips: every element's `title`, drawn in the app's own panel (app.css `.tooltip`) once the
// pointer has rested on it for a second and a half, each one anew: they are for someone who
// stops to wonder, and stay out of the way of someone who knows where they are going. A title
// ending in a shortcut, as `tip()` writes them ("Snippets (Ctrl+Shift+S)"), or in several with commas
// between, shows it in key caps, as does a shortcut within the text (keys.ts). `data-keys` on the
// element says its title names keys alone too ("press Enter").
// The title is taken off the element while the pointer is on it, so the system's own tooltip
// doesn't show as well. Over a website or BMC console the system's shows instead: those pages are
// native views laid over the window, and would cover ours.

import { keyParts, tipParts } from "./keys";

/** How long the pointer rests on an element before its tooltip shows. */
const DELAY = 1500;
const cap = (key: string) => Object.assign(document.createElement("kbd"), { textContent: key });

let on: HTMLElement | null = null;
let text = "";
let box: HTMLDivElement | null = null;
let timer = 0;
let pointer = { x: 0, y: 0 };

/** Puts the title back and takes the tooltip away. */
function leave() {
  clearTimeout(timer);
  // Svelte may have set a new title meanwhile: that one stays.
  if (on && !on.hasAttribute("title")) on.setAttribute("title", text);
  if (box) {
    box.remove();
    box = null;
  }
  on = null;
}

function show() {
  if (!on?.isConnected) return leave();
  const [words, keys] = tipParts(text);
  box = document.createElement("div");
  box.className = "tooltip";
  box.setAttribute("aria-hidden", "true");
  // One child for the words, however many keys are among them: the box sets its children apart.
  const said = document.createElement("span");
  said.append(...keyParts(words, "keys" in on.dataset).map((p, i) => (i % 2 ? cap(p) : p)));
  box.append(said, ...keys.map(cap));
  document.body.append(box);

  // Under the element, centred; above it when there's no room. A tall one (a splitter, a row of
  // the sidebar's tree) has it by the pointer instead.
  const r = on.getBoundingClientRect();
  const b = box.getBoundingClientRect();
  const tall = r.height > 34;
  const x = (tall ? pointer.x : r.left + r.width / 2) - b.width / 2;
  let y = tall ? pointer.y + 21 : r.bottom + 5;
  if (y + b.height > innerHeight - 5) y = (tall ? pointer.y - 13 : r.top - 5) - b.height;
  const left = Math.max(5, Math.min(x, innerWidth - b.width - 5));
  const top = Math.max(5, y);
  const covers = (p: DOMRect) => p.width > 1 && left < p.right && left + b.width > p.left && top < p.bottom && top + b.height > p.top;
  if ([...document.querySelectorAll(".web > .area")].some((el) => covers(el.getBoundingClientRect()))) {
    // The page would hide it: the system's tooltip, from the title put back.
    box.remove();
    box = null;
    on.setAttribute("title", text);
    return;
  }
  Object.assign(box.style, { left: `${left}px`, top: `${top}px` });
}

/** Starts the tooltips of this window. */
export function tooltips() {
  addEventListener(
    "pointerover",
    (e) => {
      const target = e.target as Element;
      if (on?.contains(target)) return;
      const el = target.closest?.<HTMLElement>("[title]");
      leave();
      const title = el?.getAttribute("title");
      if (!el || !title || e.buttons) return;
      [on, text] = [el, title];
      el.removeAttribute("title");
      timer = setTimeout(show, DELAY);
    },
    true,
  );
  addEventListener("pointermove", (e) => (pointer = { x: e.clientX, y: e.clientY }), { capture: true, passive: true });
  addEventListener(
    "pointerout",
    (e) => {
      if (on && !on.contains(e.relatedTarget as Node | null)) leave();
    },
    true,
  );
  for (const type of ["pointerdown", "keydown", "wheel", "blur"]) addEventListener(type, leave, true);
}
