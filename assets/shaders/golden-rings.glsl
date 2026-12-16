// Golden rings: circles one inside the other, and a zoom into them that never ends. Each leans to
// one side of the one around it, a little further round than the last, so together they are a funnel
// that winds away from the eye, and no two of them ever touch. On the light theme it is the negative. Written for xtermium
// (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

#define LN_PHI 0.48121183
#define LEAN 0.23606798   // how far off the middle a ring is: its radius over PHI three times
#define SPEED 0.14        // how often a second they grow PHI times larger

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.50

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 20.0, px = 1.0 / iResolution.y, light = 0.0;
  vec2 p = (at - 0.5 * iResolution.xy) * px - 0.04 * vec2(sin(t * 0.07), cos(t * 0.09));

  // Half of a line's width: a hair, and no thinner on a larger screen. A preview is drawn small,
  // with fewer rings.
  float thin = mix(0.30 * max(px, 1.0 / 1080.0), 1.3 * px, SMALL), soft = mix(px, 2.0 * px, SMALL);
  float each = mix(5.0, 2.0, SMALL), on = fract(t * SPEED * each);   // rings until they are PHI times smaller

  // The funnel winds up and unwinds. At 1.1 the rings are still two fifths of their usual distance
  // apart where they come closest; from about 1.9 they would cross and tangle.
  float wind = (0.75 + 0.35 * sin(t * 0.045)) / each;
  // A light goes round it: two bright sides, that wind with the depth.
  float sheen = 0.5 + 0.5 * cos(2.0 * atan(p.y, p.x) + 2.2 * log(length(p) + 1e-5) - t * 0.25);
  sheen = mix(0.60, 1.0, sheen * sheen);

  for (int i = -16; i < 38; i++) {
    float deep = float(i) - on, size = 0.8 * exp(-deep * LN_PHI / each), a = wind * deep + t * 0.03;
    float line = abs(distance(p, LEAN * size * vec2(cos(a), -sin(a))) - size);
    // The smallest come up out of the dark.
    light = max(light, smoothstep(0.02, 0.22, size) * clamp(0.5 + (thin - line) / soft, 0.0, 1.0));
  }
  light *= 0.58 * sheen;
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
