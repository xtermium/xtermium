<script lang="ts">
  // The terminals' colours (Settings › Appearance): a small tile for each scheme, and one to add more,
  // from a link, pasted JSON or terminal.sexy. The preview above (BackgroundPicker) shows the one
  // picked.
  import { invoke } from "@tauri-apps/api/core";
  import { score } from "./actions";
  import { css, openUrl, type Scheme } from "./api";
  import { _ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { CATALOGUE, CATALOGUE_RAW, catalogueName, parseScheme } from "./schemes";
  import { app, toast } from "./state.svelte";

  let { now }: { /** The scheme in effect. */ now: Scheme } = $props();
  const s = $derived(app.settings!);

  /** The + tile's rows are open. */
  let adding = $state(false);
  let source = $state("");
  let error = $state("");
  let busy = $state(false);
  /** terminal.sexy's catalogue: null until opened, then its file paths. */
  let catalogue = $state<string[] | null>(null);
  let catalogueQuery = $state("");
  const addFromCatalogue = (p: string) => addScheme(async () => [await invoke<string>("fetch_text", { url: CATALOGUE_RAW + p }), catalogueName(p)]);
  const catalogueHits = $derived(
    (catalogue ?? [])
      .map((p) => [p, catalogueQuery.trim() ? score(catalogueQuery, catalogueName(p)) : 0] as const)
      .filter(([, sc]) => sc >= 0)
      .sort((a, b) => b[1] - a[1])
      .map(([p]) => p),
  );

  /** Adds (or replaces, by name) an imported scheme and switches to it. */
  async function addScheme(get: () => Promise<[string, string]>) {
    [busy, error] = [true, ""];
    try {
      const [text, name] = await get();
      const sc = parseScheme(text, name);
      if (sc.name === "Auto" || app.schemes.some((b) => b.name === sc.name)) sc.name += " (imported)";
      s.custom_schemes = [...s.custom_schemes.filter((c) => c.name !== sc.name), sc];
      s.scheme = sc.name;
      source = "";
      // From the catalogue you may want to try a few.
      adding = !!catalogue;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
    busy = false;
  }
  /** A link to a scheme's JSON, or the JSON itself. */
  const importScheme = () =>
    addScheme(async () => {
      const src = source.trim();
      if (src.startsWith("{")) return [src, "Imported"];
      return [await invoke<string>("fetch_text", { url: src }), decodeURIComponent(src.split("/").pop()!.replace(/\.json$/i, ""))];
    });
  async function openCatalogue() {
    [busy, error] = [true, ""];
    try {
      const tree: { tree: { path: string }[] } = JSON.parse(await invoke<string>("fetch_text", { url: CATALOGUE }));
      catalogue = tree.tree.map((t) => t.path).filter((p) => p.startsWith("dist/schemes/") && p.endsWith(".json"));
    } catch (e) {
      error = _("The catalogue didn't load: {error}", { error: String(e) });
    }
    busy = false;
  }
  function remove(sc: Scheme) {
    const was = s.scheme;
    s.custom_schemes = s.custom_schemes.filter((c) => c.name !== sc.name);
    if (was === sc.name) s.scheme = "Auto";
    const back = () => {
      s.custom_schemes = [...s.custom_schemes, sc];
      s.scheme = was;
    };
    toast(_("{name} is gone.", { name: sc.name }), { label: _("Undo"), run: back });
  }

  /** A tile's three lines of "text": which of the scheme's colours, and how long. */
  const LINES = [
    [2, 8, 4, 13],
    [1, 13, 3, 8],
    [6, 5, 5, 13],
  ];
</script>

<div class="head">
  <h3>{_("Terminal colours")}</h3>
  <div class="seg" role="group" aria-label={_("Terminal colours")}>
    <button class:selected={s.scheme === "Auto"} aria-pressed={s.scheme === "Auto"} onclick={() => (s.scheme = "Auto")}>{_("Auto (follows theme)")}</button>
    <button class:selected={s.scheme !== "Auto"} aria-pressed={s.scheme !== "Auto"} onclick={() => (s.scheme = now.name)}>{_("Pick one")}</button>
  </div>
  <span class="end">{now.name}</span>
  {#if s.custom_schemes.some((c) => c.name === s.scheme)}
    <button class="flat icon-only" title={_("Remove {name}", { name: now.name })} aria-label={_("Remove {name}", { name: now.name })} onclick={() => remove(s.custom_schemes.find((c) => c.name === s.scheme)!)}><Icon name="trash" /></button>
  {/if}
</div>
<div class="tiles" role="group" aria-label={_("Terminal colours")}>
  {#each [...app.schemes, ...s.custom_schemes] as sc (sc.name)}
    <button class="tile" class:picked={s.scheme === sc.name} aria-pressed={s.scheme === sc.name} aria-label={sc.name} title={sc.name} style:background={css(sc.bg)} onclick={() => (s.scheme = sc.name)}>
      {#each LINES as [a, long, b, longer] (a)}<span><i style:background={css(sc.ansi[a])} style:width="{long}px"></i><i style:background={css(sc.ansi[b])} style:width="{longer}px"></i></span>{/each}
    </button>
  {/each}
  <button class="tile more" class:selected={adding} aria-expanded={adding} title={_("Add colours")} aria-label={_("Add colours")} onclick={() => (adding = !adding)}><Icon name="plus" /></button>
</div>
{#if adding}
  <p class="weak">
    {_("Import a scheme from a link to its JSON, or paste the JSON: a terminal.sexy export or a Windows Terminal scheme.")}
    <button class="link" onclick={() => openUrl("https://terminal.sexy/")}>terminal.sexy</button>
  </p>
  <div class="row">
    <input class="grow" {@attach (el) => el.focus()} bind:value={source} aria-label={_("Import")} placeholder={_("https://… .json, or the JSON itself")} onkeydown={(e) => e.key === "Enter" && source.trim() && importScheme()} />
    <button disabled={!source.trim() || busy} onclick={importScheme}>{_("Import")}</button>
    <button disabled={busy} onclick={() => (catalogue ? (catalogue = null) : openCatalogue())}>
      {#if busy}<Icon name="loader-alt" spin />{/if}{catalogue ? _("Close catalogue") : _("Browse terminal.sexy")}
    </button>
  </div>
  {#if error}<p class="error">{error}</p>{/if}
  {#if catalogue}
    <input
      type="search"
      placeholder={_("Search {n} schemes", { n: catalogue.length })}
      bind:value={catalogueQuery}
      onkeydown={(e) => e.key === "Enter" && catalogueHits.length && !busy && addFromCatalogue(catalogueHits[0])}
    />
    <div class="catalogue">
      {#each catalogueHits as p (p)}
        <button class="flat" disabled={busy} onclick={() => addFromCatalogue(p)}>
          <Icon name="download" size={14} />{catalogueName(p)}
        </button>
      {/each}
    </div>
  {/if}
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
  .end {
    margin-inline-start: auto;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(47px, 1fr));
    gap: var(--gap);
  }
  /* as tall as the background's tiles below */
  .tile {
    flex-direction: column;
    align-items: start;
    justify-content: center;
    height: 55px;
    padding: 0 8px;
    border-color: var(--line);
  }
  .tile:hover {
    border-color: var(--weak);
  }
  .tile.picked {
    border: 2px solid var(--gold-fill);
    padding: 0 calc(8px - 1px);
  }
  .tile span {
    display: flex;
    gap: 3px;
  }
  .tile i {
    height: 3px;
    border-radius: min(1px, var(--r-control));
  }
  .tile.more {
    align-items: center;
  }
  .tile.more:not(.selected) {
    background: none;
    color: var(--weak);
  }
  .catalogue {
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    max-height: 220px;
    overflow-y: auto;
    border: 1px solid var(--line);
    border-radius: var(--r-control);
  }
  .catalogue button {
    flex: none;
    justify-content: flex-start;
    gap: 8px;
    border-radius: 0;
  }
</style>
