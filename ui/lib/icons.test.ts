// Every icon a session or folder can have is drawn, in two tones, with a part that moves on hover.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

// api.ts doesn't load outside Vite: the names are read from its text, comments aside.
const api = readFileSync(new URL("./api.ts", import.meta.url), "utf8").replace(/^\s*\/\/.*$/gm, "");
const names = (start: string, end: string) => [...api.split(start)[1].split(end)[0].matchAll(/"([a-z-]+)"/g)].map((m) => m[1]);
const ICONS = names("export const ICONS = [", "];");
const KINDS = names("export const KIND_ICON: Record<KindName, string> = {", "};");

test("every session icon is drawn, and has a moving part", () => {
  const css = readFileSync(new URL("../app.css", import.meta.url), "utf8");
  assert.ok(KINDS.length > 10);
  assert.equal(new Set(ICONS).size, ICONS.length);
  const called = api.split("export const ICON_NAMES = [")[1].split("];")[0].match(/N_\(/g)!.length;
  assert.equal(called, ICONS.length, "each has a name");
  for (const name of new Set([...ICONS, ...KINDS, "folder-open"])) {
    const svg = readFileSync(new URL(`../../assets/icons/session/${name}.svg`, import.meta.url), "utf8");
    assert.match(svg, /viewBox="0 0 24 24"/, name);
    assert.doesNotMatch(svg, /#[0-9a-f]{3,6}/i, `${name} takes the session's colour`);
    const moves = [...svg.matchAll(/class="(a-[a-z]+)/g)].map((m) => m[1]);
    if (name !== "folder-open") assert.ok(moves.length, `${name} moves`);
    for (const m of moves) assert.ok(css.includes(`:not(.still) .${m} {`), `${name}: ${m}`);
  }
});
