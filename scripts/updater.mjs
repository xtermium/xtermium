// latest.json, which an installed xtermium reads to update itself (src/updater.rs): for each system and
// kind of package, where the new one is and its signature. release.yml has tauri-action make it;
// nightly.yml runs this over the files it's about to publish:
//   node scripts/updater.mjs <folder> <version> <commit> <download address>
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

/** The packages that can replace themselves, by the end of their names, and whom each is for. The plain
 *  `windows-x86_64` is for an installation that doesn't say which installer made it. */
const FOR = [
  ["-setup.exe", ["windows-x86_64", "windows-x86_64-nsis"]],
  [".msi", ["windows-x86_64-msi"]],
  [".AppImage", ["linux-x86_64", "linux-x86_64-appimage"]],
  // One app for both Macs.
  [".app.tar.gz", ["darwin-aarch64", "darwin-x86_64", "darwin-aarch64-app", "darwin-x86_64-app"]],
];

/** `files`: name → signature, for the packages that have one. */
export function manifest(files, version, commit, base, date) {
  const platforms = {};
  for (const [end, keys] of FOR) {
    const name = [...files.keys()].find((n) => n.endsWith(end));
    if (!name) throw new Error(`no signed ${end}`);
    for (const key of keys) platforms[key] = { signature: files.get(name), url: `${base}/${name}` };
  }
  // A nightly build knows a later one by the commit here.
  return { version, notes: `Nightly build of main at ${commit}.`, pub_date: date, platforms };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [dir, version, commit, base] = process.argv.slice(2);
  const signed = readdirSync(dir).filter((f) => f.endsWith(".sig"));
  const files = new Map(signed.map((f) => [f.slice(0, -4), readFileSync(join(dir, f), "utf8").trim()]));
  writeFileSync(join(dir, "latest.json"), JSON.stringify(manifest(files, version, commit, base, new Date().toISOString()), null, 2) + "\n");
}
