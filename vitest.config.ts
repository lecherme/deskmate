import vue from "@vitejs/plugin-vue";
import { defineConfig } from "vitest/config";

// Keeps vitest from picking up vite.config.ts, whose root is ui/.
// app.test.ts runs App.vue, which has to be compiled as for a browser.
export default defineConfig({
  plugins: [vue()],
  test: { include: ["test/**/*.test.ts"], testTransformMode: { web: ["**/test/app.test.ts"] } },
});
