<script lang="ts">
  // A long list read a page at a time: Previous, where you are, Next. Nothing while it all fits on
  // one page. The list shows `slice(page * per, (page + 1) * per)`.
  import { _ } from "./i18n.svelte";
  let { page = $bindable(0), count, per }: { page: number; /** How many there are, after any search. */ count: number; per: number } = $props();
  const pages = $derived(Math.max(1, Math.ceil(count / per)));
  // The last one of the last page went, or a search left fewer.
  $effect(() => void (page >= pages && (page = pages - 1)));
</script>

{#if pages > 1}
  <div class="row pager">
    <button class="flat" disabled={page === 0} onclick={() => page--}>{_("Previous")}</button>
    <span class="weak">{_("Page {n} of {total}", { n: page + 1, total: pages })} · {count}</span>
    <button class="flat" disabled={page >= pages - 1} onclick={() => page++}>{_("Next")}</button>
  </div>
{/if}

<style>
  .pager {
    justify-content: space-between;
  }
</style>
