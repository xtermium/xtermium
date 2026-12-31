<script lang="ts">
  import { _, N_ } from "./i18n.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { AGENT_EFFORTS, AGENT_MODES, AGENT_RULES, AGENTS, broadcasts, EFFORT_TOOLS, ENGINE_PROGRAM, ENGINES, here, KIND_COLOR, kindIcon, MCP_TOOLS, KIND_ICON, KVM_VENDORS, newEndpoint, newKind, newStyle, portOk, SKILL_TOOLS, sshSessions, type FilesHow, type Kind, type KindName, type Session } from "./api";
  import Appearance from "./Appearance.svelte";
  import Ciphers from "./Ciphers.svelte";
  import Endpoint from "./Endpoint.svelte";
  import Hint from "./Hint.svelte";
  import Login from "./Login.svelte";
  import Discard from "./Discard.svelte";
  import Modal from "./Modal.svelte";
  import SessionIcon from "./SessionIcon.svelte";
  import PathInput from "./PathInput.svelte";
  import QualityBar from "./QualityBar.svelte";
  import { untrack } from "svelte";
  import { nameOk, settled, switchEngine, type Typed } from "./containers";
  import { putBack } from "./pick";
  import { app, folderColor, saveStore, siteIcon } from "./state.svelte";

  /** `index`: the session being edited, or null for a new one. `onconnect` opens a saved one.
   *  `onadded` hears of a new one saved, and whether it is being opened too. */
  let {
    session,
    index,
    onclose,
    onconnect,
    onadded,
  }: { session: Session; index: number | null; onclose: () => void; onconnect?: (s: Session) => void; onadded?: (s: Session, opening: boolean) => void } = $props();

  // An editable copy: the stored session changes only on Save.
  // svelte-ignore state_referenced_locally
  let s = $state(structuredClone($state.snapshot(session)));
  /** Closing with changes asks first: a stray Escape mustn't lose a half-typed session. */
  let start = JSON.stringify($state.snapshot(s));
  let discarding = $state(false);
  const close = () => (JSON.stringify($state.snapshot(s)) === start ? onclose() : (discarding = true));
  let ports = $state<string[]>([]);
  let fonts = $state<string[]>([]);
  invoke<string[]>("fonts").then((f) => (fonts = f));
  $effect(() => {
    if (s.kind.type === "serial") invoke<string[]>("serial_ports").then((p) => (ports = p));
  });

  /** The MCP servers and skills the agent's tool would load in its folder (src/agent_mcp.rs); null while looking. */
  let servers = $state<string[] | null>(null);
  let skills = $state<string[] | null>(null);
  /** The ones that came since the session was last saved, in their list until ticked or saved. */
  let fresh = $state<string[]>([]);
  /** Takes what the tool has: what the session didn't know of is off and marked new. That isn't an
   *  edit of the person's, so closing doesn't ask about it. */
  function found(list: string[], known: string[] | undefined, off: string[]) {
    const clean = JSON.stringify($state.snapshot(s)) === start;
    for (const n of known ? list.filter((n) => n !== "xtermium" && !known.includes(n) && !off.includes(n)) : []) {
      off.push(n);
      fresh.push(n);
    }
    if (clean) start = JSON.stringify($state.snapshot(s));
    return list;
  }
  $effect(() => {
    const k = s.kind;
    if (k.type !== "agent") return;
    const [tool, dir] = [k.tool, here(k.dir)];
    servers = skills = null;
    fresh = [];
    // the folder is typed a letter at a time: look once it rests
    const t = setTimeout(() => {
      if (MCP_TOOLS.includes(tool)) invoke<string[]>("agent_mcp_servers", { tool, dir }).then((l) => (servers = found(l, k.mcp_known, k.mcp_off)), () => (servers = []));
      if (SKILL_TOOLS.includes(tool)) invoke<string[]>("agent_skills", { tool, dir }).then((l) => (skills = found(l, k.skills_known, k.skills_off)), () => (skills = []));
    }, 250);
    return () => clearTimeout(t);
  });
  /** Unticked: the server or skill stays off in this session; ticked again, it's on. */
  function serverOn(off: string[], name: string, on: boolean) {
    const at = off.indexOf(name);
    if (on && at >= 0) off.splice(at, 1);
    else if (!on && at < 0) off.push(name);
  }
  /** Enter in "another by name": that name is turned off, for ones the list can't know of. */
  function offByName(e: KeyboardEvent, off: string[]) {
    if (e.key !== "Enter") return;
    e.preventDefault();
    e.stopPropagation();
    const el = e.currentTarget as HTMLInputElement;
    const name = el.value.trim();
    if (name) serverOn(off, name, false);
    el.value = "";
  }

  // What reaches a machine first, then what doesn't: rows of five, so the longer names fit.
  const KINDS: [KindName, string][] = [["ssh", "SSH"], ["rdp", "RDP"], ["vnc", "VNC"], ["kvm", "BMC"], ["telnet", "Telnet"], ["winrm", "WinRM"], ["browser", N_("Browser")], ["shell", N_("Shell")], ["serial", N_("Serial")], ["file", N_("File")], ["files", N_("File transfer")], ["containers", N_("Containers")], ["agent", N_("AI Agent")]];
  /** The ways a File transfer session reaches its server (src/config.rs `FilesHow`). */
  const HOWS: [FilesHow, string][] = [["sftp", "SFTP"], ["s3", "S3"], ["ftp", "FTP"]];
  type Files = Extract<Kind, { type: "files" }>;
  /** What was typed before a look at another way, to come back to: the user of SFTP and FTP, the
   *  access key id of S3, and SFTP's jump host. */
  const held: { user: string; key: string; jump: Files["jump"] } = { user: "", key: "", jump: null };
  /** Another way brings its usual port, unless a port of the person's own is set. */
  function setHow(f: Files, how: FilesHow) {
    if (how === f.how) return;
    if ([21, 22, 443, 990].includes(f.port)) f.port = { sftp: 22, s3: 443, ftp: 21 }[how];
    if (f.how === "sftp") held.jump = f.jump;
    if (f.how === "s3") held.key = f.user;
    else held.user = f.user;
    // A user typed for one way isn't the other's access key id, and a jump host is SFTP's alone.
    if ((f.how === "s3") !== (how === "s3")) f.user = how === "s3" ? held.key : held.user;
    f.jump = how === "sftp" ? held.jump : null;
    f.how = how;
  }
  /** FTP over TLS from the first byte is on 990, the rest on 21. */
  function setTls(f: Files, tls: Files["tls"]) {
    if ([21, 990].includes(f.port)) f.port = tls === "implicit" ? 990 : 21;
    f.tls = tls;
  }

  /** Where a session connects: its host, or a website's host name. */
  const hostOf = (k: Kind) => ("host" in k ? k.host.trim() : k.type === "browser" ? (/^https?:\/\/([^\s/:]+)/.exec(k.url.trim())?.[1] ?? "") : "");
  /** What the session is called if Name stays empty: where it connects. */
  /** The name a session gets when none is typed: its host, serial port, or agent tool (a custom command's first word). */
  const fallback = $derived.by(() => {
    const k = s.kind;
    if (k.type === "serial") return k.port.trim();
    if (k.type === "file") return k.path.trim().split(/[\\/]/).pop() || _("File");
    if (k.type === "files" && k.how === "s3") return (k.bucket ?? "").trim() || "S3";
    if (k.type === "containers") return k.pin?.name || ENGINES.find(([id]) => id === k.engine)?.[1] || "";
    if (k.type === "agent") return k.tool === "custom" ? (k.args.trim().split(/\s+/)[0] ?? "") : (AGENTS.find(([id]) => id === k.tool)?.[1] ?? "");
    return hostOf(k);
  });

  /** Another type keeps the host and user typed so far, where it has them. */
  function setKind(t: KindName) {
    const host = hostOf(s.kind);
    const user = "user" in s.kind ? s.kind.user : "";
    const next = newKind(t);
    if ("host" in next) next.host = host;
    if ("user" in next) next.user = user;
    if (next.type === "browser" && host) next.url = `https://${host}`;
    s.kind = next;
  }

  /** The saved sessions a file can be on: the ones with a file browser. */
  const hosts = $derived(app.store.session.filter((x) => ["ssh", "rdp", "vnc"].includes(x.kind.type) && x.files !== "off"));
  /** The workspace the session is of: another window can switch to another while this is open. */
  const home = untrack(() => app.store.id);

  /** Every folder there is, parents too: the Folder field suggests them. */
  const folders = $derived.by(() => {
    const all = new Set<string>();
    for (const p of [...app.store.session.map((x) => x.folder), ...app.store.folder.map((f) => f.path)]) {
      const parts = p.split("/").filter(Boolean);
      for (let i = 1; i <= parts.length; i++) all.add(parts.slice(0, i).join("/"));
    }
    return [...all].sort();
  });

  /** What is wrong with an S3 server's address, as the backend sees it (src/s3.rs `parse_endpoint`);
   *  "" when it is fine or empty (Amazon S3). */
  function endpointProblem(address: string): string {
    const t = address.trim();
    if (!t) return "";
    let u: URL;
    try {
      u = new URL(t.includes("://") ? t : `https://${t}`);
    } catch {
      return _("That isn't a server address. Write it like https://s3.example.com");
    }
    if (u.protocol !== "http:" && u.protocol !== "https:") return _("The server address starts with http:// or https://");
    if (u.username || u.password) return _("Leave the user name out of the server address. The access key ID has its own field.");
    if (u.pathname !== "/" || u.search || u.hash) return _("The server address is just a name and a port. The bucket has its own field.");
    return "";
  }

  /** Why the session can't be saved yet; "" when it can. Where to connect comes first: the name
   *  follows from it. */
  const problem = $derived.by(() => {
    if (app.store.id !== home) return _("Another workspace is in use now. Switch back to save this session.");
    const k = s.kind;
    // S3 is reached by its address and region, not by a host and port.
    const byHost = "host" in k && !(k.type === "files" && k.how === "s3");
    if (byHost && !k.host.trim()) return _("Enter the host to connect to.");
    if (byHost && !portOk(k.port)) return _("Use a port from 1 to 65535.");
    if ((k.type === "ssh" || k.type === "files") && k.jump && !k.jump.host.trim()) return _("Enter the jump host, or untick it.");
    if ((k.type === "ssh" || k.type === "files") && k.jump && !portOk(k.jump.port)) return _("Use a port from 1 to 65535.");
    if (k.type === "files" && k.how === "s3") {
      const bad = endpointProblem(k.endpoint ?? "");
      if (bad) return bad;
    }
    if (k.type === "serial" && !k.port.trim()) return _("Choose a serial port.");
    if (k.type === "serial" && !(Number.isInteger(k.baud) && k.baud >= 50 && k.baud <= 4_000_000)) return _("Use a baud rate from 50 to 4000000.");
    if (k.type === "containers" && k.pin) {
      if (!k.pin.name) return _("Enter the container's name.");
      if (!nameOk(k.pin.name)) return _("A container's name starts with a letter or digit and may hold letters, digits and _ . : / @ -");
    }
    if (k.type === "agent" && k.tool === "custom" && !k.args.trim()) return _("Enter the command to run.");
    if (k.type === "browser" && !/^https?:\/\/[^\s/]+/.test(k.url.trim())) return _("Enter a web address starting with https://");
    if (k.type === "file" && k.session && !k.path.trim()) return _("Enter the file's path on the server.");
    if (!s.name.trim() && !fallback) return _("Give the session a name.");
    return "";
  });

  /** What was typed for each engine, kept while the editor is open: picking another engine clears the context and the program, and picking this one again brings them back. */
  const typed: Typed = {};
  function save(connect = false) {
    const v = $state.snapshot(s);
    v.name = v.name.trim() || fallback;
    // An emptied box: the usual size.
    v.style.font_size ??= newStyle().font_size;
    // What there was to choose from is settled; another folder's, or computer's, stays known too.
    // Kubernetes alone has namespaces, and a container in a pod: one typed and then switched away from isn't kept.
    if (v.kind.type === "containers") v.kind = settled(v.kind);
    if (v.kind.type === "agent") {
      const add = (known: string[] | undefined, found: string[] | null) => (found ? [...new Set([...(known ?? []), ...found])] : known);
      v.kind.mcp_known = add(v.kind.mcp_known, servers);
      v.kind.skills_known = add(v.kind.skills_known, skills);
    }
    const at = putBack(app.store.session, v, index === null ? null : (x) => x.id === session.id);
    saveStore();
    siteIcon(v);
    // Props read the parent's state, which closing clears: what to open is settled first.
    const go = connect ? onconnect : undefined;
    const saved = app.store.session[at];
    if (index === null) onadded?.(saved, !!go);
    onclose();
    go?.(saved);
  }
</script>

<!-- An agent's MCP servers or skills, ticked on: unticked ones stay off in this session. Shut
     until opened, as every section below the main fields, so the dialog stays short. -->
{#snippet toggles(title: string, found: string[] | null, off: string[], note: string, tip: (n: string) => string = (n) => n)}
  <!-- the new ones lead the list, which scrolls -->
  {@const all = [...new Set([...fresh.filter((n) => found?.includes(n)), ...(found ?? []), ...off])]}
  <details>
    <summary>{title} <span class="count">{found === null ? _("Looking…") : _("{on} of {all} on", { on: all.length - off.length, all: all.length })}</span>{#if fresh.some((n) => all.includes(n))}&nbsp;<span class="tag">{_("{n} new", { n: fresh.filter((n) => all.includes(n)).length })}</span>{/if}</summary>
    {#if fresh.some((n) => all.includes(n))}<p class="weak">{_("New ones stay off until you tick them.")}</p>{/if}
    <div class="toggles">
      <!-- Dozens of servers, plugins' among them: one click for the lot, then tick the few wanted. -->
      <div class="all">
        <button class="link" disabled={!off.length} onclick={() => off.splice(0, off.length)}>{_("All on")}</button>
        <button class="link" disabled={all.length === off.length} onclick={() => all.forEach((n) => serverOn(off, n, false))}>{_("All off")}</button>
      </div>
      <div class="list">
        {#each all as n (n)}
          <label class="check" title={tip(n)}>
            <input type="checkbox" checked={!off.includes(n)} onchange={(e) => serverOn(off, n, e.currentTarget.checked)} /><span class="name">{n}</span>{#if fresh.includes(n)}<span class="tag">{_("new")}</span>{/if}
          </label>
        {/each}
      </div>
      <input placeholder={_("Turn off another by name, then Enter")} aria-label={_("Turn off another by name, then Enter")} onkeydown={(e) => offByName(e, off)} />
      <p class="weak">{note}</p>
    </div>
  </details>
{/snippet}

<!-- Where it connects is one row for every type, as an SSH session's (Endpoint). -->
{#snippet hostPort(k: { host: string; port: number }, placeholder = "")}
  <span>{_("Host / port")}</span>
  <div class="row"><input class="grow" bind:value={k.host} {placeholder} /><input type="number" min="1" max="65535" bind:value={k.port} aria-label={_("Port")} /></div>
{/snippet}

<!-- Hung from the top: switching types or opening a section grows it downwards, so the type picker stays under the pointer. -->
<Modal title={index === null ? _("New session") : _("Edit {name}", { name: session.name })} width={610} top onclose={close}>
  {#snippet foot()}
    <button class="primary" disabled={!!problem} onclick={() => save()}>{_("Save")}</button>
    {#if onconnect}<button disabled={!!problem} onclick={() => save(true)}>{_("Save and connect")}</button>{/if}
    <button onclick={close}>{_("Cancel")}</button>
    {#if problem}<span class="weak">{problem}</span>{/if}
  {/snippet}
  <!-- The type first: it decides every field below. -->
  <div class="kinds" role="group" aria-label={_("Type")}>
    {#each KINDS as [k, label] (k)}
      <button class:selected={s.kind.type === k} aria-pressed={s.kind.type === k} title={_(label)} style:--kind={KIND_COLOR[k]} onclick={() => s.kind.type !== k && setKind(k)}>
        <span class="glyph"><SessionIcon icon={KIND_ICON[k]} size={16} /></span><span class="name">{_(label)}</span>
      </button>
    {/each}
  </div>
  <div class="form">
    {#if s.kind.type === "ssh"}
      {@const ssh = s.kind}
      <Endpoint e={ssh} hint />
      <span>{_("Command")}</span><input bind:value={ssh.command} placeholder={_("run after login")} />
      <span>{_("Jump host")}</span>
      <label class="check">
        <input type="checkbox" checked={!!ssh.jump} onchange={(e) => (ssh.jump = (e.target as HTMLInputElement).checked ? newEndpoint() : null)} />
        {_("via SSH gateway")}
      </label>
      {#if ssh.jump}<Endpoint e={ssh.jump} />{/if}
    {:else if s.kind.type === "shell"}
      {@const sh = s.kind}
      <span>{_("Program")}</span><PathInput bind:value={sh.program} exec placeholder={_("default shell")} />
      <span>{_("Working folder")}</span><PathInput bind:value={() => sh.dir ?? "", (v) => (sh.dir = v)} dirs placeholder={_("your home folder")} />
    {:else if s.kind.type === "agent"}
      {@const a = s.kind}
      <span>{_("Tool")}</span>
      <select bind:value={a.tool}>{#each AGENTS as [id, label] (id)}<option value={id}>{_(label)}</option>{/each}</select>
      {#if a.tool === "custom"}
        <span>{_("Command")}</span><input bind:value={a.args} placeholder="aider --model sonnet" />
      {:else}
        <span>{_("Mode")}</span>
        <select bind:value={a.mode}>
          <option value="">{_("The tool's default")}</option>
          {#each AGENT_MODES as [id, label] (id)}<option value={id}>{_(label)}</option>{/each}
        </select>
        {#if EFFORT_TOOLS.includes(a.tool)}
          <span>{_("Effort")}</span>
          <select bind:value={a.effort}>
            <option value="">{_("The tool's default")}</option>
            {#each AGENT_EFFORTS as e (e)}<option value={e}>{e}</option>{/each}
          </select>
        {/if}
        {#if a.tool === "claude"}
          <span>{_("Ultracode")}</span>
          <label class="check" title={_("Uses more of your plan's limits. Needs Claude Code 2.1.284 or later and a model with the xhigh effort level.")}>
            <input type="checkbox" checked={!!a.ultracode} onchange={(e) => (a.ultracode = e.currentTarget.checked)} />
            {_("Plan a workflow of several agents for each big task")}
          </label>
        {/if}
        <span>{_("Model")}</span><input bind:value={a.model} placeholder={_("the tool's default, or a name it knows")} />
        <span>{_("Arguments")}</span><input bind:value={a.args} placeholder={_("optional, e.g. --continue")} />
      {/if}
      <span>{_("Working folder")}</span><PathInput bind:value={a.dir} dirs placeholder={_("your home folder")} />
      <span>{_("Environment")}</span>
      <textarea bind:value={a.env} rows="2" placeholder={_("NAME=value, one a line")} spellcheck="false"></textarea>
      <span></span>
      <p class="weak">
        {_("Runs the tool in a local terminal. Install it first: its command has to be on your PATH.")}
        {_("These choices apply to this session only. The tool's own settings don't change.")}
        {#if a.tool === "codex"}{_("Codex runs without its shared background server, so the session's servers and settings stay its own.")}{/if}
        {#if a.tool === "omp"}{_("omp takes MCP servers only from its own mcp.json: add xtermium's there yourself, with the token from Settings › MCP.")}{/if}
      </p>
    {:else if s.kind.type === "serial"}
      <span>{_("Port")}</span>
      <input list="serial-ports" bind:value={s.kind.port} />
      <datalist id="serial-ports">{#each ports as p (p)}<option value={p}></option>{/each}</datalist>
      <span>{_("Baud")}</span><input type="number" min="50" bind:value={s.kind.baud} />
    {:else if s.kind.type === "rdp"}
      {@const rdp = s.kind}
      {@render hostPort(rdp)}
      <Login bind:value={() => rdp.credential ?? "", (v) => (rdp.credential = v)} />
      {#if !rdp.credential}<span>{_("User")}</span><input bind:value={rdp.user} placeholder={_("DOMAIN\\user; leave empty to be asked")} />{/if}
    {:else if s.kind.type === "file"}
      {@const f = s.kind}
      <span>{_("Where")}</span>
      <div class="seg">
        <button class:selected={!f.session} aria-pressed={!f.session} onclick={() => (f.session = "")}>{_("This computer")}</button>
        <button class:selected={!!f.session} aria-pressed={!!f.session} disabled={!hosts.length} title={hosts.length ? "" : _("Save an SSH, RDP or VNC session first")} onclick={() => (f.session ||= hosts[0]?.id ?? "")}>{_("On a server")}</button>
      </div>
      {#if f.session}
        <span title={_("The file is reached through this session's file browser (SFTP or SMB). Opening the file opens the session too.")}>{_("Server")}</span>
        <select bind:value={f.session}>
          {#each hosts as h (h.id)}<option value={h.id}>{h.folder ? `${h.folder}/` : ""}{h.name}</option>{/each}
        </select>
        <span>{_("File")}</span>
        <input bind:value={f.path} placeholder="/etc/ssh/sshd_config" spellcheck="false" />
      {:else}
        <span title={_("Left empty, the tab asks for the file the first time and remembers it.")}>{_("File")}</span>
        <PathInput bind:value={f.path} single placeholder={_("asked when the tab opens")} />
      {/if}
    {:else if s.kind.type === "files"}
      {@const f = s.kind}
      <span>{_("How")}</span>
      <div class="seg">
        {#each HOWS as [id, label] (id)}
          <button class:selected={f.how === id} aria-pressed={f.how === id} onclick={() => setHow(f, id)}>{label}</button>
        {/each}
      </div>
      {#if f.how === "sftp"}
        <Endpoint e={f} hint />
        <span>{_("Jump host")}</span>
        <label class="check">
          <input type="checkbox" checked={!!f.jump} onchange={(e) => (f.jump = (e.target as HTMLInputElement).checked ? newEndpoint() : null)} />
          {_("via SSH gateway")}
        </label>
        {#if f.jump}<Endpoint e={f.jump} />{/if}
      {:else if f.how === "ftp"}
        {@render hostPort(f)}
        <Login bind:value={() => f.credential ?? "", (v) => (f.credential = v)} />
        {#if !f.credential}<span>{_("User")}</span><input bind:value={f.user} placeholder={_("asked when connecting")} />{/if}
        <span>{_("Encryption")}</span>
        <select bind:value={() => f.tls ?? "explicit", (v) => setTls(f, v)}>
          <option value="explicit">{_("TLS on the usual port")}</option>
          <option value="implicit">{_("TLS from the start (usually port 990)")}</option>
          <option value="none">{_("None")}</option>
        </select>
        {#if f.tls === "none"}
          <span></span>
          <p class="warn">{_("Unencrypted: your password and files can be read on the way.")}</p>
        {/if}
      {:else}
        <Login bind:value={() => f.credential ?? "", (v) => (f.credential = v)} />
        {#if !f.credential}<span>{_("Access key ID")}</span><input bind:value={f.user} placeholder={_("asked when connecting")} spellcheck="false" />{/if}
        <span>{_("Bucket")}</span>
        <input bind:value={() => f.bucket ?? "", (v) => (f.bucket = v)} placeholder={_("leave empty to list the buckets your key can see")} spellcheck="false" />
        <span>{_("Server")}</span>
        <input bind:value={() => f.endpoint ?? "", (v) => (f.endpoint = v)} placeholder={_("leave empty for Amazon S3, or enter an address like https://s3.example.com")} spellcheck="false" />
        <span>{_("Region")}</span>
        <input bind:value={() => f.region ?? "", (v) => (f.region = v)} placeholder="us-east-1" spellcheck="false" />
        <span></span>
        <label class="check" title={_("The bucket's name goes in the path of the address, not in front of the server's name. MinIO, Garage and most servers of your own need this; Amazon S3 and R2 don't.")}>
          <input type="checkbox" checked={!!f.path_style} onchange={(e) => (f.path_style = e.currentTarget.checked)} />{_("Keep the bucket in the path (MinIO, Garage)")}
        </label>
        <span></span>
        <p class="weak">{_("The secret key is asked for when you connect, and can be remembered. A shared login keeps it for every session that uses it.")}</p>
      {/if}
      <span>{_("Server folder")}</span>
      <input bind:value={() => f.start ?? "", (v) => (f.start = v)} placeholder={f.how === "s3" ? _("a prefix in the bucket; leave empty for the top") : _("leave empty to start where the server puts you")} spellcheck="false" />
      <span>{_("This computer")}</span>
      <PathInput bind:value={() => f.local ?? "", (v) => (f.local = v)} dirs placeholder={_("your home folder")} />
    {:else if s.kind.type === "containers"}
      {@const c = s.kind}
      {#if c.pin}
        {@const pin = c.pin}
        <!-- What a pin opens: the container by its name, as a place's list gave it, and a shell or the logs. -->
        <span>{c.engine === "kubernetes" ? _("Pod or owner") : _("Container")}</span><input bind:value={pin.name} placeholder={c.engine === "kubernetes" ? "deployment/web" : ""} spellcheck="false" aria-invalid={!nameOk(pin.name)} />
        {#if c.engine === "kubernetes"}
          <!-- An owner (deployment/web, statefulset/db, daemonset/agent, job/x) opens its first ready pod, each time it opens; pod/NAME is one pod. -->
          <span>{_("Container in the pod")}</span><input bind:value={() => pin.container ?? "", (v) => (pin.container = v)} placeholder={_("the only one")} spellcheck="false" />
        {/if}
        <span>{_("Opens")}</span>
        <div class="seg">
          <button class:selected={pin.open !== "logs"} aria-pressed={pin.open !== "logs"} onclick={() => (pin.open = "shell")}>{_("Shell")}</button>
          <button class:selected={pin.open === "logs"} aria-pressed={pin.open === "logs"} onclick={() => (pin.open = "logs")}>{_("Logs")}</button>
        </div>
      {/if}
      <span>{_("Engine")}</span>
      <div class="seg">
        {#each ENGINES as [id, label] (id)}
          <button class:selected={c.engine === id} aria-pressed={c.engine === id} onclick={() => switchEngine(c, id, typed)}>{label}</button>
        {/each}
      </div>
      <span>{_("Where")}</span>
      <select bind:value={() => c.on ?? "", (v) => (c.on = v)}>
        <option value="">{_("This computer")}</option>
        {#each sshSessions(app.store.session) as o (o.id)}<option value={o.id}>{o.label}</option>{/each}
        <!-- A server that is gone stays as it was until another is picked. -->
        {#if c.on && !sshSessions(app.store.session).some((o) => o.id === c.on)}<option value={c.on}>{_("Server missing, pick it again")}</option>{/if}
      </select>
      <span>{c.engine === "podman" ? _("Connection") : _("Context")}</span><input bind:value={() => c.context ?? "", (v) => (c.context = v)} placeholder={c.engine === "podman" ? _("the default one") : _("the current one")} spellcheck="false" />
      {#if c.engine === "kubernetes"}
        <span>{_("Namespace")}</span><input bind:value={() => c.namespace ?? "", (v) => (c.namespace = v)} placeholder={_("empty shows every namespace")} spellcheck="false" />
      {/if}
      <span>{_("Program")}</span><PathInput bind:value={() => c.program ?? "", (v) => (c.program = v)} exec placeholder={ENGINE_PROGRAM[c.engine]} />
      <span>{_("Shell")}</span><input bind:value={() => c.shell ?? "", (v) => (c.shell = v)} placeholder={_("bash, then sh")} spellcheck="false" />
      <span></span>
      <p class="weak">{_("Another program works too, such as nerdctl or oc. A sudo in front of it has to work without asking for a password. A path with spaces goes in double quotes.")}</p>
    {:else if s.kind.type === "browser"}
      {@const web = s.kind}
      <span>{_("URL")}</span><input bind:value={web.url} />
      <!-- Only the login's SSH gateway is used: the pages go through it. -->
      <Login bind:value={() => web.credential ?? "", (v) => (web.credential = v)} />
      {#if app.store.credential.find((c) => c.id === web.credential)?.gateway}
        <Hint id="gateway-logins">
          {_("Websites opened through an SSH gateway don't share sign-ins with other website tabs, so you may have to sign in again in each one.")}
        </Hint>
      {/if}
      <!-- On Windows the page hands xtermium's shortcuts back (src/web.rs). -->
      {#if app.os !== "windows"}
        <Hint id="page-keys">
          {_("While a website has the keyboard, xtermium's shortcuts are paused: click outside the page (the tab bar or the address bar) to use them again.")}
        </Hint>
      {/if}
    {:else if s.kind.type === "kvm"}
      {@const k = s.kind}
      {@render hostPort(k, "192.0.2.20")}
      <span>{_("Vendor")}</span>
      <select bind:value={k.vendor}>{#each KVM_VENDORS as [id, name] (id)}<option value={id}>{name}</option>{/each}</select>
      <Login bind:value={() => k.credential ?? "", (v) => (k.credential = v)} />
      <span></span>
      <p class="weak">
        {_("Opens the BMC's own HTML5 console, signed in with the shared login: Supermicro X11 and newer, iDRAC 7 and 8, iLO 4 (firmware 2.70 or newer) and 5, and boards with AMI's MegaRAC SP-X web interface. The console tab can paste your clipboard as key presses.")}
      </p>
    {:else if s.kind.type === "winrm"}
      {@const w = s.kind}
      {@render hostPort(w)}
      <Login bind:value={() => w.credential ?? "", (v) => (w.credential = v)} />
      {#if !w.credential}<span>{_("User")}</span><input bind:value={w.user} placeholder={_("DOMAIN\\user; leave empty to use your Windows login")} />{/if}
      <span></span>
      <label class="check">
        <input
          type="checkbox"
          checked={w.https}
          onchange={(e) => {
            w.https = (e.target as HTMLInputElement).checked;
            if (w.port === (w.https ? 5985 : 5986)) w.port = w.https ? 5986 : 5985;
          }}
        />
        {_("HTTPS (WinRMS)")}
      </label>
      {#if w.https}
        <span></span>
        <label class="check"><input type="checkbox" bind:checked={w.insecure} />{_("Don't check the server's certificate (self-signed)")}</label>
      {/if}
      <span></span>
      <p class="weak">
        {_("Opens PowerShell remoting with the local PowerShell. xtermium asks for the password once and can remember it. Over HTTP, hosts outside your domain must be in WinRM's TrustedHosts.")}
      </p>
    {:else if s.kind.type === "telnet" || s.kind.type === "vnc"}
      {@const k = s.kind}
      {@render hostPort(k)}
      {#if k.type === "vnc"}
        <Login bind:value={() => k.credential ?? "", (v) => (k.credential = v)} />
        {#if !k.credential}
          {@const why = _("Who to sign in as when the server asks: a Mac's own account, or TLS with a user. The file panel signs in as them too. A server with only a VNC password doesn't need it.")}
          <span title={why}>{_("User")}</span><input bind:value={() => k.user ?? "", (v) => (k.user = v)} title={why} placeholder={_("Optional")} spellcheck="false" />
        {/if}
        <span></span>
        <label class="check" title={_("Nothing you type, click or copy goes to the desktop, and it keeps its own size")}>
          <input type="checkbox" checked={!!k.view_only} onchange={(e) => (k.view_only = e.currentTarget.checked)} />{_("View only")}
        </label>
        <span></span>
        <label class="check" title={_("The server must offer TLS with a certificate (VeNCrypt X509). You're shown the certificate to trust the first time, and asked again if it changes.")}>
          <input type="checkbox" checked={!!k.tls} onchange={(e) => (k.tls = e.currentTarget.checked)} />{_("Encrypt with TLS")}
        </label>
        <span></span>
        <label class="check" title={_("Photos and video come as JPEG, a little soft until the picture stops moving. Leave it off for text, which is sharper and uses less data without it.")}>
          <input type="checkbox" checked={!!k.jpeg} onchange={(e) => (k.jpeg = e.currentTarget.checked)} />{_("JPEG for slow links")}
        </label>
      {/if}
      <span></span>
      <p class="weak">
        {#if !(s.kind.type === "vnc" && s.kind.tls)}{_("{protocol} isn't encrypted: use it on networks you trust, or through an SSH tunnel.", { protocol: s.kind.type === "vnc" ? "VNC" : "Telnet" })}{/if}
        {#if s.kind.type === "vnc"}{_("The password is asked for when the server wants one.")}{/if}
      </p>
    {/if}
    <span>{_("Name")}</span><input bind:value={s.name} placeholder={fallback} />
    <span>{_("Folder")}</span>
    <input list="editor-folders" bind:value={s.folder} placeholder="Prod/DB" />
    <datalist id="editor-folders">{#each folders as f (f)}<option value={f}></option>{/each}</datalist>
    <!-- Assistants and scripts never see AI agents' sessions; and with the server off there are none to rule. -->
    {#if s.kind.type === "ssh" || s.kind.type === "rdp" || s.kind.type === "vnc"}
      {@const own = s.kind.type === "rdp" ? "SMB" : "SFTP"}
      <span title={_("How the file browser reaches this session's files. You can still switch an open tab to the other one, unless this is Off.")}>{_("File transfer")}</span>
      <div class="seg" title={_("How the file browser reaches this session's files. You can still switch an open tab to the other one, unless this is Off.")}>
        <button class:selected={!s.files} aria-pressed={!s.files} onclick={() => (s.files = "")}>{_("Default ({how})", { how: own })}</button>
        {#if s.kind.type !== "vnc"}
          <button class:selected={s.files === "sftp"} aria-pressed={s.files === "sftp"} onclick={() => (s.files = "sftp")}>SFTP</button>
          <button class:selected={s.files === "smb"} aria-pressed={s.files === "smb"} onclick={() => (s.files = "smb")}>SMB</button>
        {/if}
        <button class:selected={s.files === "off"} aria-pressed={s.files === "off"} onclick={() => (s.files = "off")}>{_("Off")}</button>
      </div>
    {/if}
    {#if broadcasts(s.kind)}
      {@const usual = app.settings?.log_to_file ? _("On") : _("Off")}
      <span title={_("Whether to save what this session's terminal shows to a text file in the logs folder. You can also start and stop this from a tab's menu.")}>{_("Logging")}</span>
      <div class="seg" title={_("Whether to save what this session's terminal shows to a text file in the logs folder. You can also start and stop this from a tab's menu.")}>
        <button class:selected={!s.log} aria-pressed={!s.log} onclick={() => (s.log = "")}>{_("Default ({how})", { how: usual })}</button>
        <button class:selected={s.log === "on"} aria-pressed={s.log === "on"} onclick={() => (s.log = "on")}>{_("On")}</button>
        <button class:selected={s.log === "off"} aria-pressed={s.log === "off"} onclick={() => (s.log = "off")}>{_("Off")}</button>
      </div>
      {#if s.log !== "off"}
        <span title={_("This session's own log file. {date}, {time}, {session}, {host} and {folder} are filled in for you.", { date: "{date}", time: "{time}", session: "{session}", host: "{host}", folder: "{folder}" })}>{_("Log file")}</span>
        <input class:mono={!!s.log_path || !!app.settings?.log_path} bind:value={() => s.log_path ?? "", (v) => (s.log_path = v)} maxlength="400" spellcheck="false" placeholder={app.settings?.log_path ? _("Default ({how})", { how: app.settings.log_path }) : _("As Settings › Terminal says")} />
      {/if}
    {/if}
    {#if s.kind.type !== "agent" && (app.settings?.automation || s.agent_rule)}
      <span>{_("AI assistants")}</span>
      <select bind:value={() => s.agent_rule ?? "", (v) => (s.agent_rule = v)} title={_("What AI assistants and scripts may do with it through xtermium, here and wherever else the same host and port is reached")}>
        <option value="">{_("Default ({rule})", { rule: _(AGENT_RULES.find(([id]) => id === app.settings?.agent_rule)?.[1] ?? "") })}</option>
        {#each AGENT_RULES as [id, name] (id)}<option value={id}>{_(name)}</option>{/each}
      </select>
    {/if}
  </div>
  {#if s.kind.type === "agent" && MCP_TOOLS.includes(s.kind.tool)}
    {@render toggles(
      _("MCP servers"),
      servers,
      s.kind.mcp_off,
      _("A server turned off isn't started, so its tools cost the agent no tokens. The tool's own settings don't change."),
      (n) => (n === "xtermium" ? _("xtermium's own tools, there while Settings › MCP is on") : n),
    )}
  {/if}
  {#if s.kind.type === "agent" && SKILL_TOOLS.includes(s.kind.tool)}
    {@render toggles(_("Skills"), skills, s.kind.skills_off, _("A skill turned off isn't listed to the agent, so it costs no tokens. The tool's own settings don't change."))}
  {/if}
  {#if s.kind.type === "ssh" || s.kind.type === "rdp" || broadcasts(s.kind)}
    <details>
      <summary>{_("Advanced")}</summary>
      <div class="form">
        {#if s.kind.type === "ssh"}
          {@const ssh = s.kind}
          <span>{_("Ciphers")}</span>
          <div class="picture">
            <label class="check">
              <input
                type="checkbox"
                checked={ssh.ciphers.length > 0}
                onchange={(e) => (ssh.ciphers = e.currentTarget.checked ? [...(app.settings?.ssh_ciphers ?? app.ciphers)] : [])}
              />
              {_("Use its own list instead of the one in Settings › Defaults")}
            </label>
            <Ciphers bind:value={() => (ssh.ciphers.length ? ssh.ciphers : (app.settings?.ssh_ciphers ?? [])), (v) => (ssh.ciphers = v)} disabled={!ssh.ciphers.length} />
          </div>
          <span>{_("Keepalive")}</span>
          <div class="row">
            <input
              type="number"
              min="0"
              max="3600"
              placeholder={String(app.settings?.ssh_keepalive ?? 30)}
              value={ssh.keepalive ?? ""}
              oninput={(e) => (ssh.keepalive = e.currentTarget.value === "" ? null : Math.max(0, Math.round(+e.currentTarget.value)))}
            />{_("seconds; empty uses Settings › Defaults, 0 turns it off")}
          </div>
          <span>{_("Compression")}</span>
          <select
            value={ssh.compression === null ? "" : String(ssh.compression)}
            onchange={(e) => (ssh.compression = e.currentTarget.value === "" ? null : e.currentTarget.value === "true")}
          >
            <option value="">{app.settings?.ssh_compression ? _("Default (on)") : _("Default (off)")}</option>
            <option value="true">{_("On")}</option>
            <option value="false">{_("Off")}</option>
          </select>
          <span>{_("Agent")}</span>
          <label class="check" title={_("The server's admins can use your keys while you're connected: only for servers you trust")}>
            <input type="checkbox" bind:checked={ssh.agent_forward} />{_("Forward my SSH agent (for git or hopping on from this server; trusted servers only)")}
          </label>
          <span>{_("Server usage")}</span>
          <label class="check" title={_("Turn this off for a server that runs one fixed command for your key, or a network device that says it runs OpenSSH.")}>
            <input type="checkbox" checked={!ssh.no_usage} onchange={(e) => (ssh.no_usage = !e.currentTarget.checked)} />{_("Show its CPU, memory and disk in the status bar")}
          </label>
        {:else if s.kind.type === "rdp"}
          {@const rdp = s.kind}
          <span>{_("Picture")}</span>
          <div class="picture">
            <label class="check">
              <input
                type="checkbox"
                checked={rdp.quality !== null}
                onchange={(e) => (rdp.quality = (e.target as HTMLInputElement).checked ? (app.settings?.rdp_quality ?? 0) : null)}
              />
              {_("Use its own setting instead of the one in Settings › Defaults")}
            </label>
            <QualityBar bind:value={() => rdp.quality ?? app.settings?.rdp_quality ?? 0, (v) => (rdp.quality = v)} disabled={rdp.quality === null} />
          </div>
          <span>{_("Shared folders")}</span>
          <div class="picture">
            <select
              disabled={s.files === "off" || s.files === "sftp"}
              value={rdp.smb_login == null ? "" : rdp.smb_login ? "yes" : "no"}
              onchange={(e) => {
                const v = (e.target as HTMLSelectElement).value;
                rdp.smb_login = v === "" ? null : v === "yes";
              }}
            >
              <option value="">{app.settings?.smb_auto_login ? _("Open with the desktop's login (as in Settings)") : _("Ask which account (as in Settings)")}</option>
              <option value="yes">{_("Open with the desktop's login")}</option>
              <option value="no">{_("Ask which account")}</option>
            </select>
          </div>
          <span>{_("Share a folder")}</span>
          <input
            bind:value={() => rdp.folder ?? "", (v) => (rdp.folder = v)}
            placeholder={_("a folder on this computer; empty shares none")}
            title={_("The desktop gets this folder as a drive named xtermium, to read and write, while the session is connected")}
          />
          <span>{_("Microphone")}</span>
          <label class="check" title={_("Programs on the desktop can record from this computer's default microphone while the session is connected")}>
            <input type="checkbox" checked={!!rdp.microphone} onchange={(e) => (rdp.microphone = e.currentTarget.checked)} />{_("The desktop hears this computer's microphone")}
          </label>
          <span>{_("Kerberos")}</span>
          <input
            bind:value={() => rdp.kdc ?? "", (v) => (rdp.kdc = v)}
            placeholder={_("domain controller, like dc.corp.example; empty signs in with NTLM")}
            title={_("Signs in with Kerberos through this domain controller (port 88), for domains that turned NTLM off. The user is a domain account: DOMAIN\\user or user@domain.")}
          />
          <span>{_("RD Gateway")}</span>
          <input
            bind:value={() => rdp.rd_gateway ?? "", (v) => (rdp.rd_gateway = v)}
            placeholder={_("gateway address, like rdgw.example.com; empty connects directly")}
            title={_("Reaches the host through this Remote Desktop Gateway over HTTPS, signed in to with the desktop's user and password. Its certificate must be one this computer trusts.")}
          />
        {/if}
        {#if broadcasts(s.kind)}
          <span>{_("Font")}</span>
          <input list="editor-fonts" bind:value={s.style.font} placeholder={_("system family, e.g. FiraCode Nerd Font Mono")} />
          <datalist id="editor-fonts">{#each fonts as f (f)}<option value={f}></option>{/each}</datalist>
          <span>{_("Font size")}</span><input type="number" min="6" max="48" step="0.5" bind:value={s.style.font_size} />
          <span>TERM</span><input bind:value={s.style.term} />
        {/if}
      </div>
    </details>
  {/if}
  <details>
    <summary>{_("Icon, colour and notes")}</summary>
    <div class="form">
      <Appearance
        bind:color={s.color}
        bind:icon={s.icon}
        bind:still={() => !!s.still, (v) => (s.still = v)}
        fallbackIcon={kindIcon(s.kind)}
        fallbackColor={folderColor(s.folder)}
        iconColor={KIND_COLOR[s.kind.type]}
        label={_("Name colour")}
        site={s.kind.type === "browser" && /^https?:\/\/[^\s/]+/.test(s.kind.url.trim()) ? s.kind.url.trim() : ""}
      />
      <span>{_("Notes")}</span>
      <textarea bind:value={s.notes} rows="3" placeholder={_("Anything worth remembering: owner, purpose, ticket")}></textarea>
    </div>
  </details>
</Modal>

{#if discarding}<Discard ondiscard={onclose} onkeep={() => (discarding = false)} />{/if}

<style>
  /* rows of five, whatever the language: the names end in … rather than reflowing */
  .kinds {
    display: grid;
    grid-template-columns: repeat(5, minmax(0, 1fr));
    gap: var(--gap);
  }
  .kinds button {
    min-width: 0;
    justify-content: start;
    padding: 1px;
    padding-inline-end: 5px;
  }
  .kinds .name {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* the button's curve, less the room around the tile */
  .kinds .glyph {
    border-radius: calc(var(--r-control) - 2px);
  }
  .picture {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  summary {
    cursor: pointer;
    color: var(--weak);
  }
  summary:hover {
    color: var(--fg);
  }
  details[open] > summary {
    margin-bottom: 8px;
  }
  /* a note under the fields sits a row's gap away, like a field, not a paragraph's */
  .form > p {
    margin: 0;
  }
  /* how many are on, beside the closed section's name */
  .count {
    margin-inline-start: 5px;
    font-size: var(--t-s);
  }
  .toggles {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    min-width: 0;
  }
  .toggles .all {
    display: flex;
    gap: 13px;
    font-size: var(--t-s);
  }
  /* columns of names, scrolling past six rows: some people have dozens */
  .toggles .list {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(calc(var(--row) * 9), 1fr));
    gap: 2px 8px;
    max-height: calc(var(--row) * 6);
    overflow-y: auto;
  }
  .toggles .check {
    min-width: 0;
  }
  .toggles .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
