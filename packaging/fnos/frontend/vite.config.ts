import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import babel from "@rolldown/plugin-babel";
import react, { reactCompilerPreset } from "@vitejs/plugin-react";

const repoRoot = fileURLToPath(new URL("../../../", import.meta.url));
const sourceRoot = fileURLToPath(new URL("../../../src/", import.meta.url));
const entryImporter = fileURLToPath(new URL("./main.tsx", import.meta.url));
const shim = (name: string) => fileURLToPath(new URL(`./shims/${name}.ts`, import.meta.url));

/**
 * Bare imports inside the original src/ resolve from this project's node_modules, not from
 * the desktop project's. The desktop's build configuration and node_modules are left alone.
 */
const resolveFromFrontend: Plugin = {
  name: "skykeep-fnos-resolve-frontend-deps",
  enforce: "pre",
  async resolveId(source, importer) {
    if (!importer || !importer.startsWith(sourceRoot)) return null;
    if (!source || source.startsWith(".") || source.startsWith("/") || source.startsWith("\0")) return null;
    if (source.startsWith("http:") || source.startsWith("https:") || source.startsWith("virtual:")) return null;
    if (source.startsWith("node:")) return null;
    // These two are the browser shims, not the desktop Tauri modules.
    if (source === "@tauri-apps/api/core" || source === "@tauri-apps/api/event") return null;
    return this.resolve(source, entryImporter, { skipSelf: true });
  },
};

export default defineConfig({
  base: "/app/skykeep/",
  resolve: {
    alias: {
      "@tauri-apps/api/core": shim("core"),
      "@tauri-apps/api/event": shim("event"),
    },
  },
  plugins: [
    resolveFromFrontend,
    react(),
    babel({ presets: [reactCompilerPreset({ panicThreshold: "all_errors" })] }),
  ],
  clearScreen: false,
  server: {
    port: 5274,
    strictPort: true,
    fs: { allow: [repoRoot] },
  },
  build: {
    target: "safari15",
    sourcemap: false,
    outDir: "dist",
  },
});
