import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: ".",
  testMatch: "*.spec.ts",
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  reporter: process.env.CI ? [["github"], ["list"]] : "list",
  use: { baseURL: "http://127.0.0.1:4621" },
  webServer: { command: "npx vite --config browser/vite.config.ts", cwd: "..", url: "http://127.0.0.1:4621/browser/index.html", reuseExistingServer: false },
});
