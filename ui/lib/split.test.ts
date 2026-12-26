// The Dynamic layout's tree: splitting, closing, resizing and what it starts from.
import assert from "node:assert/strict";
import { test } from "node:test";
import { cell, even, neighbour, tileRows } from "./actions.ts";
import { divide, fromRows, heir, leaves, lines, push, put, read, rects, remove, type Split } from "./split.ts";

const near = (a: number[][], b: number[][]) => {
  assert.equal(a.length, b.length);
  a.forEach((r, i) => r.forEach((x, k) => assert.ok(Math.abs(x - b[i][k]) < 1e-9, `${JSON.stringify(a)} is ${JSON.stringify(b)}`)));
};

/** The owner's example: one below, then right, down, right, right, each time in the newest pane. */
const mixed = () => [true, false, true, false, false].reduce<Split>((s, down, i) => divide(s, i, down), null);

test("each split halves the pane it is made in, and only that one", () => {
  const right = divide(divide(null, 0, false), 1, false);
  near(rects(right), [[0, 0, 50, 100], [50, 0, 25, 100], [75, 0, 25, 100]]);
  near(rects(divide(divide(null, 0, true), 1, true)), [[0, 0, 100, 50], [0, 50, 100, 25], [0, 75, 100, 25]]);
  near(rects(mixed()), [[0, 0, 100, 50], [0, 50, 50, 50], [50, 50, 50, 25], [50, 75, 25, 25], [75, 75, 12.5, 25], [87.5, 75, 12.5, 25]]);
  near(rects(divide(right, 0, true)), [[0, 0, 50, 50], [0, 50, 50, 50], [50, 0, 25, 100], [75, 0, 25, 100]]);
});

test("a closed pane's room goes to the one it was split from", () => {
  const s = mixed();
  near(rects(remove(s, 5)), rects([true, false, true, false].reduce<Split>((s, down, i) => divide(s, i, down), null)));
  near(rects(remove(s, 0)).slice(0, 1), [[0, 0, 50, 100]]);
  assert.equal(remove(null, 0), null, "the last one stays");
  let t: Split = s;
  while (leaves(t) > 1) {
    t = remove(t, leaves(t) >> 1);
    const area = rects(t).reduce((a, [, , w, h]) => a + w * h, 0);
    assert.ok(Math.abs(area - 10000) < 1e-6, "they cover it all");
  }
});

test("lines move their own split only", () => {
  const s = mixed();
  assert.deepEqual(lines(s).map((l) => l.path), ["", "b", "bb", "bbb", "bbbb"]);
  near(rects(put(s, "", 0.2)).slice(0, 2), [[0, 0, 100, 20], [0, 20, 50, 80]]);
  near(rects(put(s, "", 0)).slice(0, 1), [[0, 0, 100, 10]]);
  // The keyboard: the right (lower) edge if there is one, else the left (upper).
  const three = divide(divide(null, 0, false), 1, false);
  near(rects(push(three, 1, 0.05, 0)!), [[0, 0, 50, 100], [50, 0, 30, 100], [80, 0, 20, 100]]);
  near(rects(push(three, 2, 0.05, 0)!), [[0, 0, 50, 100], [50, 0, 30, 100], [80, 0, 20, 100]]);
  near(rects(push(three, 0, 0.1, 0)!), [[0, 0, 60, 100], [60, 0, 20, 100], [80, 0, 20, 100]]);
  assert.equal(push(three, 1, 0, 0.1), null, "no line that way");
  assert.equal(push(null, 0, 0.1, 0), null);
});

test("it starts as the layout that was there", () => {
  for (let n = 1; n <= 12; n++) {
    const shape = tileRows(n);
    near(rects(fromRows(even(shape))), Array.from({ length: n }, (_, i) => cell(shape, even(shape), i)));
  }
  near(rects(fromRows({ rows: [0.3, 0.7], cols: [[0.2, 0.8], [1]] })), [[0, 0, 20, 30], [20, 0, 80, 30], [0, 30, 100, 70]]);
});

test("the keys find the pane that is really on that side", () => {
  const r = rects(mixed());
  assert.equal(neighbour(r, 0, [1, 0]), -1, "nothing beside the top one, though others sit further right");
  assert.equal(neighbour(r, 0, [-1, 0]), -1);
  assert.ok(neighbour(r, 0, [0, 1]) > 0);
  assert.equal(neighbour(r, 5, [-1, 0]), 4);
  assert.equal(neighbour(r, 5, [0, -1]), 2);
  assert.equal(neighbour(r, 2, [-1, 0]), 1);
  assert.equal(neighbour(r, 1, [0, -1]), 0);
});

test("a saved tree comes back, panes left out and all", () => {
  const s = mixed();
  assert.deepEqual(read(JSON.parse(JSON.stringify(s, (_, v) => v ?? undefined))), s);
  assert.equal(read(undefined), null, "one pane");
});

test("closing a pane gives the keyboard to one that took its room", () => {
  const s = divide(divide(null, 0, false), 1, true); // left; right top, right bottom
  assert.deepEqual([heir(s, 0), heir(s, 1), heir(s, 2)], [0, 1, 1]);
});
