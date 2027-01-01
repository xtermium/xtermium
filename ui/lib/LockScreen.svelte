<script lang="ts">
  // The lock screen (src/lock.rs): over everything in this window while xtermium is locked or sealed
  // (src/seal.rs), and over Settings to confirm it's you before the lock changes. Sealed, the password or the
  // recovery passphrase opens it and nothing else does. It keeps itself the page's last
  // `.backdrop`, so terminals, remote desktops and dialogs under it never take a key (Modal.svelte
  // `dialogTakesKeys`) and website views step aside (Web.svelte).
  import { tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { _, N_ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { passkeyAnswer, passkeysWork } from "./passkey";
  import { app, loadLock, lock, toast } from "./state.svelte";

  const shown = $derived(lock.locked || !!lock.confirm);
  let mode = $state<"password" | "pin" | "passphrase">("password");
  let secret = $state("");
  let busy = $state(false);
  let error = $state("");

  $effect(() => {
    if (!shown) return;
    [secret, error, busy] = ["", "", false];
    loadLock().then(() => (mode = lock.info && !lock.info.password && lock.info.pin ? "pin" : "password"));
  });

  const unlock = (proof: object | Promise<object>) => attempt(async () => invoke("lock_unlock", { proof: await proof }));
  async function attempt(open: () => Promise<unknown>) {
    [busy, error] = [true, ""];
    try {
      await open();
      secret = "";
      lock.confirm?.(true);
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
    busy = false;
  }
  async function recover() {
    await invoke("unlock", { passphrase: secret });
    // (src/lock.rs `CHANGES`)
    toast(_("Opened with the recovery passphrase. If you forgot your password, set a new one in Settings › Security within five minutes. After that, xtermium asks for the old one first."), { label: _("OK"), run: () => {} }, true);
  }
  const typed = () => secret && !busy && (mode === "passphrase" ? attempt(recover) : unlock({ with: mode, secret }));
  const pick = (m: typeof mode) => ([mode, secret, error] = [m, "", ""]);
  const NAMES = { password: N_("Password"), pin: N_("PIN"), passphrase: N_("Recovery passphrase") };
  const name = $derived(_(NAMES[mode]));
  /** Said after what assistants can still do: nobody is there to answer them. */
  const unasked = $derived(lock.info?.agents && app.settings?.agent_rule === "ask" ? _("Anything that has to ask you first is refused until you unlock it.") : "");

  /** Stays the last thing in the page: a dialog or menu opened under it can't take the keyboard. */
  function keepLast(el: HTMLElement) {
    const last = () => {
      if (document.body.lastElementChild === el) return;
      const had = document.activeElement;
      document.body.append(el);
      if (had instanceof HTMLElement && el.contains(had)) had.focus();
    };
    last();
    const watch = new MutationObserver(last);
    watch.observe(document.body, { childList: true });
    return () => (watch.disconnect(), el.remove());
  }
</script>

{#if shown}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="backdrop lockscreen" {@attach keepLast} onkeydown={(e) => e.key === "Escape" && lock.confirm?.(false)}>
    <div class="box" role="dialog" aria-modal="true" aria-labelledby="lock-title">
      <Icon name="lock-alt" size={34} color="var(--gold-fill)" />
      <h2 id="lock-title">{lock.confirm ? _("Confirm it's you") : lock.sealed ? _("xtermium is sealed") : _("xtermium is locked")}</h2>
      {#if !lock.info}
        <Icon name="loader-alt" spin />
      {:else}
        {@const i = lock.info}
        <!-- Locking with Seal on is sealing, also in the moment before it's done. -->
        {@const strict = lock.sealed || (i.seal && !lock.confirm)}
        {#if i.password || i.pin}
          {#if i.password && i.pin && !strict}
            <div class="row" role="group" aria-label={_("Unlock with")}>
              <button class="flat" class:on={mode === "password"} onclick={() => pick("password")}>{_("Password")}</button>
              <button class="flat" class:on={mode === "pin"} onclick={() => pick("pin")}>{_("PIN")}</button>
            </div>
          {/if}
          <div class="row field">
            {#key mode}
              <input
                class="grow"
                type="password"
                inputmode={mode === "pin" ? "numeric" : "text"}
                bind:value={secret}
                placeholder={name}
                aria-label={name}
                autocomplete="off"
                {@attach (el) => void tick().then(() => el.focus()) /* once this is the page's last: until then a dialog under it takes the keyboard back */}
                onkeydown={(e) => e.key === "Enter" && typed()}
              />
            {/key}
            <button class="primary" disabled={!secret || busy} onclick={typed}>{#if busy}<Icon name="loader-alt" spin />{/if}{lock.confirm ? _("Confirm") : _("Unlock")}</button>
          </div>
        {/if}
        {#if !strict && ((i.passkey && passkeysWork()) || (i.biometrics && i.hello))}
          <div class="row">
            {#if i.passkey && passkeysWork()}
              <button disabled={busy} onclick={() => unlock(passkeyAnswer(i.passkey!))}><Icon name="key" />{_("Use your passkey")}</button>
            {/if}
            {#if i.biometrics && i.hello}
              <button disabled={busy} onclick={() => unlock({ with: "biometrics" })}><Icon name="identity" />{_("Windows Hello")}</button>
            {/if}
          </div>
        {/if}
      {/if}
      {#if error}<p class="error">{error}</p>{/if}
      {#if lock.confirm}
        <button class="flat" onclick={() => lock.confirm?.(false)}>{_("Cancel")}</button>
      {:else if lock.sealed}
        {@const fresh = !!lock.info?.at_start}
        <p class="weak">
          {#if mode === "passphrase"}
            {_("The recovery passphrase opens your data too. You can then set a new password in Settings › Security.")}
          {:else if fresh}
            {_("Your data opens with your password.")}
          {:else}
            {_("Your sessions keep running.")} {_("Your data opens with your password.")}
            {#if app.settings?.automation}
              {lock.info?.agents ? _("AI assistants can still use the tabs that are open.") : _("The MCP server and the command line are locked too.")} {unasked}
            {/if}
          {/if}
        </p>
        {#if lock.info?.recovery}
          <button class="link quiet" disabled={busy} onclick={() => pick(mode === "passphrase" ? "password" : "passphrase")}>{mode === "passphrase" ? _("Use your password instead") : _("Use the recovery passphrase instead")}</button>
        {/if}
        {#if mode === "passphrase" || !lock.info?.recovery}
          <details>
            <summary class="weak">{_("I have neither")}</summary>
            <p>{_("You can start over with an empty xtermium. Your sessions and settings stay on this computer in files that end in .unreadable, and nothing opens those without your password or passphrase.")}</p>
            <!-- Only before it was ever open: later there are sessions running behind this screen. -->
            {#if fresh}
              <button disabled={busy} onclick={() => attempt(() => invoke("start_over"))}><Icon name="trash" />{_("Start over")}</button>
            {:else}
              <p>{_("Quit xtermium and start it again: then you can start over here. That ends the sessions that are running.")}</p>
            {/if}
          </details>
        {/if}
      {:else}
        <p class="weak">
          {_("Your sessions keep running.")}
          {#if app.settings?.automation}{lock.info?.agents ? _("AI assistants and the command line keep working.") : _("The MCP server and the command line are locked too.")} {unasked}{/if}
        </p>
        {#if lock.info?.trouble}<p class="error">{_("xtermium was locked but couldn't be sealed: {why}", { why: lock.info.trouble })}</p>{/if}
      {/if}
    </div>
  </div>
{/if}

<style>
  /* Over everything but the title bar, dialogs included, and opaque: nothing behind it shows. */
  .lockscreen {
    position: fixed;
    inset: var(--titlebar) 0 0;
    z-index: 10000;
    display: grid;
    place-items: safe center;
    /* a small window scrolls to what it has no room for */
    overflow-y: auto;
    background: rgb(var(--window-rgb));
    animation: fade-in var(--move) var(--ease-out);
  }
  .box {
    width: min(377px, calc(100vw - 2 * 21px));
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 13px;
    text-align: center;
  }
  h2 {
    margin: 0;
    font-size: var(--t-xl);
    font-weight: 600;
  }
  .field {
    align-self: stretch;
  }
  .on {
    color: var(--gold);
  }
  p {
    margin: 0;
  }
  details > :not(summary) {
    margin-block-start: 8px;
  }
</style>
