// Names for a form's fields, from the words beside them, for screen readers and voice control. A form
// here is a grid of label and field (app.css `.form`), which the eye pairs and a screen reader can't: this
// ties each field to its label, in every dialog, as they come and go.
const FIELDS = "input:not([type=hidden]), select, textarea";
let last = 0;

/** A field says what it is already: its own words, or a <label> with words around it. */
const named = (el: Element) => el.hasAttribute("aria-label") || el.hasAttribute("aria-labelledby") || !!el.closest("label")?.textContent?.trim() || (el as HTMLInputElement).type === "button";
const idOf = (el: Element) => (el.id ||= `name-${++last}`);

function name(root: Element) {
  for (const label of root.querySelectorAll(".form > span")) {
    const beside = label.nextElementSibling;
    if (!beside || !label.textContent?.trim()) continue;
    for (const f of [beside, ...beside.querySelectorAll(FIELDS)]) {
      if (!f.matches(FIELDS) || named(f)) continue;
      // One of several there (the accent's own-colour picker, beside the swatches) says more itself.
      const title = f !== beside && f.getAttribute("title");
      if (title) f.setAttribute("aria-label", `${label.textContent.trim()}: ${title}`);
      else f.setAttribute("aria-labelledby", idOf(label));
    }
    // Buttons to pick one of (Theme: System, Dark, Light) are a group of that name.
    if (beside.matches("div") && !beside.hasAttribute("role") && beside.querySelectorAll(":scope > button[aria-pressed]").length > 1) {
      beside.setAttribute("role", "group");
      beside.setAttribute("aria-labelledby", idOf(label));
    }
  }
  for (const f of root.querySelectorAll(FIELDS)) {
    if (named(f)) continue;
    // Outside a form: what its tooltip says, else the heading it's under.
    const title = f.getAttribute("title");
    if (title) f.setAttribute("aria-label", title);
    let at: Element | null = f;
    while (!title && (at = at.previousElementSibling ?? at.parentElement) && at !== root)
      if (at.matches("h2, h3")) {
        f.setAttribute("aria-labelledby", idOf(at));
        break;
      }
  }
}

/** Keeps the fields in `root` named while it's on the page. */
export function names(root: Element) {
  let due = 0;
  const seen = new MutationObserver(() => (due ||= requestAnimationFrame(() => ((due = 0), name(root)))));
  name(root);
  seen.observe(root, { childList: true, subtree: true });
  return () => (cancelAnimationFrame(due), seen.disconnect());
}
