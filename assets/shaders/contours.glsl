// Contours: hills that never stay still, drawn as a hiker's map draws them. Hairlines join what is
// equally high, every fifth a little bolder, but here the map stands up: one looks over the land at a
// slant, near hills hide what's behind them, and all of it passes slowly by, swells and sinks. On the
// light theme it is the negative. Written for xtermium (Apache-2.0); it runs on Shadertoy as it is,
// as the dark one.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

precision highp int;

#define LINES mix(21.0, 10.0, SMALL)    // from one height to the next unit up
#define TALL 0.85                      // how tall the hills are for their width
#define FAR 17.0                       // how far the eye sees
#define ABOVE mix(2.2, 1.8, SMALL)     // how high over them the eye is
// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.25

// Chance: a number's bits stirred until nothing of it shows, the same on every graphics card (sin()
// isn't).
uint stir(uint x) {
  x = (x ^ (x >> 15u)) * 2654435769u;
  x = (x ^ (x >> 13u)) * 1640531527u;
  return x ^ (x >> 16u);
}
// Which way the land leans at a corner of the grid: each turns at a pace of its own.
vec2 lean(ivec2 c, float t) {
  uint a = stir(uint(c.x) + stir(uint(c.y)));
  float w = float(a >> 8u) / 16777216.0 * 6.2832 + t * (0.6 + 0.8 * float(a & 255u) / 255.0);
  return vec2(cos(w), sin(w));
}
// Smooth hills, and smaller ones on them, `sizes` of them: how high it is here (z), and how steep
// (xy). The small ones sink into the large with the distance (`away`), or they'd be crumbs there. The
// whole cells gone by are counted apart (`from`), so it's as fine after days. (Slope and all in one
// go: looked at from three places instead, it took four times as long to load.)
vec3 land(vec2 at, ivec2 from, float t, int sizes, float away) {
  vec3 sum = vec3(0.0);
  for (int k = 0; k < sizes; k++) {
    float size = float(1 << k), high = k == 0 ? 1.0 : (k == 1 ? 0.26 : 0.04) * smoothstep(8.0, 2.5, away);
    vec2 p = at * size + 0.37 * float(k);
    ivec2 c = ivec2(floor(p));
    vec2 f = p - vec2(c), u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0), du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    c += from * (1 << k) + 91 * k;
    for (int n = 0; n < 4; n++) {
      ivec2 o = ivec2(n & 1, n >> 1);
      vec2 g = lean(c + o, t * (0.30 + 0.15 * float(k))), far = vec2(1 - o), w = mix(u, 1.0 - u, far), dw = mix(du, -du, far);
      float d = dot(g, f - vec2(o));
      sum += high * vec3((g * w.x * w.y + d * vec2(dw.x * w.y, w.x * dw.y)) * size, d * w.x * w.y);
    }
  }
  return sum;
}

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 30.0, px = 1.0 / iResolution.y, light = 0.0;
  vec2 s = (at - 0.5 * iResolution.xy) * px, go = vec2(0.06, 0.20) * t;
  ivec2 c = ivec2(floor(go));

  // The eye looks down at a slant, that rises and sinks a little, and leans from side to side.
  float down = 0.64 + 0.07 * sin(t * 0.13), a = 0.12 * sin(t * 0.09);
  s = mat2(cos(a), -sin(a), sin(a), cos(a)) * s;
  vec3 x = vec3(1, 0, 0), y = vec3(0, sin(down), cos(down)), d = normalize(x * s.x + y * s.y + 1.15 * vec3(0, cos(down), -sin(down)));
  vec3 eye = vec3(fract(go), ABOVE);

  // Along the ray until it's under the land, and back to where it went in.
  float far = (ABOVE - 0.75 * TALL) / -d.z, gap = 0.0, was = 0.0, step_ = 0.0;
  for (int i = 0; i < 56; i++) {
    vec3 p = eye + d * far;
    gap = p.z - TALL * land(p.xy, c, t, 2, far).z;
    if (gap < 0.0 || far > FAR) break;
    was = gap;
    step_ = max(0.55 * gap, 0.010 * far);
    far += step_;
  }
  if (gap < 0.0) far -= step_ * gap / (gap - was - 1e-6);

  if (far < FAR) {
    vec3 here = land((eye + d * far).xy, c, t, 3, far), n = normalize(vec3(-here.xy * TALL, 1.0));
    // How many lines a pixel is wide here, and how many of them away the nearest is. Where it's all
    // but level the land's bend counts too, or a line would swell into a blot between two hills.
    float facing = max(-dot(d, n), 0.06), wide = far * px;
    float one = length(vec2(x.z + d.z * dot(x, n) / facing, y.z + d.z * dot(y, n) / facing)) * wide / 1.15 * LINES / TALL;
    float v = here.z * LINES + t * 0.12, line = floor(v + 0.5), off = abs(v - line), bend = 9.0 * LINES * wide * wide / facing;
    off = 2.0 * off / (one + sqrt(one * one + 2.0 * bend * off) + 1e-6);

    bool bold = mod(line, 5.0) < 0.5;
    // No thinner on a larger screen, and softer in the preview, which is drawn small.
    float thin = mix((bold ? 0.85 : 0.45) * max(1.0, iResolution.y / 1080.0), bold ? 1.7 : 1.2, SMALL), soft = 1.0 + SMALL;
    float lit = 0.5 + 0.5 * dot(n, normalize(vec3(-0.75, 0.35, 0.35)));
    light = clamp(0.5 + (thin - off) / soft, 0.0, 1.0) * (bold ? 0.58 : 0.46) * mix(0.35, 1.0, smoothstep(0.40, 0.95, lit));
    // It fades out far away, and where the lines would run together.
    light *= mix(0.25, 1.0, smoothstep(7.0, 2.0, far)) * smoothstep(FAR, FAR * 0.6, far) * smoothstep(0.75, 0.35, one);
  }
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
