/** What comes up on its own must not take the keyboard from someone who is typing. */

/** The keys a question's own buttons take; any other key is somebody still typing. Copying what
 *  it says is no typing either. */
const OURS = ["Tab", "Shift", "Enter", " ", "Escape", "ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"];
const questionKey = (e: KeyboardEvent) => OURS.includes(e.key) || e.ctrlKey || e.metaKey;

/** For a question that may come up under someone's typing: `key`, a capturing keydown listener,
 *  takes every key until a second has passed without one, and again from any key that isn't
 *  the question's. So the Enter or Space that ends what was being typed answers nothing. */
export function calm(listening: (on: boolean) => void = () => {}, swallowed: () => void = () => {}) {
  let ready = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const wait = () => {
    listening((ready = false));
    clearTimeout(timer);
    timer = setTimeout(() => listening((ready = true)), 1000);
  };
  wait();
  return {
    key(e: KeyboardEvent) {
      if (ready && questionKey(e)) return;
      e.preventDefault();
      e.stopPropagation();
      swallowed();
      wait();
    },
    stop: () => clearTimeout(timer),
  };
}

/** A question of the backend's can come up on its own (a tunnel reconnecting to a changed key) under
 *  someone's typing, and waits as an assistant's does, until the returned function is called. One
 *  with a field (`input` not null: a password) takes every key at once. */
export function hush(input: boolean | null) {
  if (input !== null) return;
  const keys = calm();
  addEventListener("keydown", keys.key, true);
  return () => (keys.stop(), removeEventListener("keydown", keys.key, true));
}

/** Whether a website's pop-up opens as a tab at once, taking the keyboard: a click asked for it,
 *  or, where the system's view can't say (`click` null), it comes from the tab in the focused
 *  pane. Any other is offered, and opens only if the person takes the offer. */
export const popupOpens = (click: boolean | null, focused: boolean) => click ?? focused;
