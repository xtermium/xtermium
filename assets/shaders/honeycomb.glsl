// Honeycomb: a comb of fine lines, laid out like a cloth that something breathes under. It heaves
// slowly, the walls that face the light are brighter, and in the cells a second, smaller one opens
// and closes as a wave goes over. On the light theme it is the negative. Written for xtermium
// (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

// How far above the comb the eye is, in cells.
#define ABOVE mix(9.5, 5.0, SMALL)
// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.90

// How high the cloth lies.
float high(vec2 p, float t) {
  return 0.55 * sin(p.x * 0.33 + t * 0.31 + 0.8 * sin(p.y * 0.21 - t * 0.13)) + 0.45 * sin(p.y * 0.41 - p.x * 0.14 - t * 0.27);
}

// The cell a point is in: how far from its middle (xy), and where that is (zw).
vec4 cell(vec2 p) {
  const vec2 s = vec2(1.0, 1.7320508);
  vec2 a = (floor(p / s) + 0.5) * s, b = floor(p / s + 0.5) * s, u = p - a, v = p - b;
  return dot(u, u) < dot(v, v) ? vec4(u, a) : vec4(v, b);
}

// How far it is to a hexagon with rounded corners, `r` from its middle to its sides.
float hexagon(vec2 p, float r) {
  float round_ = 0.16 * r;
  r -= round_;
  p = abs(p.yx);
  p -= 2.0 * min(dot(vec2(-0.8660254, 0.5), p), 0.0) * vec2(-0.8660254, 0.5);
  p -= vec2(clamp(p.x, -0.57735027 * r, 0.57735027 * r), r);
  return abs(length(p) * sign(p.y) - round_);
}

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 40.0, px = 1.0 / iResolution.y, a = 0.10 * sin(t * 0.06);
  vec2 s = mat2(cos(a), -sin(a), sin(a), cos(a)) * (at - 0.5 * iResolution.xy) * px;

  // It lies away from the eye, so its far side is at the top. The ray is brought to the cloth in a
  // few steps: it's so even that they always get there.
  vec3 d = normalize(vec3(s.x, s.y * 0.80 + 0.60, s.y * 0.60 - 1.0));
  float far = ABOVE / -d.z;
  for (int i = 0; i < 7; i++) far += 0.85 * (ABOVE + d.z * far - high(d.xy * far, t)) / -d.z;
  vec2 p = d.xy * far, e = vec2(0.05, 0.0);
  float h = high(p, t);
  vec2 slope = vec2(high(p + e.xy, t) - h, high(p + e.yx, t) - h) / e.x;

  vec4 c = cell(p);
  float wave = 0.5 + 0.5 * sin(c.z * 0.42 + c.w * 0.27 - t * 0.55 + 1.5 * sin(c.w * 0.31 + t * 0.21) + 1.1 * sin(c.z * 0.23 - c.w * 0.17 - t * 0.17));
  float lit = smoothstep(0.15, 0.85, 0.5 - 0.95 * dot(slope, vec2(-0.6, 0.8)));

  // How wide a pixel is on the cloth: more along the way one looks than across it.
  float lean = mix(1.0, 1.0 / max(-d.z, 0.2), abs(dot(normalize(c.xy + 1e-4), normalize(d.xy))));
  float wide = far * px * lean;
  // No thinner on a larger screen, and softer in the preview, which is drawn small.
  float thin = mix(0.48 * max(1.0, iResolution.y / 1080.0), 1.3, SMALL), soft = 1.0 + SMALL;
  float walls = clamp(0.5 + (thin - hexagon(c.xy, 0.47) / wide) / soft, 0.0, 1.0);
  float inner = clamp(0.5 + (thin - hexagon(c.xy, mix(0.42, 0.17, wave)) / wide) / soft, 0.0, 1.0);
  float light = max(walls * mix(0.22, 0.58, lit), inner * mix(0.06, 0.46, wave) * mix(0.5, 1.0, lit));
  light *= smoothstep(2.9, 1.1, far / ABOVE);
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
