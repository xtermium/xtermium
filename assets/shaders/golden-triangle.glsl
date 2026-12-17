// Golden triangle: a triangle in a circle in a triangle, and a zoom into them that never ends. On
// the light theme it is the negative. Written for xtermium (Apache-2.0); it runs on Shadertoy as it
// is, as the dark one.
//
// Each triangle has its corners halfway along the sides of the one around it, so it is half as large
// and upside down, and all of them share one middle. The golden ratio is in how they meet the
// circle: a line through two of those halfway points, drawn on until it gets there, is cut by the
// second one in PHI. (George Odom found that.) Those lines are here, with the other marks of
// whoever drew it: the twin the other way up, the axes, a dial of degrees, a ring at every corner.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

#define THIRD 2.09439510
#define SPEED 0.05   // triangles a second

void mainImage(out vec4 color, in vec2 at) {
  float px = 1.0 / iResolution.y, go = iTime * SPEED, on = fract(go), light = 0.0;
  float flip = mod(floor(go), 2.0) > 0.5 ? -1.0 : 1.0, spin = iTime * 0.01, c = cos(spin), s = sin(spin);
  vec2 p = (at - 0.5 * iResolution.xy) * px - 0.04 * vec2(sin(iTime * 0.04), cos(iTime * 0.05));
  p = flip * vec2(c * p.x - s * p.y, s * p.x + c * p.y);

  // Half of a line's width: a hair, and no thinner on a larger screen. A preview is drawn small.
  float thin = mix(0.32 * max(px, 1.0 / 1080.0), 1.6 * px, SMALL), soft = mix(px, 2.0 * px, SMALL);
  #define DRAW(d, much) light = max(light, (much) * clamp(0.5 + (thin - (d)) / soft, 0.0, 1.0))

  // The dial's marks, sixty in a round and every fifth a long one, the same for every circle: one of
  // them points at each corner.
  float r = length(p), a = atan(p.x, p.y) * 9.54929659, mark = floor(a + 0.5);
  float off = abs(a - mark) * r / 9.54929659, reach = mod(mark + 60.0, 5.0) < 0.5 ? 0.050 : 0.022;

  for (int i = -2; i < 8; i++) {
    float size = exp2(on - float(i));   // from the middle to a corner
    vec2 q = mod(float(i) + 2.0, 2.0) > 0.5 ? -p : p;
    // The smallest come up out of the dark, their marks after them.
    float near = smoothstep(0.004, 0.12, size), marks = smoothstep(0.08, 0.45, size) * (1.0 - SMALL);

    float line = 1e3, twin = 1e3, chord = 1e3, axis = 1e3, corner = 1e3;
    for (int k = 0; k < 3; k++) {
      float b = float(k) * THIRD;
      vec2 n = vec2(sin(b), cos(b));
      float up = dot(q, n), along = abs(dot(q, vec2(n.y, -n.x))), past = along - size * 0.86602540;
      line = min(line, max(abs(up + size * 0.5), past));
      twin = min(twin, max(abs(up - size * 0.5), past));
      chord = min(chord, abs(up - size * 0.25));
      axis = min(axis, along);
      corner = min(corner, distance(q, n * size));
    }
    float within = r - size;
    DRAW(line, near * 0.58);
    DRAW(abs(within), near * 0.40);
    DRAW(twin, marks * 0.27);
    DRAW(max(chord, within), marks * 0.30);
    DRAW(max(axis, max(within, 0.5 * size - r)), marks * 0.20);
    DRAW(abs(corner - size * 0.025), marks * 0.56);
    DRAW(abs(within - size * 0.05), marks * 0.27);
    DRAW(max(off, abs(within - 0.5 * reach * size) - 0.5 * reach * size), marks * 0.46);
  }
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
