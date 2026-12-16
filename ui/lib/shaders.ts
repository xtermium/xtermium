// The shaders xtermium brings with it (Settings › Appearance, Background). Each is a file in
// assets/shaders, written for xtermium or fitted to it: light enough to be drawn sharp (shader.ts),
// and readable under text in both themes. Most are black and white; Liquid metal and Star nest, which
// are others' work, keep their colours. A new one is a file there and a line here.
import aura from "../../assets/shaders/aura.glsl?raw";
import contours from "../../assets/shaders/contours.glsl?raw";
import rings from "../../assets/shaders/golden-rings.glsl?raw";
import spiral from "../../assets/shaders/golden-spiral.glsl?raw";
import triangle from "../../assets/shaders/golden-triangle.glsl?raw";
import goo from "../../assets/shaders/goo.glsl?raw";
import honeycomb from "../../assets/shaders/honeycomb.glsl?raw";
import metal from "../../assets/shaders/liquid-metal.glsl?raw";
import nest from "../../assets/shaders/star-nest.glsl?raw";
import swarm from "../../assets/shaders/swarm.glsl?raw";
import universe from "../../assets/shaders/universe.glsl?raw";
import vortex from "../../assets/shaders/vortex.glsl?raw";
import wind from "../../assets/shaders/wind.glsl?raw";
import type { Background } from "./api";
import { shadersIn } from "./backdrop";
import { N_ } from "./i18n.svelte";

/** Each one's name and source, in the order they're offered: ones that look alike stay apart. */
export const SHADERS: [string, string][] = [
  [N_("Universe"), universe],
  [N_("Vortex"), vortex],
  [N_("Swarm"), swarm],
  [N_("Golden triangle"), triangle],
  [N_("Goo"), goo],
  [N_("Contours"), contours],
  [N_("Aura"), aura],
  [N_("Wind"), wind],
  [N_("Golden rings"), rings],
  [N_("Honeycomb"), honeycomb],
  [N_("Star nest"), nest],
  [N_("Golden spiral"), spiral],
  [N_("Liquid metal"), metal],
];

/** Their names. */
export const NAMES = SHADERS.map(([name]) => name);

/** The sources of the built-in shaders a background is, none if it's something else. They're picked
 *  by name and drawn from here rather than from the copy kept with the background (the first one's),
 *  so they stay the ones this version brings. */
export const builtIn = (b: Background) => shadersIn(b, NAMES).map((name) => SHADERS[NAMES.indexOf(name)][1]);
