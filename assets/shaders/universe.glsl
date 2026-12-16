// Universe: flying through small orbs of light, past drifting clouds of gas, in black and white. On
// the light theme it is the negative: dark orbs on white. Written for xtermium (Apache-2.0); it runs
// on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)

#ifdef XTERMIUM
#define LIGHT xtermiumLight
#else
#define LIGHT 0.0
#endif

// How many sheets of orbs are in flight, and how many of them pass in a second.
#define SHEETS 12.0
#define SPEED 0.42
// How far the camera rolls in a second, in radians.
#define ROLL 0.052

// Chance: a number's bits stirred until nothing of it shows, the same on every graphics card (sin()
// isn't). Each gives numbers from 0 up to 1.
precision highp int;
uint stir(uint x) {
  x = (x ^ (x >> 15u)) * 2654435769u;
  x = (x ^ (x >> 13u)) * 1640531527u;
  return x ^ (x >> 16u);
}
float unit(uint x) { return float(x >> 8u) / 16777216.0; }
uint seedOf(vec2 p) {
  uvec2 u = floatBitsToUint(p);
  return stir(u.x + stir(u.y + 77u));
}
float hash(vec2 p) { return unit(seedOf(p)); }
vec4 hash4(vec2 p) {
  uint a = seedOf(p), b = stir(a + 1u), c = stir(b + 2u), d = stir(c + 3u);
  return vec4(unit(a), unit(b), unit(c), unit(d));
}
mat2 turn(float a) {
  float c = cos(a), s = sin(a);
  return mat2(c, s, -s, c);
}

float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  f = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
}

// Gas: soft clouds bent by one another, with bright threads where they fold.
float gas(vec2 p, float t) {
  float bend = noise(p * 0.9 + vec2(t * 0.05, 3.0)) + 0.5 * noise(p * 1.9 - vec2(t * 0.07, 1.0));
  p += 1.5 * vec2(cos(bend * 4.2), sin(bend * 4.2)) * 0.45;
  float sum = 0.0, amp = 0.5, crease = 1.0;
  for (int i = 0; i < 5; i++) {
    float n = 1.0 - abs(2.0 * noise(p) - 1.0);
    n *= n;
    sum += amp * n * crease;
    crease = clamp(n * 1.6, 0.0, 1.0);
    p = mat2(1.62, 1.18, -1.18, 1.62) * p + vec2(t * 0.03, 7.0);
    amp *= 0.5;
  }
  return sum;
}

// One sheet of orbs, at most one per cell of a grid, `cells` of them to the window's height. An
// orb keeps clear of its cell's edge, so no neighbour has to be looked at.
float sheet(vec2 p, float cells, float seed, float px, float t) {
  vec2 g = turn(seed * 2.4) * p * cells + seed * 19.7;
  g.x += 3.1 * hash(vec2(floor(g.y), seed)); // each row moved over, so they never line up
  vec4 r = hash4(floor(g) + seed * 7.1);
  if (r.z > 0.44) return 0.0;
  float d = length(fract(g) - 0.5 - (r.xy - 0.5) * 0.5) / cells, edge = 0.25 / cells;
  if (d > edge) return 0.0;
  // Most are small and a few large, and all grow as they come nearer. A far one is only a point.
  float big = r.w * r.w * r.w * r.w;
  float size = max((0.010 + 0.045 * big) / cells, px * 0.6);
  // An orb of light: a bright round core, and its glow spreading evenly out from it. The larger
  // it shows, the fainter, so a near one never blots out the text over it.
  float soft = max(size * 0.22, px * 0.6);
  float core = smoothstep(size * 0.62 + soft, size * 0.62 - soft, d);
  float glow = exp(-d / (size * 0.85 + px * 0.4)) * smoothstep(edge, edge * 0.4, d);
  float level = (0.35 + 0.65 * r.w) / (1.0 + 0.05 * max(size / px - 2.0, 0.0));
  return level * (0.70 * core + 0.55 * glow) * (0.9 + 0.1 * sin(t * (0.4 + r.x) + r.y * 40.0));
}

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.40

void mainImage(out vec4 color, in vec2 at) {
  float px = 1.0 / iResolution.y, t = iTime * PACE;
  vec2 p = (at - 0.5 * iResolution.xy) * px;

  // The camera rolls as it flies, a turn in about five minutes, now faster and now slower, and
  // where it's heading wanders.
  vec2 ahead = vec2(0.34 * sin(t * 0.071), 0.20 * sin(t * 0.097 + 1.0));
  vec2 q = turn(t * ROLL + 0.45 * sin(t * 0.083)) * (p - ahead);

  // The gas comes nearer too: two copies, each growing as it fades in and out, half a turn apart.
  float cloud = 0.0;
  for (float i = 0.0; i < 2.0; i++) {
    float go = t * 0.036 + i * 0.5, at = fract(go);
    cloud += (1.0 - abs(2.0 * at - 1.0)) * gas(q * exp2(1.5 - 1.6 * at) + 31.7 * (floor(go) + i * 0.37), t);
  }
  cloud = smoothstep(0.20, 0.95, cloud);

  // Held back where the gas is thickest, so text stays readable over it.
  float light = 0.46 * cloud;

  // The orbs, sheet after sheet, each from far (many, small) to near (few, large) and past.
  for (float i = 0.0; i < SHEETS; i++) {
    float go = (t * SPEED + i) / SHEETS, near = fract(go);
    light += sheet(q, 24.0 * (1.0 - near) + 1.1, mod(floor(go), 64.0) * SHEETS + i, px, t) * smoothstep(0.0, 0.22, near) * smoothstep(1.0, 0.90, near);
  }
  light = clamp(light, 0.0, 1.0);

  // A little grain: shown at a low strength, the dark gradients would step.
  light += (hash(at) - 0.5) * 0.014;
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
