// Horizon: a ruled plain running to the horizon, passing slowly under the eye, its far lines
// lost in haze and a thin glow where land meets sky. Black and white, so any colour laid over it
// suits it. Written for xtermium (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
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
// How high in the window the horizon is, from its middle (the height is 1).
#define SKY 0.16

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 10.0;
  vec2 p = (at - 0.5 * iResolution.xy) / iResolution.y;
  float below = SKY - p.y, light = 0.0;
  if (below > 0.0) {
    // Where on the plain this pixel looks: how far off, and how far to the side there.
    float far = 0.32 / below;
    vec2 land = vec2(p.x * far, far + t * 0.6) * mix(2.4, 1.5, SMALL);
    // A line's width in pixels, the same near and far, until they'd run together: then haze.
    vec2 wide = max(fwidth(land), 1e-5), near_ = abs(fract(land + 0.5) - 0.5) / wide;
    vec2 lines = (1.0 - smoothstep(0.5, 1.6, near_)) * clamp(0.6 / wide - 0.2, 0.0, 1.0);
    light = 0.5 * max(lines.x, lines.y) * exp(-far * 0.09);
  }
  // The glow at the horizon, wider below it than above.
  light += 0.2 * exp(-abs(below) * (below > 0.0 ? 9.0 : 40.0));
  light = min(light, 0.6);
  // So soft a light shows as steps in 256 greys; a little grain hides them.
  light += (fract(52.9829189 * fract(dot(at, vec2(0.06711056, 0.00583715)))) - 0.5) / 255.0;
  light = clamp(light, 0.0, 1.0);
  // Light on black; on the light theme its negative, ink on white.
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
