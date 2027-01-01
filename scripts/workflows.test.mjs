// The jobs that build what people install: actions of others run there beside the signing keys.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";

const dir = new URL("../.github/workflows/", import.meta.url);
const files = readdirSync(dir).map((f) => [f, readFileSync(new URL(f, dir), "utf8").replaceAll("\r", "")]);

test("actions that aren't GitHub's own are pinned to a commit", () => {
  for (const [f, text] of files)
    for (const [, use] of text.matchAll(/uses: (\S+)/g)) assert.ok(/^(actions|\.)\//.test(use) || /@[0-9a-f]{40}$/.test(use), `${f}: ${use}`);
});

test("the nightly compiles before a signing key is there", () => {
  const steps = files.find(([f]) => f === "nightly.yml")[1].split(/\n {6}- /);
  const compiles = steps.flatMap((s, i) => (s.includes("tauri build") ? [i] : []));
  const keys = steps.findIndex((s) => /secrets\.(TAURI_SIGNING|APPLE)/.test(s));
  assert.ok(compiles.length === 1 && compiles[0] < keys, `compiles at steps ${compiles}, keys at ${keys}`);
});
