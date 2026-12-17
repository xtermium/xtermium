// Star nest: a slow flight through stars and dust, folded out of a few lines of arithmetic. After
// "Star Nest" by Pablo Roman Andrioli, fitted to xtermium: it turns by itself, flies calmly, its
// stars are never so bright that text in front is lost, and on the light theme they're ink on white.
// It runs on Shadertoy as it is, as the dark one.
// Copyright (c) Pablo Roman Andrioli, under the MIT License: its text is in LICENSE-star-nest.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

#define FOLDS 15
#define LAYERS 16
#define TILE 0.75
// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.15

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE, go = t * 0.010 + 0.25;
  vec2 uv = (at - 0.5 * iResolution.xy) / iResolution.x;
  vec3 dir = vec3(uv * mix(0.9, 0.3, SMALL), 1.0), from = vec3(1.0, 0.5, 0.5) + vec3(go * 2.0, go, -2.0);

  // The view turns slowly, back and forth.
  float a = 0.5 + 0.6 * sin(t * 0.015), b = 0.8 + 0.4 * cos(t * 0.0105);
  mat2 one = mat2(cos(a), sin(a), -sin(a), cos(a)), two = mat2(cos(b), sin(b), -sin(b), cos(b));
  dir.xz *= one;
  dir.xy *= two;
  from.xz *= one;
  from.xy *= two;

  // Layer on layer away from the eye: space folded over and over, and where the folds never settle
  // there's a star.
  float s = 0.1, fade = 1.0;
  vec3 v = vec3(0.0);
  for (int r = 0; r < LAYERS; r++) {
    vec3 p = abs(vec3(TILE) - mod(from + s * dir * 0.5, vec3(TILE * 2.0)));
    float was = 0.0, sum = 0.0;
    for (int i = 0; i < FOLDS; i++) {
      p = abs(p) / dot(p, p) - 0.53;
      float now = length(p);
      sum += abs(now - was);
      was = now;
    }
    // Dark matter, in front of what's far.
    if (r > 6) fade *= 1.0 - max(0.0, 0.3 - sum * sum * 0.001);
    v += fade + vec3(s, s * s, s * s * s * s) * sum * sum * sum * 0.00042 * fade;
    fade *= 0.82;
    s += 0.1;
  }
  v = mix(vec3(length(v)), v, 0.85);

  // Brighter in the preview, which is drawn small. Without the haze that lay over all of it, so the dark is dark, and the brightest no brighter than
  // the other shaders' lines.
  vec3 c = max(1.0 - exp(-v * mix(0.02, 0.03, SMALL)) - mix(0.12, 0.16, SMALL), 0.0) * (1.0 - 0.6 * dot(uv, uv));
  c *= 0.64 / (0.64 + 0.46 * max(c.r, max(c.g, c.b)));
  // Light for dark and dark for light, each colour staying itself.
  float most = max(c.r, max(c.g, c.b)), least = min(c.r, min(c.g, c.b));
  color = vec4(mix(c, c + 1.0 - most - least, LIGHT), 1.0);
}
