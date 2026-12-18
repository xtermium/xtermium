// Dots: a board of round lamps. Two slow waves cross it, and each lamp is as big and as bright as
// the water is high there. Black and white, so any colour laid over it suits it. Written for xtermium
// (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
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
// How many lamps fit in the window's height.
#define ROWS mix(34.0, 9.0, SMALL)

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 10.0;
  vec2 p = (at - 0.5 * iResolution.xy) / iResolution.y * ROWS, lamp = floor(p) + 0.5, in_ = p - lamp;
  // By the lamp's own place, so each is evenly lit. A ring spreading from a point that wanders, and a
  // swell passing through.
  vec2 q = lamp / ROWS;
  float ring = sin(length(q - 0.45 * vec2(sin(t * 0.13), cos(t * 0.17))) * 9.0 - t * 0.8);
  float swell = sin(dot(q, vec2(3.1, 4.7)) + t * 0.45 + 1.5 * sin(q.x * 2.3 - t * 0.2));
  float high = smoothstep(-1.5, 1.9, ring + swell);
  float r = 0.07 + 0.36 * high, soft = 1.5 * ROWS / iResolution.y;
  float light = (0.10 + 0.48 * high * high) * (1.0 - smoothstep(r - soft, r + soft, length(in_)));
  // Light on black; on the light theme its negative, ink on white.
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
