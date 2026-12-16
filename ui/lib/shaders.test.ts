import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const at = new URL("../../assets/shaders/", import.meta.url);
const files = readdirSync(at).filter((f) => f.endsWith(".glsl"));
const list = readFileSync(new URL("./shaders.ts", import.meta.url), "utf8");

test("every built-in shader is offered, drawn sharp, and has a light theme", () => {
  assert.ok(files.length);
  for (const f of files) {
    const src = readFileSync(new URL(f, at), "utf8");
    assert.ok(list.includes(`assets/shaders/${f}?raw`), `${f} isn't in shaders.ts`);
    assert.match(src, /^#pragma xtermium\(sharp\)$/m, `${f} would be drawn at half resolution`);
    assert.match(src, /\bmix\(.*\bLIGHT\)/, `${f} looks the same on the light theme`);
    assert.doesNotMatch(src, /iChannel/, `${f} reads a texture, and they are black here`);
  }
});
