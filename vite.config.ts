import { defineConfig } from "vite";

export default defineConfig({
  build: { outDir: "dist", target: "es2021", assetsInlineLimit: 0, modulePreload: { polyfill: false } },
  server: { port: 1420, strictPort: true },
});
