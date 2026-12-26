<script lang="ts">
  // Colour and icon for a session or folder, as rows of a `.form` grid. The icon is a built-in
  // one, an image file, or an image from a link; images are kept inside the session (as a
  // `data:` URL) so they show offline. Photos are shrunk to icon size; GIFs and SVGs stay as they are.
  // Images are also kept in the settings, under Custom, to pick again and rename.
  import { _ } from "./i18n.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { AMBER, COLORS, ICON_NAMES, ICONS } from "./api";
  import Icon from "./Icon.svelte";
  import { shrinkIcon } from "./images";
  import SessionIcon from "./SessionIcon.svelte";
  import { app } from "./state.svelte";

  /** `site`: a website session's address, offering its icon. `still`: a built-in icon stays still on hover.
   *  `iconColor`: the icons' own colour when the picked one goes elsewhere (a session's name and
   *  tab line: its icon keeps its kind's colour); `label` names the colour row then. */
  let {
    color = $bindable(),
    icon = $bindable(),
    still = $bindable(false),
    fallbackIcon,
    fallbackColor,
    iconColor = "",
    label = _("Colour"),
    site = "",
  }: { color: string; icon: string; still?: boolean; fallbackIcon: string; fallbackColor: string; iconColor?: string; label?: string; site?: string } = $props();
  // the colour it has without one of its own: its folder's, else the text's (a fresh session has neither)
  const autoColor = $derived(fallbackColor || "var(--fg)");

  let url = $state("");
  let busy = $state(false);
  let error = $state("");
  let file: HTMLInputElement;

  const MAX = 512 * 1024;
  const saved = $derived(app.settings?.custom_icons ?? []);
  /** The picked icon, when it's a saved one. */
  const mine = $derived(saved.find((c) => c.data === icon));
  const keep = (name: string) => app.settings?.custom_icons.push({ name, data: icon });
  const forget = () => app.settings && (app.settings.custom_icons = saved.filter((c) => c.data !== icon));
  /** A link's file name without its extension, else its host. */
  function linkName(u: string) {
    try {
      const l = new URL(u);
      return decodeURIComponent(l.pathname.split("/").pop() ?? "").replace(/\.\w+$/, "") || l.hostname;
    } catch {
      return u;
    }
  }

  /** `name`: what to keep it under in Custom; null for a site's icon, which isn't kept. */
  async function set(get: () => Promise<string>, name: string | null) {
    [busy, error] = [true, ""];
    try {
      icon = await shrinkIcon(await get());
      if (!mine && name !== null) keep(name);
      url = "";
    } catch (e) {
      error = String(e).replace(/^Error: /, "");
    }
    busy = false;
  }

  function pick(f: File | undefined) {
    if (!f) return;
    if (f.size > MAX) return void (error = _("Pick an image under 512 KB."));
    set(
      () =>
        new Promise((ok, fail) => {
          const r = new FileReader();
          r.onload = () => (String(r.result).startsWith("data:image/") ? ok(String(r.result)) : fail(_("That file isn't an image.")));
          r.onerror = () => fail(_("Could not read the file."));
          r.readAsDataURL(f);
        }),
      f.name.replace(/\.\w+$/, ""),
    );
  }
</script>

<span>{label}</span>
<div class="row wrap swatches">
  <button class="swatch auto" class:selected={!color} title={_("Default")} aria-label={_("Default colour")} onclick={() => (color = "")} style:--c={autoColor}></button>
  {#each COLORS as c (c)}
    <button class="swatch" class:selected={color === c} title={c} aria-label={_("Colour {c}", { c })} style:--c={c} onclick={() => (color = c)}></button>
  {/each}
  <label class="swatch custom" class:selected={color && !COLORS.includes(color)} title={_("Any colour")} style:--c={color || autoColor}>
    <input type="color" value={color || AMBER} oninput={(e) => (color = (e.target as HTMLInputElement).value)} />
  </label>
</div>

<span>{_("Icon")}</span>
<div class="col">
  <div class="row wrap icons">
    <button class="flat icon-only" class:selected={!icon} aria-pressed={!icon} title={_("Default")} onclick={() => (icon = "")}><SessionIcon icon={fallbackIcon} color={iconColor || color || autoColor} {still} /></button>
    {#each ICONS.filter((i) => i !== fallbackIcon) as i (i)}
      {@const name = _(ICON_NAMES[ICONS.indexOf(i)])}
      <button class="flat icon-only" class:selected={icon === i} aria-pressed={icon === i} aria-label={name} title={name} onclick={() => (icon = i)}><SessionIcon icon={i} color={iconColor || color || autoColor} {still} /></button>
    {/each}
  </div>
  {#if !icon.startsWith("data:")}
    <div class="seg motion" role="group" aria-label={_("Icon motion")}>
      <button class:selected={!still} aria-pressed={!still} onclick={() => (still = false)} title={_("The icon moves while the pointer is over it")}>{_("Animated")}</button>
      <button class:selected={still} aria-pressed={still} onclick={() => (still = true)} title={_("The icon never moves")}>{_("Static")}</button>
    </div>
  {/if}
  {#if saved.length || icon.startsWith("data:")}
    <span class="weak">{_("Custom")}</span>
    <div class="row wrap icons">
      {#each saved as c (c.data)}
        <button class="flat icon-only" class:selected={icon === c.data} aria-pressed={icon === c.data} title={c.name} onclick={() => (icon = c.data)}><SessionIcon icon={c.data} /></button>
      {/each}
      {#if icon.startsWith("data:") && !mine}
        <button class="flat icon-only selected" title={_("Keep under Custom")} onclick={() => keep(_("Your image"))}><SessionIcon {icon} /></button>
      {/if}
    </div>
  {/if}
  {#if mine}
    <div class="row">
      <input class="grow" bind:value={mine.name} placeholder={_("Name")} aria-label={_("Icon name")} />
      <button onclick={forget} title={_("Remove it from Custom; sessions using it keep it")}><Icon name="trash" />{_("Remove")}</button>
    </div>
  {/if}
  <div class="row wrap">
    {#if site}
      <button disabled={busy} title={_("Download the icon the website shows in browser tabs")} onclick={() => set(() => invoke<string>("fetch_favicon", { url: site }), null)}>
        <Icon name="globe" />{_("Website icon")}
      </button>
    {/if}
    <input
      class="grow link"
      bind:value={url}
      placeholder={_("https://… link to a PNG, GIF or SVG")}
      onkeydown={(e) => e.key === "Enter" && url && set(() => invoke<string>("fetch_icon", { url }), linkName(url))}
    />
    <button disabled={!url || busy} onclick={() => set(() => invoke<string>("fetch_icon", { url }), linkName(url))}>{#if busy}<Icon name="loader-alt" spin />{/if}{_("Use link")}</button>
    <button onclick={() => file.click()}><Icon name="upload" />{_("Image…")}</button>
    <input bind:this={file} type="file" accept="image/png,image/gif,image/svg+xml,image/jpeg,image/webp,image/x-icon" hidden onchange={(e) => pick((e.target as HTMLInputElement).files?.[0])} />
  </div>
  {#if error}<span class="error">{error}</span>{/if}
</div>

<style>
  .col {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .swatches {
    gap: var(--gap);
  }
  .swatch {
    width: var(--row);
    height: var(--row);
    cursor: pointer;
  }
  .swatch.custom {
    display: inline-block;
    background: conic-gradient(
      var(--k-agent),
      var(--k-telnet),
      var(--k-serial),
      var(--k-shell),
      var(--k-ssh),
      var(--k-rdp),
      var(--k-browser),
      var(--k-agent)
    ); /* the kind hues of the theme in use */;
    position: relative;
    overflow: hidden;
  }
  .swatch.custom input {
    position: absolute;
    inset: 0;
    opacity: 0;
    cursor: pointer;
  }
  /* side by side: the 42 make three rows of fourteen in the session editor */
  .icons {
    gap: 0;
  }
  /* an icon keeps its own colour, so on dark nothing else would say which is picked */
  .icons .selected {
    background: var(--picked);
    border-color: var(--picked-line);
  }
  /* under the icons it is about, from the same edge */
  .motion {
    align-self: start;
  }
  .link {
    min-width: 144px;
  }
  .icons button {
    min-height: var(--control);
    padding: 5px;
    border: 1px solid transparent;
  }
</style>
