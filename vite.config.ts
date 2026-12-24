import vue from "@vitejs/plugin-vue";
import { defineConfig } from "vite";

export default defineConfig({
  root: "ui",
  plugins: [vue()],
  build: { outDir: "../dist", emptyOutDir: true },
  // Tauri loads the dev server from this exact port (see src-tauri/tauri.conf.json).
  server: { port: 1420, strictPort: true },
});
