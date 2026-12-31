// A remote desktop's picture: a desktop-sized image that changed areas are written into, shown
// on a canvas. WebGL2 when the system has it: each area is one texture upload and the screen is
// one draw per display refresh. A desktop larger than its pane is drawn at the pane's own pixels,
// every one the average of the desktop pixels under it (`fit`): scaled by CSS instead, small text
// loses strokes. One that fits, and Canvas2D, keep a desktop-sized canvas that CSS scales.

export type Surface = {
  /** New desktop size; the picture starts black. */
  size(w: number, h: number): void;
  /** RGBA pixels of a changed area. */
  put(x: number, y: number, w: number, h: number, px: Uint8Array): void;
  /** The room the picture has, in device pixels (the pane, or what changed of it). */
  fit(width: number, height: number): void;
  /** Show what was put since the last call; cheap to call once per animation frame. */
  show(): void;
  readonly kind: "webgl2" | "canvas2d";
  /** Give the GPU context back (the tab closed). */
  drop(): void;
};

/** A page gets about 16 live WebGL contexts and loses the oldest beyond that (a terminal or
 *  desktop goes blank). Terminals (glyphs.ts) and desktops share a budget below that; past it
 *  they draw with Canvas2D, slower but fine. */
const BUDGET = 14;
let live = 0;
export const contexts = {
  room: () => live < BUDGET,
  take: () => void live++,
  give: () => void (live = Math.max(0, live - 1)),
};

const GL: WebGLContextAttributes = { alpha: false, antialias: false, depth: false, desynchronized: true };

export function surface(canvas: HTMLCanvasElement): Surface {
  const gl = contexts.room() ? canvas.getContext("webgl2", GL) : null;
  if (!gl) return canvas2d(canvas);
  contexts.take();
  return webgl(canvas, gl);
}

const VERTEX = `#version 300 es
out vec2 uv;
void main() {
  // One triangle covering the canvas; texture row 0 (the desktop's top) at the top.
  vec2 p = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? -3.0 : 1.0);
  uv = vec2((p.x + 1.0) / 2.0, (1.0 - p.y) / 2.0);
  gl_Position = vec4(p, 0.0, 1.0);
}`;

// `taps` squared samples spread over the desktop pixels one canvas pixel covers (`span`, in
// texture coordinates): their average. One tap is the pixel itself.
const FRAGMENT = `#version 300 es
precision highp float;
uniform sampler2D desktop;
uniform vec2 span;
uniform int taps;
in vec2 uv;
out vec4 color;
void main() {
  vec3 sum = vec3(0.0);
  for (int j = 0; j < taps; j++)
    for (int i = 0; i < taps; i++)
      sum += texture(desktop, uv + ((vec2(i, j) + 0.5) / float(taps) - 0.5) * span).rgb;
  color = vec4(sum / float(taps * taps), 1.0);
}`;

/** Samples per axis at most: a desktop shown at a quarter of its size or less takes 16 a pixel. */
const TAPS = 4;

function webgl(canvas: HTMLCanvasElement, gl: WebGL2RenderingContext): Surface {
  let w = 0;
  let h = 0;
  let dirty = false;
  // The room last given (`fit`), device pixels; none yet: the canvas is the desktop's size.
  let room: [number, number] = [0, 0];

  const shader = (type: number, src: string) => {
    const s = gl.createShader(type)!;
    gl.shaderSource(s, src);
    gl.compileShader(s);
    return s;
  };
  const program = gl.createProgram()!;
  gl.attachShader(program, shader(gl.VERTEX_SHADER, VERTEX));
  gl.attachShader(program, shader(gl.FRAGMENT_SHADER, FRAGMENT));
  gl.linkProgram(program);
  gl.useProgram(program);
  const [span, taps] = [gl.getUniformLocation(program, "span"), gl.getUniformLocation(program, "taps")];
  gl.bindVertexArray(gl.createVertexArray());
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);

  let texture: WebGLTexture | null = null;
  function allocate() {
    if (texture) gl.deleteTexture(texture);
    texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, Math.max(1, w), Math.max(1, h));
    gl.clearColor(0, 0, 0, 1);
    scale();
    gl.clear(gl.COLOR_BUFFER_BIT);
    dirty = false;
  }

  /** Sizes the canvas for the room: the desktop's own size when it fits (texels are canvas
   *  pixels, and CSS scales it up), else the size it is shown at, to the device pixel. An axis
   *  with room left takes the room's parity, so centring it lands on whole pixels. */
  function scale() {
    const by = Math.min(1, room[0] / Math.max(1, w), room[1] / Math.max(1, h)) || 1;
    const fitted = (v: number, max: number) => {
      const n = Math.max(1, Math.min(max, Math.round(v * by)));
      return n < max && (max - n) % 2 ? n + 1 : n;
    };
    const [cw, ch] = by < 1 ? [fitted(w, room[0]), fitted(h, room[1])] : [w, h];
    // Setting a canvas's size clears it, even to the size it has.
    if (canvas.width !== cw || canvas.height !== ch) [canvas.width, canvas.height] = [cw, ch];
    gl.viewport(0, 0, cw, ch);
    const n = Math.min(TAPS, Math.ceil(Math.max(w / cw, h / ch)));
    const filter = n > 1 ? gl.LINEAR : gl.NEAREST;
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
    gl.uniform2f(span, 1 / cw, 1 / ch);
    gl.uniform1i(taps, n);
  }

  // ponytail: after a GPU reset the picture comes back area by area as the server repaints;
  // keep a CPU copy (or ask the server for a full refresh) if that proves too visible.
  canvas.addEventListener("webglcontextlost", (e) => e.preventDefault());
  canvas.addEventListener("webglcontextrestored", () => {
    Object.assign(api, webgl(canvas, canvas.getContext("webgl2", GL)!));
    api.size(w, h);
    api.fit(...room);
  });

  const api: Surface = {
    kind: "webgl2",
    size(nw, nh) {
      [w, h] = [nw, nh];
      allocate();
    },
    fit(rw, rh) {
      if (rw === room[0] && rh === room[1]) return;
      room = [rw, rh];
      if (!texture) return;
      scale();
      dirty = true;
      api.show();
    },
    put(x, y, pw, ph, px) {
      if (!texture || x + pw > w || y + ph > h) return;
      gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, pw, ph, gl.RGBA, gl.UNSIGNED_BYTE, px);
      dirty = true;
    },
    show() {
      if (!dirty) return;
      dirty = false;
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },
    drop() {
      // By hand: WebKitGTK keeps them until the garbage collector comes by.
      gl.deleteTexture(texture);
      canvas.width = canvas.height = 1;
      gl.getExtension("WEBGL_lose_context")?.loseContext();
      contexts.give();
    },
  };
  return api;
}

function canvas2d(canvas: HTMLCanvasElement): Surface {
  const c = canvas.getContext("2d", { alpha: false })!;
  return {
    kind: "canvas2d",
    size(w, h) {
      [canvas.width, canvas.height] = [w, h];
      c.fillStyle = "#000";
      c.fillRect(0, 0, w, h);
    },
    put(x, y, w, h, px) {
      if (w && h && px.length === w * h * 4) c.putImageData(new ImageData(new Uint8ClampedArray(px.buffer as ArrayBuffer, px.byteOffset, px.length), w, h), x, y);
    },
    fit() {},
    show() {},
    drop() {},
  };
}
