<script lang="ts">
  // The terminals' colours (Settings › Terminal): the three built-in families, each dark, light or
  // following the theme, then your own, and a tile to add one from terminal.sexy's JSON export (or
  // a Windows Terminal scheme), pasted or by a link. The preview above shows the one picked.
  import { invoke } from "@tauri-apps/api/core";
  import { css, openUrl, type Scheme } from "./api";
  import { _, N_ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { PAIRS, pairOf, parseScheme } from "./schemes";
  import { app, toast } from "./state.svelte";

  const s = $derived(app.settings!);
  const all = $derived([...app.schemes, ...s.custom_schemes]);
  const byName = (name: string) => all.find((c) => c.name === name);
  /** The family picked and how, none while one of your own is. */
  const pick = $derived(pairOf(s.scheme));
  /** Dark, light or the theme's: kept while one of your own is picked, for the next family. */
  let chosen = $state<"dark" | "light" | "auto">("dark");
  const mode = $derived(pick?.mode ?? chosen);
  const MODES = [
    ["dark", N_("Dark")],
    ["light", N_("Light")],
    ["auto", N_("Follows theme")],
  ] as const;
  /** The theme the page is in, for a family that follows it. */
  const dark = () => document.documentElement.dataset.theme !== "light";
  /** The name to store for `family` shown `how`. */
  function nameOf(family: string, how: typeof mode) {
    const [, d, l] = PAIRS.find(([f]) => f === family)!;
    return how === "auto" ? `${family} Auto` : how === "dark" ? d : l;
  }
  /** A family's tile shows the scheme it would be now. */
  const shown = (family: string) => byName(nameOf(family, mode === "auto" ? (dark() ? "dark" : "light") : mode))!;
  function setMode(to: typeof mode) {
    chosen = to;
    if (pick) s.scheme = nameOf(pick.family, to);
  }

  let adding = $state(false);
  let source = $state("");
  let error = $state("");
  let busy = $state(false);
  /** terminal.sexy's "JSON Scheme" export, as the box's example. */
  const EXAMPLE = '{\n  "name": "",\n  "author": "",\n  "color": ["#090300", "#db2d20", … 16 colours],\n  "foreground": "#a5a2a2",\n  "background": "#090300"\n}';

  /** Adds (or replaces, by name) a scheme of your own from JSON or a link to it, and picks it. */
  async function add() {
    [busy, error] = [true, ""];
    try {
      const src = source.trim();
      const [text, name] = src.startsWith("{") ? [src, _("My colours")] : [await invoke<string>("fetch_text", { url: src }), decodeURIComponent(src.split("/").pop()!.replace(/\.json$/i, ""))];
      const sc = parseScheme(text, name);
      if (sc.name === "Auto" || sc.name.endsWith(" Auto") || app.schemes.some((b) => b.name === sc.name)) sc.name += ` (${_("mine")})`;
      s.custom_schemes = [...s.custom_schemes.filter((c) => c.name !== sc.name), sc];
      s.scheme = sc.name;
      [source, adding] = ["", false];
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
    busy = false;
  }
  function remove(sc: Scheme) {
    const was = s.scheme;
    s.custom_schemes = s.custom_schemes.filter((c) => c.name !== sc.name);
    if (was === sc.name) s.scheme = nameOf("xtermium", chosen);
    toast(_("{name} is gone.", { name: sc.name }), {
      label: _("Undo"),
      run: () => {
        s.custom_schemes = [...s.custom_schemes, sc];
        s.scheme = was;
      },
    });
  }

  /** A tile's three lines of "text": which of the scheme's colours, and how long. */
  const LINES = [
    [2, 8, 4, 13],
    [1, 13, 3, 8],
    [6, 5, 5, 13],
  ];
  const mine = $derived(s.custom_schemes.find((c) => c.name === s.scheme));
</script>

{#snippet tile(sc: Scheme, picked: boolean, label: string, pickIt: () => void)}
  <button class="tile" class:picked aria-pressed={picked} aria-label={label} title={label} style:background={css(sc.bg)} onclick={pickIt}>
    {#each LINES as [a, long, b, longer] (a)}<span><i style:background={css(sc.ansi[a])} style:width="{long}px"></i><i style:background={css(sc.ansi[b])} style:width="{longer}px"></i></span>{/each}
  </button>
{/snippet}

<div class="head">
  <h3>{_("Colours")}</h3>
  <div class="seg" role="group" aria-label={_("Dark or light")}>
    {#each MODES as [id, name] (id)}<button class:selected={!mine && mode === id} aria-pressed={!mine && mode === id} onclick={() => setMode(id)}>{_(name)}</button>{/each}
  </div>
  <span class="end">{mine?.name ?? byName(nameOf(pick?.family ?? "xtermium", mode === "auto" ? (dark() ? "dark" : "light") : mode))?.name}</span>
  {#if mine}
    <button class="flat icon-only" title={_("Remove {name}", { name: mine.name })} aria-label={_("Remove {name}", { name: mine.name })} onclick={() => remove(mine)}><Icon name="trash" /></button>
  {/if}
</div>
<div class="tiles" role="group" aria-label={_("Colours")}>
  {#each PAIRS as [family] (family)}
    {@render tile(shown(family), pick?.family === family, family, () => (s.scheme = nameOf(family, mode)))}
  {/each}
  {#each s.custom_schemes as sc (sc.name)}
    {@render tile(sc, s.scheme === sc.name, sc.name, () => (s.scheme = sc.name))}
  {/each}
  <button class="tile more" class:selected={adding} aria-expanded={adding} title={_("Add your own")} aria-label={_("Add your own")} onclick={() => (adding = !adding)}><Icon name="plus" /></button>
</div>
{#if adding}
  <p class="weak">
    {_("Paste a scheme as JSON, or a link to one: terminal.sexy's “JSON Scheme” export, or a Windows Terminal scheme.")}
    <button class="link" onclick={() => openUrl("https://terminal.sexy/")}>terminal.sexy</button>
  </p>
  <textarea class="mono" rows="7" spellcheck="false" {@attach (el) => el.focus()} bind:value={source} aria-label={_("Your scheme")} placeholder={EXAMPLE}></textarea>
  <div class="row">
    <button class="primary" disabled={!source.trim() || busy} onclick={add}>{#if busy}<Icon name="loader-alt" spin />{/if}{_("Add")}</button>
    {#if error}<span class="error">{error}</span>{/if}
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
  .end {
    margin-inline-start: auto;
  }
  .tiles {
    display: grid;
    /* as the background's tiles (BackgroundPicker): one size, never stretched */
    grid-template-columns: repeat(auto-fill, 89px);
    gap: var(--gap);
  }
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
  textarea {
    resize: vertical;
    font-size: var(--t-s);
  }
</style>
