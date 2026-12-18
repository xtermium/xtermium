<script lang="ts">
  // Whether the shader behind the window moves with what the computer plays, and how (Settings ›
  // Appearance, under the background; sound.svelte.ts does it, for every workspace's). A card for each
  // effect, as strong as you pick, with a small picture that does what the effect does, with the music.
  import { OS } from "./actions";
  import { shaderIn } from "./backdrop";
  import { _ } from "./i18n.svelte";
  import Levels from "./Levels.svelte";
  import { still } from "./motion";
  import { filled } from "./slider";
  import { EFFECTS, hearing, LEVELS, sound, trouble, tryOut, type Effect } from "./sound.svelte";
  import { app } from "./state.svelte";

  const heed = $derived(app.settings!.background_sound);
  const shader = $derived(shaderIn(app.settings!, app.store.id));

  /** Whether it hears anything: null for the first moments, while it can't tell. */
  let hears = $state<boolean | null>(null);
  $effect(() => {
    if (!heed.on) return;
    const since = performance.now();
    const look = setInterval(() => (hears = hearing() || (performance.now() - since < 2500 ? null : false)), 250);
    return () => (clearInterval(look), (hears = null));
  });

  /** An effect's picture, in `much` of it at a beat or loudness of `on` (0 to 1): arrows `gone` steps
   *  along, frames coming nearer, or dots lighting up. Each is drawn in grey, then in the accent as
   *  far as it's on. */
  function paint(el: HTMLCanvasElement, id: Effect, much: number, on: number, gone: number) {
    const [g, css, w, h, dpr] = [el.getContext("2d")!, getComputedStyle(el), el.clientWidth, el.clientHeight, devicePixelRatio];
    if (el.width !== Math.round(w * dpr) || el.height !== Math.round(h * dpr)) [el.width, el.height] = [Math.round(w * dpr), Math.round(h * dpr)];
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, w, h);
    const lit = much ? Math.min(1, on) : 0;
    for (const [colour, alpha] of [[css.color, 0.55], [css.caretColor, lit]] as const) {
      [g.strokeStyle, g.fillStyle, g.globalAlpha] = [colour, colour, alpha];
      g.beginPath();
      if (id === "zoom") {
        const near = 1 + 0.21 * much * lit;
        for (let k = 1; k * 13 * near < w / 2; k++) g.rect(w / 2 - k * 13 * near, h / 2 - k * 6.5 * near, k * 26 * near, k * 13 * near);
        g.stroke();
      } else if (id === "glow") {
        // light from the middle, further out the more of it there is
        for (let x = (w / 2) % 13; x < w; x += 13)
          for (let y = (h / 2) % 13; y < h; y += 13) {
            const far = Math.hypot(x - w / 2, y - h / 2) / (w / 2);
            const bright = colour === css.color ? 0 : lit * Math.max(0, Math.min(1, 1.3 * much ** 0.6 - 1.6 * far));
            const size = 3 + 2 * bright;
            g.globalAlpha = colour === css.color ? 0.34 : bright;
            g.fillRect(x - size / 2, y - size / 2, size, size);
          }
      } else {
        for (let x = (gone % 1) * 21 - 21; x < w; x += 21) {
          g.moveTo(x, 13);
          g.lineTo(x + 13, h / 2);
          g.lineTo(x, h - 13);
        }
        g.stroke();
      }
    }
  }

  /** How strong each effect was when it was turned off: as strong when it's turned on again. */
  const was: Partial<Record<Effect, number>> = {};
  function turn(id: Effect) {
    if (heed[id]) [was[id], heed[id]] = [heed[id], 0];
    else {
      heed[id] = was[id] ?? 1;
      tryOut(id);
    }
  }

  /** The card pointed at or focused: with nothing playing it shows its effect to a beat of its own. */
  let shown = $state<Effect | null>(null);
  /** Keeps an effect's picture going. With less motion asked for it stands still, at the top of a beat. */
  const picture = (id: Effect) => (el: HTMLCanvasElement) => {
    if (still()) return paint(el, id, heed[id], 1, 0.5);
    let [raf, last, gone, on] = [0, performance.now(), 0, 0];
    const draw = (now: number) => {
      raf = requestAnimationFrame(draw);
      const dt = Math.min(0.1, Math.max(0, now - last) / 1000);
      last = now;
      const beat = id === "speed" ? 0.5 - 0.5 * Math.cos(now / 480) : Math.exp(-(now % 500) / 110);
      const want = hearing() ? sound[id === "speed" ? "loud" : "beat"] : shown === id ? beat : 0;
      on += (want - on) * (1 - Math.exp(-dt / 0.03));
      gone += dt * (0.3 + 4 * heed[id] * on);
      paint(el, id, heed[id], on, gone);
    };
    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  };
</script>

<div class="head">
  <h3>{_("Sound")}</h3>
  <label class="check"><input type="checkbox" bind:checked={heed.on} disabled={!shader} /><span>{_("Move with what this computer plays")}</span></label>
  {#if shader && heed.on && !(trouble.why && !hears)}
    <!-- nothing to say while it hears something: the pictures move -->
    <span class="weak state" role="status">{hears ? "" : hears === null ? _("Listening…") : _("Nothing is playing")}</span>
  {/if}
</div>
{#if !shader}
  <p class="weak">{_("Only shaders move: pick one for the background first.")}</p>
{:else if !heed.on}
  <p class="weak">{_("Only how loud it is gets measured: nothing is recorded or sent, and the microphone isn't used.")}</p>
{:else}
  {#if trouble.why && !hears}<p class="error">{trouble.why}</p>{/if}
  <!-- by doublings, a quarter to four times: the middle is as made -->
  <label class="sense"><span>{_("Sensitivity")}</span><input type="range" min="-2" max="2" step="0.1" value={Math.log2(heed.sense)} oninput={(e) => (heed.sense = +(2 ** +e.currentTarget.value).toFixed(2))} {@attach filled(heed.sense)} title={_("How small a sound still moves it")} /><span class="weak">{heed.sense.toFixed(2)}×</span></label>
  {#if OS === "macos" && hears === false}<p class="weak">{_("Music is playing, but nothing moves? Allow xtermium in System Settings › Privacy & Security › Screen & System Audio Recording.")}</p>{/if}
  <div class="cards">
    {#each EFFECTS as [id, name, what] (id)}
      <div class="card" role="presentation" title={_(what)} onpointerenter={() => (shown = id)} onpointerleave={() => (shown = null)} onfocusin={() => (shown = id)} onfocusout={() => (shown = null)}>
        <button class="turn" class:off={!heed[id]} aria-pressed={!!heed[id]} aria-label={_(name)} onclick={() => turn(id)}>
          <canvas {@attach picture(id)}></canvas>
          <span class="say">{#if !heed[id]}<span class="rest">{_("Off")}</span>{/if}<span class="pointed">{heed[id] ? _("Turn off") : _("Turn on")}</span></span>
        </button>
        <div class="what"><span>{_(name)}</span><Levels label={_(what)} levels={LEVELS} value={heed[id]} onpick={(to) => ((heed[id] = to), tryOut(id))} /></div>
      </div>
    {/each}
  </div>
{/if}

<style>
  p {
    margin: 0;
    max-width: 70ch;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 13px;
    margin-top: 5px;
  }
  h3 {
    margin: 0;
  }
  .sense {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .sense input {
    width: 144px;
  }
  .state {
    margin-inline-start: auto;
  }
  .cards {
    --apart: 8px;
    display: flex;
    flex-wrap: wrap;
    gap: var(--apart);
  }
  /* four in a row, or two by two where that's narrower than 610px: never three and one */
  .card {
    flex: 1 1 max(25% - var(--apart), min(50% - var(--apart), (610px - 100%) * 999));
    box-sizing: border-box;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
    overflow: hidden;
  }
  .what {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 0 8px;
  }
  /* its two colours, for `paint` */
  canvas {
    width: 100%;
    display: block;
    height: 55px;
    border-bottom: 1px solid var(--line);
    color: var(--weak);
    caret-color: var(--gold-fill);
  }
  /* the picture turns its effect off and on, and says so when pointed at */
  .turn {
    position: relative;
    display: grid;
    place-items: center;
    width: 100%;
    min-height: 0;
    padding: 0;
    border: 0;
    border-radius: 0;
  }
  .turn,
  .turn:hover:not(:disabled) {
    background: none;
  }
  .turn:focus-visible {
    outline-offset: -3px;
  }
  .off canvas {
    opacity: 0.34;
  }
  /* on ground of its own, to be read over the picture */
  .say {
    position: absolute;
    padding: 1px 8px;
    border-radius: var(--r-control);
    background: rgb(var(--panel-rgb));
    color: var(--fg);
  }
  .say:not(:has(.rest)) {
    visibility: hidden;
  }
  .rest {
    color: var(--weak);
  }
  .pointed {
    display: none;
  }
  .turn:is(:hover, :focus-visible) .say {
    visibility: visible;
  }
  .turn:is(:hover, :focus-visible) .rest {
    display: none;
  }
  .turn:is(:hover, :focus-visible) .pointed {
    display: inline;
  }
</style>
