import { getCurrentWebview } from "@tauri-apps/api/webview";
import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { ownWindow } from "./lib/actions";
import Detached from "./lib/Detached.svelte";
import { tooltips } from "./lib/tooltip";

// Website tabs are browser views with xtermium's own address reachable (http://tauri.localhost)
// and the same command rights as the main window (capabilities/default.json): a page that
// navigates its view there, or frames it, would start a second interface on the backend. Only
// xtermium's own windows run it.
if (!ownWindow(getCurrentWebview().label, window.top !== window)) throw new Error("not one of xtermium's windows");

// Keep the webview's own shortcuts (reload, print, find) and context menu out of the way:
// reloading would drop every open session.
window.addEventListener(
  "keydown",
  (e) => {
    // Shift+Tab on X11 has a key of its own (ISO_Left_Tab), which WebKitGTK has no name for: it is Tab to
    // all that listens after this.
    if (e.key === "Unidentified" && e.code === "Tab") Object.defineProperty(e, "key", { value: "Tab" });
    const k = e.key.toLowerCase();
    // Ctrl+Shift+arrows (⇧⌘ on macOS) would select page text; outside text fields they belong to the terminal.
    // a synthetic event aimed at the document has no element to ask
    const field = (e.target as HTMLElement).closest?.("input, select");
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.startsWith("Arrow") && !field) e.preventDefault();
    if (e.key === "F5" || e.key === "F7" || ((e.ctrlKey || e.metaKey) && ["r", "p", "f", "g", "j", "u"].includes(k))) {
      e.preventDefault();
    }
  },
  true,
);
window.addEventListener("contextmenu", (e) => {
  const t = e.target as HTMLElement;
  if (!t.closest?.("input, textarea")) e.preventDefault();
});

tooltips();

// A detached tab's window (src/main.rs `detach_tab`) shows just that terminal.
mount("__DETACHED__" in window ? Detached : App, { target: document.getElementById("app")! });
