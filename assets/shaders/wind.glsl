// Wind: the symbols of a command line, carried off by the wind. They stream by in sheets that
// billow one behind another, and gusts run through them in waves, as over a field of grass: where one
// passes they crowd together and light up. In pixel art, in black and white; on the light theme it is
// the negative. Written for xtermium (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)

#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

// In how many sheets, one behind another, the symbols fly, and between which depths.
#define SHEETS 15
#define NEAR 2.6
#define FAR 9.0
// How many of them there are to a unit of length, and how fast the wind carries them.
#define CROWD mix(4.4, 0.75, SMALL)
#define WIND 0.42
// How many big pixels the window is high, about, and in how many shades they are. (In the app's
// preview there are fewer symbols, and bigger ones: as many rows as it has itself.)
#define ROWS mix(400.0, 89.0, SMALL)
#define SHADES 6.0

precision highp int;

// The symbols, five pixels by five, a bit each from the top left:
// $ # > / ~ % & * | { } _ $ # $ #
const int SYMBOLS[16] = int[16](
  16398526, 11512810, 2236546, 1118480, 283712, 27070835, 23386150, 703136,
  4329604, 12720268, 6434950, 32505856, 16398526, 11512810, 16398526, 11512810);

// Chance: a number's bits stirred until nothing of it shows, the same on every graphics card (sin()
// isn't).
uint stir(uint x) {
  x = (x ^ (x >> 15u)) * 2654435769u;
  x = (x ^ (x >> 13u)) * 1640531527u;
  return x ^ (x >> 16u);
}
// Three numbers from 0 up to 1 for a cell of a sheet.
vec3 chance(ivec2 cell, int sheet) {
  uint a = stir(uint(cell.x) + stir(uint(cell.y) + stir(uint(sheet)))), b = stir(a + 1u), c = stir(b + 2u);
  return vec3(a >> 8u, b >> 8u, c >> 8u) / 16777216.0;
}

// The gusts: waves that run with the wind, faster than what it carries, and slant and bend on the way.
float gust(vec2 p, float z, float t) {
  return p.x * 0.80 + 0.70 * sin(p.y * 0.7 + t * 0.19) + 0.30 * p.y + z * 0.22 - t * 0.80;
}

// Where what is at a point of a sheet would be in still air: the wind carries it along, a gust pushes
// it ahead, and the whole sheet billows.
vec2 still(vec2 p, float z, float t) {
  float rise = 0.80 * sin(p.x * 0.58 - t * 0.35 + z * 0.24) + 0.30 * sin(p.x * 1.25 - t * 0.63 - z * 0.20 + 1.0)
    + 0.09 * sin(p.x * 2.8 - t * 1.20 + z * 0.6);
  return vec2(p.x - t * WIND + 0.42 * sin(gust(p, z, t)), p.y - rise);
}

// How crowded it is at a point `p` of a sheet, which in still air would be at `q` (x), and how much
// of a gust is passing (y): streams in the air, with clear sky between them.
vec2 crowded(vec2 p, vec2 q, float z, float t) {
  float crest = 0.5 + 0.5 * cos(gust(p, z, t));
  float stream = 0.5 + 0.5 * sin(q.y * 1.55 + z * 0.30 + 0.8 * sin(q.x * 0.28 + z * 0.4));
  return vec2(stream * stream * stream * (0.30 + 0.60 * crest), crest);
}

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.30

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 60.0, px = 1.0 / iResolution.y;
  // Every pixel of a big one asks for its middle.
  float big = max(1.0, floor(iResolution.y / ROWS + 0.5));
  vec2 p = ((floor(at / big) + 0.5) * big - 0.5 * iResolution.xy) * px;
  // The wind turns a little, now up, now down.
  float turn_ = 0.22 + 0.16 * sin(t * 0.053), c = cos(turn_), s = sin(turn_);
  p = mat2(c, -s, s, c) * p + vec2(0.0, 0.06 * sin(t * 0.11));

  float light = 0.0;
  for (int i = 0; i < SHEETS; i++) {
    // A third of them will do in the preview, or its big symbols cover each other.
    if (SMALL > 0.5 && i % 3 != 1) continue;
    float k = (float(i) + 0.5) / float(SHEETS), z = mix(NEAR, FAR, k), e = big * px * z;
    vec2 here = p * z, q = still(here, z, t);
    vec2 crowd = crowded(here, q, z, t);
    if (crowd.x < 0.04 * (1.0 - SMALL)) continue;

    // How `still` changes from one big pixel to the next says how many of them away a symbol is.
    mat2 j = mat2(still(here + vec2(e * c, -e * s), z, t) - q, still(here + vec2(e * s, e * c), z, t) - q) * CROWD;
    q *= CROWD;
    mat2 to = mat2(j[1][1], -j[0][1], -j[1][0], j[0][0]) / (j[0][0] * j[1][1] - j[1][0] * j[0][1]);

    float bright = (0.18 + 0.36 * crowd.y * crowd.y) * mix(1.0, 0.50, k) * (1.0 + 0.5 * SMALL);
    // The nearest are twice the size, and the farthest a dot; all a size bigger in the preview.
    int size = (z < 3.6 ? 2 : z < 7.2 ? 1 : 0) + int(SMALL);
    vec2 cell = floor(q - 0.5);
    for (int n = 0; n < 4; n++) {
      vec2 id = cell + vec2(n & 1, n >> 1);
      vec3 a = chance(ivec2(id), i);
      // Each flutters about its place.
      vec2 place = id + mix(a.xy, vec2(0.5), 0.5 * SMALL) + 0.10 * sin(a.yx * 6.28 + t * (0.7 + a.xy)), d = to * (place - q);
      float near_ = crowd.x;
      if (SMALL > 0.5) {
        // Across a symbol as big as the preview's the wind bends, and the crowd thins out: both are
        // taken from its middle, looking again from where that seems to be, so that it's whole.
        for (int m = 0; m < 3; m++) d += to * (place - still(here + e * (d * mat2(c, s, -s, c)), z, t) * CROWD);
        near_ = crowded(here + e * (d * mat2(c, s, -s, c)), place / CROWD, z, t).x;
      }
      float there = smoothstep(a.z, a.z + 0.2, near_);
      if (there <= 0.0) continue;
      ivec2 o = ivec2(floor(d + 0.5)) * ivec2(-1, 1) + size * 5 / 2;
      if (size == 0) { if (o == ivec2(0)) light += bright * there; continue; }
      if (o.x < 0 || o.y < 0 || o.x >= size * 5 || o.y >= size * 5) continue;
      o /= size;
      if ((SYMBOLS[int(a.x * 4096.0) & 15] >> (o.y * 5 + o.x) & 1) == 1) light += bright * there;
    }
  }
  light = floor(min(light / 0.55, 1.0) * SHADES + 0.5) / SHADES * 0.55;

  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
