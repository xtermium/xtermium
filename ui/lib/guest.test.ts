// Run with `npm test`. The script every website gets for a Co-op guest's copy and paste (src/web.rs
// `GUEST`), run against a page that is only what the script touches.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const GUEST = readFileSync(new URL("../../src/web.rs", import.meta.url), "utf8").match(/const GUEST: &str = r##"([\s\S]*?)"##;/)![1];

/** A page whose focused element is `el`; `did` is what got past the script to the browser, `say` a message
 *  to it and `press` a key of the keyboard: whether the page's own listeners hear it. */
function page(el: Record<string, unknown>) {
  const did: string[] = [];
  const listeners: Record<string, (e: any) => void> = {};
  const heard = (type: string, e: object) => {
    let on = true;
    listeners[type]({ ...e, stopImmediatePropagation: () => (on = false) });
    return on;
  };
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
    addEventListener: (type: string, f: (e: any) => void) => void (listeners[type] ??= f),
    removeEventListener() {},
  } as any;
  w.parent = w;
  class Clock { now() { return time; } }
  new Function("window", "performance", GUEST)(w, new Clock());
  return { w, did, later: (ms: number) => (time += ms), clipboard: new Clipboard(), guest: (...a: unknown[]) => w.__xtmGuest(...a),
    say: (data: unknown, source: unknown) => heard("message", { data, source }), press: (type: string, code: string) => heard(type, { code }) };
}

/** A frame of another site in page `p`: nothing of it can be read, and it is asked by message. */
const foreign = (p: { w: unknown }) => {
  const asked: string[] = [];
  const f = new Proxy({ closed: false } as any, {
    get: (t, k) => {
      if (k === "parent") return p.w;
      if (k === "closed") return t.closed;
      if (k === "postMessage") return (m: string) => asked.push(m);
      throw new Error("SecurityError");
    },
  });
  return { f, asked };
};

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

test("a frame in a web component hears of a guest too, and is safe only once it has answered", () => {
  const p = page({});
  const { f, asked } = foreign(p);
  p.w.document.activeElement = { tagName: "IFRAME", contentWindow: f };
  assert.equal(p.guest(), false, "a frame nothing is known of");
  assert.equal(p.say("xtm-here", f), false, "the page's own listeners don't hear it");
  assert.deepEqual([p.guest(), asked.splice(0)], [false, ["xtm-guest"]]);
  p.say("xtm-safe", f);
  assert.equal(p.guest(), true);
  // In a closed web component the page sees only the element around the frame.
  p.w.document.activeElement = { tagName: "X-VIEWER" };
  p.say("xtm-unsafe", f);
  assert.equal(p.guest(), false);
  p.say("xtm-safe", f);
  assert.equal(p.guest(), true);
  f.closed = true;
  asked.length = 0;
  assert.deepEqual([p.guest(), asked], [true, []], "a frame that is gone is forgotten");
});

test("a frame's answer counts for one press, since it may show a PDF by the next", () => {
  const p = page({});
  const { f } = foreign(p);
  Object.assign(p.w, { 0: f, length: 1 });
  p.w.document.activeElement = { tagName: "IFRAME", contentWindow: f };
  p.say("xtm-safe", f);
  assert.deepEqual([p.guest(), p.guest()], [true, false]);
  p.say("xtm-safe", f);
  p.say("xtm-here", f);
  assert.equal(p.guest(), false, "another document came into it after the answer");
});

test("only the page around a frame says that a guest drives it, and other messages are left as they are", async () => {
  const p = page({});
  p.say("xtm-guest", foreign(p).f);
  p.say("xtm-guest", p.w);
  await p.clipboard.writeText("the owner's");
  const answers: string[] = [];
  p.w.parent = { postMessage: (m: string) => answers.push(m) };
  p.say("xtm-guest", p.w.parent);
  await assert.rejects(p.clipboard.writeText("b"), { name: "NotAllowedError" });
  assert.deepEqual([p.did, answers], [["write the owner's"], ["xtm-safe"]]);
  const big = { toString: () => assert.fail("made a string of it") };
  assert.equal(p.say(big, null), true);
});

test("a copy holds the clipboard from the start, and spares the program in a web terminal", async () => {
  const wrote: Promise<void>[] = [];
  const own = page({ tagName: "TEXTAREA", selectionStart: 0, selectionEnd: 0, dispatchEvent: (e: any) => (wrote.push(own.clipboard.writeText("x")), e.clipboardData.setData("text/plain", "its line"), false) });
  assert.equal(own.guest("copy", "", 9), "its line");
  await assert.rejects(wrote[0], { name: "NotAllowedError" });
  assert.deepEqual([own.press("keydown", "ControlLeft"), own.press("keydown", "KeyC"), own.press("keydown", "KeyC")], [true, false, false]);
  own.press("keyup", "KeyC");
  assert.equal(own.press("keydown", "KeyC"), true, "the owner's next one");
  // Nothing selected in it, or a page that isn't one: the key goes on.
  const none = page({ tagName: "TEXTAREA", selectionStart: 0, selectionEnd: 0 });
  none.w.getSelection = () => "";
  const text = page({});
  for (const p of [none, text]) {
    p.guest("copy", "", 9);
    assert.equal(p.press("keydown", "KeyC"), true);
  }
});
