// Liquid metal: a pool of it, folding over itself under a warm light and a cool one. After "Liquid
// Metal", a Shadertoy shader its author gave away (CC0), fitted to xtermium: it loads several times
// faster, its highlights stay soft enough for text in front, and on the light theme it turns bright
// and keeps its colours. It runs on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 1.0

vec2 turn(vec2 p, float a) {
  float c = cos(a), s = sin(a);
  return vec2(c * p.x + s * p.y, c * p.y - s * p.x);
}
// tanh, near enough and cheaper.
float soft(float x) {
  return clamp(x * (27.0 + x * x) / (27.0 + 9.0 * x * x), -1.0, 1.0);
}
float chance(vec2 p) {
  return fract(sin(dot(p, vec2(12.9898, 58.233))) * 13758.5453);
}
float noise(vec2 p) {
  vec2 i = floor(p), w = p - i, u = w * w * w * (w * (w * 6.0 - 15.0) + 10.0);
  return mix(mix(chance(i), chance(i + vec2(1, 0)), u.x), mix(chance(i + vec2(0, 1)), chance(i + vec2(1, 1)), u.x), u.y);
}
// Waves on waves, `sizes` of them, each about half as large as the last and turned.
float waves(vec2 p, int sizes) {
  float h = 0.0, all = 0.0, much = 1.0, flip = pow(noise(0.9 * p), 0.25);
  for (int i = 0; i < sizes; i++) {
    float a = sin(0.5 * p.x), b = sin(0.5 * p.y);
    h += much * mix(a, b, 0.5 + 0.5 * sin(6.2831853 * soft(a * b + a + b)));
    all += much;
    much *= 0.45;
    p = turn((p - vec2(1.23, 1.5)) * 2.03, 1.2);
  }
  return h / all * (1.0 - 1.5 * flip);
}
// How high the metal stands: waves, moved aside by waves that were moved aside by waves.
float high(vec2 p, float t) {
  p = 2.0 * (p + 5.0 * vec2(cos(0.005 * t), sin(0.005 * t))) + 13.0;
  vec2 v = vec2(0.0);
  for (int k = 0; k < 2; k++) {
    // The second pair starts where the first says. (One call in a loop: written out five times, it
    // took the compiler several times as long.)
    vec2 a = k == 0 ? p : p + 3.7 * v, b = (k == 0 ? p : p - 2.7 * v.yx) + 0.7, w = vec2(0.0);
    for (int i = 0; i < 2; i++) {
      float h = waves(i == 0 ? a : b, k == 0 ? 5 : 7);
      w += i == 0 ? vec2(h, 0.0) : vec2(0.0, h);
    }
    v = turn(w, k == 0 ? 1.0 + t * 0.1 : -1.0 + t * 0.21315);
  }
  return 0.35 / 3.0 * soft(3.0 * waves(p + 1.4 * v, 3));
}

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE, px = 2.0 / iResolution.y;
  vec2 q = at / iResolution.xy, p = (2.0 * at - iResolution.xy) / iResolution.y * mix(1.0, 0.6, SMALL);
  const vec3 warm = vec3(0.9, -0.5, 0.8), cool = vec3(-0.9, -1.5, 0.9), hue = vec3(1.0, 0.8, 0.6);

  // Its height here, a step to the right and up, and a little nearer to the warm light.
  vec2 to = warm.xz - p;
  vec4 h;
  for (int i = 0; i < 4; i++) {
    float one = high(p + (i == 1 ? vec2(px, 0) : i == 2 ? vec2(0, px) : i == 3 ? 0.05 * to : vec2(0)), t);
    h = i == 0 ? vec4(one) : i == 1 ? vec4(h.x, one, h.zw) : i == 2 ? vec4(h.xy, one, h.w) : vec4(h.xyz, one);
  }
  vec3 here = vec3(p.x, h.x, p.y), n = normalize(vec3(h.x - h.y, -px, h.x - h.z));
  float one = max(dot(normalize(warm - here), n), 0.0), two = max(dot(normalize(cool - here), n), 0.0);

  vec3 c = hue * (pow(one, 6.0) + 0.1 * pow(one, 1.5)) + hue.zyx * (0.15 * pow(two, 8.0) + 0.015 * two * two);
  // Not shadows, but they pass for them: what's lower than its neighbour on the light's side is darker.
  c += 0.5 * hue * (smoothstep(0.0, 0.125, h.x) - smoothstep(0.0, 0.125, h.w));
  c = pow(clamp(c, 0.0, 1.0), vec3(0.75));
  c = c * 0.6 + 0.4 * c * c * (3.0 - 2.0 * c);
  c = mix(c, vec3(dot(c, vec3(0.33))), -0.4) * (0.5 + 0.5 * pow(19.0 * q.x * q.y * (1.0 - q.x) * (1.0 - q.y), 0.7));

  // The brightest no brighter than the other shaders' lines, so text in front stays readable.
  c = max(c, 0.0);
  c *= 0.64 / (0.64 + 0.42 * max(c.r, max(c.g, c.b)));
  // Light for dark and dark for light, each colour staying itself.
  float most = max(c.r, max(c.g, c.b)), least = min(c.r, min(c.g, c.b));
  color = vec4(mix(c, c + 1.0 - most - least, LIGHT), 1.0);
}
