import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// `class:` and `{@const}` are deprecated since Svelte 5.62; 339 places use them.
// They still work, so the check stays quiet about these two until they are migrated.
const LATER = ["class_directive_deprecated", "const_tag_deprecated"];

// The UI lives in ui/ and builds to dist/, which tauri.conf.json bundles into the app.
export default defineConfig({
  root: "ui",
  plugins: [svelte({ compilerOptions: { warningFilter: (w) => !LATER.includes(w.code) } })],
  clearScreen: false,
  // No PostCSS; an inline config stops Vite searching parent folders for one.
  css: { postcss: {} },
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/target/**", "**/src/**", "**/rdp/**"] } },
  build: { outDir: "../dist", emptyOutDir: true, target: "es2022" },
});
