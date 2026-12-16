<script lang="ts">
  // Picks what's behind the window (Settings › Appearance): nothing, one or several of the built-in
  // shaders (shaders.ts), or a picture or a shader of your own from a file or a link, for every
  // workspace or only the one in use. Only what belongs to the pick shows: the shaders, or the file's
  // rows. This window covers the terminals, so one is shown here, in their colours (SchemePicker,
  // between it and the background's rows) over the background at its strength. Shaders are compiled first: one that doesn't compile isn't kept, and says why.
  import { _, N_ } from "./i18n.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { css, FITS, type Background, type Settings } from "./api";
  import { alphas, backgroundOf, LAID, shadersIn, toggled } from "./backdrop";
  import Icon from "./Icon.svelte";
  import Levels from "./Levels.svelte";
  import SchemePicker from "./SchemePicker.svelte";
  import { isLight, schemeOf } from "./schemes";
  import { fault, show } from "./shader";
  import { builtIn, NAMES, SHADERS } from "./shaders";
  import { app, backdrop, toast } from "./state.svelte";

  /** Whose background this sets: every workspace's, or the one in use's own (it starts on the one
   *  this window shows). */
  let own = $state(!!app.settings!.workspace_backgrounds[app.store.id]?.kind);
  /** Its id, as the backend takes it ("" for every workspace's). */
  const of = $derived(own ? app.store.id : "");
  /** A workspace with none of its own yet: nothing, at the starting strength. */
  const none = $state<Background>({ kind: "", name: "", show: 0.25, fit: "fill", stamp: 0 });
  const it = (whose: string) => (whose ? (app.settings!.workspace_backgrounds[whose] ?? none) : app.settings!.background);
  const b = $derived(it(of));
  /** The built-in shaders it is now. */
  const on = $derived(shadersIn(b, NAMES));

  /** The background to show here: a workspace with none of its own has every workspace's. */
  const seen = $derived(own && !b.kind ? { of: "", b: app.settings!.background } : { of, b });
  /** How much of it shows, and of the terminal's own ground over it. */
  const clear = $derived(alphas(0, seen.b.kind ? seen.b.show : 0));
  /** The theme the page is in, which App.svelte sets. */
  let dark = $state(true);
  $effect(() => {
    const root = document.documentElement;
    const look = () => (dark = root.dataset.theme !== "light");
    look();
    const watch = new MutationObserver(look);
    watch.observe(root, { attributeFilter: ["data-theme"] });
    return () => watch.disconnect();
  });
  /** The terminals' colours. */
  const scheme = $derived(schemeOf(app.settings!.scheme, [...app.schemes, ...app.settings!.custom_schemes], dark));

  type Kind = "none" | "built-in" | "own";
  /** The kind being looked at, before anything of it is picked. */
  let looking = $state<Kind | null>(null);
  const kind = $derived<Kind>(looking ?? (!b.kind ? "none" : on.length ? "built-in" : "own"));
  const KINDS = $derived<[Kind, string][]>([
    ["none", own ? _("Same as the others") : _("Nothing")],
    ["built-in", _("Built-in shaders")],
    ["own", _("Your own file")],
  ]);

  /** Its picture or shaders, to show here: the window has them already when it's the one it shows. */
  let fetched = $state("");
  const inUse = $derived(backgroundOf(app.settings!, app.store.id).of === seen.of);
  $effect(() => {
    const [whose, { kind, stamp }] = [seen.of, seen.b];
    fetched = "";
    if (kind && !inUse && !builtIn(seen.b).length) invoke<string>("background_get", { workspace: whose }).then((d) => seen.of === whose && seen.b.stamp === stamp && (fetched = d));
  });
  const data = $derived(seen.b.kind ? builtIn(seen.b).join("\0") || (inUse ? backdrop.data : fetched) : "");

  /** How strong it can be. Any other strength, from when it was a slider, shows as the nearest, and
   *  stays until another is picked. */
  const STRENGTHS = [
    [0.1, N_("Faint")],
    [0.25, N_("Low")],
    [0.5, N_("Mid")],
    [0.8, N_("High")],
  ] as const;
  const strength = $derived(STRENGTHS.map(([n]) => n as number).reduce((a, c) => (Math.abs(c - b.show) < Math.abs(a - b.show) ? c : a)));
  let url = $state("");
  let busy = $state(false);
  let error = $state("");
  /** The shader under the pointer, named below: its tile has no room for that. */
  let pointed = $state("");

  /** Sets it, and goes on looking at `then`: null for the kind it is now. */
  async function set(kind: "" | "image" | "shader", name: string, data: string, then: Kind | null = null) {
    error = "";
    if (kind === "shader") {
      const why = await fault(data);
      if (why) return void (error = _("The shader doesn't compile: {why}", { why }));
    }
    try {
      app.settings = await invoke<Settings>("background_set", { workspace: of, kind, name, data });
      [url, looking] = ["", then];
    } catch (e) {
      error = String(e);
    }
  }

  /** Puts the background in use back, as it was: for an Undo once it's been replaced. */
  async function keepsake() {
    const [whose, was] = [of, $state.snapshot(b)];
    const data = await invoke<string>("background_get", { workspace: whose });
    return async () => {
      app.settings = await invoke<Settings>("background_set", { workspace: whose, kind: was.kind, name: was.name, data });
      looking = null;
      Object.assign(it(whose), { show: was.show, fit: was.fit });
    };
  }

  /** Turns to another kind. Nothing is a pick of its own; the others wait for one. */
  async function turnTo(to: Kind) {
    error = "";
    if (to !== "none" || !b.kind) return void (looking = to);
    const back = await keepsake();
    await set("", "", "");
    toast(_("The background is gone."), { label: _("Undo"), run: back });
  }

  /** Adds a built-in shader to the ones shown, or takes it out. One at a time, so two quick clicks
   *  both count. What's kept as the source is the first one's, for a version that knows no others. */
  let turn = Promise.resolve();
  const toggle = (one: string, src: string) =>
    (turn = turn.then(async () => {
      const name = toggled(b, NAMES, one);
      const why = await fault(src);
      if (why && !on.includes(one)) return void (error = _("The shader doesn't compile: {why}", { why }));
      const back = b.kind && !on.length ? await keepsake() : null;
      const first = SHADERS.find(([n]) => name.startsWith(n));
      await (first ? set("shader", name, first[1], "built-in") : set("", "", "", "built-in"));
      if (back) toast(_("Your own background is gone."), { label: _("Undo"), run: back });
    }));

  /** The system's own file dialog (src/support.rs): the page's picker left shader files greyed
   *  out on some desktops. */
  async function pickFile() {
    [busy, error] = [true, ""];
    try {
      const got = await invoke<["image" | "shader", string, string] | null>("pick_background");
      if (got) await set(got[0], got[1], got[2]);
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }

  async function link() {
    [busy, error] = [true, ""];
    try {
      const [kind, data] = await invoke<["image" | "shader", string]>("fetch_background", { url });
      await set(kind, url.trim(), data);
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
</script>

<!-- A terminal as it will look: the scheme's colours, let through as Terminal.svelte does. -->
<div class="stage">
  {#if seen.b.kind === "image"}
    <div class="picture" style:opacity={clear.picture} style:background="url('{data}') {LAID[seen.b.fit]}"></div>
  {:else if seen.b.kind && data}
    {#key data}<canvas class="picture" style:opacity={clear.picture} {@attach (el) => show(el, data.split("\0"))}></canvas>{/key}
  {/if}
  <pre aria-hidden="true" style:color={css(scheme.fg)} style:background={css(scheme.bg, isLight(scheme.bg) === dark ? Math.max(clear.chrome, 0.9) : clear.chrome)}><b style:color={css(scheme.ansi[4])}>~/app</b> <b style:color={css(scheme.ansi[2])}>$</b> ls
<b style:color={css(scheme.ansi[4])}>src</b>  <b style:color={css(scheme.ansi[2])}>run.sh</b>  <b style:color={css(scheme.ansi[1])}>old.tar.gz</b>  notes.txt
<b style:color={css(scheme.ansi[4])}>~/app</b> <b style:color={css(scheme.ansi[2])}>$</b> git status -s
<b style:color={css(scheme.ansi[2])}>M </b> src/main.rs
<b style:color={css(scheme.ansi[1])}>??</b> notes.txt
<b style:color={css(scheme.ansi[4])}>~/app</b> <b style:color={css(scheme.ansi[2])}>$</b> tail -f app.log
<b style:color={css(scheme.ansi[6])}>14:02:10</b> <b style:color={css(scheme.ansi[2])}>INFO</b>  listening on :8080
<b style:color={css(scheme.ansi[6])}>14:02:11</b> <b style:color={css(scheme.ansi[3])}>WARN</b>  slow query, <b style:color={css(scheme.ansi[5])}>812 ms</b>
<b style:color={css(scheme.ansi[6])}>14:02:12</b> <b style:color={css(scheme.ansi[1])}>ERROR</b> disk full <i style:background={css(scheme.cursor)}></i></pre>
  {#if b.kind}
    <div class="strength"><span>{_("Visibility")}</span><Levels label={_("Visibility")} levels={STRENGTHS} value={strength} onpick={(to) => (b.show = to)} /></div>
  {/if}
</div>
<SchemePicker now={scheme} />
<div class="head">
  <h3>{_("Background")}</h3>
  <div class="seg" role="group" aria-label={_("Background")}>
    {#each KINDS as [id, name] (id)}<button class:selected={kind === id} aria-pressed={kind === id} disabled={busy} onclick={() => turnTo(id)}>{name}</button>{/each}
  </div>
  {#if kind === "built-in"}
    {@const names = on.map((n) => _(n)).join(" + ")}
    <span class="name" title={names}>{#if pointed}{_(pointed)}{:else if names}<strong>{names}</strong>{:else}<span class="weak">{_("Pick one or more")}</span>{/if}</span>
  {/if}
  {#if own || app.workspaceList.length > 1}
    <div class="seg end" role="group" aria-label={_("Show it in")}>
      <button class:selected={!own} aria-pressed={!own} onclick={() => ([own, looking] = [false, null])}>{_("Every workspace")}</button>
      <button class:selected={own} aria-pressed={own} onclick={() => ([own, looking] = [true, null])} title={_("Only {name} shows it, instead of every workspace's", { name: app.workspace || _("Default") })}>{_("This workspace")}</button>
    </div>
  {/if}
</div>
{#if kind === "built-in"}
  <div class="strip" role="group" aria-label={_("Built-in shaders")}>
    {#each SHADERS as [name, src] (name)}
      <button class:selected={on.includes(name)} aria-pressed={on.includes(name)} aria-label={_(name)} title={_(name)} disabled={busy} onclick={() => toggle(name, src)} onpointerenter={() => (pointed = name)} onpointerleave={() => (pointed = "")} onfocus={() => (pointed = name)} onblur={() => (pointed = "")}>
        <canvas {@attach (el) => show(el, [src], () => pointed === name)}></canvas>
      </button>
    {/each}
  </div>
{:else if kind === "own"}
  <p class="weak">{_("A picture (PNG, JPEG, GIF, WebP or SVG) or an animated GLSL shader, such as one from Shadertoy.")}</p>
  <div class="row">
    <button disabled={busy} onclick={pickFile}><Icon name="upload" />{_("Choose a file…")}</button>
    <span class="weak">{_("or")}</span>
    <input class="grow" bind:value={url} placeholder={_("https://… link to a picture or a shader file")} aria-label={_("Link to a picture or a shader file")} onkeydown={(e) => e.key === "Enter" && url.trim() && link()} />
    <button disabled={!url.trim() || busy} onclick={link}>{#if busy}<Icon name="loader-alt" spin />{/if}{_("Use link")}</button>
  </div>
{:else if own}
  <p class="weak">{_("This workspace shows the background every workspace has. Pick another kind to give it its own.")}</p>
{/if}
{#if error}<pre class="error">{error}</pre>{/if}
{#if kind === "own" && b.kind && !on.length}
  <div class="now">
    <span class="name" title={b.name}><strong>{b.name}</strong><span class="weak">{b.kind === "image" ? _("Picture") : _("Shader")}</span></span>
    {#if b.kind === "image"}
      <div class="seg" role="group" aria-label={_("Fit")}>
        {#each FITS as [id, name] (id)}<button class:selected={b.fit === id} aria-pressed={b.fit === id} onclick={() => (b.fit = id)}>{_(name)}</button>{/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  p {
    margin: 0;
    max-width: 70ch;
  }
  .head,
  .now {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 21px;
  }
  .head {
    margin-top: 5px;
  }
  h3 {
    margin: 0;
  }
  .end {
    margin-inline-start: auto;
  }
  /* the window's background as it is behind text: its middle, at its strength */
  .stage {
    position: relative;
    flex: none;
    height: var(--stage);
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
    background: rgb(var(--panel-rgb));
  }
  /* It stays while what's under it scrolls, where that leaves room for both. The ring isn't a shadow:
     it hides what scrolls by in the gap around it. */
  @media (min-height: 610px) {
    .stage {
      position: sticky;
      top: calc(8px - 13px); /* 8px under the bar: it counts from inside the page's padding */
      z-index: 1;
      box-shadow: 0 0 0 8px rgb(var(--panel-rgb));
    }
  }
  .picture {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
  .stage pre {
    position: absolute;
    inset: 0;
    margin: 0;
    padding: 8px 13px;
    line-height: var(--phi);
  }
  /* on the picture it's for, across from the text (a terminal's starts on the left in
     every language), with ground of its own to be read on */
  .strength {
    position: absolute;
    inset: auto 8px 8px auto;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 8px;
    border: 1px solid var(--line);
    border-radius: var(--r-control);
    background: rgb(var(--panel-rgb));
  }
  .stage b {
    font-weight: 400;
  }
  .stage i {
    display: inline-block;
    width: 8px;
    height: 13px;
    vertical-align: -2px;
  }
  /* the built-in shaders, all in one row where there's room: still, but for the one pointed at, which
     is named above them too */
  .strip {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(47px, 1fr));
    gap: var(--gap);
  }
  .strip button {
    --pad: 2px;
    display: block;
    padding: var(--pad);
  }
  .strip canvas {
    display: block;
    width: 100%;
    aspect-ratio: 1;
    border-radius: calc(var(--r-control) - var(--pad));
  }
  .name {
    flex: 1 1 89px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name strong {
    font-weight: 600;
    margin-inline-end: 8px;
  }
  pre.error {
    margin: 0;
    max-height: 144px;
    overflow: auto;
    white-space: pre-wrap;
    font-size: var(--t-s);
    user-select: text;
  }
</style>
