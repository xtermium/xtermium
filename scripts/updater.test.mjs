// Run with `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { manifest } from "./updater.mjs";

const files = new Map([
  ["xtermium_nightly_x64-setup.exe", "sig-nsis"],
  ["xtermium_nightly_x64_en-US.msi", "sig-msi"],
  ["xtermium_nightly_amd64.AppImage", "sig-appimage"],
  ["xtermium_nightly_amd64.deb", "sig-deb"],
  ["xtermium.app.tar.gz", "sig-mac"],
]);

test("every system that can update itself finds its package", () => {
  const m = manifest(files, "0.11.0", "abc123", "https://example.com/nightly", "2026-12-17T00:00:00Z");
  assert.deepEqual(m.platforms["windows-x86_64-msi"], { signature: "sig-msi", url: "https://example.com/nightly/xtermium_nightly_x64_en-US.msi" });
  assert.equal(m.platforms["darwin-aarch64"].signature, "sig-mac");
  assert.equal(m.platforms["linux-x86_64"].url, "https://example.com/nightly/xtermium_nightly_amd64.AppImage");
  assert.ok(!JSON.stringify(m).includes(".deb"), "a .deb is the system's to update");
  assert.ok(m.notes.includes("abc123"), "the commit tells a later night's build");
});

test("a missing signature stops the publishing", () => {
  assert.throws(() => manifest(new Map([...files].slice(1)), "0.11.0", "abc", "https://example.com", ""), /setup\.exe/);
});
