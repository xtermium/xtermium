// The window's background and see-through, worked out (api.ts `seeThrough` and Backdrop.svelte
// apply them). Nothing here touches the page, so `npm test` runs it.
import type { Background, Fit, Settings } from "./api";

/** The `object-fit` of a picture for each way it fits (src/settings.rs `FITS`); tiles are a CSS background. */
const LAID: Record<Exclude<Fit, "tile">, string> = { fill: "cover", stretch: "fill", fit: "contain", center: "none" };

/** Shows a picture (a `data:` address) all over an element, for `{@attach}`. An `<img>`, as WebKitGTK
 *  drawing with GPU buffers doesn't repaint a CSS background when a GIF's next frame is due (2.54, X11):
 *  it moved a frame per click. Tiles can only be a background, so there a GIF's element is made to repaint. */
export const picture = (data: string, fit: Fit) => (el: HTMLElement) => {
  if (fit !== "tile") {
    const img = new Image();
    img.alt = "";
    img.style.cssText = `display: block; width: 100%; height: 100%; object-fit: ${LAID[fit]}`;
    img.src = data;
    el.append(img);
    return () => img.remove();
  }
  el.style.background = `url("${data}") 0 0 / auto repeat`;
  // ponytail: ten frames a second at most, and on every system; the GIF's own pace would need it decoded.
  const nudge = data.startsWith("data:image/gif") ? setInterval(() => (el.style.outline = el.style.outline ? "" : "1px solid transparent"), 100) : 0;
  return () => (clearInterval(nudge), (el.style.background = el.style.outline = ""));
};

/** How much of the see-through the window's ground takes: it lets through (1 - opacity) to this
 *  power, the panel on it the rest. Nearly all of it: the ground is the work area's own colour in
 *  both themes, so the title bar and activity bar look the same as the work beside them, with or
 *  without a panel or terminal on it (their own colours are faint then). A terminal in the other
 *  theme's colours paints itself near solid instead (Terminal.svelte `--term-alpha`). */
export const GROUND = 0.95;

/** The layers' opacities (`seeThrough`) for a window that lets `glass` of the desktop through
 *  (0 = no window effect) and shows a background at strength `show` (0 = none): the ground's, the
 *  panels' on it and the picture's. The panels let through the desktop or the picture, whichever
 *  asks for more. */
export function alphas(glass: number, show: number) {
  const behind = Math.max(glass, show);
  return { window: 1 - glass ** GROUND, chrome: behind ? 1 - behind ** (1 - GROUND) : 1, picture: show ** GROUND };
}

const AND = " + ";

/** The built-in shaders a background is, by its name: one, or several shown together, in the order
 *  they're offered in (`all`). Empty for anything else: a file's name carries its ending. */
export const shadersIn = (b: Background, all: string[]) => (b.kind === "shader" ? all.filter((name) => b.name.split(AND).includes(name)) : []);

/** The name of that background with the shader `one` added, or taken out when it's in. "" once
 *  none is left. */
export function toggled(b: Background, all: string[], one: string) {
  const now = shadersIn(b, all);
  return all.filter((name) => now.includes(name) !== (name === one)).join(AND);
}

/** The background a window shows while `workspace` (its id) is in use: the workspace's own when
 *  it has one, else every workspace's. `of` names whose it is, as `background_get` takes it. */
export function backgroundOf(s: Settings, workspace: string): { of: string; b: Background } {
  const own = s.workspace_backgrounds?.[workspace];
  return own?.kind ? { of: workspace, b: own } : { of: "", b: s.background };
}

/** The colour a shader is seen through (`Background.tint`: "" none, "accent" the interface's accent,
 *  or a `#rrggbb` of one's own), as a colour to draw with; "" for none, and for a picture. The
 *  accent not set is the built-in amber. */
export const tintOf = (b: Background | undefined, s: Settings) => (b?.kind !== "shader" || !b.tint ? "" : b.tint === "accent" ? s.accent || "#ffb000" /* api.ts `AMBER`: this file imports only types, so its tests run without the app */ : b.tint);

/** Whether the background in use there is a shader: only those move with the sound. */
export const shaderIn = (s: Settings, workspace: string) => backgroundOf(s, workspace).b.kind === "shader";
