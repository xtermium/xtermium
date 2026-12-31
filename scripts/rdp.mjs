// Builds the RDP helper (rdp/, its own crate) and puts it where Tauri takes sidecars from:
// binaries/xtermium-rdp-<target triple>. Tauri then copies it next to xtermium in every build
// and ships it in the installers. On Windows also Microsoft's console host (`conpty`).
import { execFileSync, execSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const host = /host: (\S+)/.exec(execSync("rustc -vV").toString())[1];
// Tauri sets this for its before-commands when building with --target.
const triple = process.env.TAURI_ENV_TARGET_TRIPLE ?? host;
const ext = process.platform === "win32" ? ".exe" : "";
// The shared target dir, or CARGO_TARGET_DIR if set. Resolved here: cargo would resolve a
// relative CARGO_TARGET_DIR from rdp/, and we'd copy an old helper from target/.
const target = resolve(process.env.CARGO_TARGET_DIR ?? "target");
mkdirSync("binaries", { recursive: true });

// Builds for one triple and returns the path of the helper.
function build(t) {
  const flag = t === host ? "" : ` --target ${t}`;
  execSync(`cargo build --release${flag}`, { cwd: "rdp", stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: target } });
  const out = `${target}/${t === host ? "" : `${t}/`}release/xtermium-rdp${ext}`;
  copyFileSync(out, `binaries/xtermium-rdp-${t}${ext}`);
  return out;
}

// The console host of Windows Terminal, which portable-pty takes over the system's own when it is
// next to the app: it passes a program's output on instead of drawing it again (measured: 15 to 52
// MB/s, a third of the processor time). Microsoft's files as they come, signed by them; MIT
// (assets/LICENSE-conpty). A new version: change both constants.
const CONPTY = "1.25.261218001";
const CONPTY_SHA256 = "86e2d70f26646b6d717471d31d3c66651de9c2d96fd3e893a798e1682c9054ed";
async function conpty() {
  const mark = "binaries/conpty.version";
  const files = { "conpty.dll": "runtimes/win-x64/native/conpty.dll", "OpenConsole.exe": "build/native/runtimes/x64/OpenConsole.exe" };
  if (existsSync(mark) && readFileSync(mark, "utf8") === CONPTY && Object.keys(files).every((f) => existsSync(`binaries/${f}`))) return;
  const id = "microsoft.windows.console.conpty";
  const r = await fetch(`https://api.nuget.org/v3-flatcontainer/${id}/${CONPTY}/${id}.${CONPTY}.nupkg`);
  if (!r.ok) throw new Error(`${id} ${CONPTY}: ${r.status}`);
  const zip = Buffer.from(await r.arrayBuffer());
  const sum = createHash("sha256").update(zip).digest("hex");
  if (sum !== CONPTY_SHA256) throw new Error(`${id} ${CONPTY} isn't the file it was: ${sum}`);
  const dir = mkdtempSync(join(tmpdir(), "conpty-"));
  writeFileSync(join(dir, "it.zip"), zip);
  // Windows' own tar, which reads zips (Git's doesn't).
  execFileSync(join(process.env.SystemRoot, "System32", "tar.exe"), ["-xf", "it.zip", ...Object.values(files)], { cwd: dir });
  for (const [to, from] of Object.entries(files)) copyFileSync(join(dir, from), `binaries/${to}`);
  rmSync(dir, { recursive: true });
  writeFileSync(mark, CONPTY);
}

if (process.platform === "win32") await conpty();
if (triple === "universal-apple-darwin") {
  const arm = build("aarch64-apple-darwin");
  const x86 = build("x86_64-apple-darwin");
  execSync(`lipo -create -output binaries/xtermium-rdp-${triple} "${arm}" "${x86}"`, { stdio: "inherit" });
} else {
  build(triple);
}
