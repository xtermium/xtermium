<script lang="ts">
  // An RDP tab: the helper's changed areas are painted into a canvas the size of the remote
  // desktop (surface.ts), scaled to fit; keyboard and mouse go back in remote coordinates. The
  // remote desktop follows the pane's size when the server allows it.
  import { _, N_ } from "./i18n.svelte";
  import { onDestroy, onMount } from "svelte";
  import { Channel, invoke } from "@tauri-apps/api/core";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { dropPoint, optionSign } from "./actions";
  import { bytes, COOP_MSG_JPEG, type Meta, type Session } from "./api";
  import { clipboardKey, sharesAgain, throttle } from "./coop";
  import AgentHand from "./AgentHand.svelte";
  import type { AgentWork } from "./agents.svelte";
  import CoopCursors from "./CoopCursors.svelte";
  import Icon from "./Icon.svelte";
  import Keys from "./Keys.svelte";
  import { dialogTakesKeys } from "./Modal.svelte";
  import { app, failed, startTab } from "./state.svelte";
  import { retype } from "./ime";
  import { areasIn, letGo, received } from "./shared";
  import { surface, type Surface } from "./surface";

  /** Sentences the backends say in English: why a desktop ended (rdp/src/main.rs `ended`) and what
   *  didn't cross its clipboard (src/vnc.rs `NOT_SENT`). */
  const SAID: string[] = [
    N_("The server ended the session."),
    N_("You signed out of the desktop."),
    N_("You disconnected from inside the desktop."),
    N_("An administrator signed you out on the server."),
    N_("An administrator disconnected this session."),
    N_("Another connection signed in and took over the desktop."),
    N_("The server ended the session because it sat idle too long."),
    N_("The session reached the server's time limit."),
    N_("The server is shutting down."),
    N_("The server is restarting."),
    N_("The server refused the connection."),
    N_("This user isn't allowed to sign in over Remote Desktop."),
    N_("The server found no Remote Desktop licence server."),
    N_("The server has no Remote Desktop licence left for this connection."),
    N_("The server isn't licensed for remote connections."),
    N_("What's copied here didn't reach the desktop: VNC's clipboard takes only ASCII text up to 1 MB. Ctrl+Shift+V types it."),
  ];

  let {
    session,
    active,
    onid,
    onmeta,
    onconnected,
    onfocus,
    onexit,
    onfiles,
    onreconnect,
    attach = 0,
    agent,
    remote: peer = 0,
    shared = 0,
  }: {
    session: Session;
    active: boolean;
    /** An RDP tab that's already running (one moving between windows): shown, not opened. */
    attach?: number;
    /** An AI assistant or a script working in it now. */
    agent?: AgentWork;
    /** Another person's desktop in a Terminal Co-op ring, by its number at the owner: shown on the frames the
     *  ring sends, never opened or resized here (the picture is letterboxed). Keys and the mouse go to the owner. */
    remote?: number;
    /** Your own tab's number in the ring while you share it: the others' pointers show over it. */
    shared?: number;
    onid: (id: number) => void;
    onmeta: (m: Meta) => void;
    /** The desktop's picture arrived (true), or the connection is gone or starting over (false). */
    onconnected: (on: boolean) => void;
    onfocus: () => void;
    /** Signed out from inside the session. */
    onexit: () => void;
    /** Files dropped or pasted on a VNC desktop: the protocol carries none, so the tab's file panel uploads them. */
    onfiles?: (paths: string[]) => void;
    /** In a window of its own, connecting again is the main window's to do: closing the old
     *  connection closes that window (main.rs `close_tab`). */
    onreconnect?: () => void;
  } = $props();

  let box: HTMLDivElement;
  /** The unseen text field that holds the keyboard. */
  let sink: HTMLTextAreaElement;
  /** Bound once drawn: the cursors over the picture measure it. */
  let canvas: HTMLCanvasElement = $state()!;
  let id = 0;
  /** The channel of the latest connect(): a viewer's backend stops sending to it when this view goes. */
  let channel = 0;
  /** The tab's number in the ring, if it is in one: pointers are shown over it and sent from it. */
  const ringTab = $derived(peer || shared);
  // One person at a time drives a shared desktop (src/coop.rs `may_drive`): the owner, or the one
  // guest they gave control to. A guest asks; the owner gives, declines or takes it back any time.
  /** The guest driving this desktop, "" for the owner. */
  const controller = $derived(ringTab ? (app.coop.control.find((c) => c.tab === ringTab)?.user_id ?? "") : "");
  const me = $derived(app.coop.ring?.members.find((m) => m.you)?.id ?? "");
  const ownerName = $derived(app.coop.ring?.members.find((m) => m.owner)?.name ?? _("The owner"));
  const nameOf = (id: string) => app.coop.ring?.members.find((m) => m.id === id)?.name ?? _("Someone");
  /** The asks for this desktop: the owner sees every guest's, a guest their own. */
  const asks = $derived(ringTab ? app.coop.wants.filter((w) => w.tab === ringTab) : []);
  /** A guest drives only with control; the owner's own keys and pointer always go. */
  const mayDrive = $derived(!peer || (!!me && controller === me));
  /** Someone else's website: what is copied and pasted there is this computer's (`clipboard`). */
  const site = $derived(!!peer && !!app.coop.remote.find((r) => r.id === peer)?.site);
  const ask = (want: boolean) => invoke("coop_ask_control", { ringTab: peer, want }).catch(failed).finally(() => sink.focus());
  const give = (user: string) => invoke("coop_control", { tab: shared, user }).catch(failed).finally(() => sink.focus());
  const decline = (user: string) => invoke("coop_decline_control", { tab: shared, user }).catch(failed).finally(() => sink.focus());
  let status = $state(_("starting…"));
  let closed = $state(false);
  let size = $state<[number, number] | null>(null);
  /** VNC is plain text on the wire: every new connection says so, until dismissed or ended. */
  let insecure = $state(false);
  /** A VNC session reached through an SSH gateway (its shared login's) or a tunnel's port here. */
  function tunneled() {
    const k = session.kind;
    if (k.type !== "vnc" || k.tls) return true;
    return /^(127\.|localhost$|::1$|\[::1\]$)/i.test(k.host.trim()) || !!app.store.credential.find((c) => c.id === k.credential)?.gateway;
  }
  let move: PointerEvent | null = null;
  let screen: Surface;
  let queued = false;

  /** Desktop sizes RDP accepts: even widths, 200 to 8192 pixels. */
  const desktop = (r: DOMRect): [number, number] => {
    const fit = (v: number) => Math.max(200, Math.min(8192, Math.round((v * devicePixelRatio) / 2) * 2));
    return [fit(r.width), fit(r.height)];
  };
  /** This screen's scaling in percent, which an RDP desktop draws at too (Settings › Defaults ›
   *  Remote desktop); 100 asks for none. */
  const scaling = () => ((app.settings?.rdp_scale ?? true) ? Math.round(devicePixelRatio * 100) : 100);
  /** The scaling the desktop was last asked for. */
  let scaled = 100;

  /** The size the desktop was opened at, [0, 0] for one attached to. */
  let asked: [number, number] = [0, 0];

  /** Messages are handled one after another: a packed frame inflates asynchronously, and a size
   *  or a pointer that comes after it must not overtake it. */
  let inbox: Promise<void> = Promise.resolve();
  function message(m: unknown) {
    const b = bytes(m);
    // A frame drawn: the backend may send the next (it holds them back while we're behind), so
    // frames never pile up here waiting to be inflated and drawn.
    const frame = (b[0] === 3 || b[0] === 8 || b[0] === 10) && id && !peer;
    inbox = inbox
      .then(() => handle(b))
      .catch(() => {})
      .then(() => void (frame && !gone && drawn()));
  }

  /** A frame came while the tab was out of the panes, and the backend hasn't been told it was drawn. */
  let owed = false;
  /** The backend may send the next frame. Out of the panes nobody sees them, so it isn't told: it
   *  then sends a few a second (its own rule for a window that doesn't answer), and the picture is
   *  nearly right when the tab comes back. Not while the ring watches the tab: it gets the same frames. */
  function drawn() {
    owed = !canvas.clientWidth && !shared;
    if (!owed) invoke("rdp_drawn", { id }).catch(() => {});
  }
  $effect(() => {
    if (shared && owed) drawn();
  });

  async function handle(b: Uint8Array) {
    if (gone) return;
    const dv = new DataView(b.buffer, b.byteOffset, b.byteLength);
    const u16 = (at: number) => dv.getUint16(at, true);
    if (b[0] === 2) {
      const first = !size;
      size = [u16(1), u16(3)];
      // The pane may have changed while it was connecting, with no size yet to change.
      if (first && (String(desktop(box.getBoundingClientRect())) !== String(asked) || scaling() !== scaled)) askSize();
      locks = ""; // a new connection: its lock keys are whatever the desktop had
      // A new connection with the keyboard here: right-click › Paste on it finds this computer's clipboard.
      if (focused) clip();
      screen.size(...size);
      showPointer();
      // A viewer who joins mid-stream may never get the status that says the desktop is up.
      if (peer) status = "";
      onconnected(true);
    } else if (b[0] === 3) paint(b.subarray(1));
    else if (b[0] === 8) {
      // Deflated on the way (src/rdp.rs `frame_msg`): inflated natively.
      const inflated = new Blob([b.subarray(1) as BlobPart]).stream().pipeThrough(new DecompressionStream("deflate"));
      const areas = new Uint8Array(await new Response(inflated).arrayBuffer());
      if (!gone) paint(areas);
    } else if (b[0] === 9) take(dv.getUint32(1, true));
    else if (b[0] === 10) areasIn(dv.getUint32(1, true), b[5], dv.getUint32(6, true), paint);
    else if (b[0] === 11) clipFiles = b[1] === 1;
    else if (b[0] === 4) {
      closed = b[1] === 1;
      const said = new TextDecoder().decode(b.subarray(2));
      // the word for a password prompt taken back, as a sentence
      status = said === "cancelled" ? _("Cancelled.") : SAID.includes(said) ? _(said) : said;
      // Ended, or not showing the desktop for now (reconnecting): its picture comes back with a size.
      if (closed || status) onconnected(false);
      onmeta({ cursor: null, title: "", alive: !closed, ended: false, lost: false, link: false, scrolled: false, images: [] });
    } else if (b[0] === 12) app.status = _(new TextDecoder().decode(b.subarray(1)));
    else if (b[0] === 5) onexit();
    else if (b[0] === 7) {
      pointer = b.slice();
      showPointer();
    } else if (b[0] === COOP_MSG_JPEG && peer) jpeg(b.subarray(1));
  }

  /** Changed areas back to back, `[x][y][w][h: u16][w*h RGBA pixels]`, into the picture; it's
   *  shown at the next display refresh. */
  function paint(areas: Uint8Array) {
    const dv = new DataView(areas.buffer, areas.byteOffset, areas.byteLength);
    const u16 = (at: number) => dv.getUint16(at, true);
    for (let at = 0; at + 8 <= areas.length; ) {
      const [x, y, w, h] = [u16(at), u16(at + 2), u16(at + 4), u16(at + 6)];
      const end = at + 8 + w * h * 4;
      if (end > areas.length) break;
      screen.put(x, y, w, h, areas.subarray(at + 8, end));
      at = end;
    }
    if (!queued) {
      queued = true;
      requestAnimationFrame(() => ((queued = false), screen.show()));
    }
  }

  /** The desktop's pointer as it last came (`[7]…`, src/rdp.rs `MSG_POINTER`). It becomes this
   *  computer's pointer over the picture, as in mstsc: one pointer, moving without delay. */
  let pointer: Uint8Array | null = null;
  function showPointer() {
    if (!pointer || !canvas) return;
    if (pointer[1] !== 2) return void (canvas.style.cursor = pointer[1] === 1 ? "none" : "");
    const dv = new DataView(pointer.buffer, pointer.byteOffset, pointer.byteLength);
    const [w, h, hx, hy] = [2, 4, 6, 8].map((at) => dv.getUint16(at, true));
    if (!w || !h || pointer.length < 10 + w * h * 4) return void (canvas.style.cursor = "none");
    const c = document.createElement("canvas");
    [c.width, c.height] = [w, h];
    c.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(pointer.slice(10, 10 + w * h * 4).buffer), w, h), 0, 0);
    // The picture is scaled to fit: the pointer is drawn at the same scale, its hot spot with it.
    const r = canvas.getBoundingClientRect();
    const [dw, dh] = size ?? [w, h];
    const scale = Math.min(r.width / dw, r.height / dh) || 1;
    const hot = (v: number, max: number) => Math.min(Math.round(v * scale), Math.max(0, Math.round(max * scale) - 1));
    if (scale > 1) {
      // Bigger (a desktop smaller than its pane, as while it is made larger): drawn at that size. A resolution
      // under 1x would do, but GTK's Wayland code divides by its whole part, 0, and takes xtermium down with it.
      // (128 pixels is the biggest pointer the engines take.)
      const k = Math.min(scale, 128 / Math.max(w, h));
      const big = document.createElement("canvas");
      [big.width, big.height] = [Math.max(1, Math.round(w * k)), Math.max(1, Math.round(h * k))];
      big.getContext("2d")!.drawImage(c, 0, 0, big.width, big.height);
      const at = (v: number, max: number) => Math.min(Math.round(v * k), max - 1);
      canvas.style.cursor = `url(${big.toDataURL()}) ${at(hx, big.width)} ${at(hy, big.height)}, default`;
      return;
    }
    // Smaller: image-set's resolution. Where it isn't taken, the plain picture stays.
    const url = c.toDataURL();
    canvas.style.cursor = `url(${url}) ${Math.min(hx, w - 1)} ${Math.min(hy, h - 1)}, default`;
    canvas.style.cursor = `image-set(url(${url}) ${1 / scale}x) ${hot(hx, w)} ${hot(hy, h)}, default`;
  }

  /** A website shared with you arrives as the whole page in a JPEG, with no size message first (src/coop.rs
   *  MSG_JPEG). It is decoded into the same surface, which CSS scales to fit; one decodes at a time and only
   *  the newest waits, so a slow decode never queues stale pages.
   *  ponytail: a read-back of the whole page per frame (4 a second at most); upload the bitmap as a texture
   *  if that shows up in a profile. */
  let latest: Uint8Array | null = null;
  let decoding = false;
  /** Its pictures come as JPEGs: someone else's website or BMC console, not a desktop. */
  let paged = false;
  async function jpeg(data: Uint8Array) {
    [latest, paged] = [data, true];
    if (decoding) return;
    decoding = true;
    while (latest) {
      const next: Uint8Array = latest;
      latest = null;
      try {
        const page = await createImageBitmap(new Blob([next as BlobPart], { type: "image/jpeg" }));
        const [w, h] = [page.width, page.height];
        const scratch = new OffscreenCanvas(w, h).getContext("2d", { willReadFrequently: true })!;
        scratch.drawImage(page, 0, 0);
        page.close();
        if (gone) break;
        if (!size || size[0] !== w || size[1] !== h) {
          size = [w, h];
          screen.size(w, h);
        }
        // The first page ends "starting…".
        if (status) [status, closed] = ["", false];
        onconnected(true);
        screen.put(0, 0, w, h, new Uint8Array(scratch.getImageData(0, 0, w, h).data.buffer));
        screen.show();
      } catch {
        // A frame that doesn't decode is skipped; the next one replaces it.
      }
    }
    decoding = false;
  }

  /** The memory the backend puts big frames in (src/pane.rs): its token, 0 before there is any. */
  let memory = 0;
  /** Takes the buffers of a new token, and says so once the tab has its number. */
  async function take(token: number) {
    if (memory) letGo(memory);
    memory = token;
    await received(token);
    while (!id && !gone && memory === token) await new Promise((r) => setTimeout(r, 20));
    if (!gone && memory === token) invoke("rdp_shared", { id, token }).catch(() => {});
  }

  /** Connecting again closed a shared tab: the new one is shared once it has its number. */
  let reshare = false;
  /** Attached (or opened) once already. */
  let attached = false;
  async function connect() {
    const [width, height] = desktop(box.getBoundingClientRect());
    const out = new Channel<unknown>(message);
    channel = out.id;
    [closed, status, size] = [false, _("starting…"), null];
    onconnected(false);
    onmeta({ cursor: null, title: "", alive: true, ended: false, lost: false, link: false, scrolled: false, images: [] });
    // One moving here is attached to (once: reconnecting opens anew); if it's gone, it opens anew.
    const to = attached ? 0 : attach;
    attached = true;
    asked = [0, 0];
    if (peer) {
      // Someone else's desktop: its frames come on this channel, and nothing here owns the tab.
      await invoke("coop_open_remote", { ringTab: peer, out }).catch(failed);
      id = peer;
    } else if (to && (await invoke<boolean>("tab_attach", { id: to, out }))) id = to;
    else {
      insecure = !tunneled();
      asked = [width, height];
      id = await startTab<number>("open_rdp", {
        session: $state.snapshot(session),
        out,
        width,
        height,
        scale: (scaled = scaling()),
      });
    }
    // Closed while starting: end it now (onDestroy found no id yet).
    if (gone) return void (!peer && invoke("close_tab", { id }));
    if (!peer) {
      onid(id);
      if (reshare) invoke("coop_share", { tab: id, on: true }).catch(failed);
      reshare = false;
    }
    // The keyboard was taken before the tab had its number: now the hook knows where keys go.
    if (focused) keys();
  }

  /** Pointer position in remote desktop pixels. */
  function remote(e: { clientX: number; clientY: number }): { x: number; y: number } {
    const r = canvas.getBoundingClientRect();
    const [w, h] = size ?? [1, 1];
    const scale = Math.min(r.width / w, r.height / h);
    const [ox, oy] = [(r.width - w * scale) / 2, (r.height - h * scale) / 2];
    const clamp = (v: number, max: number) => Math.max(0, Math.min(max - 1, Math.round(v)));
    return { x: clamp((e.clientX - r.left - ox) / scale, w), y: clamp((e.clientY - r.top - oy) / scale, h) };
  }

  /** Input goes one message after another: a quick tap's press and release must not swap places
   *  on the way (a Windows key released before it was pressed stays held on the desktop). */
  let queue: Promise<unknown> = Promise.resolve();
  const send = (ev: object) => {
    if (!id || closed || !mayDrive) return;
    const to = id;
    queue = queue.then(() => deliver(to, ev)).catch(() => {});
  };
  /** A viewer's keys, text and pointer go to the owner as the events rdp_input takes; their desktop (or VNC
   *  server, website or BMC console) handles them as it does its own, while the owner gave them control. */
  const deliver = (to: number, ev: object) => (peer ? invoke("coop_remote_input", { ringTab: peer, ev }) : invoke("rdp_input", { id: to, ev }));

  /** Where the pointer is over a tab in the ring, in desktop pixels, for the others to see (20 times a
   *  second at most; -1 when it leaves). */
  const pointing = throttle((x: number, y: number) => void (ringTab && invoke("coop_cursor", { tab: ringTab, col: x, row: y }).catch(() => {})), 50);
  /** A press over a tab in the ring: the others see a mark there. */
  const clicking = (e: PointerEvent) => {
    if (!ringTab || !size) return;
    const { x, y } = remote(e);
    invoke("coop_click", { tab: ringTab, col: x, row: y, button: e.button }).catch(() => {});
  };

  /** A mouse button went down or up over the picture. */
  function button(e: PointerEvent, down: boolean) {
    if (down) (clicking(e), e.button === 2 && clip());
    send({ t: "button", button: e.button, down, ...remote(e) });
  }

  /** Where a desktop pixel is in the box, in CSS pixels: the picture is centred and scaled to fit. */
  function pixelAt(x: number, y: number): [number, number] {
    const r = canvas.getBoundingClientRect();
    const [w, h] = size ?? [1, 1];
    const scale = Math.min(r.width / w, r.height / h);
    return [(r.width - w * scale) / 2 + x * scale, (r.height - h * scale) / 2 + y * scale];
  }

  const MODIFIERS = new Set(["ControlLeft", "ControlRight", "AltLeft", "AltRight", "ShiftLeft", "ShiftRight", "MetaLeft", "MetaRight"]);
  const LOCKS = ["CapsLock", "NumLock", "ScrollLock"];
  /** The lock keys' states the desktop has from us, "" until it has them. */
  let locks = "";
  /** Gives the desktop the lock keys' states here, when they differ from what it has. */
  function sync(e: KeyboardEvent | PointerEvent) {
    const [caps, num, scroll] = LOCKS.map((k) => e.getModifierState(k));
    if (!id || closed || `${caps}${num}${scroll}` === locks) return;
    locks = `${caps}${num}${scroll}`;
    send({ t: "sync", caps, num, scroll });
  }

  /** The Windows keys held, by code. WebKitGTK says neither of the two things other webviews do: it names
   *  these keys OSLeft and OSRight, and leaves `metaKey` off for the keys pressed with them. */
  const win = new Set<string>();
  /** Ctrl+Alt+End is held as the desktop's Delete. */
  let cad = false;

  /** What the input method has written since the caret on the desktop last moved by other means:
   *  it is kept in the field, since some (ibus-bamboo) reach back into it to put a tone on a
   *  letter, and `composed` types the difference. */
  let written = "";
  /** The caret moved on the desktop (a key of ours, a click): what was written is no longer before it. */
  function fresh() {
    if (!sink) return;
    [sink.value, written] = ["", ""];
  }
  /** The field changed: the desktop gets the same change, as Backspaces and text. */
  function composed() {
    const { back, text } = retype(written, sink.value);
    written = sink.value;
    if (dialogTakesKeys()) return fresh();
    for (let i = 0; i < back; i++) (send({ t: "key", code: "Backspace", down: true }), send({ t: "key", code: "Backspace", down: false }));
    if (text) send({ t: "text", text });
    // Nothing reaches back further than a word or two.
    if (written.length > 64) fresh();
  }

  function key(e: KeyboardEvent, down: boolean) {
    // An input method is at work on this key: what it writes comes as text (`composed`).
    if (e.isComposing || e.keyCode === 229 || e.key === "Process") return;
    e.preventDefault();
    // Shift or Caps Lock on the way to a letter moves nothing.
    if (down && !MODIFIERS.has(e.code) && !LOCKS.includes(e.code)) fresh();
    let code = e.code.replace(/^OS(?=Left|Right)/, "Meta");
    // Ctrl+Alt+End is Ctrl+Alt+Del on the desktop, as in mstsc: the real one never gets here
    // on Windows. The End let go is the Delete let go, whatever is still held by then.
    if (code === "End" && (down ? e.ctrlKey && e.altKey : cad)) {
      cad = down;
      code = "Delete";
    }
    const isWin = code === "MetaLeft" || code === "MetaRight";
    if (isWin) down ? win.add(code) : win.delete(code);
    // A dialog is open over the window: the key is its (a release still goes, nothing stays held).
    if (down && dialogTakesKeys()) return;
    // Gone (or it couldn't connect): R tries again; Return, Escape, Backspace or Ctrl+C close the tab.
    if (closed) {
      const quit = ["Enter", "Escape", "Backspace"].includes(e.key) || (e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey && e.code === "KeyC");
      if (down && e.key.toLowerCase() === "r") reconnect();
      else if (down && quit) onexit();
      return;
    }
    // Shift+Insert / Ctrl+Shift+V: type the local clipboard into the session.
    const paste = (e.shiftKey && e.code === "Insert") || (e.ctrlKey && e.shiftKey && e.code === "KeyV");
    // Shared desktops take nothing to or from a clipboard (the owner's app refuses it too, coop.rs
    // `desktop_ok`): a viewer's paste chord only says so. A website's and a BMC console's get the keys.
    if (paste && peer && !paged && !site) return void (down && (app.status = _("Copy and paste aren't available in shared desktops.")));
    if (paste && !peer) return down && send({ t: "paste" });
    // Files copied here can't cross this desktop's clipboard: they're uploaded, and the desktop hears no Ctrl+V,
    // which would paste what it had before. What is typed next waits for the answer (`queue`).
    if (takesFiles && down && e.ctrlKey && !e.altKey && !e.shiftKey) {
      const to = id;
      const files = () => invoke<string[]>("clipboard_files").catch(() => []);
      if (e.code === "KeyV") {
        if (e.repeat) return;
        queue = queue
          .then(async () => {
            const paths = await files();
            if (paths.length && String(paths) !== passed) {
              passed = String(paths);
              return onfiles?.(paths);
            }
            await deliver(to, { t: "clip" });
            await deliver(to, { t: "key", code, down });
          })
          .catch(() => {});
        return;
      }
      // Something is copied on the desktop: Ctrl+V means that from now on.
      if ((e.code === "KeyC" || e.code === "KeyX") && !e.repeat) queue = queue.then(async () => (passed = String(await files())));
    }
    // Ctrl+V pastes on the desktop: it gets what the clipboard here holds first, if that changed.
    if (down && !e.repeat && e.ctrlKey && e.code === "KeyV") clip();
    // The Windows keys stay this computer's unless the desktop may take them (Settings › Defaults › Remote desktop).
    if (!grabs && isWin) return;
    // The lock keys go over as their states here, not as presses that would toggle whatever the
    // desktop had (Num Lock on there would turn the arrows of a numpad here into digits).
    sync(e);
    if (LOCKS.includes(e.code)) return;
    // A held modifier repeats here; the desktop already has it down.
    if (down && e.repeat && MODIFIERS.has(code)) return;
    // An accent waiting for its letter: the next key's character comes with it (as "é"). RDP is
    // told of the key too: a server that is typed on by keys composes there (src/rdp.rs `keyed`).
    if (e.key === "Dead") return void (session.kind.type === "rdp" && send(down ? { t: "text", text: "", key: code } : { t: "key", code, down }));
    // Plain characters go as themselves (any layout), with the key that typed them for the servers
    // that are better typed on by key; everything else as scancodes.
    const sign = optionSign(e);
    const chord = (e.ctrlKey || e.altKey || e.metaKey || win.size) && !sign && !e.getModifierState("AltGraph");
    // The desktop has the Option of a Mac's sign ("@", "|") down as Alt, which would make Alt+@ of it. Ctrl
    // goes down in between: an Alt pressed and let go alone opens a menu there.
    // ponytail: Option held on for a chord after the sign (⌥F) is only the letter there until pressed again.
    if (down && sign)
      for (const [code, down] of [["ControlLeft", true], ["AltLeft", false], ["AltRight", false], ["ControlLeft", false]] as const) send({ t: "key", code, down });
    if (down && [...e.key].length === 1 && !chord) send({ t: "text", text: e.key, ...(!sign && { key: code }) });
    else send({ t: "key", code, down });
    // The page heard the key; what it means for the clipboard comes after it.
    const clips = site && down && !e.repeat && clipboardKey(e);
    if (clips) clipboard(clips);
  }

  /** Copy, cut and paste in someone else's website: between its page and this computer's clipboard, never
   *  the owner's (src/web.rs `GUEST`). In `queue`, so it stays between the keys before and after it. */
  function clipboard(what: "copy" | "cut" | "paste", text?: string) {
    if (!id || closed || !mayDrive) return;
    const ringTab = peer;
    queue = queue
      .then(async () => {
        if (what === "paste") {
          text ??= await navigator.clipboard.readText().catch(() => "");
          if (text) await invoke("coop_remote_paste", { ringTab, text });
          return;
        }
        const picked = await invoke<{ cut: boolean }>("coop_remote_select", { ringTab, a: [0, 0], b: [0, 0], block: false, unit: what === "cut" ? 1 : 0, copy: true });
        if (picked.cut) app.status = _("Copied the first 512 KB of the selection.");
      })
      .catch((e) => void (app.status = String(e)));
  }
  /** The same when it comes as such, not as keys: macOS gives ⌘C, ⌘X and ⌘V to the Edit menu before the page. */
  function clipped(e: ClipboardEvent) {
    if (!site || dialogTakesKeys()) return;
    e.preventDefault();
    const text = e.clipboardData?.getData("text/plain");
    // (WebKit empties the clipboard once this returns: a copy goes there after that.)
    setTimeout(() => clipboard(e.type as "copy" | "cut" | "paste", text));
  }

  // The Windows keys and the system's shortcuts (Win+E, Alt+Tab, Ctrl+Esc…) reach the desktop,
  // not this computer, while this view has the keyboard, if Settings › Defaults › Remote desktop says so:
  // the backend takes them from the system (src/rdp.rs `grab`); on Windows it sends them to the tab itself,
  // on Linux and macOS they come here as any other key.
  // Anywhere else in xtermium (settings, the sidebar, another pane) they're this computer's.
  // Not for a viewer's: its keys go to the owner (as they come here).
  /** The desktop may take them (on until the settings say otherwise). */
  const grabs = $derived(app.settings?.rdp_keyboard ?? true);
  /** The view has the keyboard. */
  let focused = false;
  const keys = () => invoke("desktop_keys", { id, on: focused && grabs && !!id && !peer });
  // The setting changed while this desktop has the keyboard.
  $effect(() => {
    void grabs;
    if (focused) keys();
  });

  /** The desktop gets to paste what the clipboard here holds (only what changed crosses, and
   *  only if Settings › Defaults › Remote desktop lets it). A viewer's would be the owner's. */
  const clip = () => void (!peer && send({ t: "clip" }));

  function wheel(e: WheelEvent) {
    e.preventDefault();
    // In notches of the desktop's wheel: one here is 100 pixels or 3 lines; trackpads send less.
    const scale = e.deltaMode === 1 ? 1 / 3 : e.deltaMode === 2 ? 3 : 1 / 100;
    send({ t: "wheel", dx: e.deltaX * scale, dy: -e.deltaY * scale });
  }

  /** The files this computer's clipboard held when they were uploaded, or when something was copied on the
   *  desktop since: Ctrl+V is the desktop's again until others are copied here.
   *  ponytail: the same files copied again here look the same; dropping them always uploads. */
  let passed = "";
  /** The desktop's clipboard takes files (an RDP server says so as it connects; KDE's own doesn't). */
  let clipFiles = $state(true);
  /** A desktop files can't be pasted on, whose tab can upload them: VNC's (not a guest's, nor one only
   *  looked at), and RDP's where the server's clipboard takes none. */
  const takesFiles = $derived((session.kind.type === "vnc" ? !session.kind.view_only : !clipFiles) && !peer && !!onfiles);
  /** Files are dragged over the desktop and may be dropped there (or, "off", not: the setting says no). */
  let dragging = $state<"" | "on" | "off">("");
  // Files dragged from the file manager onto the desktop are pasted where they're dropped: offered as
  // the shared clipboard, then a Ctrl+click there and Ctrl+V (src/rdp.rs `drop_files`). With several
  // views on screen (and the file panel beside them) the one under the pointer takes the drop.
  // Not a Co-op guest's (the owner's desktop takes no files from a guest). Where files can't be pasted
  // (`takesFiles`) the tab's file panel uploads them (`onfiles`).
  const unlistenDrop = getCurrentWebview().onDragDropEvent((e) => {
    const p = e.payload;
    const r = box.getBoundingClientRect();
    const [x, y] = "position" in p ? dropPoint(p.position, app.settings?.ui_scale) : [-1, -1];
    const over = x >= r.left && x < r.right && y >= r.top && y < r.bottom && !!size && !closed && !peer && (session.kind.type === "rdp" || takesFiles) && !dialogTakesKeys();
    const may = takesFiles || ((app.settings?.rdp_clipboard ?? 3) & 1) !== 0;
    dragging = over && (p.type === "enter" || p.type === "over") ? (may ? "on" : "off") : "";
    if (p.type !== "drop" || !over || !p.paths.length) return;
    if (takesFiles) return void onfiles?.(p.paths);
    const off = _("Turn on Settings › Defaults › Remote desktop › Shared clipboard, To the desktop, to drop files on a desktop.");
    if (!may) return void (app.status = off);
    const to = id;
    const at = remote({ clientX: x, clientY: y });
    // The backend checks the setting too (the one place every way in passes).
    const failed = (e: unknown) => (app.status = String(e).includes("Shared clipboard") ? off : _("The desktop didn't take the files. Drop them on a folder's window or on the desktop."));
    queue = queue.then(() => invoke("rdp_drop", { id: to, ...at, paths: p.paths }).catch(failed));
  });

  function reconnect() {
    if (onreconnect) return onreconnect();
    // Kept until a connection works: a try that fails leaves no tab to share.
    reshare ||= sharesAgain(app.coop.ring, app.coop.shared, id);
    if (!peer) invoke("close_tab", { id });
    id = 0;
    connect();
  }

  $effect(() => {
    if (active) sink.focus();
  });

  /** The picture is drawn for the pane's own pixels (surface.ts `fit`). */
  function room() {
    if (owed) drawn();
    const r = box.getBoundingClientRect();
    if (r.width >= 1 && r.height >= 1) screen.fit(Math.round(r.width * devicePixelRatio), Math.round(r.height * devicePixelRatio));
  }

  // Ask for the pane's size once it has stopped changing (dragging a splitter resizes it often).
  let resizeTimer = 0;
  function askSize() {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => {
      const r = box.getBoundingClientRect();
      if (!size || closed || peer || r.width < 50 || r.height < 50) return; // hidden or not connected yet; a viewer follows the owner
      const [width, height] = desktop(r);
      // A window moved to a screen scaled otherwise asks again, at the same size too.
      const scale = scaling();
      if (width !== size[0] || height !== size[1] || scale !== scaled) send({ t: "resize", width, height, scale: (scaled = scale) });
    }, 400);
  }
  const observer = new ResizeObserver(() => {
    room();
    askSize();
  });

  onMount(() => {
    screen = surface(canvas);
    observer.observe(box);
    connect();
  });
  /** The tab moves to another window: leaving this one doesn't end it. */
  let released = false;
  export function release(on = true) {
    released = on;
  }

  let gone = false;
  onDestroy(() => {
    gone = true;
    // Leaving for another window: nothing stays held (a focused view taken away gets no blur).
    send({ t: "release" });
    focused = false;
    keys();
    observer.disconnect();
    clearTimeout(resizeTimer);
    screen?.drop();
    if (memory) letGo(memory);
    unlistenDrop.then((f) => f());
    if (id && !released && !peer) invoke("close_tab", { id });
    if (peer && channel) invoke("coop_close_remote", { ringTab: peer, channel }).catch(() => {});
  });
</script>

<!-- A click beside the picture gives the view the keyboard too. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="rdp" bind:this={box} onpointerdown={(e) => e.target === box && sink.focus()} onmousedown={(e) => !(e.target as Element).closest("button") && e.preventDefault()}>
  <!-- The keyboard goes to a text field nobody sees, as a terminal's does: only there does an input
       method (Vietnamese, Japanese, a compose key) come up, and what it writes is typed on the desktop. -->
  <textarea
    bind:this={sink}
    class="sink"
    aria-label={_("remote desktop")}
    autocomplete="off"
    spellcheck="false"
    onkeydown={(e) => key(e, true)}
    onkeyup={(e) => key(e, false)}
    oninput={(e) => !(e as unknown as InputEvent).isComposing && composed()}
    oncompositionend={composed}
    oncopy={clipped}
    oncut={clipped}
    onpaste={clipped}
    onfocus={() => !dialogTakesKeys() && ((focused = true), keys(), clip(), onfocus())}
    onblur={() => (send({ t: "release" }), win.clear(), (focused = false), keys(), fresh())}
  ></textarea>
  <canvas
    bind:this={canvas}
    class:hidden={!size}
    onpointerdown={(e) => (sink.focus(), fresh(), canvas.setPointerCapture(e.pointerId), sync(e), button(e, true))}
    onpointerup={(e) => button(e, false)}
    onpointermove={(e) => {
      // A second button pressed or let go while one is held comes as a move, not as down or up.
      // e.buttons has the bits in another order than e.button's numbers.
      if (e.button >= 0) {
        const down = !!(e.buttons & [1, 4, 2, 8, 16][e.button]);
        if (down) fresh();
        button(e, down);
      }
      if (!move) requestAnimationFrame(() => move && (send({ t: "move", ...remote(move) }), (move = null)));
      move = e;
      if (ringTab && size) pointing(remote(e).x, remote(e).y);
    }}
    onpointerleave={() => ringTab && pointing(-1, -1)}
    onwheel={wheel}
  ></canvas>
  {#if ringTab && canvas}<CoopCursors tab={ringTab} at={pixelAt} />{/if}
  {#if agent && canvas && size}<AgentHand work={agent} at={pixelAt} />{/if}
  {#if dragging}
    <div class="dropping" class:off={dragging === "off"} role="status">
      <span>{dragging === "on" ? (takesFiles ? _("Drop to upload to the desktop's computer") : _("Drop to paste here on the desktop")) : _("The shared clipboard doesn't let files go to the desktop")}</span>
    </div>
  {/if}
  {#if status}
    <div class="status" class:over={size}>
      {#if !closed}<Icon name="loader-alt" size={32} spin />{/if}
      <div>{status}</div>
      {#if closed}<div class="weak"><Keys bare text={_("R reconnects; Return, Esc, Backspace or Ctrl+C close the tab")} /></div>{/if}
    </div>
  {/if}
  {#if insecure && !closed && session.kind.type === "vnc"}
    <div class="insecure" role="alert">
      <Icon name="error" color="var(--warn)" />
      <span>
        {_("VNC isn't encrypted: anyone on the way to {host} can watch this screen and read what you type. Connect through an SSH gateway or a tunnel.", { host: session.kind.host })}
      </span>
      <button class="flat icon-only" title={_("Dismiss")} aria-label={_("Dismiss")} onclick={() => ((insecure = false), sink.focus())}><Icon name="x" /></button>
    </div>
  {/if}
  <!-- Who drives a shared desktop. A guest always sees it (with the way to ask); the owner only while a guest drives or asks. -->
  {#if ringTab && !closed && (peer || controller || asks.length)}
    <div class="control" role="status">
      <Icon name="group" color={controller === me && me ? "var(--gold)" : undefined} />
      <span>
        {#if peer}
          {controller === me ? _("You have control.") : _("{name} has control.", { name: controller ? nameOf(controller) : ownerName })}
        {:else if controller}
          {_("{name} has control.", { name: nameOf(controller) })}
        {/if}
      </span>
      {#if peer}
        {#if controller === me}
          <button class="flat" onclick={() => ask(false)}>{_("Give control back")}</button>
        {:else if asks.some((a) => a.user_id === me)}
          <span class="weak">{_("Asked…")}</span>
          <button class="flat" onclick={() => ask(false)}>{_("Cancel")}</button>
        {:else}
          <button class="flat" onclick={() => ask(true)}>{_("Ask for control")}</button>
        {/if}
      {:else}
        {#if controller}<button class="flat" onclick={() => give("")}>{_("Take control")}</button>{/if}
        {#each asks as a (a.user_id)}
          <span class="asker">{_("{name} asks for control.", { name: nameOf(a.user_id) })}</span>
          <button class="flat" onclick={() => give(a.user_id)}>{_("Give control")}</button>
          <button class="flat" onclick={() => decline(a.user_id)}>{_("Not now")}</button>
        {/each}
      {/if}
    </div>
  {/if}
</div>

<style>
  .rdp {
    position: absolute;
    inset: 0;
    background: #0c0c0c;
    outline: none;
  }
  canvas {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }
  .hidden {
    visibility: hidden;
  }
  /* takes the keyboard, shows nothing (Terminal.svelte's) */
  .sink {
    position: absolute;
    left: 0;
    top: 0;
    width: 1px;
    height: 1px;
    opacity: 0;
    resize: none;
    border: 0;
    padding: 0;
    pointer-events: none;
  }
  .status {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 13px;
    /* a small tile: the sentence and its keys wrap inside it */
    padding: 0 13px;
    text-align: center;
    overflow-wrap: anywhere;
    font-size: var(--t-xxl);
    color: #ccc; /* over the picture's black, which doesn't follow the theme */
    pointer-events: none;
    /* what the session says (connecting, waiting for a picture, ended) arrives over the desktop */
    animation: fade-in var(--move) var(--ease-out);
  }
  /* Float over the desktop's top edge, in the app's colours. */
  .insecure,
  .control {
    position: absolute;
    top: 8px;
    inset-inline: 8px;
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 5px 8px;
    color: var(--fg);
    /* a floating layer's fill: `--raised` turns to a tint on a see-through window */
    background: rgba(var(--panel-rgb), var(--float-alpha));
    border: 1px solid var(--float-line);
    border-radius: var(--r-menu);
    box-shadow: var(--shadow-float);
    animation: float-in var(--move) var(--ease-out);
  }
  .insecure {
    border-color: color-mix(in srgb, var(--warn) 55%, var(--float-line));
  }
  .insecure span,
  .control > span:first-of-type {
    flex: 1;
    min-width: 0;
  }
  /* one line, its buttons small, under the VNC warning when both show */
  .control {
    align-items: center;
    flex-wrap: wrap;
    width: fit-content;
    max-width: calc(100% - 2 * 8px);
    inset-inline-start: 8px;
    inset-inline-end: auto;
    font-size: var(--t-s);
  }
  .control button {
    min-height: var(--row);
    padding: 0 5px;
  }
  .insecure ~ .control {
    top: calc(8px + var(--bar) + 8px);
  }
  /* Files dragged over the desktop: the drop target's amber edge and what a drop does. */
  .dropping {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: flex-end;
    justify-content: center;
    padding: 21px;
    outline: 1px solid var(--gold);
    outline-offset: -2px;
    pointer-events: none;
  }
  .dropping.off {
    outline-color: var(--warn);
  }
  .dropping span {
    padding: 5px 8px;
    color: var(--fg);
    background: rgba(var(--panel-rgb), var(--float-alpha));
    border: 1px solid var(--float-line);
    border-radius: var(--r-menu);
    box-shadow: var(--shadow-float);
  }
  /* Over the last picture (reconnecting, or the connection ended): dimmed so the words read. */
  .over {
    background: rgb(12 12 12 / 0.75);
  }
</style>
