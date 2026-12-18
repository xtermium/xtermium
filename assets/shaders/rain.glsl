// Rain: columns of small glyphs fall down the screen, each column at a pace of its own, bright at
// its head and fading behind. The glyphs are made of chance, five dots by three: no alphabet's. Black
// and white, so any colour laid over it suits it. Written for xtermium (Apache-2.0); it runs on
// Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.3
// How many rows of glyphs fit in the window's height.
#define ROWS mix(38.0, 10.0, SMALL)

// Chance: a number's bits stirred until nothing of it shows, the same on every graphics card (sin()
// isn't).
uint stir(uint x) {
  x = (x ^ (x >> 15u)) * 2654435769u;
  x = (x ^ (x >> 13u)) * 1640531527u;
  return x ^ (x >> 16u);
}

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 100.0;
  // A glyph's cell is three wide and five high, with a gap around it: 5 by 7 dots.
  vec2 p = vec2(at.x - 0.5 * iResolution.x, iResolution.y - at.y) / iResolution.y * ROWS * vec2(1.4, 1.0);
  ivec2 cell = ivec2(floor(p));
  ivec2 dot_ = ivec2(floor(fract(p) * vec2(5.0, 7.0)));
  uint column = stir(uint(cell.x + 4096));
  // How far the column's head has fallen, in whole rows: it steps, as text does. Then how far behind
  // the head this row is; the next head comes a column's own while later.
  float pace = 2.0 + 5.0 * float(column & 255u) / 255.0, gap = ROWS * (1.3 + float((column >> 8u) & 255u) / 255.0);
  float fallen = floor(t * pace + float((column >> 16u) & 255u));
  float behind = mod(fallen - float(cell.y), gap);
  // The glyph: 15 dots of chance, which change now and then, sooner near the head.
  uint when = uint(floor(t * 0.7 + float(column & 15u))) + uint(behind < 2.0 ? fallen : 0.0);
  uint glyph = stir(uint(cell.y + 4096) * 7919u + column + stir(when));
  bool inside = dot_.x >= 1 && dot_.x <= 3 && dot_.y >= 1 && dot_.y <= 5;
  float on = inside && ((glyph >> uint(dot_.x - 1 + 3 * (dot_.y - 1))) & 1u) == 1u ? 1.0 : 0.0;
  // Each dot a little smaller than its square, so they stay apart.
  vec2 in_ = abs(fract(fract(p) * vec2(5.0, 7.0)) - 0.5);
  on *= 1.0 - smoothstep(0.34, 0.46, max(in_.x, in_.y));
  float light = on * (behind < 1.0 ? 0.6 : 0.42 * exp(-behind * 5.5 / ROWS * mix(1.0, 0.45, SMALL)));
  // Light on black; on the light theme its negative, ink on white.
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
