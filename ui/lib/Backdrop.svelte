<script lang="ts">
  // The window's background (Settings › Appearance): a picture, a shader or several of the built-in
  // ones together, behind everything, the title bar included, rather than one per panel. It lies on the window's ground (the body's
  // colour) at `--picture-alpha`, and the panels over it are as see-through as on a Transparent
  // window (api.ts `seeThrough`), so it shows at its strength everywhere. The workspace in use
  // shows its own when it has one (backdrop.ts `backgroundOf`).
  import { backgroundOf, LAID, tintOf } from "./backdrop";
  import { show } from "./shader";
  import { builtIn } from "./shaders";
  import { app, backdrop, loadBackdrop } from "./state.svelte";

  const mine = $derived(app.settings && backgroundOf(app.settings, app.store.id));
  $effect(() => void (mine && loadBackdrop(mine.of, mine.b)));
  const b = $derived(mine?.b);
  /** Several shaders are one text, with a NUL between two (no shader has one): the same ones stay
   *  the same value, so nothing starts over when another setting changes. */
  const data = $derived(b?.kind ? builtIn(b).join("\0") || backdrop.data : "");
</script>

{#if b && data}
  {#if b.kind === "image"}
    <div class="window-backdrop" style:background="url('{data}') {LAID[b.fit]}"></div>
  {:else}
    {#key data}<canvas class="window-backdrop" {@attach (el) => show(el, data.split("\0"), false, tintOf(b, app.settings!))}></canvas>{/key}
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
