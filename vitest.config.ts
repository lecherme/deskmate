import { defineConfig } from "vitest/config";

// Keeps vitest from picking up vite.config.ts, whose root is ui/.
export default defineConfig({ test: { include: ["test/**/*.test.ts"] } });
