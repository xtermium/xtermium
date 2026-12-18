// Trace: an oscilloscope. Three signals drift across a faint graticule, each a thin line with the
// afterglow of a phosphor screen. Black and white, so any colour laid over it suits it. Written for
// xtermium (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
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

// The height of signal n at x: a carrier that swells and fades, with a ripple on it.
float signal(float x, float t, float n) {
  return 0.17 * sin(x * 2.1 + t * 0.9 + n * 2.4) * sin(x * 0.7 - t * 0.31 + n) + 0.05 * sin(x * 5.3 - t * 1.3 + n * 5.1);
}

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 10.0, zoom = mix(1.0, 0.7, SMALL), px = zoom / iResolution.y;
  vec2 p = (at - 0.5 * iResolution.xy) * px;

  // The graticule: a line every eighth of the height, the two axes a little stronger.
  vec2 cell = abs(fract(p * 8.0 + 0.5) - 0.5) / 8.0, axis = abs(p);
  float light = 0.055 * (1.0 - smoothstep(0.0, 1.5 * px, min(cell.x, cell.y)));
  light += 0.05 * (1.0 - smoothstep(0.0, 1.5 * px, min(axis.x, axis.y)));

  for (int i = 0; i < 3; i++) {
    float n = float(i), y = signal(p.x, t, n) + (n - 1.0) * 0.24;
    // How far the line is, not how far above or below: a steep stretch is as thin as a flat one.
    float slope = (signal(p.x + px, t, n) - y + (n - 1.0) * 0.24) / px;
    float d = abs(p.y - y) / sqrt(1.0 + slope * slope);
    light += (0.52 - 0.11 * n) * (1.0 - smoothstep(0.6 * px, 2.2 * px, d)) + (0.13 - 0.03 * n) * exp(-d * 55.0 * zoom);
  }
  light = min(light, 0.6);
  // So soft a light shows as steps in 256 greys; a little grain hides them.
  light += (fract(52.9829189 * fract(dot(at, vec2(0.06711056, 0.00583715)))) - 0.5) / 255.0;
  light = clamp(light, 0.0, 1.0);
  // Light on black; on the light theme its negative, ink on white.
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
