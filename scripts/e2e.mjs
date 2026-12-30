// The built app, started on a data folder of its own and used as a person and a script would: the page comes up,
// a session is saved and still there after a restart, and the command line opens a shell and reads what it prints.
//   node scripts/e2e.mjs <xtermium.exe>          (scripts/check.sh release)
import assert from "node:assert/strict";
import { execFile, spawn, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const exe = process.argv[2];
const dir = mkdtempSync(join(tmpdir(), "xtermium-e2e-"));
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const free = () => new Promise((r) => { const s = createServer().listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => r(port)); }); });
const [debug, port] = [await free(), await free()];
const env = { ...process.env, XTERMIUM_HOME: join(dir, "home"), WEBVIEW2_USER_DATA_FOLDER: join(dir, "webview"), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${debug}` };
// What a shell run by an agent or another xtermium sets.
for (const k of ["XTERMIUM_PROFILE", "XTERMIUM_TOKEN", "NO_COLOR"]) delete env[k];

let app;
/** Starts the app; what it gives runs a script in its page. */
async function start() {
  app = spawn(exe, { env, stdio: "ignore" });
  for (let i = 0; i < 120; i++) {
    await wait(500);
    const list = await fetch(`http://127.0.0.1:${debug}/json`).then((r) => r.json()).catch(() => []);
    const page = list.find((t) => t.type === "page" && t.url.includes("tauri.localhost"));
    if (!page) continue;
    const ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((r, no) => ((ws.onopen = r), (ws.onerror = no)));
    let n = 0;
    const js = (body) =>
      new Promise((done, no) => {
        const id = ++n;
        ws.addEventListener("message", function hear(m) {
          const { id: of, result } = JSON.parse(m.data);
          if (of !== id) return;
          ws.removeEventListener("message", hear);
          if (result.exceptionDetails) no(new Error(result.exceptionDetails.exception?.description ?? "the page's script failed"));
          else done(result.result.value);
        });
        const expression = `(async () => { const invoke = window.__TAURI_INTERNALS__.invoke; ${body} })()`;
        ws.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
      });
    for (let k = 0; k < 60; k++) if (await js("return !!document.querySelector('.titlebar')")) return js;
      else await wait(250);
  }
  throw new Error("the app's page didn't come up");
}
/** Ends this app alone, and the programs it started. */
async function stop() {
  spawnSync("taskkill", ["/F", "/T", "/PID", String(app.pid)]);
  await wait(1500);
}
const cli = async (...args) => JSON.parse((await promisify(execFile)(exe, args, { env, timeout: 30_000 })).stdout);

try {
  let js = await start();
  // (A script is asked about by default, and nobody is here to answer.)
  await js(`const b = await invoke('boot');
    b.store.session.push({ name: 'kept', folder: 'E2E', kind: { type: 'ssh', host: '192.0.2.1', port: 22, user: 'sotiris', key: '' } });
    await invoke('save_store', { store: b.store, workspace: b.workspace });
    await invoke('save_settings', { settings: { ...b.settings, automation: true, automation_port: ${port}, agent_rule: "allow" } });`);
  console.log("ok  starts, saves a session");
  await stop();

  js = await start();
  const kept = await js("return (await invoke('boot')).store.session.map((s) => [s.name, s.folder, s.kind.host])");
  assert.deepEqual(kept, [["kept", "E2E", "192.0.2.1"]]);
  assert.ok(await js("return document.body.innerText.length > 0"));
  console.log("ok  the session is there after a restart");

  const { sessions } = await cli("sessions");
  assert.equal(sessions[0].name, "kept");
  const { tab } = await cli("open", "--shell", "cmd.exe");
  const said = await promisify(execFile)(exe, ["run", String(tab), "echo e2e-%OS%", "--until", "^e2e-Windows"], { env, timeout: 30_000 });
  assert.match(said.stdout, /e2e-Windows_NT/);
  await cli("close", String(tab));
  console.log("ok  the command line opens a shell, runs a command and reads it");
} finally {
  await stop();
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
}
