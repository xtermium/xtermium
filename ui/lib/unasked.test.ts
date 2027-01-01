import { test } from "node:test";
import assert from "node:assert/strict";
import { calm, hush, popupOpens } from "./unasked.ts";

const press = (c: ReturnType<typeof calm>, key: string) => {
  let taken = false;
  c.key({ key, ctrlKey: false, metaKey: false, preventDefault: () => (taken = true), stopPropagation: () => {} } as unknown as KeyboardEvent);
  return !taken;
};

test("a question takes no key while somebody types", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const c = calm();
  assert.equal(press(c, "Enter"), false, "as it comes up");
  t.mock.timers.tick(900);
  assert.equal(press(c, "l"), false);
  t.mock.timers.tick(900);
  assert.equal(press(c, "Enter"), false, "typing on starts the wait again");
  t.mock.timers.tick(1000);
  assert.equal(press(c, "Enter"), true);
  assert.equal(press(c, "s"), false, "typing again");
  assert.equal(press(c, "Enter"), false);
  c.stop();
});

test("a question with a field takes what is typed at once", (t) => {
  const heard = new Set<unknown>();
  Object.assign(globalThis, { addEventListener: (_: string, f: unknown) => heard.add(f), removeEventListener: (_: string, f: unknown) => heard.delete(f) });
  t.after(() => void (delete (globalThis as any).addEventListener, delete (globalThis as any).removeEventListener));
  for (const input of [true, false]) assert.equal(hush(input), undefined);
  assert.equal(heard.size, 0);
  const stop = hush(null);
  assert.equal(heard.size, 1, "yes or no waits");
  stop?.();
  assert.equal(heard.size, 0);
});

test("a pop-up without a click doesn't take the keyboard", () => {
  assert.equal(popupOpens(true, false), true);
  assert.equal(popupOpens(false, true), false);
  assert.equal(popupOpens(null, true), true);
  assert.equal(popupOpens(null, false), false);
});
