<script lang="ts">
  // How much of something, as a few small bars to click: filled up to the one picked. Their names
  // are only in the tooltips.
  import { _ } from "./i18n.svelte";
  let { label, levels, value, onpick }: { label: string; levels: readonly (readonly [number, string])[]; value: number; onpick: (to: number) => void } = $props();
</script>

<div role="group" aria-label={label}>
  {#each levels as [much, name] (much)}
    <button class:full={much <= value} aria-label={_(name)} aria-pressed={much === value} title={_(name)} onclick={() => onpick(much)}></button>
  {/each}
</div>

<style>
  div {
    display: flex;
    flex: none;
  }
  /* much more to click than shows: the bar is in the middle of it */
  button {
    display: grid;
    align-items: center;
    width: 21px;
    min-height: 34px;
    padding: 0 1px;
    border: 0;
  }
  button,
  button:hover:not(:disabled) {
    background: none;
  }
  button::before {
    content: "";
    height: 5px;
    border-radius: min(1px, var(--r-control));
    background: var(--hover);
  }
  button:hover::before {
    background: var(--weak);
  }
  button.full::before {
    background: var(--gold-fill);
  }
</style>
