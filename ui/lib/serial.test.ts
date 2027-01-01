// Run with `npm test`: node runs TypeScript directly.
import assert from "node:assert/strict";
import { test } from "node:test";
import { heldBack, oneAtATime } from "./serial.ts";

test("idle waits for the run that is on and the one after it, and starts none", async () => {
  let runs = 0;
  const run = oneAtATime(async () => {
    await new Promise((r) => setTimeout(r, 5));
    runs++;
  });
  await run.idle();
  assert.equal(runs, 0);
  void run();
  void run();
  await run.idle();
  assert.equal(runs, 2);
});

test("a save held back is sent once, with the last of what was given, and at once when asked", async () => {
  const sent: number[] = [];
  const save = heldBack(20, async (n: number) => {
    await new Promise((r) => setTimeout(r, 5));
    sent.push(n);
  });
  save.later(1);
  save.later(2);
  await save.now();
  assert.deepEqual(sent, [2]);
  save.later(3);
  save.drop();
  await new Promise((r) => setTimeout(r, 40));
  await save.now();
  assert.deepEqual(sent, [2], "nothing held back: nothing sent");
  save.later(4);
  await new Promise((r) => setTimeout(r, 22));
  await save.now();
  assert.deepEqual(sent, [2, 4], "one already on its way is waited for, not sent again");
});

test("one run at a time; calls during one share the next run", async () => {
  let [runs, now, most] = [0, 0, 0];
  const run = oneAtATime(async () => {
    runs++;
    most = Math.max(most, ++now);
    await new Promise((r) => setTimeout(r, 5));
    now--;
  });
  const [a, b, c] = [run(), run(), run()];
  assert.equal(b, c, "the calls during the first share one run");
  await Promise.all([a, b, c]);
  assert.deepEqual([runs, most], [2, 1]);
  await run();
  assert.equal(runs, 3, "idle again: a call runs at once");
});

test("a run that fails doesn't stop the next", async () => {
  let runs = 0;
  const run = oneAtATime(async () => {
    if (++runs === 1) throw new Error("disk full");
  });
  const first = run().catch(() => "failed");
  await run();
  assert.equal(await first, "failed");
  assert.equal(runs, 2);
});
