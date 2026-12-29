// The server ports SSH tabs have open on this computer (src/ports.rs): every tab's, for the tabs'
// icons and the Tunnels window. The `ports` event says to read them again.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { newSession, type Session, type TabPorts } from "./api";

/** A forwarded port's address as the website session that shows it (a tab, or the browser, as Settings says). */
export function forwardedSession(url: string): Session {
  const session = newSession("browser", "", url.replace(/^\w+:\/\//, ""));
  (session.kind as Extract<Session["kind"], { type: "browser" }>).url = url;
  return session;
}

export const openPorts = $state<{ tabs: TabPorts[] }>({ tabs: [] });
export const readPorts = () => invoke<TabPorts[]>("ports_all").then((t) => void (openPorts.tabs = t), () => {});
export const portCount = (tab: number) => openPorts.tabs.find((t) => t.tab === tab)?.ports.length ?? 0;
listen("ports", readPorts);
readPorts();
