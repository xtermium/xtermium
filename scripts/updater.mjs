// latest.json, which an installed xtermium reads to update itself (src/updater.rs): for each system and
// kind of package, where the new one is and its signature. release.yml has tauri-action make it;
// nightly.yml runs this over the files it's about to publish:
//   node scripts/updater.mjs <folder> <version> <commit> <download address> [the latest.json before]
// The last one only when GitHub had no Mac to build on: macOS keeps the build it has.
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

/** `files`: name → signature, for the packages that have one. `before`: the manifest macOS is taken
 *  from when `files` has nothing for it. */
export function manifest(files, version, commit, base, date, before) {
  const platforms = {};
  // A nightly build knows a later one by the commit here.
  let notes = `Nightly build of main at ${commit}.`;
  for (const [end, keys] of FOR) {
    const name = [...files.keys()].find((n) => n.endsWith(end));
    if (!name && before && end === ".app.tar.gz") {
      // Its own commit, or the one it was still at. Seven digits, not all of them: an installed
      // xtermium looks for its whole commit, and Windows and Linux at this one do have a later build
      // (src/support.rs `is_latest_nightly`).
      const at = /macOS build is still the one of main at (\w{7})/.exec(before.notes) ?? /main at (\w{7})/.exec(before.notes);
      if (!at) throw new Error("no commit in the manifest before");
      notes += `\nThe macOS build is still the one of main at ${at[1]}: GitHub had no Mac free for this one.`;
      // A signature names its version, so one from before a release fits no longer.
      if (before.version === version) for (const key of keys) if (before.platforms[key]) platforms[key] = before.platforms[key];
      continue;
    }
    if (!name) throw new Error(`no signed ${end}`);
    for (const key of keys) platforms[key] = { signature: files.get(name), url: `${base}/${name}` };
  }
  return { version, notes, pub_date: date, platforms };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [dir, version, commit, base, before] = process.argv.slice(2);
  const signed = readdirSync(dir).filter((f) => f.endsWith(".sig"));
  const files = new Map(signed.map((f) => [f.slice(0, -4), readFileSync(join(dir, f), "utf8").trim()]));
  const old = before && JSON.parse(readFileSync(before, "utf8"));
  writeFileSync(join(dir, "latest.json"), JSON.stringify(manifest(files, version, commit, base, new Date().toISOString(), old), null, 2) + "\n");
}
