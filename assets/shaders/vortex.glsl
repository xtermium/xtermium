// Vortex: a ring wound with one fine thread, as thick as the golden section has it, that rolls into
// its own middle without end. The thread goes round in Fibonacci numbers, 55 times through the hole
// for 34 around it, so it never crosses itself. On the light theme it is the negative. Written for
// xtermium (Apache-2.0); it runs on Shadertoy as it is, as the dark one.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

#define TUBE 0.61803399   // the ring's thickness, half of it, for a radius of 1
#define TAU 6.28318531
#define THROUGH mix(55.0, 21.0, SMALL)
#define AROUND mix(34.0, 13.0, SMALL)
#define LENS 1.15

// How much of the speeds given here it goes at: slow enough to work in front of.
#define PACE 0.45

void mainImage(out vec4 color, in vec2 at) {
  float t = iTime * PACE + 25.0, px = 1.0 / iResolution.y, light = 0.0;
  vec2 s = (at - 0.5 * iResolution.xy) * px;
  // The eye circles the ring and nods, so it's seen now from above, now from the side.
  float tilt = 0.72 + 0.34 * sin(t * 0.083), turn_ = t * 0.05;
  mat3 m = mat3(1, 0, 0, 0, cos(tilt), sin(tilt), 0, -sin(tilt), cos(tilt))
    * mat3(cos(turn_), sin(turn_), 0, -sin(turn_), cos(turn_), 0, 0, 0, 1);
  vec3 from = vec3(0.10 * sin(t * 0.07), 0.08 * cos(t * 0.09), -2.35) * m;
  vec3 x = vec3(1, 0, 0) * m, y = vec3(0, 1, 0) * m, d = normalize(vec3(s, LENS)) * m, p = from;

  float far = 0.6;
  for (int i = 0; i < 56; i++) {
    p = from + d * far;
    float gap = length(vec2(length(p.xy) - 1.0, p.z)) - TUBE;
    far += gap;
    if (gap < 0.0004 * far || far > 5.0) break;
  }
  if (far < 5.0) {
    // Where on the ring that is: how far around it, and how far through the hole, in turns.
    float out_ = length(p.xy);
    vec2 q = vec2(out_ - 1.0, p.z);
    vec3 n = normalize(vec3(p.xy / out_ * q.x, q.y)), along = vec3(-p.y, p.x, 0.0) / out_;
    float u = atan(p.y, p.x) / TAU, v = atan(q.y, q.x) / TAU, w = v * THROUGH + u * AROUND + t * 0.55;
    // How many threads a pixel is wide, worked out on the surface: there's no seam in it then.
    vec3 change = (AROUND * along / out_ - THROUGH * cross(along, n) / TUBE) / TAU;
    float facing = max(-dot(d, n), 0.02);
    float one = length(vec2(dot(change, x + d * dot(x, n) / facing), dot(change, y + d * dot(y, n) / facing))) * far * px / LENS;

    // No thinner on a larger screen, and softer in the preview, which is drawn small.
    float thin = mix(0.42 * max(1.0, iResolution.y / 1080.0), 1.4, SMALL), soft = 1.0 + SMALL;
    float sheen = 0.5 + 0.5 * sin(v * TAU * 2.0 + u * TAU - t * 0.35);
    light = clamp(0.5 + (thin - abs(fract(w) - 0.5) / one) / soft, 0.0, 1.0) * mix(0.36, 0.58, sheen * sheen);
    // It sinks into the dark at its edge, far down, and where the threads would run together.
    light *= smoothstep(0.02, 0.35, facing) * smoothstep(0.75, 0.30, one) * smoothstep(3.6, 1.9, far);
  }
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
