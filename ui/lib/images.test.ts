import assert from "node:assert/strict";
import { test } from "node:test";
import { decode, fits, MAX_FRAMES, MAX_PIXELS } from "./images.ts";

// No browser here: count what would have been decoded.
let made = 0;
Object.assign(globalThis, {
  ImageData: class {
    constructor(data: Uint8ClampedArray, w: number, h: number) {
      assert.equal(data.length, w * h * 4);
    }
  },
  createImageBitmap: async () => ({ close() {}, n: ++made }),
});

/** Format 2's body: `[frames u32][duration u32 each][RGBA each]`, cut or padded to `bytes`. */
function anim(frames: number, bytes: number) {
  const b = new Uint8Array(bytes);
  new DataView(b.buffer).setUint32(0, frames, true);
  return b;
}

test("a picture within the budget is decoded, every frame of it", async () => {
  made = 0;
  assert.equal((await decode(0, 2, 2, new Uint8Array(16))).frames.length, 1);
  const p = await decode(2, 2, 1, anim(3, 4 + 12 + 24));
  assert.deepEqual([p.frames.length, p.ends.length, made], [3, 3, 4]);
});

test("a picture that claims more than it may, or more than it carries, is dropped before any decoding", async () => {
  made = 0;
  const bad: [number, number, number, Uint8Array][] = [
    [2, 1, 1, anim(10_000_000, 16)], // a few bytes that claim ten million frames
    [2, 1, 1, anim(MAX_FRAMES + 1, 8 * (MAX_FRAMES + 1) + 4)], // too many frames, all of them there
    [2, 4, 4, anim(3, 4 + 12 + 2 * 64)], // the last frame is missing
    [2, 0, 5, anim(2, 64)],
    [2, 1, 1, anim(0, 64)],
    [2, 1, 1, new Uint8Array(2)],
    [0, 65536, 65536, new Uint8Array(16)], // the sizes of a wall, the bytes of a dot
    [0, 3, 3, new Uint8Array(35)],
    [0, 0, 0, new Uint8Array(0)],
  ];
  for (const [format, w, h, data] of bad) await assert.rejects(decode(format, w, h, data as Uint8Array<ArrayBuffer>), /too big/, `${format} ${w}x${h} ${data.length}`);
  assert.equal(made, 0);
});

test("the budget counts every frame", () => {
  assert.ok(fits(1, 8192, 8192) && fits(MAX_FRAMES, 128, 128));
  assert.ok(!fits(1, 8193, 8192) && !fits(2, 8192, 8192) && !fits(MAX_FRAMES + 1, 1, 1) && !fits(1, 0, 1) && !fits(0, 1, 1));
  assert.equal(MAX_PIXELS, 8192 * 8192);
});
