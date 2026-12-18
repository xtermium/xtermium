// Isolines: a map of land that never settles. Lines of equal height wander as the hills rise and
// sink under them, every fourth drawn stronger, as on a chart. Black and white, so any colour laid
// over it suits it. Written for xtermium (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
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
// How many lines one unit of height is cut into.
#define LINES mix(7.0, 4.5, SMALL)

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 10.0;
  vec2 p = (at - 0.5 * iResolution.xy) / iResolution.y * mix(1.5, 0.9, SMALL);
  // The land: three sizes of hills, pulled out of line so no row or column of them shows.
  p += 0.33 * vec2(sin(p.y * 1.3 + t * 0.21), cos(p.x * 1.1 - t * 0.17));
  float high = sin(p.x * 1.2 + t * 0.11) * cos(p.y * 1.5 - t * 0.07) + 0.5 * sin(p.x * 2.3 - p.y * 1.7 + t * 0.13) + 0.22 * sin(p.y * 4.1 + p.x * 3.3 - t * 0.2);
  high *= LINES;
  // How far the nearest line is, in pixels: as thin on a slope as on a plain.
  float steep = max(fwidth(high), 1e-5), near_ = abs(fract(high + 0.5) - 0.5) / steep;
  float fourth = abs(fract(high * 0.25 + 0.5) - 0.5) * 4.0 / steep;
  float light = 0.26 * (1.0 - smoothstep(0.4, 1.4, near_)) + 0.30 * (1.0 - smoothstep(0.7, 1.9, fourth));
  // Where the land is nearly flat a line would spread into a stain.
  light *= smoothstep(0.0, 0.004, steep * mix(1.0, 4.0, SMALL));
  // Light on black; on the light theme its negative, ink on white.
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
