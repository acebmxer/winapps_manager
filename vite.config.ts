import { defineConfig } from "vitest/config";

// Tauri expects a fixed dev port and must not have the screen cleared.
export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  // The window's code is tested in a simulated page (jsdom); no real window is opened.
  test: { environment: "jsdom", include: ["src/**/*.test.ts"] },
});
