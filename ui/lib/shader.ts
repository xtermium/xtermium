// Terminal background shaders (Settings › Terminal). One WebGL 2 context per window compiles a
// shader once (programs kept by source; the GPU driver also caches compiled programs between
// runs) and draws one frame for every terminal showing it, at the size of the biggest of them;
// each terminal copies its middle part into a canvas of its own. WebGL 2 is in WebView2, WebKit
// and WebKitGTK alike, so this runs wherever xtermium does.
// Half resolution and 30 frames a second, as a shader from anywhere may be heavy. One made to be
// light asks for every pixel and 60 frames with a line `#pragma xtermium(sharp)`, which other
// GLSL compilers pass over.
import { _ } from "./i18n.svelte";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { still as less } from "./motion";
import { hear, push, sound } from "./sound.svelte";
import { lock } from "./state.svelte";

const SCALE = 0.5;
const FPS = 30;
const SHARP_FPS = 60;
/** A sharp shader's pixels at most: all of a 1440p window's, two thirds each way of a 4K one's. */
const SHARP_PIXELS = 3.8e6;
/** How many times its size a preview is drawn, then made small: what's a pixel wide in a window
 *  would be as wide in a thumbnail, and the picture only noise. */
const SHRINK = 4;
const SHARP = /^[ \t]*#pragma[ \t]+xtermium\(sharp\)/m;

// Shadertoy's inputs. Its textures (iChannel0-3) aren't fed: they read black. And two of our own:
// `xtermiumLight`, 1 on the light theme and 0 on the dark, and `xtermiumPreview`, 1 in a thumbnail,
// where fine detail is better drawn bigger. `XTERMIUM` is defined beside them, so a shader that uses
// them can still run on Shadertoy.
const PRELUDE = `#version 300 es
precision highp float;
uniform vec3 iResolution;
uniform float iTime;
uniform float iTimeDelta;
uniform int iFrame;
uniform vec4 iMouse;
uniform vec4 iDate;
uniform sampler2D iChannel0, iChannel1, iChannel2, iChannel3;
uniform vec3 iChannelResolution[4];
#define XTERMIUM 1
uniform float xtermiumLight;
uniform float xtermiumPreview;
uniform float xtermiumZoom, xtermiumGlow;
out vec4 xtermiumColor;
`;
const MAIN = "\nvoid main() {\n  mainImage(xtermiumColor, (gl_FragCoord.xy - 0.5 * iResolution.xy) / xtermiumZoom + 0.5 * iResolution.xy);\n  vec3 lit = mix(xtermiumColor.rgb, 1.0 - xtermiumColor.rgb, xtermiumLight);\n  lit = min(lit * xtermiumGlow, max(lit, vec3(0.95)));\n  xtermiumColor = vec4(mix(lit, 1.0 - lit, xtermiumLight), 1.0);\n}\n";
const VERTEX_300 = "#version 300 es\nin vec2 p;\nvoid main() { gl_Position = vec4(p, 0.0, 1.0); }";
const VERTEX_100 = "attribute vec2 p;\nvoid main() { gl_Position = vec4(p, 0.0, 1.0); }";
/** Uniforms set when a shader has them: Shadertoy's, GLSL Sandbox's and The Book of Shaders'. */
const UNIFORMS = ["iResolution", "iTime", "iTimeDelta", "iFrame", "iMouse", "iDate", "time", "resolution", "mouse", "u_time", "u_resolution", "u_mouse", "xtermiumLight", "xtermiumPreview", "xtermiumZoom", "xtermiumGlow"];

type Program = { prog: WebGLProgram; at: Record<string, WebGLUniformLocation | null> };

const canvas = document.createElement("canvas");
let gl: WebGL2RenderingContext | null = null;
/** Compiled programs, why one didn't compile, or how to see whether one has by now, by source. */
const programs = new Map<string, Program | string | (() => Program | string | undefined)>();

/** The shader as compiled: a Shadertoy one (`mainImage`) inside its inputs, others as they
 *  are. And how many lines came before the user's, for error messages. */
function fragment(src: string): [string, number] {
  if (/\bmainImage\s*\(/.test(src) && !/\bvoid\s+main\s*\(/.test(src)) return [PRELUDE + src + MAIN, PRELUDE.split("\n").length - 1];
  return [src, 0];
}

// The GPU started over (a driver update, a crash): the browser gives the context back only when told
// that it's wanted. Everything made in it is gone by then.
canvas.addEventListener("webglcontextlost", (e) => e.preventDefault());
canvas.addEventListener("webglcontextrestored", () => {
  gl = null;
  programs.clear();
});

/** The context, null where there is none. A lost one is given as it is until it's back. */
function context(): WebGL2RenderingContext | null {
  if (gl) return gl;
  gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false });
  if (!gl) return null;
  // One triangle over the whole frame.
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  return gl;
}

/** `src` compiled (once: later calls get the same program), or why it doesn't compile. Undefined
 *  while it's being done: that takes up to a second the first time, and waiting for it would hold up
 *  the whole window. */
function compiled(src: string): Program | string | undefined {
  const g = context();
  if (!g) return _("Shaders need WebGL 2, which this system doesn't have.");
  if (g.isContextLost()) return undefined;
  const known = programs.get(src);
  if (known) return typeof known === "function" ? known() : known;
  const [fs, before] = fragment(src);
  const shader = (type: number, text: string) => {
    const s = g.createShader(type)!;
    g.shaderSource(s, text);
    g.compileShader(s);
    return s;
  };
  const v = shader(g.VERTEX_SHADER, /^\s*#version\s+300\s+es/.test(fs) ? VERTEX_300 : VERTEX_100);
  const f = shader(g.FRAGMENT_SHADER, fs);
  const prog = g.createProgram()!;
  g.attachShader(prog, v);
  g.attachShader(prog, f);
  g.bindAttribLocation(prog, 0, "p");
  g.linkProgram(prog);
  // Asking how it went waits for it, so ask first whether it's done. Where the system can't say
  // (no such extension) it is waited for.
  const done = g.getExtension("KHR_parallel_shader_compile")?.COMPLETION_STATUS_KHR;
  const finish = () => {
    if (done && !g.isContextLost() && !g.getProgramParameter(prog, done)) return undefined;
    let made: Program | string;
    if (g.getProgramParameter(prog, g.LINK_STATUS)) {
      made = { prog, at: Object.fromEntries(UNIFORMS.map((n) => [n, g.getUniformLocation(prog, n)])) };
    } else {
      // "ERROR: 0:12: …" counts the lines added before the user's.
      const log = g.getShaderInfoLog(f) || g.getProgramInfoLog(prog) || "";
      made = log.replace(/\b0:(\d+)/g, (_m, n) => _("line {n}", { n: Math.max(1, +n - before) })).trim() || _("It doesn't compile.");
      g.deleteProgram(prog);
    }
    g.deleteShader(v);
    g.deleteShader(f);
    programs.set(src, made);
    return made;
  };
  programs.set(src, finish);
  return finish();
}

/** Why `src` doesn't compile, "" if it does: once that's known, with the window going on meanwhile. */
export async function fault(src: string): Promise<string> {
  for (;;) {
    const made = compiled(src);
    if (made) return typeof made === "string" ? made : "";
    await new Promise((r) => setTimeout(r, 16));
  }
}

type View = { canvas: HTMLCanvasElement; ctx: CanvasRenderingContext2D; srcs: string[]; sharp: boolean; preview: false | (() => boolean); tint: string; at: number; drawn: string };
const views = new Set<View>();
let fps = FPS;
let raf = 0;
let last = 0;
let frames = 0;
/** How much of their sharpness the sharp shaders keep (1 is all): less on a computer that can't
 *  draw them in time, as one without a graphics card of its own. `late` counts towards it.
 *  After `wait` seconds' worth of frames in time (`fine`) it tries sharper again. */
let quality = 1;
let late = 0;
let fine = 0;
let wait = 10;
/** Without a graphics card the processor puts the whole window together again for each frame, whatever is drawn
 *  in it, with all it has. It shows in the page being called back late after a drawn frame (`held`, in ms, over the last ones)
 *  on a screen that calls it back sooner when nothing was drawn (`idle`). When that has gone on for a few seconds
 *  (`over`, in frames; a graphics card that is only weak has had a coarser picture by then), a few frames a second
 *  have to do until `until`. Then it is tried again, after twice as long each time (`hold`). */
let slow = false;
const SLOW_FPS = 5;
let [held, idle, called, drew, over, until, hold] = [0, 0, 0, false, 0, 0, 60_000];
const start = performance.now();
/** The seconds after which a shader's time starts over. Its numbers have seven digits or so: after a
 *  day too few of them are left for what's between two pixels, and smooth shapes tear into stripes.
 *  ponytail: the picture jumps once when it does. */
const AGE = 7200;

/** How big a shader is drawn for the views in `list`: the biggest one's size, times `k`. */
function size(list: View[]) {
  const [cw, ch] = [Math.max(...list.map((v) => v.canvas.clientWidth)), Math.max(...list.map((v) => v.canvas.clientHeight))];
  const { sharp, preview } = list[0];
  const k = sharp ? quality * Math.min(devicePixelRatio, Math.sqrt(SHARP_PIXELS / (cw * ch))) : devicePixelRatio * (preview ? SHRINK : SCALE);
  return { list, k, w: Math.ceil(cw * k), h: Math.ceil(ch * k) };
}

/** Shows the shaders `srcs` in `target` (a window's background), one over the other, until the
 *  returned function runs: at each pixel the brightest of them, on the light theme the darkest, so
 *  several are no harder to read text on than one. They're light on black, as the built-in ones. A
 *  `preview` is the whole picture made small, not a part of the window's. It moves only while what
 *  it's given says so, and never when the system asks for less motion: nobody picked it yet.
 *  `tint` (a CSS colour, "" for none) is the colour it's seen through: its light takes that colour
 *  on the dark theme, its ink on the light one. */
export function show(target: HTMLCanvasElement, srcs: string[], preview: View["preview"] = false, tint = ""): () => void {
  const view = { canvas: target, ctx: target.getContext("2d")!, srcs, sharp: !preview && srcs.every((s) => SHARP.test(s)), preview, tint, at: 100, drawn: "" };
  views.add(view);
  pace();
  wake();
  return () => {
    views.delete(view);
    pace();
    if (views.size) return;
    cancelAnimationFrame(raf);
    raf = 0;
  };
}

/** What a preview's picture depends on. */
const still = (v: View) => `${v.at} ${v.canvas.clientWidth} ${v.canvas.clientHeight} ${devicePixelRatio} ${document.documentElement.dataset.theme}`;

/** Nobody sees the window: it's minimized, or hidden behind the tray. The page isn't told so, and would
 *  go on drawing every frame, so it asks, once a second while there is something to draw. */
let asleep = false;
async function look() {
  if (!views.size) return;
  const w = getCurrentWindow();
  asleep = (await w.isMinimized()) || !(await w.isVisible());
  wake();
}
/** Goes on drawing, if there is something to and someone to see it. */
function wake() {
  if (views.size && !asleep && !lock.locked) raf ||= requestAnimationFrame(tick);
}
setInterval(() => look().catch(() => {}), 1000);
addEventListener("focus", () => ((asleep = false), wake()));
// The lock screen covers it all. Unlocked, it goes on at once (after state.svelte.ts heard it too).
void listen("lock", () => setTimeout(wake));

/** As fast as the fastest shader on show asks. */
function pace() {
  fps = [...views].some((v) => v.sharp) ? SHARP_FPS : FPS;
}

function tick(now: number) {
  if (asleep || lock.locked) return void (raf = 0);
  raf = requestAnimationFrame(tick);
  const gap = now - called;
  called = now;
  // (One long stop of a busy page counts for no more than 100 ms.)
  if (gap < 250) drew ? (held += (Math.min(gap, 100) - held) / 10) : (idle += (gap - idle) / 10);
  drew = false;
  // (A 30 Hz screen is late either way: its own pace, not the drawing's.)
  if (idle > 25) slow = false;
  else if (slow && now > until) [slow, over, held, hold] = [false, 0, 0, Math.min(hold * 2, 3_600_000)];
  else if (!slow && held > 24) {
    if (++over > 150) [slow, until] = [true, now + hold];
  } else if (over) over--;
  // 4 ms of slack: a 60 Hz screen's frames come a little early or late, and 144 Hz skips every other.
  if (now - last < 1000 / (slow ? SLOW_FPS : fps) - 4) return;
  const dt = (now - last) / 1000;
  last = now;
  hear(dt);
  // Half a second's worth of late frames, less the ones in time, and it's drawn coarser. It may have
  // been a busy terminal, so it gets sharper again later, after twice as long each time. A long gap
  // is the window having been hidden, or the page busy once.
  // ponytail: a screen slower than 40 Hz counts as late too, and settles for the coarsest.
  if (fps === SHARP_FPS && !slow && dt < 0.25) {
    if (dt > 1.5 / fps) late++;
    else [late, fine] = [Math.max(0, late - 1), fine + 1];
  }
  if (late > fps / 2) {
    if (quality > 0.4) [quality, wait] = [quality * 0.8, wait * 2];
    late = fine = 0;
  } else if (quality < 1 && fine > fps * wait) [quality, fine] = [Math.min(1, quality / 0.8), 0];
  // Views on screen (hidden ones have no size), by what they show; the previews apart.
  const by = new Map<string, View[]>();
  for (const v of views) {
    if (!v.canvas.clientWidth || !v.canvas.clientHeight) continue;
    if (v.preview && !less() && v.preview()) v.at += dt;
    // A still one is drawn once, and again when its size or the theme changes.
    if (v.preview && v.drawn === still(v)) continue;
    const key = (v.preview ? "preview " : "") + v.srcs.join("\0");
    by.set(key, [...(by.get(key) ?? []), v]);
  }
  const g = by.size ? context() : null;
  if (!g || g.isContextLost()) return;
  const d = new Date();
  const light = +(document.documentElement.dataset.theme === "light");
  frames++;
  const all = [...by.values()].map(size);
  // One size for all of them, the biggest's: a canvas that changes size between two makes its
  // buffers anew, every frame. A smaller one is drawn in its bottom left corner.
  const [cw, ch] = [Math.max(...all.map((s) => s.w)), Math.max(...all.map((s) => s.h))];
  if (canvas.width !== cw || canvas.height !== ch) [canvas.width, canvas.height] = [cw, ch];
  for (const { list, k, w, h } of all) {
    // All of them are asked for at once, so they compile side by side; the ones done are drawn.
    const layers = list[0].srcs.flatMap((src) => {
      const made = compiled(src);
      return typeof made === "object" ? [{ ...made, ahead: list[0].preview ? 0 : sound.ahead * push(src) }] : [];
    });
    if (!layers.length) continue;
    g.viewport(0, 0, w, h);
    g.blendEquation(light ? g.MIN : g.MAX);
    for (const [i, { prog, at: u, ahead }] of layers.entries()) {
      const t = list[0].preview ? list[0].at : ((now - start) / 1000 + ahead) % AGE;
      if (i) g.enable(g.BLEND);
      else g.disable(g.BLEND);
      g.useProgram(prog);
      g.uniform3f(u.iResolution, w, h, 1);
      for (const n of ["iTime", "time", "u_time"]) g.uniform1f(u[n], t);
      g.uniform1f(u.iTimeDelta, dt);
      g.uniform1f(u.xtermiumLight, light);
      g.uniform1f(u.xtermiumPreview, +!!list[0].preview);
      g.uniform1f(u.xtermiumZoom, list[0].preview ? 1 : sound.zoom);
      g.uniform1f(u.xtermiumGlow, list[0].preview ? 1 : sound.glow);
      g.uniform1i(u.iFrame, frames);
      g.uniform4f(u.iMouse, 0, 0, 0, 0);
      g.uniform4f(u.iDate, d.getFullYear(), d.getMonth(), d.getDate(), d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds());
      for (const n of ["resolution", "u_resolution"]) g.uniform2f(u[n], w, h);
      for (const n of ["mouse", "u_mouse"]) g.uniform2f(u[n], 0.5, 0.5);
      g.drawArrays(g.TRIANGLES, 0, 3);
    }
    // Copied in the same frame: the drawing buffer is cleared once it's shown.
    for (const v of list) {
      const [sw, sh] = [Math.ceil(v.canvas.clientWidth * k), Math.ceil(v.canvas.clientHeight * k)];
      const [vw, vh] = v.preview ? [Math.ceil(sw / SHRINK), Math.ceil(sh / SHRINK)] : [sw, sh];
      if (v.canvas.width !== vw || v.canvas.height !== vh) [v.canvas.width, v.canvas.height] = [vw, vh];
      v.ctx.imageSmoothingQuality = "high";
      v.ctx.drawImage(canvas, (w - sw) >> 1, ch - h + ((h - sh) >> 1), sw, sh, 0, 0, vw, vh);
      // Through the colour, on the copy: one drawing serves views of every colour. White times it
      // is the colour and black stays black; on the light theme black screened with it is the colour
      // and white stays white.
      if (v.tint) {
        v.ctx.globalCompositeOperation = light ? "screen" : "multiply";
        v.ctx.fillStyle = v.tint;
        v.ctx.fillRect(0, 0, vw, vh);
        v.ctx.globalCompositeOperation = "source-over";
      }
      v.drawn = still(v);
      drew = true;
    }
  }
}
