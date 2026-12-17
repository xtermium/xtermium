<script lang="ts">
  // Over a tab an AI assistant or a script is working in: who, what it does, and where its pointer is.
  // It takes no pointer of yours: you can work on under it. A website's view would cover it, so
  // there the page draws the hand itself (src/web.rs `__xtmAgent`) and the address bar has the words.
  import { _ } from "./i18n.svelte";
  import { agentDoes, type AgentWork } from "./agents.svelte";
  import Icon from "./Icon.svelte";

  /** `at`: a cell (col, row) or a desktop pixel (x, y) → where that is in the host's box, in CSS
   *  pixels; without it only the words show, in line. */
  let { work, at }: { work: AgentWork; at?: (x: number, y: number) => [number, number] } = $props();
  const hand = $derived(at && work.x !== undefined && work.y !== undefined ? at(work.x, work.y) : null);
</script>

{#if at && hand}
  {#each work.clicks as c (c.at)}
    {@const [x, y] = at(c.x, c.y)}
    <i class="click" class:other={c.button !== "left"} style:translate="{x - 17}px {y - 17}px"></i>
  {/each}
  <svg class="hand" style:translate="{hand[0]}px {hand[1]}px" width="21" height="21" viewBox="0 0 21 21" aria-hidden="true">
    <path d="M2 2l6.2 16 2.5-6.6 6.6-2.5z" />
  </svg>
{/if}
<span class="chip" class:floating={!!at} role="status" title={_("{who}: {does}", { who: work.who, does: agentDoes(work.tool) })}>
  <Icon name="bot" size={14} /><b>{work.who}</b><span class="does">{agentDoes(work.tool)}</span>
  {#if work.busy || work.typing}<span class="dots" aria-hidden="true"><i></i><i></i><i></i></span>{/if}
</span>

<style>
  .hand {
    position: absolute;
    left: 0;
    top: 0;
    z-index: 4;
    /* its tip is the point */
    margin: -2px 0 0 -2px;
    fill: var(--k-agent);
    stroke: #fff;
    stroke-width: 1.5;
    stroke-linejoin: round;
    pointer-events: none;
    filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.5));
    transition: translate var(--glide) var(--ease-out);
    animation: fade-in var(--move) var(--ease-out);
  }
  .click {
    position: absolute;
    left: 0;
    top: 0;
    z-index: 4;
    width: 34px;
    height: 34px;
    border: 2px solid var(--k-agent);
    border-radius: 50%;
    pointer-events: none;
    animation: ripple 700ms var(--ease-out) forwards;
  }
  .click.other {
    border-style: dashed;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
    max-width: 100%;
    height: var(--row);
    padding: 0 8px 0 5px;
    border: 1px solid color-mix(in srgb, var(--k-agent) 55%, transparent);
    border-radius: var(--r-control);
    background: color-mix(in srgb, var(--k-agent) 13%, rgb(var(--panel-rgb)));
    color: var(--fg);
    font-size: var(--t-s);
    white-space: nowrap;
  }
  .chip :global(.icon) {
    flex: none;
    color: var(--k-agent);
  }
  .chip b {
    font-weight: 600;
  }
  .does {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--weak);
  }
  /* in a website's bar the address comes first */
  .chip:not(.floating) {
    flex: 0 1 auto;
    max-width: 50%;
    overflow: hidden;
  }
  /* out of the way of what's typed and read: the foot's far corner, clear of the scroll bar */
  .floating {
    position: absolute;
    z-index: 4;
    inset-block-end: 8px;
    right: 13px;
    max-width: calc(100% - 2 * 13px);
    box-shadow: var(--shadow-float);
    pointer-events: none;
    animation: float-in var(--move) var(--ease-out);
  }
  /* typing, or at it still */
  .dots {
    display: inline-flex;
    gap: 3px;
    margin-inline-start: 3px;
  }
  .dots i {
    width: 3px;
    height: 3px;
    border-radius: 50%;
    background: var(--k-agent);
    animation: hop 1.2s ease-in-out infinite;
  }
  .dots i:nth-child(2) {
    animation-delay: 0.15s;
  }
  .dots i:nth-child(3) {
    animation-delay: 0.3s;
  }
  @keyframes hop {
    0%,
    60%,
    100% {
      translate: 0 0;
      opacity: 0.5;
    }
    30% {
      translate: 0 -3px;
      opacity: 1;
    }
  }
  @keyframes ripple {
    from {
      scale: 0;
      opacity: 1;
    }
    to {
      scale: 1;
      opacity: 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .dots i {
      opacity: 1;
    }
  }
</style>
