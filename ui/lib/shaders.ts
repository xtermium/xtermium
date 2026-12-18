// The shaders xtermium brings with it (Settings › Appearance, Background). Each is a file in
// assets/shaders, written for xtermium: light enough to be drawn sharp (shader.ts), readable under
// text in both themes, and black and white, so the colour picked for a background (its `tint`)
// suits every one. A new one is a file there and a line here.
import dots from "../../assets/shaders/dots.glsl?raw";
import horizon from "../../assets/shaders/horizon.glsl?raw";
import isolines from "../../assets/shaders/isolines.glsl?raw";
import rain from "../../assets/shaders/rain.glsl?raw";
import scanlines from "../../assets/shaders/scanlines.glsl?raw";
import trace from "../../assets/shaders/trace.glsl?raw";
import type { Background } from "./api";
import { shadersIn } from "./backdrop";
import { N_ } from "./i18n.svelte";

/** Each one's name and source, in the order they're offered: ones that look alike stay apart. */
export const SHADERS: [string, string][] = [
  [N_("Trace"), trace],
  [N_("Dots"), dots],
  [N_("Rain"), rain],
  [N_("Isolines"), isolines],
  [N_("Scanlines"), scanlines],
  [N_("Horizon"), horizon],
];

/** Their names. */
export const NAMES = SHADERS.map(([name]) => name);

/** The sources of the built-in shaders a background is, none if it's something else. They're picked
 *  by name and drawn from here rather than from the copy kept with the background (the first one's),
 *  so they stay the ones this version brings. */
export const builtIn = (b: Background) => shadersIn(b, NAMES).map((name) => SHADERS[NAMES.indexOf(name)][1]);
