import assert from "node:assert/strict";
import { test } from "node:test";
import type { Background, Settings } from "./api.ts";
import { alphas, backgroundOf, shaderIn, shadersIn, tintOf, toggled } from "./backdrop.ts";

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
  const b = (kind: Background["kind"]): Background => ({ kind, name: "", show: 0.25, fit: "fill", tint: "", stamp: 1 });
  const s = { background: b("image"), workspace_backgrounds: { aa: b("shader"), bb: b("") } } as unknown as Settings;
  assert.deepEqual([backgroundOf(s, "aa").of, backgroundOf(s, "aa").b.kind], ["aa", "shader"]);
  assert.equal(backgroundOf(s, "bb").of, "");
  assert.equal(backgroundOf(s, "cc").b, s.background);
  // Only where a shader shows is the sound listened to (sound.svelte.ts).
  assert.deepEqual(["aa", "bb", "cc"].map((w) => shaderIn(s, w)), [true, false, false]);
});

test("several built-in shaders are one background", () => {
  const all = ["Trace", "Rain", "Dots"];
  const b = (name: string, kind: Background["kind"] = "shader"): Background => ({ kind, name, show: 0.25, fit: "fill", tint: "", stamp: 1 });
  assert.equal(toggled(b("", ""), all, "Dots"), "Dots");
  // In the order they're offered in, whichever was picked first.
  assert.equal(toggled(b("Dots"), all, "Trace"), "Trace + Dots");
  assert.equal(toggled(b("Trace + Dots"), all, "Trace"), "Dots");
  assert.equal(toggled(b("Dots"), all, "Dots"), "");
  // A picture or a file of one's own isn't one of them: picking one takes its place.
  assert.deepEqual(shadersIn(b("Dots.glsl"), all), []);
  assert.equal(toggled(b("Dots", "image"), all, "Trace"), "Trace");
  // One this version doesn't have is left out.
  assert.deepEqual(shadersIn(b("Rain storm + Dots"), all), ["Dots"]);
});

test("a shader is seen through the colour picked, a picture never", () => {
  const b = (kind: Background["kind"], tint: string): Background => ({ kind, name: "", show: 0.25, fit: "fill", tint, stamp: 1 });
  const s = (accent: string) => ({ accent }) as unknown as Settings;
  assert.equal(tintOf(b("shader", ""), s("#112233")), "");
  assert.equal(tintOf(b("shader", "#abcdef"), s("#112233")), "#abcdef");
  // The accent's follows it; unset, it's the built-in amber.
  assert.equal(tintOf(b("shader", "accent"), s("#112233")), "#112233");
  assert.equal(tintOf(b("shader", "accent"), s("")), "#ffb000");
  assert.equal(tintOf(b("image", "accent"), s("")), "");
  assert.equal(tintOf(undefined, s("")), "");
});
