// Aura: a rabbit hole of light. Energy streams out of a dark core in fine, folding veils, and the
// glow about it breathes outwards, so one seems to be sinking in. On the light theme it is the
// negative. Written for xtermium (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.35

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 40.0;
  vec2 p = (at - 0.5 * iResolution.xy) / iResolution.y - 0.07 * vec2(sin(t * 0.11), cos(t * 0.08));
  p *= mix(1.0, 0.85, SMALL);
  float r = length(p) + 1e-4, deep = log(r);

  // Wound up towards the core, and endless: the third axis is how deep it is, and slides outwards.
  float wind = 0.55 * deep + t * 0.03;
  vec2 d = mat2(cos(wind), sin(wind), -sin(wind), cos(wind)) * p / r;
  vec3 w = vec3(d * 1.15, deep * 0.75 - t * 0.12);

  // Veils: where a folded field passes through nothing, over and over, finer each time.
  float veils = 0.0, much = 0.5, fine = 1.0;
  for (int i = 0; i < 5; i++) {
    w += 0.42 / fine * sin(w.yzx * fine * 1.9 + vec3(0.0, 1.7, t * 0.10) + float(i) * 1.3);
    veils += much * exp(-abs(dot(sin(w * fine * 1.5), cos(w.yzx * fine * 1.7))) * 3.0);
    much *= 0.62;
    fine *= 1.75;
  }

  // The core breathes, and its edge is as uneven as the light around it.
  float core = 0.115 * (1.0 + 0.10 * sin(t * 0.35)) * (1.0 + 0.22 * sin(w.x * 1.3));
  float halo = exp(-max(r - core, 0.0) * 1.9);
  float breath = 0.5 + 0.5 * sin(deep * 3.2 - t * 0.45 + 0.9 * sin(w.y));
  float light = 1.05 * veils * veils * (0.30 + 0.95 * halo) + (0.07 + 0.15 * breath * breath) * halo;
  light *= smoothstep(core * 0.45, core * 2.2, r);
  light = 0.58 * (1.0 - exp(-light * 1.7));

  // So soft a light shows as steps in 256 greys; a little grain hides them.
  light += (fract(52.9829189 * fract(dot(at, vec2(0.06711056, 0.00583715)))) - 0.5) / 255.0;
  light = clamp(light, 0.0, 0.58);
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
