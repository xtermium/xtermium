import assert from "node:assert/strict";
import { test } from "node:test";
import { keep, NONE, pick, step, putBack } from "./pick.ts";

const names = ["a", "b", "c", "d", "e"];
const of = (p: { chosen: ReadonlySet<string> }) => [...p.chosen].sort().join("");

test("clicks pick as file managers do", () => {
  const b = pick(names, NONE, "b");
  assert.equal(of(b), "b");
  assert.equal(of(pick(names, b, "d", { add: true })), "bd");
  assert.equal(of(pick(names, pick(names, b, "d", { add: true }), "d", { add: true })), "b", "Ctrl again lets go");
  const range = pick(names, b, "e", { range: true });
  assert.equal(of(range), "bcde");
  assert.equal(of(pick(names, range, "a", { range: true })), "ab", "Shift turns about the anchor");
  assert.equal(of(pick(names, pick(names, b, "e", { add: true }), "d", { add: true, range: true })), "bde");
  assert.equal(of(pick(names, range, "c")), "c");
  assert.equal(of(pick(names, NONE, "c", { range: true })), "c", "nothing to reach from");
});

test("keys walk the rows and stop at the ends", () => {
  assert.equal(step(names, null, "ArrowDown", 3), "a");
  assert.equal(step(names, null, "ArrowUp", 3), "e");
  assert.equal(step(names, "e", "ArrowDown", 3), "e");
  assert.equal(step(names, "b", "PageDown", 2), "d");
  assert.equal(step(names, "b", "PageUp", 9), "a");
  assert.equal(step(names, "b", "x", 2), null);
  assert.equal(step([], null, "End", 2), null);
});

test("a refresh keeps what's still there", () => {
  const p = keep(["e", "b", "new"], pick(names, pick(names, NONE, "b"), "d", { range: true }));
  assert.deepEqual([of(p), p.anchor, p.cursor], ["b", "b", null]);
});

test("an edited thing goes back where it is by now", () => {
  const list = [{ id: "a" }, { id: "b", n: 1 }, { id: "c" }];
  const is = (x: { id: string }) => x.id === "b";
  list.splice(0, 1); // another window deleted the one before it
  assert.equal(putBack(list, { id: "b", n: 2 }, is), 0);
  assert.deepEqual(list, [{ id: "b", n: 2 }, { id: "c" }]);
  list.splice(0, 1); // and now the thing itself
  assert.equal(putBack(list, { id: "b", n: 3 }, is), 1);
  assert.equal(putBack(list, { id: "d" }, null), 2, "a new one goes on the end");
});
