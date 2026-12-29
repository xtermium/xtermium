<script lang="ts">
  // The Terminal Co-op dialog (Ctrl+Shift+G): start a ring, join one, or open the tabs of another
  // computer of yours. In a ring it is where the ring is run: who asks to join, who is in (with the
  // ring drawn over them, CoopRing.svelte), the passcode, the tabs shared and the ring's options; a
  // guest sees whose ring it is, who is in it and what is shared with them. It polls nothing itself:
  // while it is open it asks the backend for a fresh look every 2 seconds and for the traffic every
  // second, and what it draws is the `coop` event's picture, kept in `app.coop` (state.svelte.ts).
  import { invoke } from "@tauri-apps/api/core";
  import { _, N_ } from "./i18n.svelte";
  import { kindIcon, openUrl, OS_NAME, type CoopComputer, type CoopLogRing, type CoopMember, type CoopTraffic } from "./api";
  import { clock, passcode, PASSCODE_LENGTH, rate, type RingFlow } from "./coop";
  import CoopLog from "./CoopLog.svelte";
  import CoopPic from "./CoopPic.svelte";
  import CoopRing from "./CoopRing.svelte";
  import Icon from "./Icon.svelte";
  import { menu } from "./menu";
  import Modal from "./Modal.svelte";
  import SessionIcon from "./SessionIcon.svelte";
  import { openSettings } from "./Settings.svelte";
  import { app, failed, CHECKOUT, coopColor, copyText, loadAccount, standingBy, toast } from "./state.svelte";

  let {
    onclose,
    tabs,
    onshow,
  }: {
    onclose: () => void;
    /** This window's tabs that can be shared. */
    tabs: { id: number; name: string; icon: string; color: string; still?: boolean }[];
    /** Brings a tab shared with you on screen. */
    onshow: (id: number) => void;
  } = $props();
  const s = $derived(app.settings);

  /** The ring you are in. This computer standing by for your other ones is not one: a ring can
   *  still be started or joined, and it steps aside. */
  const ring = $derived(standingBy() ? null : app.coop.ring);
  const signedIn = $derived(!!app.settings?.sync_token);
  /** The server said so, the account says it has no Pro, or starting a ring was refused for want of it. */
  let refused = $state(false);
  const needsPro = $derived(refused || app.sync.needsPro || app.sync.account?.pro.active === false);
  const pending = $derived(ring?.members.filter((m) => m.state === "pending") ?? []);
  // The owner hears of the people turned away too ("kicked"); they are no longer in the ring.
  const inside = $derived(ring?.members.filter((m) => m.state === "approved") ?? []);

  let code = $state("");
  let error = $state("");
  let busy = $state(false);
  let now = $state(Date.now());
  /** Left to the passcode, in seconds. */
  const left = $derived(ring?.passcode_until ? ring.passcode_until - now / 1000 : 0);

  /** Only the owner asks the server who is waiting; a viewer hears of changes from the `coop` event. */
  const owns = $derived(!!ring?.owner);
  const refresh = () => owns && invoke("coop_refresh").catch(() => {});
  /** What each person sends and receives, by their id (the backend says whose it knows). */
  let flows = $state<Record<string, RingFlow>>({});
  /** The counters as read over the last 3 seconds, oldest first. A rate is the growth since the
   *  oldest, so the figures move calmly instead of leaping with every burst. */
  let reads: { at: number; by: Map<string, CoopTraffic> }[] = [];
  async function measure() {
    if (!ring) return void (flows = {});
    const list = await invoke<CoopTraffic[]>("coop_traffic").catch(() => [] as CoopTraffic[]);
    const at = performance.now();
    flows = Object.fromEntries(
      list.map((t) => {
        const old = reads.find((r) => r.by.has(t.id));
        const was = old?.by.get(t.id);
        const secs = old ? (at - old.at) / 1000 : 0;
        return [t.id, { up: was ? rate(t.up, was.up, secs) : 0, down: was ? rate(t.down, was.down, secs) : 0, sent: t.up, received: t.down }];
      }),
    );
    reads = [...reads.filter((r) => at - r.at < 3500), { at, by: new Map(list.map((t) => [t.id, t])) }];
  }
  $effect(() => {
    refresh();
    measure();
    const [look, tick] = [setInterval(refresh, 2000), setInterval(() => ((now = Date.now()), measure()), 1000)];
    return () => (clearInterval(look), clearInterval(tick));
  });
  // Whether the account has Pro is asked afresh each time the dialog opens; a refusal is forgotten once it has it.
  $effect(() => void (signedIn && loadAccount()));
  $effect(() => void (app.sync.account?.pro.active && (refused = false)));

  /** Runs one of the backend's commands, then looks again at once; its refusal is shown in words.
   *  True when it went through. */
  async function act(command: string, args?: Record<string, unknown>) {
    // A second press while one is going does nothing. Buttons say so with aria-disabled: a disabled
    // one would drop the keyboard. Ticking tabs one after another is never held back.
    if (busy && command !== "coop_share") return false;
    [busy, error] = [true, ""];
    try {
      await invoke(command, args);
      refresh();
      return true;
    } catch (e) {
      error = String(e);
      // The server's answer to a ring without Pro names it ("needs xtermium Pro"): show the link instead.
      if (command === "coop_create" && /\bPro\b/.test(error)) refused = true;
      return false;
    } finally {
      busy = false;
    }
  }

  /** The backend answers at once; the ring then waits ("pending") until the owner says yes. */
  async function join() {
    const typed = passcode(code);
    if (typed.length === PASSCODE_LENGTH && !busy && (await act("coop_join", { passcode: typed }))) code = "";
  }

  /** Whose ring it is, for someone who joined it. */
  const owner = $derived(ring?.members.find((m) => m.owner)?.name);
  /** The owner let you in to watch only. */
  const watching = $derived(!!ring?.members.find((m) => m.you)?.view_only);
  /** The ring's people as it is drawn: someone watching says so after their name. */
  const drawn = $derived(inside.map((m) => (m.view_only && !m.you ? { ...m, name: _("{name} (watching)", { name: m.name }) } : m)));

  /** Your other computers that can be reached now (Settings › Account and sync turns it on there),
   *  asked for while the dialog shows no ring. */
  let computers = $state<CoopComputer[]>([]);
  const look = () =>
    invoke<CoopComputer[]>("reach_devices")
      .then((list) => (computers = list))
      .catch(() => {});
  $effect(() => {
    if (ring || !signedIn || needsPro) return void (computers = []);
    look();
    const again = setInterval(look, 5000);
    return () => clearInterval(again);
  });
  /** The computer being paired with, and the code typed so far (the one it shows in its Settings). */
  let pairing = $state<{ id: string; name: string; code: string } | null>(null);
  async function pair() {
    const p = pairing;
    if (!p || busy || passcode(p.code).length !== PASSCODE_LENGTH) return;
    if (!(await act("reach_pair", { id: p.id, code: passcode(p.code) }))) return;
    pairing = null;
    toast(_("Paired with {name}.", { name: p.name }));
    look();
  }
  /** The paired computer about to be forgotten: asked first, since pairing again takes someone sitting at it. */
  let forgetting = $state<string | null>(null);
  async function forget(c: CoopComputer) {
    if (!(await act("reach_forget", { id: c.id }))) return;
    forgetting = null;
    // Shown at once: with the server away, asking for the list again changes nothing.
    computers = computers.filter((x) => x.on || x.id !== c.id).map((x) => (x.id === c.id ? { ...x, paired: false } : x));
    look();
  }
  /** Whether this computer holds a log of an earlier ring, to offer it before there is one. */
  let logs = $state(false);
  let logOpen = $state(false);
  $effect(() => {
    if (ring || logOpen) return;
    invoke<CoopLogRing[]>("coop_log").then((list) => (logs = list.length > 0), () => {});
  });

  /** The invitation is folded away once someone is in, unless it was opened or closed by hand. */
  let invite = $state<boolean | null>(null);
  const inviting = $derived(invite ?? inside.length < 2);

  /** The person whose menu is open, and where. */
  let picked = $state<{ m: CoopMember; x: number; y: number } | null>(null);
  function more(e: MouseEvent, m: CoopMember) {
    e.stopPropagation();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    picked = { m, x: r.left, y: r.bottom };
  }
  /** Things in a row, with the language's own comma. */
  const list = (all: string[]) => all.join(_(", "));
  /** How the connection to someone goes; "" when nothing is known. */
  function link(m: CoopMember) {
    if (m.online === false) return _("not connected");
    if (!m.route) return "";
    const way = m.route === "relay" ? _("through the relay") : _("direct");
    return m.ms === undefined ? way : list([way, m.ms < 1 ? "<1 ms" : _("{n} ms", { n: m.ms })]);
  }
  const tabName = (id: number) => tabs.find((t) => t.id === id)?.name ?? _("a tab");
  const nameOf = (id: string) => inside.find((m) => m.id === id)?.name ?? _("Someone");
  const typingIn = (user: string) => app.coop.typing.filter((t) => t.user_id === user).map((t) => tabName(t.tab));
  async function may(m: CoopMember, select: HTMLSelectElement) {
    const watch = select.value === "watch";
    // A refusal leaves them as they were: so does the choice.
    if (!(await act("coop_view_only", { user: m.id, on: watch }))) select.value = m.view_only ? "watch" : "type";
  }
  const unshared = $derived(tabs.filter((t) => !app.coop.shared.includes(t.id)));
  const elsewhere = $derived(app.coop.shared.filter((id) => !tabs.some((t) => t.id === id)).length);
  async function shareAll() {
    if (busy) return;
    for (const t of unshared) if (!(await act("coop_share", { tab: t.id, on: true }))) break;
  }
  const AWAY = () => _("A ring you started ends automatically once you haven't moved the mouse or pressed a key for this long, so a forgotten ring doesn't stay open.") + " " + _("A ring lasts a week at most.");
  const QUALITY = () => _("How the websites and BMC consoles you share look to the others: Low sends 2 pictures a second for slow links, Average 4, High 8 in full detail.");

  /** The person being given another name, and the name typed so far. */
  let renaming = $state<{ id: string; was: string; name: string } | null>(null);
  const keep = () => ([renaming, error] = [null, ""]);
  async function rename() {
    const r = renaming;
    const name = r?.name.trim();
    if (!r || !name || busy) return;
    if (name === r.was || (await act("coop_rename", { user: r.id, name }))) renaming = null;
  }
</script>

<!-- A click anywhere closes a person's menu. -->
<svelte:window onclick={() => (picked = null)} />

{#snippet pic(m: CoopMember)}
  <CoopPic name={m.name} image={m.image} color={coopColor(m.id)} />
{/snippet}

{#snippet renameFoot()}
  <button onclick={keep}>{_("Cancel")}</button>
  <button class="primary" disabled={!renaming?.name.trim()} aria-disabled={busy} onclick={rename}>{_("Rename")}</button>
{/snippet}

{#snippet foot()}
  {#if ring?.owner}
    <button class="danger" aria-disabled={busy} onclick={() => act("coop_end")}><Icon name="x-circle" />{_("End the ring")}</button>
    <span class="grow"></span>
    <button onclick={() => (logOpen = true)}><Icon name="history" />{_("Log")}</button>
  {:else if ring?.reach}
    <button aria-disabled={busy} onclick={() => act("coop_leave")}><Icon name="log-out" />{_("Disconnect")}</button>
  {:else if ring?.state === "joined"}
    <button aria-disabled={busy} onclick={() => act("coop_leave")}><Icon name="log-out" />{_("Leave the ring")}</button>
  {:else}
    <button aria-disabled={busy} onclick={() => act("coop_leave")}>{_("Cancel")}</button>
  {/if}
{/snippet}

<Modal title={_("Terminal Co-op")} width={377} top {onclose} foot={ring ? foot : undefined}>
  {#if !ring}
    <p class="weak">{_("Share tabs with up to eight more people. What you share goes straight between your computers, end-to-end encrypted.")}</p>
    {#if !signedIn}
      <p>
        {_("Terminal Co-op needs an account.")}
        <button class="link" onclick={() => (app.signIn = true)}>{_("Sign in")}</button>
      </p>
    {:else if needsPro}
      <p>
        {_("Terminal Co-op needs xtermium Pro.")}
        <button class="link" onclick={() => openUrl(CHECKOUT).catch(failed)}>{_("Get Pro")}</button>
      </p>
    {/if}
    <div class="row start">
      <button class="primary" disabled={!signedIn || needsPro} aria-disabled={busy} onclick={() => act("coop_create")}>
        {#if busy}<Icon name="loader-alt" spin />{/if}{_("Start a ring")}
      </button>
      {#if logs}<button class="flat" onclick={() => (logOpen = true)}><Icon name="history" />{_("Ring log")}</button>{/if}
    </div>
    <p class="weak small">{_("You get a passcode. The people you give it to ask to join, and you say yes.")}</p>
    <h3 class="section">{_("Join a ring")}</h3>
    <p class="weak">{_("Type the passcode from the person who started it: 8 letters and numbers.")}</p>
    <div class="row">
      <input
        class="grow code"
        value={code}
        placeholder={_("Passcode")}
        autocomplete="off"
        autocapitalize="characters"
        spellcheck="false"
        aria-label={_("Passcode")}
        oninput={(e) => (code = e.currentTarget.value = passcode(e.currentTarget.value))}
        onkeydown={(e) => e.key === "Enter" && join()}
      />
      <button disabled={!signedIn || passcode(code).length !== PASSCODE_LENGTH} aria-disabled={busy} onclick={join}>{_("Join")}</button>
    </div>
    <p class="weak small">{_("They may keep a log of who joined, what was shared and when people typed, not what they typed.")}</p>
    <h3 class="section">{_("Your computers")}</h3>
    {#each computers as c (c.id)}
      <div class="row person">
        <Icon name="desktop" />
        <span class="grow who">
          <span dir="auto" class="name" title={c.name}>{c.name}</span>
          <span class="name fact">{OS_NAME[c.os] ?? c.os}</span>
        </span>
        {#if c.paired}
          {#if c.on}
            <button aria-disabled={busy} onclick={() => act("reach_open", { id: c.id })}>{_("Open its tabs")}</button>
          {:else}
            <span class="weak" title={_("Its xtermium is closed, locked or offline, or it no longer lets your computers reach it.")}>{_("Can't be reached now")}</span>
          {/if}
          <button class="flat icon-only" aria-disabled={busy} title={_("Forget")} aria-label={_("Forget {name}", { name: c.name })} onclick={() => ([error, pairing, forgetting] = ["", null, c.id])}><Icon name="trash" /></button>
        {:else}
          <button aria-disabled={busy} onclick={() => ([error, forgetting, pairing] = ["", null, { id: c.id, name: c.name, code: "" }])}>{_("Pair…")}</button>
        {/if}
      </div>
      {#if forgetting === c.id}
        <p class="weak">{_("Forget {name}? This computer can't open its tabs any more, and pairing again takes a new code from it.", { name: c.name })}</p>
        <div class="row">
          <span class="grow"></span>
          <button {@attach (el) => el.focus()} onclick={() => (forgetting = null)}>{_("Cancel")}</button>
          <button class="danger" aria-disabled={busy} onclick={() => forget(c)}>{_("Forget")}</button>
        </div>
      {/if}
      {#if pairing?.id === c.id}
        <!-- Once per computer: the code shows there, in its Settings, to whoever sits at it. -->
        <p class="weak">{_("On {name}, open Settings › Account and sync › Your computers › Pair a computer, and type the code it shows.", { name: c.name })}</p>
        <div class="row">
          <input
            class="grow code"
            value={pairing.code}
            placeholder={_("8 letters and numbers")}
            autocomplete="off"
            autocapitalize="characters"
            spellcheck="false"
            aria-label={_("Pairing code")}
            {@attach (el) => el.focus()}
            oninput={(e) => pairing && (pairing.code = e.currentTarget.value = passcode(e.currentTarget.value))}
            onkeydown={(e) => e.key === "Enter" && pair()}
          />
          <button class="flat" onclick={() => (pairing = null)}>{_("Cancel")}</button>
          <button class="primary" disabled={passcode(pairing.code).length !== PASSCODE_LENGTH} aria-disabled={busy} onclick={pair}>
            {#if busy}<Icon name="loader-alt" spin />{/if}{_("Pair")}
          </button>
        </div>
      {/if}
    {:else}
      <p class="weak">
        {_("None of your other computers can be reached right now. On the computer you want to reach, turn it on in")}
        <button class="link" onclick={() => (onclose(), openSettings("sync"))}>{_("Settings › Account and sync")}</button>
      </p>
    {/each}
  {:else if ring.reach}
    <p>{_("You're on {name}. The tabs it runs are open here as tabs: type and click in them as if you sat there.", { name: owner ?? _("your computer") })}</p>
    <p class="weak">{_("They travel straight between your two computers, end-to-end encrypted. Closing one here leaves it running there.")}</p>
  {:else if ring.owner}
    <CoopRing people={drawn} {flows} />
    {#if pending.length}
      <h3>{_("Asking to join")}</h3>
      {#each pending as m (m.id)}
        <div class="row asking">
          {@render pic(m)}
          <span dir="auto" class="grow name" title={m.name}>{m.name}</span>
          <!-- Quiet, and Approve the one gold button: Enter never lets anyone in by itself (the keyboard starts on the dialog). -->
          <span class="row answers">
            <button class="flat" aria-disabled={busy} onclick={() => act("coop_decline", { user: m.id })}>{_("Decline")}</button>
            <button aria-disabled={busy} title={_("They see what you share, and nothing they type or click reaches your tabs")} onclick={() => act("coop_approve", { user: m.id, viewOnly: true })}>{_("Watch only")}</button>
            <button class="primary" aria-disabled={busy} onclick={() => act("coop_approve", { user: m.id })}>{_("Approve")}</button>
          </span>
        </div>
      {/each}
    {/if}

    <h3>{_("People")} <span class="count">{inside.length}/9</span></h3>
    <ul>
      {#each inside as m (m.id)}
        {@const typing = typingIn(m.id)}
        <li class="row">
          {@render pic(m)}
          <span class="grow who">
            <span dir="auto" class="name" title={m.name}>{m.you ? _("{name} (you)", { name: m.name }) : m.name}</span>
            {#if !m.owner}
              {@const how = [link(m), ...(typing.length ? [_("typing in {tab}", { tab: list(typing) })] : []), ...(m.untold ? [_("not told about the log: their xtermium is older")] : [])].filter(Boolean).join(" · ")}
              {#if how}<span class="name fact" title={how}>{how}</span>{/if}
            {/if}
          </span>
          {#if !m.owner}
            <select class="may" data-not-first value={m.view_only ? "watch" : "type"} aria-disabled={busy} aria-label={_("What {name} may do", { name: m.name })} onchange={(e) => may(m, e.currentTarget)}>
              <option value="type">{_("Can type")}</option>
              <option value="watch">{_("Only watches")}</option>
            </select>
            <button class="flat icon-only" aria-haspopup="menu" aria-expanded={picked?.m.id === m.id} title={_("Rename or remove {name}", { name: m.name })} aria-label={_("Rename or remove {name}", { name: m.name })} onclick={(e) => more(e, m)}><Icon name="dots-vertical-rounded" /></button>
          {/if}
        </li>
      {/each}
    </ul>
    {#if inside.length < 2}<p class="weak">{_("Nobody else is in yet.")}</p>{/if}

    <button class="flat fold" aria-expanded={inviting} onclick={() => (invite = !inviting)}><Icon name={inviting ? "chevron-down" : "chevron-right"} />{_("Invite")}</button>
    {#if inviting}
      <p class="weak">{_("Give people this passcode. They ask to join, and you say yes.")}</p>
      <div class="passcode row">
        <output class="grow" aria-label={_("Passcode")}>{ring.passcode ?? ""}</output>
        <button class="flat icon-only" disabled={!ring.passcode} title={_("Copy the passcode")} aria-label={_("Copy the passcode")} onclick={() => ring.passcode && copyText(ring.passcode)}><Icon name="copy" /></button>
      </div>
      <div class="row">
        <span class="grow weak">{left > 0 ? _("Works for {time} more.", { time: clock(left) }) : _("The passcode has expired.")}</span>
        <button aria-disabled={busy} onclick={() => act("coop_passcode")}><Icon name="refresh" />{_("New passcode")}</button>
      </div>
    {/if}

    <div class="row head">
      <h3 class="grow">{_("Shared tabs")}</h3>
      {#if unshared.length}<button class="flat" aria-disabled={busy} onclick={shareAll}>{_("Share all")}</button>{/if}
    </div>
    {#if tabs.length}
      <ul class="tabs">
        {#each tabs as t (t.id)}
          {@const on = app.coop.shared.includes(t.id)}
          {@const typing = on ? app.coop.typing.filter((x) => x.tab === t.id).map((x) => nameOf(x.user_id)) : []}
          {@const driver = app.coop.control.find((c) => c.tab === t.id)?.user_id}
          <li class="row">
            <label class="check grow">
              <input type="checkbox" data-not-first checked={on} onchange={async (e) => {
                const box = e.currentTarget;
                if (!(await act("coop_share", { tab: t.id, on: box.checked }))) box.checked = !box.checked;
              }} />
              <SessionIcon icon={t.icon} color={t.color} size={15} still />
              <span class="who">
                <span dir="auto" class="name" title={t.name}>{t.name}</span>
                {#if driver}
                  <span class="name fact">{_("{name} has control", { name: nameOf(driver) })}</span>
                {:else if typing.length}
                  <span class="name fact">{_("{name} is typing", { name: list(typing) })}</span>
                {/if}
              </span>
            </label>
            {#if driver}<button aria-disabled={busy} onclick={() => act("coop_control", { tab: t.id, user: "" })}>{_("Take back")}</button>{/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="weak">{_("Open a tab to share it here.")}</p>
    {/if}
    {#if elsewhere}<p class="weak">{_("{n} shared tabs are in other windows.", { n: elsewhere })}</p>{/if}

    {#if s}
      <h3>{_("Options")}</h3>
      <div class="form">
        <span title={QUALITY()}>{_("Picture quality")}</span>
        <div class="seg" title={QUALITY()}>
          {#each [["low", N_("Low")], ["average", N_("Average")], ["high", N_("High")]] as [v, name] (v)}
            <button class:selected={s.coop_quality === v} aria-pressed={s.coop_quality === v} onclick={() => (s.coop_quality = v as typeof s.coop_quality)}>{_(name)}</button>
          {/each}
        </div>
        <span title={AWAY()}>{_("End the ring when away")}</span>
        <select class="may" data-not-first bind:value={s.coop_idle} title={AWAY()}>
          <option value={60}>{_("After 1 hour")}</option>
          {#each [2, 8] as n (n)}<option value={n * 60}>{_("After {n} hours", { n })}</option>{/each}
          <option value={1440}>{_("After 1 day")}</option>
          <option value={4320}>{_("After {n} days", { n: 3 })}</option>
          <option value={10080}>{_("After 1 week")}</option>
          <option value={0}>{_("Never")}</option>
        </select>
      </div>
      <label class="check" title={_("Who joined, what was shared and when people typed, never what they typed. It stays on this computer, encrypted, and guests on an up-to-date xtermium are told. It applies to your next rings too.")}>
        <input type="checkbox" data-not-first bind:checked={s.coop_log} />{_("Keep a log of this ring")}
      </label>
    {/if}
  {:else if ring.state !== "joined"}
    <p class="row weak">
      <Icon name="loader-alt" spin /><span class="grow">{ring.state === "pending" ? _("Waiting for the owner to say yes…") : _("Connecting to the owner…")}</span>
    </p>
    <p class="weak small">{_("They may keep a log of who joined, what was shared and when people typed, not what they typed.")}</p>
  {:else}
    <p>{owner ? _("You're in {name}'s ring.", { name: owner }) : _("You're in a ring.")}</p>
    <p class="row weak">
      <Icon name={watching ? "show" : "terminal"} />
      <span class="grow">{watching ? _("You can only watch: nothing you type or click reaches the tabs.") : _("You can type and click in the tabs shared with you.")}</span>
    </p>
    <CoopRing people={drawn} {flows} />
    <h3>{_("People")}</h3>
    <ul>
      {#each inside as m (m.id)}
        <li class="row">
          {@render pic(m)}
          <span class="grow who">
            <span dir="auto" class="name" title={m.name}>{m.you ? _("{name} (you)", { name: m.name }) : m.name}</span>
            {#if m.owner && link(m)}<span class="name fact">{link(m)}</span>{/if}
          </span>
          {#if m.owner}<span class="weak">{_("started it")}</span>{:else if m.view_only}<span class="weak">{_("watching")}</span>{/if}
        </li>
      {/each}
    </ul>
    <h3>{_("Shared with you")}</h3>
    {#if app.coop.remote.length}
      <ul class="tabs">
        {#each app.coop.remote as r (r.id)}
          <li class="row">
            <button class="flat open" title={_("Go to the tab")} onclick={() => onshow(r.id)}>
              <Icon name={r.kind === "text" ? "terminal" : r.kind === "file" ? "file" : "monitor"} />
              <span dir="auto" class="name">{r.title}</span>
            </button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="weak">{_("Nothing is shared with you yet.")}</p>
    {/if}
    {#if ring.logged}
      <p class="row note">
        <Icon name="info-circle" />
        <span class="grow">{owner ? _("{name} keeps a log of this ring: who joined, what was shared and when people typed, not what they typed.", { name: owner }) : _("The owner keeps a log of this ring: who joined, what was shared and when people typed, not what they typed.")}</span>
      </p>
    {/if}
  {/if}
  {#if error && !refused && !renaming}<p class="error" role="alert">{error}</p>{/if}
</Modal>

{#if picked}
  {@const m = inside.find((i) => i.id === picked?.m.id) ?? picked.m}
  <div class="menu" {@attach menu(() => (picked = null), picked.x, picked.y)}>
    <button onclick={() => (renaming = { id: m.id, was: m.name, name: m.name })}><Icon name="edit" />{_("Rename…")}</button>
    <button class="danger" disabled={busy} onclick={() => act("coop_kick", { user: m.id })}><Icon name="x" />{_("Remove")}</button>
  </div>
{/if}

{#if logOpen}<CoopLog onclose={() => (logOpen = false)} />{/if}

{#if renaming}
  <Modal title={_("Rename")} onclose={keep} foot={renameFoot}>
    <p class="weak">{_("Give {name} another name. Everyone in the ring sees it instead of the one they chose.", { name: renaming.was })}</p>
    <div class="row">
      <input class="grow" bind:value={renaming.name} maxlength="120" autocomplete="off" spellcheck="false" aria-label={_("Name")} onkeydown={(e) => e.key === "Enter" && rename()} />
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </Modal>
{/if}

<style>
  .code {
    font-family: var(--mono);
    letter-spacing: 0.2em;
    text-align: center;
  }
  /* an empty field says what goes in it in words, not set out like a passcode already typed */
  .code:placeholder-shown {
    font-family: var(--ui);
    letter-spacing: normal;
    text-align: start;
  }
  .passcode {
    padding: 8px 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
    background: rgba(var(--deep-rgb), 1);
  }
  /* the passcode, big enough to read out across a room */
  output {
    font-family: var(--mono);
    font-size: var(--t-xxl);
    font-weight: 600;
    letter-spacing: 0.2em;
    user-select: text;
    -webkit-user-select: text;
  }
  .person {
    gap: 8px;
    min-height: var(--control);
  }
  ul {
    flex: none;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li,
  .asking {
    gap: 8px;
    min-height: var(--bar);
  }
  /* thirty tabs are a list, row under row */
  .tabs li {
    min-height: var(--control);
  }
  /* a name and, under it, what is going on with them */
  .who {
    display: flex;
    flex-direction: column;
    min-width: 0;
    line-height: var(--dense);
  }
  /* A name reads its own way (and is cut at its own end), and stands on the side the window reads from. */
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fact,
  .small,
  .count {
    font-size: var(--t-s);
    color: var(--weak);
  }
  .count {
    font-weight: 400;
  }
  /* long labels wrap before the Picture quality choices do */
  .form {
    grid-template-columns: fit-content(120px) minmax(0, 1fr);
  }
  .may {
    flex: none;
    justify-self: start;
    max-width: 100%;
  }
  /* The three answers stay together; with long words they take a line of their own under the name. */
  /* never squeezed by a scrolled dialog: a squeezed row lies over the next one's buttons */
  .asking {
    flex: none;
    flex-wrap: wrap;
  }
  .asking .name {
    flex: 1 1 auto;
    min-width: 0;
    max-width: calc(100% - 34px);
  }
  .answers {
    flex-wrap: wrap;
    justify-content: flex-end;
    margin-inline-start: auto;
  }
  /* the first screen's three ways in stand apart; so does Start from the words over it */
  .section {
    margin-top: 13px;
  }
  .start {
    margin-top: 5px;
  }
  .head {
    margin-top: 5px;
  }
  .head h3 {
    margin: 0;
  }
  /* a heading that folds what is under it */
  .fold {
    align-self: flex-start;
    margin-top: 5px;
    padding-inline-start: 0;
    font-weight: 600;
  }
  :global([dir="rtl"]) .name {
    text-align: right;
  }
  :global([dir="rtl"]) .fold[aria-expanded="false"] > :global(.icon) {
    transform: scaleX(-1);
  }
  li label.check {
    min-width: 0;
  }
  label.check {
    align-self: flex-start;
  }
  li label.check {
    align-self: stretch;
  }
  .open {
    max-width: 100%;
    min-width: 0;
    padding-inline-start: 0;
  }
  .note {
    align-items: flex-start;
    gap: 8px;
    color: var(--weak);
  }
  p {
    margin: 0;
  }
</style>
