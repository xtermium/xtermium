// Golden spiral: the golden rectangle, cut into squares with a quarter circle in each, and a zoom
// into it that never ends. On the light theme it is the negative. Written for xtermium (Apache-2.0);
// it runs on Shadertoy as it is, as the dark one.
//
// Cut a square off a golden rectangle and what is left is a golden rectangle again, PHI times
// smaller and a quarter turn round. So the whole drawing is one square, shrunk and turned about the
// point all of them close in on, and zooming by PHI brings it back to where it was.
#pragma xtermium(sharp)
#ifdef XTERMIUM
#define LIGHT xtermiumLight
#define SMALL xtermiumPreview
#else
#define LIGHT 0.0
#define SMALL 0.0
#endif

precision highp int;
#define PHI 1.61803399
#define SPEED 0.09   // squares a second

void mainImage(out vec4 color, in vec2 at) {
  float px = 1.0 / iResolution.y, go = iTime * SPEED, on = fract(go), light = 0.0;
  int turned = int(floor(go));
  vec2 p = (at - 0.5 * iResolution.xy) * px - vec2(0.17, -0.07);

  // Half of a line's width: thin, and no thinner on a larger screen. A preview is drawn small.
  float thin = mix(0.55 * max(px, 1.0 / 1080.0), 2.2 * px, SMALL), bold = thin * mix(2.7, 1.8, SMALL);

  for (int i = -5; i < 11; i++) {
    float side = pow(PHI, on - float(i));
    // The square's middle and the corner its quarter circle is drawn about, a quarter turn on from
    // the square before it.
    vec2 middle = vec2(-0.6708204, 0.2236068), corner = vec2(0.5, -0.5);
    int quarter = (turned + i + 4000) & 3;
    if ((quarter & 1) == 1) { middle = vec2(middle.y, -middle.x); corner = vec2(corner.y, -corner.x); }
    if ((quarter & 2) == 2) { middle = -middle; corner = -corner; }

    vec2 q = p - middle * side, out_ = abs(q) - 0.5 * side;
    float away = max(out_.x, out_.y), edge = length(max(out_, 0.0)) + min(away, 0.0);
    float arc = abs(length(q - corner * side) - side);

    // The smallest come up out of the dark.
    float near = smoothstep(0.002, 0.05, side);
    light = max(light, near * 0.26 * smoothstep(thin + px, thin, abs(edge)));
    // The arc touches its square's sides, so half of its line lies outside them there.
    light = max(light, near * 0.58 * smoothstep(bold + px, bold, arc) * step(away, bold + px));
  }
  color = vec4(vec3(mix(light, 1.0 - light * 0.92, LIGHT)), 1.0);
}
