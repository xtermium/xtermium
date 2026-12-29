// Run with `npm test`. What the sidebar's Detailed layout writes under a session's name stays on
// screen, so it must not carry a password or a token.
import assert from "node:assert/strict";
import { test } from "node:test";
import { bare, lead } from "./address.ts";

test("an address on screen carries no password", () => {
  assert.equal(bare("https://ada:s3cret@example.com/x?token=abc#t", "browser"), "https://example.com/x");
  assert.equal(bare("ada:s3cret@example.com", "browser"), "example.com");
  assert.equal(bare("https://example.com/@ada", "browser"), "https://example.com/@ada");
  assert.equal(bare("s3 https://k:s@minio.lan", "files"), "s3 https://minio.lan");
  assert.equal(bare("ftp u:p@ss@ftp.lan:21", "files"), "ftp u@ftp.lan:21");
  assert.equal(bare("ada@web-01:22", "ssh"), "ada@web-01:22");
  assert.equal(bare("claude --api-key SECRET", "agent"), "claude");
  assert.equal(bare("mysql -pSECRET", "shell"), "mysql");
  assert.equal(bare("my-agent TOKEN=SECRET", "agent"), "my-agent");
  assert.equal(bare("C:\\Program Files\\Git\\bin\\bash.exe", "shell"), "C:\\Program Files\\Git\\bin\\bash.exe");
});

test("a narrow row's address starts at the host", () => {
  const rest = (a: string, type: string) => a.slice(lead(a, type).length);
  assert.equal(rest("ada@web-01:22", "ssh"), "web-01:22");
  assert.equal(rest("sftp ada@ftp.lan:22", "files"), "ftp.lan:22");
  assert.equal(rest("vnc 127.0.0.1:5901", "vnc"), "127.0.0.1:5901");
  assert.equal(rest("s3 http://127.0.0.1:3900", "files"), "127.0.0.1:3900");
  assert.equal(rest("https://example.com/x", "browser"), "example.com/x");
  assert.equal(rest("COM3 @ 9600", "serial"), "COM3 @ 9600");
});
