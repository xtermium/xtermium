// Run with `npm test`. The script that types into a BMC console (src/kvm/mod.rs `INPUT`), run against a page
// that listens for key events as iLO's, MegaRAC's and iDRAC's do.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const mod = readFileSync(new URL("../../src/kvm/mod.rs", import.meta.url), "utf8").replaceAll("\r\n", "\n");
const [FIND, INPUT] = ["FIND", "INPUT"].map((name) => mod.match(new RegExp(`const ${name}: &str = r#"([\\s\\S]*?)"#;`))![1]);

/** What the server gets of `evs`: each key pressed as [the modifiers held then, its code], and what is still held. */
function typed(evs: object[], novnc = false) {
  const [got, down, log]: [string[], Set<string>, string[]] = [[], new Set(), []];
  const mods = /^(Shift|Control|Alt|Meta)/;
  const press = (code: string, on: boolean) => {
    log.push((on ? "+" : "-") + code);
    if (!on) down.delete(code);
    else if (mods.test(code)) down.add(code);
    else got.push([...down, code].join(" "));
  };
  const body = { tagName: "BODY", focus() {}, dispatchEvent: (e: any) => press(e.code, e.type === "keydown") };
  const document = { activeElement: null, body, getElementById: () => null };
  const names: Record<number, string> = { 0xffe1: "ShiftLeft", 0xffe3: "ControlLeft", 0xffea: "AltRight" };
  const window = { document, frames: [], ...(novnc && { rfb: { sendKey: (sym: number, on: boolean) => press(names[sym] ?? String.fromCharCode(sym), on) } }) };
  class KeyboardEvent { constructor(type: string, init: object) { Object.assign(this, { type }, init); } }
  const waiting: (() => void)[] = [];
  new Function("window", "document", "KeyboardEvent", "setTimeout", "evs", FIND + INPUT)(window, document, KeyboardEvent, (f: () => void) => waiting.push(f), evs);
  while (waiting.length) waiting.shift()!();
  return { got, held: [...down], log };
}
const key = (code: string, down = true) => ({ t: "key", code, down });
const text = (text: string) => ({ t: "text", text });

test("a character comes as itself, whatever its typist's layout has held down for it", () => {
  // German: / is Shift+7. French: 1 is Shift and its key. The Shift is still down for the arrow after.
  const { got, held } = typed([key("ShiftLeft"), text("/1"), key("ArrowRight")]);
  assert.deepEqual({ got, held }, { got: ["Slash", "Digit1", "ShiftLeft ArrowRight"], held: ["ShiftLeft"] });
  // German: @ is AltGr+Q, which Windows says as Ctrl+Alt.
  assert.deepEqual(typed([key("ControlLeft"), key("AltRight"), text("@"), key("AltRight", false), key("ControlLeft", false)]).got, ["ShiftLeft Digit2"]);
  // A character that has Shift on a US keyboard too takes the one that is held.
  assert.deepEqual(typed([key("ShiftRight"), text("A"), key("ShiftRight", false)]).log, ["+ShiftRight", "+KeyA", "-KeyA", "-ShiftRight"]);
  assert.deepEqual(typed([text("A/")]), { got: ["ShiftLeft KeyA", "Slash"], held: [], log: ["+ShiftLeft", "+KeyA", "-KeyA", "-ShiftLeft", "+Slash", "-Slash"] });
  // Linux has AltGr alone: another key comes between its press and its letting go, so no menu opens.
  assert.deepEqual(typed([key("AltRight"), text("{")]).log.slice(0, 4), ["+AltRight", "+ControlLeft", "-ControlLeft", "-AltRight"]);
  assert.deepEqual(typed([key("ControlLeft"), key("KeyC")]).got, ["ControlLeft KeyC"], "a chord is a chord");
});

test("noVNC's viewer gets them the same way", () => {
  assert.deepEqual(typed([key("ShiftLeft"), text("/")], true), { got: ["/"], held: ["ShiftLeft"], log: ["+ShiftLeft", "-ShiftLeft", "+/", "-/", "+ShiftLeft"] });
  assert.deepEqual(typed([key("ControlLeft"), key("AltRight"), text("@")], true).got, ["ShiftLeft @"]);
});
