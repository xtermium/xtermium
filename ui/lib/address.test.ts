// Run with `npm test`. What the sidebar's Detailed layout writes under a session's name stays on
// screen, so it must not carry a password or a token.
import assert from "node:assert/strict";
import { test } from "node:test";
import { bare } from "./address.ts";

test("an address on screen carries no password", () => {
  assert.equal(bare("https://ada:s3cret@example.com/x?token=abc#t", true), "https://example.com/x");
  assert.equal(bare("ada:s3cret@example.com", true), "example.com");
  assert.equal(bare("https://example.com/@ada", true), "https://example.com/@ada");
  assert.equal(bare("s3 https://k:s@minio.lan", false), "s3 https://minio.lan");
  assert.equal(bare("ada@web-01:22", false), "ada@web-01:22");
});
