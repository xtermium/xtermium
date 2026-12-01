<script lang="ts">
  // The window's background (Settings › Appearance): one picture or shader behind everything, the
  // title bar included, rather than one per panel. It lies on the window's ground (the body's
  // colour) at `--picture-alpha`, and the panels over it are as see-through as on a Transparent
  // window (api.ts `seeThrough`), so it shows at its strength everywhere. The workspace in use
  // shows its own when it has one (backdrop.ts `backgroundOf`).
  import { backgroundOf } from "./backdrop";
  import { show } from "./shader";
  import { app, backdrop, loadBackdrop } from "./state.svelte";

  const mine = $derived(app.settings && backgroundOf(app.settings, app.store.id));
  $effect(() => void (mine && loadBackdrop(mine.of, mine.b)));
  const b = $derived(mine?.b);
  const data = $derived(b?.kind ? backdrop.data : "");
  /** A picture's position, size and repeat for each way it fits (src/settings.rs `FITS`). */
  const FIT: Record<string, string> = {
    fill: "center / cover no-repeat",
    stretch: "0 0 / 100% 100% no-repeat",
    fit: "center / contain no-repeat",
    tile: "0 0 / auto repeat",
    center: "center / auto no-repeat",
  };
</script>

{#if b && data}
  {#if b.kind === "image"}
    <div class="window-backdrop" style:background="url('{data}') {FIT[b.fit] ?? FIT.fill}"></div>
  {:else}
    {#key data}<canvas class="window-backdrop" {@attach (el) => show(el, data)}></canvas>{/key}
  {/if}
{/if}

<style>
  /* Under the page (no ancestor stacks, so -1 is over the body's ground only), the whole window. */
  .window-backdrop {
    position: fixed;
    inset: 0;
    z-index: -1;
    width: 100%;
    height: 100%;
    opacity: var(--picture-alpha);
    pointer-events: none;
  }
</style>
