import { defineConfig } from "vite";

/**
 * The service worker, as one classic script at the root of `dist/`: a worker
 * controls only its own path and below, and module workers do not run
 * everywhere an app installs. Built by Vite, as the page is, from the same
 * sources.
 */
export default defineConfig({
  build: {
    outDir: "dist",
    emptyOutDir: false,
    copyPublicDir: false,
    lib: {
      entry: "frontend/sw.ts",
      formats: ["iife"],
      name: "sw",
      fileName: () => "sw.js",
    },
  },
});
