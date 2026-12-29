<script lang="ts">
  // A colour, and where it makes sense how much of it shows: a swatch of it as it is now, which opens a
  // panel with the default, ready ones, any other (the system's picker, or its code typed or pasted) and
  // the opacity. The opacity is ours because the system's picker has none on Windows and Linux.
  import { _ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { panel } from "./menu";
  import { filled } from "./slider";

  /** `value`: `#rrggbb`, "" for the default, which looks like `plain` (any CSS colour); `start`: where the
   *  system's picker opens then. `alpha`: 0 to 1, no slider without it; `least`: how low it goes.
   *  `ready`: [colour, its name]. */
  let {
    value = $bindable(),
    alpha = $bindable(),
    least = 0,
    name,
    plain,
    start,
    ready,
  }: { value: string; alpha?: number; least?: number; name: string; plain: string; start: string; ready: [colour: string, name: string][] } = $props();

  let at = $state<{ x: number; y: number } | null>(null);
  let button: HTMLButtonElement;
  const close = () => (at = null);
  function toggle() {
    const r = button.getBoundingClientRect();
    at = at ? null : { x: document.documentElement.dir === "rtl" ? r.right : r.left, y: r.bottom + 5 };
  }

  const share = $derived(Math.round((alpha ?? 1) * 100));
  const said = $derived(`${value || _("Default")}${share < 100 ? `, ${share}%` : ""}`);

  /** A typed code: `33b8a6`, `#3ba`, or with its opacity (`#33b8a6bf`). Anything else waits for more. */
  function typed(text: string) {
    let hex = text.trim().replace(/^#/, "").toLowerCase();
    if (!/^[0-9a-f]+$/.test(hex)) return;
    if (hex.length === 3) hex = [...hex].map((c) => c + c).join("");
    if (hex.length !== 6 && hex.length !== 8) return;
    value = `#${hex.slice(0, 6)}`;
    if (hex.length === 8 && alpha !== undefined) alpha = Math.max(least, Math.round((parseInt(hex.slice(6), 16) / 255) * 100) / 100);
  }
</script>

<svelte:window onpointerdown={(e) => at && !(e.target as Element).closest?.(".color-panel") && !button.contains(e.target as Node) && close()} onresize={close} />

<button bind:this={button} class="chip" title="{name}: {said}" aria-label="{name}: {said}" aria-haspopup="dialog" aria-expanded={!!at} style:--c={value || plain} style:--a="{share}%" onclick={toggle}></button>
{#if at}
  <div class="menu color-panel" role="dialog" aria-label={name} {@attach panel(close, at.x, at.y)}>
    <div class="row tint">
      <button class="swatch" class:selected={!value} aria-pressed={!value} title={_("Default")} aria-label={_("Default")} style:--c={plain} onclick={() => (value = "")}></button>
      {#each ready as [c, label] (c)}
        <button class="swatch" class:selected={value === c} aria-pressed={value === c} title={label} aria-label={label} style:--c={c} onclick={() => (value = c)}></button>
      {/each}
      <span class="any"><input type="color" title={_("Any colour")} aria-label={_("Any colour")} value={value || start} oninput={(e) => (value = (e.target as HTMLInputElement).value)} /><span aria-hidden="true"><Icon name="plus" size={13} /></span></span>
    </div>
    <label class="line"><span>{_("Colour code")}</span><input value={value} maxlength="9" placeholder={start} spellcheck="false" autocomplete="off" oninput={(e) => typed((e.target as HTMLInputElement).value)} onblur={(e) => ((e.target as HTMLInputElement).value = value)} /></label>
    {#if alpha !== undefined}
      <label class="line"><span>{_("Opacity")}</span><input type="range" min={least} max="1" step="0.05" bind:value={alpha} {@attach filled(alpha)} /><span class="num">{share}%</span></label>
    {/if}
    <button class="sep" disabled={!value && share === 100} onclick={() => ((value = ""), alpha !== undefined && (alpha = 1))}>{_("Back to the default")}</button>
  </div>
{/if}

<style>
  /* the colour as it will show: over a chequered ground, so what is see-through reads as that */
  .chip {
    --mix: color-mix(in srgb, var(--c) var(--a), transparent);
    width: 34px;
    height: var(--row);
    min-height: 0;
    padding: 0;
    border: 1px solid var(--weak);
    background:
      linear-gradient(var(--mix) 0 0),
      repeating-conic-gradient(var(--raised) 0 25%, var(--weak) 0 50%) 0 0 / 8px 8px;
  }
  .chip:hover:not(:disabled) {
    background:
      linear-gradient(var(--mix) 0 0),
      repeating-conic-gradient(var(--raised) 0 25%, var(--weak) 0 50%) 0 0 / 8px 8px;
    border-color: var(--fg);
  }
  .color-panel {
    width: 233px;
  }
  /* a plus on the system's picker, or it reads as one more swatch */
  .any {
    display: grid;
    place-items: center;
  }
  .any > * {
    grid-area: 1 / 1;
  }
  .any input {
    width: 18px;
    height: 18px;
    min-height: 0;
    border-radius: 50%;
    overflow: hidden;
  }
  .any input::-webkit-color-swatch-wrapper {
    padding: 0;
  }
  .any input::-webkit-color-swatch {
    border: 0;
    border-radius: 50%;
  }
  .any > span {
    display: grid;
    border-radius: 50%;
    background: rgb(var(--panel-rgb));
    pointer-events: none;
  }
  .line {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 8px;
  }
  .line > span:first-child {
    flex: none;
    color: var(--weak);
  }
  .line input {
    flex: 1;
    min-width: 0;
  }
  .num {
    min-width: 34px;
    text-align: end;
    font-variant-numeric: tabular-nums;
  }
</style>
