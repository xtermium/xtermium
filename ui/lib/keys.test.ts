// Run with `npm test`. Keys are found in a sentence of any language, and nothing else is taken for one.
import assert from "node:assert/strict";
import { test } from "node:test";
import { locales, texts } from "../../scripts/i18n.mjs";
import { keyParts, tipParts } from "./keys.ts";

const keys = (text: string, bare = false) => keyParts(text, bare).filter((_, i) => i % 2);

test("shortcuts in a sentence are found", () => {
  assert.deepEqual(keyParts("Ctrl+Shift++ splits the pane to the right, Ctrl+Shift+- splits it down."), ["", "Ctrl+Shift++", " splits the pane to the right, ", "Ctrl+Shift+-", " splits it down."]);
  assert.deepEqual(keys("⇧⌘+ splits, ⇧⌘- too; ⌃⌘← moves, F6 goes on"), ["⇧⌘+", "⇧⌘-", "⌃⌘←", "F6"]);
  assert.deepEqual(keys("(Win+E, Alt+Tab) Strg+Alt+Entf Ctrl+Shift+PageDown Ctrl+,"), ["Win+E", "Alt+Tab", "Strg+Alt+Entf", "Ctrl+Shift+PageDown", "Ctrl+,"]);
});

test("plain words aren't keys", () => {
  for (const t of ["Enter the host to connect to.", "Tab name", "Windows Hello", "Alt text", "C++ and F1x", "a+b"]) assert.deepEqual(keys(t), [], t);
  // A sentence known to name keys: still not the tab it closes.
  assert.deepEqual(keys("R verbindet neu; Eingabe, Esc, Rücktaste oder Strg+C schließen den Tab", true), ["R", "Eingabe", "Esc", "Rücktaste", "Strg+C"]);
  assert.deepEqual(keys("Ctrl+right-click for the menu", true), ["Ctrl"]);
});

test("the shortcut ending a tooltip is found", () => {
  assert.deepEqual(tipParts("Snippets (Ctrl+Shift+S)"), ["Snippets", ["Ctrl+Shift+S"]]);
  assert.deepEqual(tipParts("Settings (Ctrl+,)"), ["Settings", ["Ctrl+,"]]);
  assert.deepEqual(tipParts("Settings (⌘,)"), ["Settings", ["⌘,"]]);
  assert.deepEqual(tipParts("Dynamic (Ctrl+Shift++, Ctrl+Shift+-)"), ["Dynamic", ["Ctrl+Shift++", "Ctrl+Shift+-"]]);
  assert.deepEqual(tipParts("Nächster Treffer, neuer (Umschalt+Enter)"), ["Nächster Treffer, neuer", ["Umschalt+Enter"]]);
  assert.deepEqual(tipParts("下一个匹配，更新（Shift+回车）"), ["下一个匹配，更新", ["Shift+回车"]]);
  assert.deepEqual(tipParts("web (production)"), ["web (production)", []]);
});

test("every language shows the keys the English does", () => {
  const bare = [
    "Type a command and press Enter to run it in a shell.",
    "Type a command on the start screen and press Enter to run it in a shell",
    "R reconnects; Return, Esc, Backspace or Ctrl+C close the tab",
    "Ctrl+right-click for xtermium's menu: put back, paste, close",
    "Search only these; pick again for everything. Tab and Shift+Tab step through the filters.",
    "Click a shortcut, then press the new keys. Backspace removes it, Escape keeps it as it was.",
    "Use ⌘, ⌃, ⌥ or a function key (F1–F12).",
    "Use Ctrl, Alt or a function key (F1–F12).",
    "Hold ⌘, ⌃, ⌥ or ⇧ and turn the mouse wheel.",
    "Hold Ctrl, Alt, Shift or Meta and turn the mouse wheel.",
    "Press Enter at the end (runs it)",
    "Each line is typed and ends with Enter. Write <code>{{name}}</code> for a value to ask for when it runs.",
  ];
  const all = texts();
  for (const t of bare) assert.ok(all.has(t), `"${t}" isn't in the interface any more`);
  for (const [code, dict] of Object.entries(locales()) as [string, Record<string, string>][])
    for (const [en, tr] of Object.entries(dict)) {
      const named = bare.includes(en);
      assert.equal(keys(tr, named).length, keys(en, named).length, `${code}: "${tr}"`);
      assert.equal(tipParts(tr)[1].length, tipParts(en)[1].length, `${code}: "${tr}"`);
    }
});
