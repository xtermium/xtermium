// Scanlines: a picture tube left on. Its lines glow faintly with a signal that drifts, and a band
// of light rolls slowly down the screen, the tube's edges a little darker. Black and white, so any
// colour laid over it suits it. Written for xtermium (Apache-2.0); it runs on Shadertoy as it is, as
// the dark one.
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
// How many lines the screen has; never finer than three pixels each.
#define LINES mix(200.0, 13.0, SMALL)

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 10.0;
  vec2 uv = at / iResolution.xy, mid = uv - 0.5;
  float pitch = max(iResolution.y / LINES, 3.0);
  float line = 0.5 + 0.5 * cos(at.y / pitch * 6.2832);
  // The signal: slow, soft patches of light passing through.
  float signal = 0.5 + 0.5 * sin(uv.x * 3.0 + t * 0.2 + 2.0 * sin(uv.y * 2.0 - t * 0.13));
  signal *= 0.5 + 0.5 * sin(uv.y * 2.6 - t * 0.11 + 1.7 * sin(uv.x * 1.7 + t * 0.07));
  // The band: sharp at its leading edge, with a long tail above it.
  float above = fract(uv.y + t * 0.045), band = exp(-above * 7.0) + 0.5 * exp(-fract(uv.y + t * 0.045 + 0.5) * 16.0);
  float light = (0.10 + 0.30 * signal + 0.34 * band) * (0.3 + 0.7 * line * line);
  // The glass curves away at the corners.
  light *= 1.0 - 1.1 * dot(mid, mid);
  // So soft a light shows as steps in 256 greys; a little grain hides them.
  light += (fract(52.9829189 * fract(dot(at, vec2(0.06711056, 0.00583715)))) - 0.5) / 255.0;
  light = clamp(light, 0.0, 1.0);
  // Light on black; on the light theme its negative, ink on white.
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
