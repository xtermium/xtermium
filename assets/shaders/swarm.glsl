// Swarm: a great flock, as starlings fly at dusk, in pixel art. Thousands of birds, most of them one
// big pixel, surge and slow, bunch up, tear apart and fold over each other, with waves of light
// running through them, in black and white. On the light theme it is the negative. Written for
// xtermium (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)

#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

// In how many sheets, one behind another, the flock is drawn, and between which depths.
#define SHEETS 22
#define NEAR 2.2
#define FAR 9.5
// How many knots the flock is strung on, by the four, and how far apart in time they follow each other.
#define FOURS 3
#define APART 1.6
// How long a bird is followed before another takes its place, in seconds.
#define LIFE 4.0
// How many birds there are to a unit of length.
#define CROWD mix(10.0, 4.2, SMALL)
// How many big pixels the window is high, about, and in how many shades they are. (In the app's
// preview there are fewer birds, and bigger ones: as many rows as it has itself.)
#define ROWS mix(290.0, 89.0, SMALL)
#define SHADES 5.0

precision highp int;

// Chance: a number's bits stirred until nothing of it shows, the same on every graphics card (sin()
// isn't).
uint stir(uint x) {
  x = (x ^ (x >> 15u)) * 2654435769u;
  x = (x ^ (x >> 13u)) * 1640531527u;
  return x ^ (x >> 16u);
}
// Three numbers from 0 up to 1 for a cell of a sheet.
vec3 chance(ivec2 cell, int sheet) {
  uint a = stir(uint(cell.x) + stir(uint(cell.y) + stir(uint(sheet)))), b = stir(a + 1u), c = stir(b + 2u);
  return vec3(a >> 8u, b >> 8u, c >> 8u) / 16777216.0;
}

// Where four knots are, one behind another on a path of loops within loops that never closes. Each
// surges and lulls in its own time, and strays from the path. (Four at once, as below: that draws
// faster and loads in a fraction of the time.)
void knot(vec4 k, float t, out vec4 x, out vec4 y, out vec4 z) {
  vec4 own = k * 2.399, at = t - k * APART + 1.5 * sin(t * 0.31 - k * 0.35) + 0.5 * sin(t * 0.77 + own);
  x = 2.7 * sin(at * 0.190) + 1.1 * sin(at * 0.413 + 1.0) + 0.48 * sin(t * 0.37 + own) + 0.29 * sin(t * 0.83 + own * 1.7);
  y = 1.4 * sin(at * 0.271 + 2.0) + 0.7 * sin(at * 0.367) + 0.42 * sin(t * 0.43 + own * 1.3) + 0.25 * sin(t * 0.71 + own * 1.9);
  z = 5.4 + 1.5 * sin(at * 0.157 + 0.5) + 0.7 * sin(at * 0.331) + 0.45 * sin(t * 0.29 + own) + 0.27 * sin(t * 0.59 + own * 1.7);
}

// The knots: where each is, how wide the flock is there, and which way it flies.
vec4 xs[FOURS], ys[FOURS], zs[FOURS], wide[FOURS], goX[FOURS], goY[FOURS];
void place(float t) {
  for (int i = 0; i < FOURS; i++) {
    vec4 k = float(i * 4) + vec4(0.0, 1.0, 2.0, 3.0), x, y, z;
    knot(k, t, xs[i], ys[i], zs[i]);
    knot(k, t + 0.1, x, y, z);
    goX[i] = (x - xs[i]) / 0.1;
    goY[i] = (y - ys[i]) / 0.1;
    wide[i] = 0.60 + 0.22 * sin(k * 1.1 + t * 0.33) + 0.14 * sin(k * 2.7 - t * 0.71);
  }
}

// How the flock flies at a point (xy), and how close together (z).
vec3 flock(vec3 p, float t) {
  // Gusts, big ones and small ones: they tear at its edges and carry the birds about.
  vec3 gust = sin(p.yzx * vec3(1.3, 1.1, 1.5) + t * vec3(0.41, 0.35, 0.29));
  vec3 puff = sin(p.zxy * vec3(2.3, 3.1, 2.7) + 2.0 * gust + t * vec3(0.53, 0.67, 0.47));
  vec3 sum = vec3(0.0), q = p + 0.22 * gust + 0.16 * puff;
  for (int i = 0; i < FOURS; i++) {
    vec4 x = xs[i] - q.x, y = ys[i] - q.y, z = zs[i] - q.z;
    vec4 w = exp(-(x * x + y * y + z * z) / (wide[i] * wide[i]));
    sum += vec3(dot(goX[i], w), dot(goY[i], w), dot(w, vec4(1.0)));
  }
  float all = sum.z + 1e-5;
  return vec3(sum.xy / all + 0.17 * gust.xy + 0.10 * puff.yx, sum.z * (0.85 + 0.30 * puff.z));
}

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.20

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 60.0, px = 1.0 / iResolution.y;
  // Every pixel of a big one asks for its middle.
  float big = max(1.0, floor(iResolution.y / ROWS + 0.5));
  vec2 p = ((floor(at / big) + 0.5) * big - 0.5 * iResolution.xy) * px;
  place(t);

  float light = 0.0;
  for (int i = 0; i < SHEETS; i++) {
    float k = (float(i) + 0.5) / float(SHEETS), z = mix(NEAR, FAR, k), open = z * 1.05;
    vec3 s = vec3(p * open, z);
    float close_ = flock(s, t).z;
    if (close_ < 0.03) continue;

    // Each sheet's birds are followed for a while, then others take over, a few sheets at a time.
    float turn_ = t / LIFE + float(i) * 0.618034, life = fract(turn_), back = (life - 0.5) * LIFE;
    float shown = smoothstep(0.0, 0.25, life) * smoothstep(1.0, 0.75, life);

    // Where what's here set off: back along the way it flew. And how that changes from one big pixel
    // to the next, which says how many of them away a bird is. (In loops: each `flock` written out
    // is compiled again, and that's slow.)
    vec2 from[3];
    for (int n = 0; n < 3; n++) {
      vec2 here = s.xy + vec2(n == 1, n == 2) * big * px * open, there = here;
      for (int m = 1; m < 3; m++) there = here - flock(vec3(there, z), t).xy * back * 0.5 * float(m);
      from[n] = there * CROWD;
    }
    vec2 q = from[0];
    mat2 j = mat2(from[1] - q, from[2] - q);
    float det = j[0][0] * j[1][1] - j[1][0] * j[0][1];
    // Where the flock folds over itself a whole crowd would land on one spot.
    float plain = big * px * open * CROWD;
    if (det < 0.12 * plain * plain) continue;
    mat2 to = mat2(j[1][1], -j[0][1], -j[1][0], j[0][0]) / det;

    // Waves of light run through the flock as it turns.
    float wave = 0.5 + 0.5 * sin(dot(s.xy, vec2(1.1, 0.8)) + 1.3 * sin(s.y * 0.9 + t * 0.37) + z * 1.2 - t * 0.8);
    float bright = (0.22 + 0.44 * wave * wave) * mix(1.0, 0.55, k);
    vec2 cell = floor(q - 0.5);
    for (int n = 0; n < 4; n++) {
      vec2 c = cell + vec2(n & 1, n >> 1);
      ivec2 id = ivec2(c);
      vec3 a = chance(id, i + SHEETS * int(floor(turn_)));
      // The thinner the flock, the fewer of them are there.
      if (a.z > close_ * 1.5 * shown) continue;
      // Each has a will of its own, and darts about its place.
      vec3 will = a.yzx * 6.28 + t * (1.0 + 1.6 * a.zxy);
      vec2 d = to * (c + a.xy + 0.13 * sin(will.xy) + 0.07 * sin(will.yx * 2.3 + will.z) - q);
      // It is one big pixel, or four in a square when it's near.
      vec2 o = floor(d + 0.5);
      float more = z < 3.4 ? 1.0 : 0.0;
      if (o.x >= 0.0 && o.x <= more && o.y >= 0.0 && o.y <= more) light += bright;
    }
  }
  light = floor(min(light / 0.60, 1.0) * SHADES + 0.5) / SHADES * 0.60;

  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
