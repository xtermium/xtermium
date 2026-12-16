// Goo: drifting through the inside of a lava lamp. Thick wet liquid hangs all around, rising,
// stretching into necks, letting go and running together again, in black and white. On the light
// theme it is the negative. Written for xtermium (Apache-2.0); it runs on Shadertoy as it is, as the
// dark one.
#pragma xtermium(sharp)

#ifdef XTERMIUM
#define LIGHT xtermiumLight
#else
#define LIGHT 0.0
#endif

// How far the eye sees, and in how many steps at most it gets there.
#define FAR 18.0
#define STEPS 64
// How many strands of liquid are around, four drops each, and how readily drops melt together.
#define STRANDS 10
#define MELT 0.62
// How fast the camera drifts.
#define DRIFT 0.16

mat2 turn(float a) {
  float c = cos(a), s = sin(a);
  return mat2(c, -s, s, c);
}

// Where the camera is: always on, and wandering about its way.
vec3 eye(float t) {
  return vec3(1.1 * sin(t * 0.061), 0.8 * sin(t * 0.083 + 1.0), t * DRIFT);
}

// Chance: a number's bits stirred until nothing of it shows, the same on every graphics card (sin()
// isn't). It gives three numbers from 0 up to 1.
precision highp int;
uint stir(uint x) {
  x = (x ^ (x >> 15u)) * 2654435769u;
  x = (x ^ (x >> 13u)) * 1640531527u;
  return x ^ (x >> 16u);
}
vec3 chance(int n) {
  uint a = stir(uint(n) + 11u), b = stir(a + 1u), c = stir(b + 2u);
  return vec3(a >> 8u, b >> 8u, c >> 8u) / 16777216.0;
}

// The drops: where each is, and its radius. Four make a strand that bends like a ribbon, and each
// wanders about its place, so it's always stretching, parting and running together. The strands rise
// and sink, each in its own time, and one the camera has passed comes back far ahead, out of sight
// both times. A strand's four are kept side by side and worked out at once, which draws faster and
// loads in a fraction of the time.
vec4 xs[STRANDS], ys[STRANDS], zs[STRANDS], rs[STRANDS];
void place(vec3 o, float t) {
  for (int i = 0; i < STRANDS; i++) {
    vec3 a = chance(i), b = chance(i + 100);
    // Left and right in turn, so there's always some of it on either side.
    float hand = float(i % 2) * 2.0 - 1.0;
    vec3 c = vec3(hand * (0.9 + 4.6 * a.x), (a.y - 0.5) * 5.0, 0.0);
    c.y += 1.5 * sin(t * (0.09 + 0.05 * b.y) + a.z * 6.28);
    c.z = o.z - 4.0 + mod((float(i) + 0.6 * a.z) / float(STRANDS) * (FAR + 4.0) - o.z, FAR + 4.0);
    // which way it hangs, slowly turning
    float lean = b.z * 6.28 + t * 0.05 * hand;
    vec3 along = normalize(vec3(0.75 * sin(lean), 1.0, 0.75 * cos(lean))), aside = vec3(cos(lean), 0.0, -sin(lean));
    // what each of the four does for itself
    vec4 k = vec4(-1.5, -0.5, 0.5, 1.5);
    vec4 e = vec4(chance(i + 200), a.y), f = e.yzwx, g = e.zwxy;
    vec4 wx = sin(t * (0.13 + 0.12 * e) + f * 6.28), wy = sin(t * (0.13 + 0.12 * f) + g * 6.28), wz = sin(t * (0.13 + 0.12 * g) + e * 6.28);
    vec4 far = k * (1.35 + 0.35 * wx), bend = 0.9 * sin(k * 1.3 + t * 0.17 + b.x * 6.28);
    xs[i] = c.x + along.x * far + aside.x * bend + 0.55 * wx;
    ys[i] = c.y + along.y * far + 0.55 * wy;
    zs[i] = c.z + along.z * far + aside.z * bend + 0.55 * wz;
    rs[i] = 0.58 + 0.66 * e * (1.0 - 0.22 * abs(k));
  }
}

// How far outside the liquid a point is, about; below 0 it's inside. The drops melt into one another
// with no seam, and are pulled about a little, so none is a ball. Around the camera (`o`) the liquid
// gives way, or it would fly into it.
float goo(vec3 p, vec3 o, float t) {
  vec3 q = p + 0.34 * sin(p.yzx * 0.48 + t * vec3(0.23, 0.19, 0.27));
  float sum = 1e-30;
  for (int i = 0; i < STRANDS; i++) {
    vec4 x = xs[i] - q.x, y = ys[i] - q.y, w = zs[i] - q.z;
    sum += dot(exp((rs[i] - sqrt(x * x + y * y + w * w)) / MELT), vec4(1.0));
  }
  vec3 d = p - o;
  return -MELT * log(sum) + 2.2 * exp(-0.22 * dot(d, d));
}

// A light the surface mirrors: clear at its near edge (`from`), and dying away evenly past it, so it
// lies on the liquid as a sheen. `r` is how the mirrored ray leans towards it.
float lamp(float r, float from, float soft, float length_) {
  return smoothstep(from - soft, from + soft, r) * exp(-max(r - from, 0.0) / length_);
}

// The light a point `s` of the surface sends back along the ray `v`, `z` away from the eye (x), and
// how fast the liquid deepens there (y).
vec2 shine(vec3 s, vec3 v, float z, vec3 o, float t) {
  // Four points around it, in a loop: each `goo` written out is compiled again.
  vec3 g = vec3(0.0);
  for (int i = 0; i < 4; i++) {
    vec3 e = vec3(i == 0 || i == 3 ? 1 : -1, i == 2 || i == 3 ? 1 : -1, i == 1 || i == 3 ? 1 : -1);
    g += e * goo(s + 0.012 * e, o, t);
  }
  g /= 4.0 * 0.012;
  vec3 n = normalize(g);
  // It's wet: it mirrors a wide lamp above, to the left, and a fainter one below. Its sides catch the
  // rest.
  vec3 r = reflect(v, n);
  float side = clamp(1.0 + dot(v, n), 0.0, 1.0), lean = dot(r, vec3(-0.30, 0.94, -0.16));
  float wet = 0.56 * lamp(lean, 0.68, 0.030, 0.13) + 0.20 * lamp(-lean, 0.74, 0.035, 0.12);
  // The farther, the darker, until it's gone.
  float far = z / FAR;
  return vec2((0.042 + wet + 0.30 * side * side * side) * exp(-1.9 * far * far) * smoothstep(1.0, 0.7, far), length(g));
}

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.50

void mainImage(out vec4 color, in vec2 at) {
  float px = 1.0 / iResolution.y, t = iTime * PACE;
  vec2 p = (at - 0.5 * iResolution.xy) * px;

  // The camera looks about and leans over a little as it goes.
  vec3 o = eye(t), v = normalize(vec3(p, 0.95));
  v.yz *= turn(0.22 * sin(t * 0.071));
  v.xz *= turn(0.38 * sin(t * 0.053 + 2.0));
  v.xy *= turn(0.50 * sin(t * 0.043));
  place(o, t);

  // Along the ray until it meets the liquid. Where it only just missed some on the way (by `miss`,
  // at `edge`), that part's outline is laid over what's behind, so no outline is jagged.
  float z = 1.2, miss = 4.0, edge = 0.0, light = 0.0, d = 0.0, was = 0.0, go = 0.0;
  for (int i = 0; i < STEPS && z < FAR; i++) {
    d = goo(o + v * z, o, t);
    if (d < 0.0) {
      z -= go * d / (d - was); // a step too far: back to where it crossed the surface
      break;
    }
    if (d < miss * z * px) { miss = d / (z * px); edge = z; }
    was = d;
    go = max(d * 0.75, 0.009 * z); // never so short that a ray along the surface gets nowhere
    z += go;
  }
  if (d >= 0.0) z = FAR;
  for (int i = 0; i < 2; i++) {
    float y = i == 0 ? z : edge;
    if (i == 0 ? z >= FAR : edge <= 0.0 || z - edge <= 0.15) continue;
    vec2 s = shine(o + v * y, v, y, o, t);
    light = i == 0 ? s.x : mix(s.x, light, clamp(miss / s.y, 0.0, 1.0));
  }

  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
