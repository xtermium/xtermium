// The profiles on this computer (src/profiles.rs): separate data folders, each run by an xtermium
// of its own. Which there are, and which this window belongs to.
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { failed } from "./state.svelte";

export type Profile = {
  id: string;
  name: string;
  /** `#rrggbb`, or "" for none. */
  color: string;
  folder: string;
  /** In a folder picked elsewhere, not in xtermium's own. */
  elsewhere: boolean;
  /** Its folder isn't there now. */
  missing: boolean;
  open: boolean;
};

export const profiles = $state({
  current: "default",
  /** The one a plain start opens: an id, or `last`. */
  start: "default",
  list: [] as Profile[],
  /** Why the list can't be read. */
  error: "",
});

export const loadProfiles = () =>
  invoke<{ current: string; start: string; list: Profile[] }>("profiles").then(
    (p) => void Object.assign(profiles, p, { error: "" }),
    (e) => void (profiles.error = String(e)),
  );

export const openProfile = (id: string) => invoke("profile_open", { id }).then(loadProfiles, failed);

// Another profile's window may have changed them meanwhile.
loadProfiles();
getCurrentWindow().onFocusChanged((e) => e.payload && loadProfiles());
