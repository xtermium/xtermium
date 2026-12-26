<script lang="ts">
  // The window in small, as Settings › Appearance makes it (BackgroundPicker's preview, over the
  // background): the title bar, the sidebar with a few sessions at the sidebar's text size, and the
  // start screen with the logo. Its corners and the room between its panels are the live
  // `--r-window` and `--panel-gap` (api.ts `shape`), the accent is `--gold`, and the interface scale
  // zooms it with everything else.
  import Logo from "./Logo.svelte";
  import { app } from "./state.svelte";

  /** How much of the panels' own colour covers the background (BackgroundPicker `alphas`). */
  let { chrome }: { chrome: number } = $props();
  const s = $derived(app.settings!);
  const SESSIONS = ["web-01", "db-02", "router", "build"];
</script>

<div class="win" style:--alpha={chrome} aria-hidden="true">
  <div class="bar"><span class="mark"><Logo mark /></span><span class="find" dir="ltr">~/xtermium</span><span class="dots"><i></i><i></i><i></i></span></div>
  <div class="body">
    {#if s.sidebars}
      <div class="panel side" style:font-size="{s.sidebar_font_size}px">
        {#each SESSIONS as name, i (name)}<div class="row" class:on={i === 0}><i></i>{name}</div>{/each}
      </div>
    {/if}
    <div class="panel main">
      <span class="prompt" dir="ltr">~/xtermium <b>$</b></span>
      <span class="logo"><Logo /></span>
    </div>
  </div>
</div>

<style>
  .win {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    font-size: var(--t-s);
  }
  .bar {
    display: flex;
    flex: none;
    align-items: center;
    gap: 8px;
    height: 21px;
    padding: 0 8px;
  }
  .mark {
    width: 13px;
  }
  .find {
    margin-inline: auto;
    padding: 0 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-control);
    color: var(--weak);
    font-family: var(--mono);
  }
  .dots {
    display: flex;
    gap: 8px;
  }
  .dots i {
    width: 8px;
    height: 1px;
    background: var(--weak);
  }
  .body {
    display: flex;
    flex: 1;
    min-height: 0;
    gap: var(--panel-gap);
    padding: 0 var(--panel-gap) var(--panel-gap);
  }
  .panel {
    min-width: 0;
    border: 1px solid var(--line);
    border-radius: var(--r-window);
    background: rgba(var(--panel-rgb), var(--alpha));
    overflow: hidden;
  }
  .side {
    flex: 0 0 144px;
    padding: 5px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 1px 5px;
    border-radius: var(--r-control);
    white-space: nowrap;
  }
  .row i {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: calc(var(--r-control) - 1px);
    background: var(--k-ssh);
  }
  .row.on {
    background: var(--hover);
  }
  .main {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
  }
  .prompt {
    font-family: var(--mono);
    color: var(--weak);
  }
  .prompt b {
    color: var(--gold);
    font-weight: 400;
  }
  .logo {
    width: 144px;
  }
</style>
