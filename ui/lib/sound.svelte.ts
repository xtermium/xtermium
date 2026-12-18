// Backgrounds that move with the sound the computer plays (src/sound.rs tells how loud it is).
// shader.ts reads `sound` every frame.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { untrack } from "svelte";
import { shaderIn } from "./backdrop";
import { N_ } from "./i18n.svelte";
import { SHADERS } from "./shaders";
import { app } from "./state.svelte";

/** What the sound can do to a shader: its name, and what happens when. */
export const EFFECTS = [
  ["rush", N_("Speed"), N_("Faster on the beat")],
  ["zoom", N_("Zoom"), N_("Nearer on the beat")],
  ["glow", N_("Glow"), N_("Brighter on the beat")],
  ["speed", N_("Loudness"), N_("Faster when it's loud")],
] as const;
export type Effect = (typeof EFFECTS)[number][0];

/** How strong an effect can be, besides off (0): 1 is as made. */
export const LEVELS = [
  [0.5, N_("Low")],
  [1, N_("Mid")],
  [2, N_("High")],
] as const;

/** Why it can't listen, while it can't. */
export const trouble = $state({ why: "" });
/** When a background's last frame was drawn (`hear`): none is while the window is minimized, covered
 *  or hidden behind the tray. */
let drew = -Infinity;
/** Whether this window has use for the sound now: it's on, and a shader is there, being drawn. */
const needs = () => !!app.settings?.background_sound.on && shaderIn(app.settings, app.store.id) && performance.now() - drew < 1000;
let said = false;
/** Tells src/sound.rs, which listens only while some window goes on saying so, and how keenly. */
function say() {
  const on = needs();
  if (on || said) void invoke("sound_listen", { on, sense: app.settings?.background_sound.sense ?? 1 }).catch(() => {}); // why not: `sound-trouble`
  said = on;
}
setInterval(say, 2000);
$effect.root(() => {
  // At once when it's turned on or off, the sensitivity or the background changes.
  $effect(() => void [app.settings?.background_sound.on, app.settings?.background_sound.sense, app.settings && shaderIn(app.settings, app.store.id), untrack(say)]);
});

void listen<string>("sound-trouble", (e) => (trouble.why = e.payload));
void invoke<string>("sound_trouble").then((why) => (trouble.why = why));

/** What's heard: bass, middle, treble, hit. */
let heard = [0, 0, 0, 0];
/** When something last was. */
let last = -Infinity;
/** Whether anything is playing: a pause between two songs, or in one, counts too. */
export const hearing = () => performance.now() - last < 2000;
/** What the shaders make of it: how many seconds they're ahead of the clock, how much nearer
 *  everything is, and how bright: never less than without sound. And what of (0 to 1): how far into a
 *  beat it is, and how loud. */
export const sound = { ahead: 0, zoom: 1, glow: 1, beat: 0, loud: 0 };

/** How much further than `sound.ahead` the sound takes each built-in shader. They all have a calm pace
 *  of their own, which slows what's added to their clock too; with these the most of each picture goes
 *  about as fast at the top of a beat, and the fastest parts not so fast that they smear.
 *  ponytail: set by eye from their paces, not measured with sound playing; tune one if it lags or smears. */
const PUSH: Record<string, number> = { Trace: 4, Dots: 4, Rain: 3, Isolines: 5, Scanlines: 5, Horizon: 4 };
const pushes = new Map(SHADERS.map(([name, src]) => [src, PUSH[name]]));
export const push = (src: string) => pushes.get(src) ?? 1;

/** The effect whose strength was just picked, and until when it's shown. */
let tried: { id: Effect; until: number } | null = null;
/** Shows an effect for three seconds to a beat of its own, or the loudness to a swell: with nothing
 *  playing, what was picked couldn't be seen. */
export const tryOut = (id: Effect) => (tried = { id, until: performance.now() + 3000 });

/** One frame on. With nothing playing everything goes back to as it was. */
export function hear(dt: number) {
  const heed = app.settings?.background_sound;
  dt = Math.min(dt, 0.1);
  const t = (drew = performance.now());
  const only = tried && t < tried.until && !hearing() ? tried.id : null;
  const much = (id: Effect) => (!heed || (only && only !== id) ? 0 : heed[id]);
  const swell = 0.5 - 0.5 * Math.cos(t / 480);
  const now = !heed?.on ? [0, 0, 0, 0] : !only ? heard : only === "speed" ? [swell, swell, swell, 0] : [0, 0, 0, 0.7 * Math.exp(-(t % 500) / 110)];
  const level = 0.5 * now[0] + 0.3 * now[1] + 0.2 * now[2];
  sound.loud += (level - sound.loud) * Math.min(1, dt * 20);
  // Up within a frame, as the hit is said the moment it falls (src/sound/ear.rs), and down softly:
  // a drop as sudden looks like a flicker. Its top is about 1.
  const hit = now[3] / 0.7;
  sound.beat += (hit - sound.beat) * (1 - Math.exp(-dt / (hit > sound.beat ? 0.008 : 0.03)));
  const { beat, loud } = sound;
  // Small enough that thin lines stay lines: faster or nearer than this and they smear, so more of
  // an effect would only show less of the picture.
  sound.ahead += dt * (much("rush") * 2 * beat + much("speed") * 0.8 * loud * loud);
  sound.zoom = 1 + much("zoom") * 0.03 * beat;
  sound.glow = 1 + much("glow") * 0.8 * beat;
}

void listen<number[]>("sound", (e) => {
  heard = e.payload;
  if (Math.max(...heard) > 0.05) last = performance.now();
});
