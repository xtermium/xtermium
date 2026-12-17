<script lang="ts">
  import { _ } from "./i18n.svelte";
  import { onDestroy } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { GITHUB, HOMEPAGE, human, openUrl, type Update } from "./api";
  import Logo from "./Logo.svelte";
  import Icon from "./Icon.svelte";
  import { app, copyText } from "./state.svelte";
  // Settings › About: the version, build and kind of build, and the latest release on GitHub.

  // A nightly build (main as it stood that night) also names its commit, and is checked against
  // the latest nightly instead (src/support.rs).
  type About = { version: string; build: number; kind: "debug" | "nightly" | "beta" | "release"; commit: string };
  const KINDS = { debug: _("debug build"), nightly: _("nightly"), beta: _("beta"), release: _("release") };
  let about = $state<About | null>(null);
  invoke<About>("about").then((a) => (about = a));

  let update = $state<{ busy: boolean; latest: Update | null; error: string }>({ busy: false, latest: null, error: "" });
  async function check() {
    Object.assign(update, { busy: true, error: "" });
    try {
      update.latest = await invoke<Update>("update_check");
    } catch (e) {
      update.error = String(e);
    }
    update.busy = false;
  }

  // xtermium updating itself (src/updater.rs): downloaded first, then put in place on your word.
  let own = $state<{ stage: "" | "loading" | "ready" | "installing"; done: number; total: number; error: string }>({ stage: "", done: 0, total: 0, error: "" });
  const heard = listen<{ done: number; total: number }>("update-progress", ({ payload }) => Object.assign(own, payload));
  onDestroy(() => void heard.then((f) => f()));
  async function download() {
    Object.assign(own, { stage: "loading", done: 0, total: 0, error: "" });
    await invoke("update_download").then(() => (own.stage = "ready")).catch((e) => Object.assign(own, { stage: "", error: String(e) }));
  }
  async function install() {
    Object.assign(own, { stage: "installing", error: "" });
    await invoke("update_install").catch((e) => Object.assign(own, { stage: "", error: String(e) }));
  }

  // The licences of the code xtermium is built from, in the system's viewer for text.
  let noticesError = $state("");
  function notices() {
    noticesError = "";
    invoke("open_notices").catch((e) => (noticesError = String(e)));
  }
</script>

<div class="about">
  <div class="logo"><Logo /></div>
  <div class="version">
    {_("version {version}", { version: app.version })}
    {#if about}<span class="weak">{about.build ? _("build {build}", { build: about.build }) : ""} ({KINDS[about.kind]}{about.commit ? ` ${about.commit}` : ""})</span>{/if}
  </div>
  <em>{_("co-created with Claude by Sotirios Roussis")}</em>
  <div class="weak">{_("Logo, logo animations, colours and design system by")} <button class="link" onclick={() => openUrl("https://github.com/dehawk202")}>dehawk</button></div>
  <div class="row">
    <button onclick={() => openUrl(HOMEPAGE)}><Icon name="world" />xtermium.com</button>
    <button onclick={() => openUrl(GITHUB)}><Icon name="github" />GitHub</button>
  </div>

  <div class="update">
    {#if update.latest?.newer}
      {@const u = update.latest}
      <strong>{_("xtermium {version} is out.", { version: u.version })}</strong>
      {#if u.keeper.by === "manager"}
        {@const k = u.keeper}
        <p class="weak">{_("{name} keeps xtermium up to date here. Update it there:", { name: k.name })}</p>
        <div class="row"><code>{k.command}</code><button onclick={() => copyText(k.command)}><Icon name="copy" />{_("Copy")}</button></div>
        <button class="link quiet" onclick={() => openUrl(u.page)}>{_("What's new")}</button>
      {:else if u.keeper.by === "own"}
        <div class="row">
          {#if own.stage === "ready"}
            <button class="primary" onclick={install}><Icon name="refresh" />{_("Restart to update")}</button>
          {:else}
            <button class="primary" disabled={!!own.stage} onclick={download}><Icon name={own.stage ? "loader-alt" : "download"} spin={!!own.stage} />{own.stage === "installing" ? _("Updating…") : own.stage ? _("Downloading…") : _("Update now")}</button>
          {/if}
          <button class="link quiet" onclick={() => openUrl(u.page)}>{_("What's new")}</button>
        </div>
        {#if own.stage === "loading"}
          <progress aria-label={_("Downloading…")} max={own.total || undefined} value={own.total ? own.done : undefined}></progress>
          <span class="weak">{own.total ? _("{done} of {total}", { done: human(own.done), total: human(own.total) }) : human(own.done)}</span>
        {:else if own.error}
          <span class="row error"><Icon name="x-circle" />{own.error}</span>
          <button class="link" onclick={() => openUrl(u.download ?? u.page)}>{_("Download for this computer")}</button>
        {/if}
        <p class="weak">{_("Only a download signed by xtermium runs. Restarting ends open sessions; what you saved stays.")}</p>
      {:else}
      <div class="row">
        <button class="primary" onclick={() => openUrl(u.download ?? u.page)}><Icon name="download" />{u.download ? _("Download for this computer") : _("Open the release")}</button>
        <button class="link quiet" onclick={() => openUrl(u.page)}>{_("What's new")}</button>
      </div>
      <p class="weak">{_("Updating is up to you: close xtermium, run the new installer, start it again. Your sessions and settings stay as they are.")}</p>
      {/if}
    {:else if update.latest}
      <span class="row"><Icon name="check-circle" color="var(--ok)" />{about?.kind === "nightly" ? _("You have the latest nightly build.") : _("You have the latest release.")}</span>
    {:else if update.error}
      <span class="row error"><Icon name="x-circle" />{update.error}</span>
    {/if}
    <div class="row">
      <button disabled={update.busy} onclick={check}>{#if update.busy}<Icon name="loader-alt" spin />{/if}{_("Check for updates")}</button>
    </div>
    {#if app.settings}
      <label class="check"><input type="checkbox" bind:checked={app.settings.update_notify} />{_("Tell me when a new version is out")}</label>
    {/if}
  </div>

  <strong>{_("Built with")}</strong>
  <div class="weak">Tauri, Svelte, wezterm-term, russh, russh-sftp, IronRDP, portable-pty, serialport.<br />{_("Icons from Boxicons, code and keys set in JetBrains Mono.")}</div>
  <div class="weak">Apache License 2.0 · <button class="link" onclick={notices}>{_("Third-party notices")}</button></div>
  {#if noticesError}<span class="row error"><Icon name="x-circle" />{noticesError}</span>{/if}
</div>

<style>
  .about {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    text-align: center;
  }
  .logo {
    width: 233px;
    margin-block: 8px;
  }
  .version {
    font-size: var(--t-l);
  }
  .version .weak {
    font-size: var(--t);
  }
  /* the release check, a panel of its own */
  .update {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 8px 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
  }
  .update p {
    margin: 0;
    max-width: 55ch;
    text-wrap: balance;
  }
  .update progress {
    width: 100%;
  }
</style>
