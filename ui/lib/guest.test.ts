// Run with `npm test`. The script every website gets for a Co-op guest's copy and paste (src/web.rs
// `GUEST`), run against a page that is only what the script touches.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const GUEST = readFileSync(new URL("../../src/web.rs", import.meta.url), "utf8").match(/const GUEST: &str = r##"([\s\S]*?)"##;/)![1];

/** A page whose focused element is `el`; `did` is what got past the script to the browser. */
function page(el: Record<string, unknown>) {
  const did: string[] = [];
  let time = 1000;
  class Clipboard {
    async writeText(text: string) {
      did.push("write " + text);
    }
    async readText() {
      did.push("read");
      return "the owner's";
    }
  }
  class Document {
    contentType = "text/html";
    activeElement = { tagName: "INPUT", dispatchEvent: () => true, ...el };
    execCommand(name: string, _ui?: boolean, value?: string) {
      did.push(value === undefined ? name : `${name} ${value}`);
      return true;
    }
  }
  const w = {
    Clipboard, Document, DOMException, Promise,
    DataTransfer: class { text = ""; setData(_: string, t: string) { this.text = t; } getData() { return this.text; } },
    ClipboardEvent: class { constructor(type: string, init: object) { Object.assign(this, { type }, init); } },
    document: new Document(),
    length: 0,
    getSelection: () => "picked",
    addEventListener() {},
    removeEventListener() {},
  } as any;
  class Clock { now() { return time; } }
  new Function("window", "performance", GUEST)(w, new Clock());
  return { w, did, later: (ms: number) => (time += ms), clipboard: new Clipboard(), guest: (...a: unknown[]) => w.__xtmGuest(...a) };
}

test("while a guest drives a website, its scripts leave the owner's clipboard alone", async () => {
  const p = page({});
  await p.clipboard.writeText("a");
  p.w.document.execCommand("copy");
  assert.deepEqual(p.did.splice(0), ["write a", "copy"], "as ever, before");
  assert.equal(p.guest(), true);
  await assert.rejects(p.clipboard.writeText("b"), { name: "NotAllowedError" });
  await assert.rejects(p.clipboard.readText(), { name: "NotAllowedError" });
  for (const name of ["copy", "Cut", "paste", "pasteAndMatchStyle"]) assert.equal(p.w.document.execCommand(name), false);
  assert.deepEqual(p.did, []);
  p.w.document.execCommand("bold");
  p.later(9000);
  await p.clipboard.writeText("c");
  assert.deepEqual(p.did, ["bold", "write c"], "the rest goes on, and so does all of it after");
});

test("a guest copies, cuts and pastes as the browser would", () => {
  const p = page({});
  p.guest();
  assert.equal(p.guest("copy", "", 9), "picked");
  assert.deepEqual(p.did, []);
  assert.equal(p.guest("cut", "", 9), "picked");
  assert.equal(p.guest("paste", "one\r\ntwo"), "");
  assert.deepEqual(p.did.splice(0), ["delete", "insertText one\ntwo"]);
  // Too long to copy whole: one character more says so, and a cut leaves it in the page.
  assert.equal(p.guest("cut", "", 3), "pick");
  assert.deepEqual(p.did, []);
  const area = page({ tagName: "TEXTAREA" });
  area.guest("paste", "<b>\n&");
  assert.deepEqual(area.did, ["insertHTML &#60;b>\n&#38;"]);
});

test("a password is never copied, a page's own handler comes first, and a PDF gets no clipboard key", () => {
  const secret = page({ type: "password" });
  assert.deepEqual([secret.guest("copy", "", 9), secret.guest("cut", "", 9), secret.did], ["", "", []]);
  const own = page({ dispatchEvent: (e: any) => (e.type !== "paste" && e.clipboardData.setData("text/plain", "its own"), false) });
  assert.deepEqual([own.guest("copy", "", 9), own.guest("cut", "", 9), own.guest("paste", "x"), own.did], ["its own", "its own", "", []]);
  assert.equal(page({ tagName: "EMBED" }).guest(), false);
});
