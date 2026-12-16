// Backgrounds that move with the sound the computer plays (src/sound.rs tells how loud it is).
// shader.ts reads `sound` every frame.
// ponytail: a test still, so what's picked is remembered by the page alone; a Settings field when it stays.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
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

const KEY = "sound-test-4";
/** What was picked before an effect was turned off when they were sliders: those turned off are at 0. */
const { on: wasOn = false, off = [], much = {} } = JSON.parse(localStorage.getItem("sound-test-3") ?? "{}");
for (const effect of off) much[effect] = 0;
/** On at all, and how strong each effect is (one of `LEVELS`, or 0). */
export const heed: { on: boolean; much: Record<Effect, number> } = $state({ on: wasOn, much: { rush: 1, zoom: 1, glow: 1, speed: 1, ...much }, ...JSON.parse(localStorage.getItem(KEY) ?? "{}") });
// From when they were sliders: anything between two levels goes to the nearest.
for (const [id] of EFFECTS) heed.much[id] = [0, ...LEVELS.map(([much]) => much)].reduce((a, b) => (Math.abs(b - heed.much[id]) < Math.abs(a - heed.much[id]) ? b : a));
/** Every effect as strong as it was made. */
export const asMade = () => EFFECTS.forEach(([id]) => (heed.much[id] = 1));
/** Why it can't listen, while it can't. */
export const trouble = $state({ why: "" });
$effect.root(() => {
  $effect(() => localStorage.setItem(KEY, JSON.stringify(heed)));
  // It listens only while a shader is there to move. The main window says so for all of them: only it
  // has the Settings, so another's `heed` may be an old one.
  // ponytail: a detached window keeps the workspace it opened in, so its shader holds to its own pace
  // while the main window's workspace shows none; count the windows in src/sound.rs if that's missed.
  const wanted = $derived(app.settings && heed.on && shaderIn(app.settings, app.store.id));
  $effect(() => {
    const on = wanted;
    if (on === null || getCurrentWebview().label !== "main") return;
    void invoke("sound_listen", { on }).then(() => "", String).then((why) => wanted === on && (trouble.why = why));
  });
});

/** What's heard: bass, middle, treble, beat. */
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
 *  about as fast at the top of a beat (measured), and the fastest parts not so fast that they smear. */
const PUSH: Record<string, number> = { Universe: 6, Vortex: 6, Swarm: 3, "Golden triangle": 4.5, Goo: 3.5, Contours: 5.5, Aura: 3.5, Wind: 3, "Golden rings": 4.5, Honeycomb: 14, "Golden spiral": 6, "Star nest": 4, "Liquid metal": 7 };
const pushes = new Map(SHADERS.map(([name, src]) => [src, PUSH[name]]));
export const push = (src: string) => pushes.get(src) ?? 1;

/** The effect whose strength was just picked, and until when it's shown. */
let tried: { id: Effect; until: number } | null = null;
/** Shows an effect for three seconds to a beat of its own, or the loudness to a swell: with nothing
 *  playing, what was picked couldn't be seen. */
export const tryOut = (id: Effect) => (tried = { id, until: performance.now() + 3000 });

/** One frame on. With nothing playing everything goes back to as it was. */
export function hear(dt: number) {
  dt = Math.min(dt, 0.1);
  const t = performance.now();
  const only = tried && t < tried.until && !hearing() ? tried.id : null;
  const much = (id: Effect) => (only && only !== id ? 0 : heed.much[id]);
  const swell = 0.5 - 0.5 * Math.cos(t / 480);
  const now = !heed.on ? [0, 0, 0, 0] : !only ? heard : only === "speed" ? [swell, swell, swell, 0] : [0, 0, 0, 0.7 * Math.exp(-(t % 500) / 110)];
  const level = 0.5 * now[0] + 0.3 * now[1] + 0.2 * now[2];
  sound.loud += (level - sound.loud) * Math.min(1, dt * 9);
  // It swells and settles: a jump looks like a flicker. src/sound.rs says the beat that much sooner
  // (LEAD there), so the top of the swell is on it, and that top is about 1.
  sound.beat += (now[3] / 0.7 - sound.beat) * (1 - Math.exp(-dt / 0.03));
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
