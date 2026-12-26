<script lang="ts">
  // Whether the shader behind the window moves with what the computer plays, and how (Settings ›
  // Appearance, under the background; sound.svelte.ts does it, for every workspace's). The effects in
  // one row: each a check box and how strong it is. Picking one shows it on the background itself.
  import { OS } from "./actions";
  import { shaderIn } from "./backdrop";
  import { _ } from "./i18n.svelte";
  import Levels from "./Levels.svelte";
  import { filled } from "./slider";
  import { EFFECTS, hearing, LEVELS, trouble, tryOut, type Effect } from "./sound.svelte";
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

  /** How strong each effect was when it was turned off: as strong when it's turned on again. */
  const was: Partial<Record<Effect, number>> = {};
  function turn(id: Effect) {
    if (heed[id]) [was[id], heed[id]] = [heed[id], 0];
    else {
      heed[id] = was[id] ?? 1;
      tryOut(id);
    }
  }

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
  <p class="weak">{_("xtermium only measures how loud it is. Nothing is recorded or sent, and the microphone isn't used.")}</p>
{:else}
  {#if trouble.why && !hears}<p class="error">{trouble.why}</p>{/if}
  <!-- by doublings, a quarter to four times: the middle is as made -->
  <label class="sense"><span>{_("Sensitivity")}</span><input type="range" min="-2" max="2" step="0.1" value={Math.log2(heed.sense)} oninput={(e) => (heed.sense = +(2 ** +e.currentTarget.value).toFixed(2))} {@attach filled(heed.sense)} title={_("How quiet a sound can be and still move it")} /><span class="weak">{heed.sense.toFixed(2)}×</span></label>
  {#if OS === "macos" && hears === false}<p class="weak">{_("Music is playing, but nothing moves? Allow xtermium in System Settings › Privacy & Security › Screen & System Audio Recording.")}</p>{/if}
  <div class="effects">
    {#each EFFECTS as [id, name, what] (id)}
      <div class="effect" title={_(what)}>
        <label class="check"><input type="checkbox" checked={!!heed[id]} onchange={() => turn(id)} />{_(name)}</label>
        <Levels label={_(what)} levels={LEVELS} value={heed[id]} onpick={(to) => ((heed[id] = to), tryOut(id))} />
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
  /* one row, each effect as wide as its name and bars; they wrap where there's no room */
  .effects {
    display: flex;
    flex-wrap: wrap;
    gap: 3px 21px;
  }
  .effect {
    display: flex;
    align-items: center;
    gap: 8px;
  }
</style>
