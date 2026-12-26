import assert from "node:assert/strict";
import { test } from "node:test";
import { one } from "./plural.ts";

test("one of a thing is said in the singular", () => {
  assert.equal(one("used by {n} sessions", { n: 1 }), "used by {n} session");
  assert.equal(one("used by {n} sessions", { n: 2 }), "used by {n} sessions");
  assert.equal(one("the {n} picked folders with everything", { n: 1 }), "the {n} picked folder with everything");
  assert.equal(one("ends in {n} s", { n: 1 }), "ends in {n} s", "a unit isn't a plural");
  assert.equal(one("{name} is there already", { name: "a" }), "{name} is there already");
});
