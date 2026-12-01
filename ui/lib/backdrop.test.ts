import assert from "node:assert/strict";
import { test } from "node:test";
import type { Background, Settings } from "./api.ts";
import { alphas, backgroundOf } from "./backdrop.ts";

const near = (a: number, b: number) => assert.ok(Math.abs(a - b) < 1e-9, `${a} is not ${b}`);

test("a background shows at its strength under the panels", () => {
  // Nothing behind: everything solid.
  assert.deepEqual(alphas(0, 0), { window: 1, chrome: 1, picture: 0 });
  // The picture through a panel is as strong as set, and stronger on the bare ground (the bar).
  for (const show of [0.05, 0.25, 0.95]) {
    const a = alphas(0, show);
    near(a.picture * (1 - a.chrome), show);
    assert.equal(a.window, 1);
  }
  // A Transparent window alone: ground and panel together are the opacity set.
  const glass = alphas(0.2, 0);
  near((1 - glass.window) * (1 - glass.chrome), 0.2);
});

test("a workspace's own background wins over every workspace's", () => {
  const b = (kind: Background["kind"]): Background => ({ kind, name: "", show: 0.25, fit: "fill", stamp: 1 });
  const s = { background: b("image"), workspace_backgrounds: { aa: b("shader"), bb: b("") } } as unknown as Settings;
  assert.deepEqual([backgroundOf(s, "aa").of, backgroundOf(s, "aa").b.kind], ["aa", "shader"]);
  assert.equal(backgroundOf(s, "bb").of, "");
  assert.equal(backgroundOf(s, "cc").b, s.background);
});
