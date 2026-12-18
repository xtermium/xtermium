import assert from "node:assert/strict";
import { test } from "node:test";
import { pairOf, parseScheme, isLight, schemeOf } from "./schemes.ts";

test("terminal.sexy and Windows Terminal schemes", () => {
  const colors = Array.from({ length: 16 }, (_, i) => `#${i.toString(16).repeat(6)}`);
  const sexy = parseScheme(JSON.stringify({ name: "Hybrid", color: colors, foreground: "#C5C8C6", background: "#1d1f21" }), "x");
  assert.equal(sexy.name, "Hybrid");
  assert.equal(sexy.ansi[15], 0xffffff);
  assert.equal(sexy.fg, 0xc5c8c6);
  assert.equal(sexy.cursor, sexy.fg);

  const wt = parseScheme(
    JSON.stringify({ name: "WT", background: "#000", foreground: "#fff", cursorColor: "#f00", black: "#111", red: "#222", green: "#333", yellow: "#444", blue: "#555", purple: "#666", cyan: "#777", white: "#888", brightRed: "#abc" }),
    "x",
  );
  assert.deepEqual([wt.bg, wt.fg, wt.cursor], [0, 0xffffff, 0xff0000]);
  assert.equal(wt.ansi[9], 0xaabbcc, "bright red");
  assert.equal(wt.ansi[8], 0x111111, "a missing bright colour falls back to the normal one");

  assert.equal(parseScheme(JSON.stringify({ color: colors, foreground: "#fff", background: "#000" }), "file").name, "file");
  assert.throws(() => parseScheme("{}", "x"), /Expected/);
  assert.throws(() => parseScheme(JSON.stringify({ color: colors, foreground: "nope", background: "#000" }), "x"), /colour/);
});

test("the scheme in effect, as src/settings.rs picks it", () => {
  const all = ["xtermium Dark", "xtermium Light", "Nord"].map((name) => ({ name, bg: 0, fg: 0, cursor: 0, selection: 0, ansi: [] }));
  assert.equal(schemeOf("Auto", all, true).name, "xtermium Dark");
  assert.equal(schemeOf("Auto", all, false).name, "xtermium Light");
  assert.equal(schemeOf("Nord", all, false).name, "Nord");
  assert.equal(schemeOf("gone", all, false).name, "xtermium Dark");
  assert.deepEqual([isLight(0xfdf6e3), isLight(0x1a1b26)], [true, false]);
});

test("a family's Auto follows the theme, and a pick is known by its family", () => {
  const all = ["xtermium Dark", "xtermium Light", "Catppuccin Mocha", "Catppuccin Latte"].map((name) => ({ name, bg: 0, fg: 0, cursor: 0, selection: 0, ansi: [] }));
  assert.equal(schemeOf("Catppuccin Auto", all, false).name, "Catppuccin Latte");
  assert.equal(schemeOf("Catppuccin Auto", all, true).name, "Catppuccin Mocha");
  assert.deepEqual(pairOf("Catppuccin Latte"), { family: "Catppuccin", mode: "light" });
  assert.deepEqual(pairOf("Auto"), { family: "xtermium", mode: "auto" });
  assert.equal(pairOf("My own"), null);
});
