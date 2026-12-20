import assert from "node:assert/strict";
import { test } from "node:test";
import { retype } from "./ime.ts";

test("an input method's change becomes backspaces and text", () => {
  assert.deepEqual(retype("", "a"), { back: 0, text: "a" });
  assert.deepEqual(retype("a", "â"), { back: 1, text: "â" }); // Telex: a, a
  assert.deepEqual(retype("vie", "viê"), { back: 1, text: "ê" });
  assert.deepEqual(retype("viêt", "việt"), { back: 2, text: "ệt" }); // the tone lands two letters back
  assert.deepEqual(retype("abc", "ab"), { back: 1, text: "" });
  assert.deepEqual(retype("same", "same"), { back: 0, text: "" });
  assert.deepEqual(retype("😀x", "😀"), { back: 1, text: "" }); // one Backspace takes one character
});
