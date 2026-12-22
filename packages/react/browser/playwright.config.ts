import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: ".",
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  reporter: process.env.CI ? [["github"], ["list"]] : "list",
  projects: [
    { name: "react", testMatch: "components.spec.ts", use: { baseURL: "http://127.0.0.1:4621" } },
    { name: "native", testMatch: "native.spec.ts", use: { baseURL: "http://127.0.0.1:4622", viewport: { width: 390, height: 844 } } },
  ],
  webServer: [
    { command: "npx vite --config browser/vite.config.ts", cwd: "..", url: "http://127.0.0.1:4621/browser/index.html", reuseExistingServer: false },
    { command: "npx vite --config browser/vite.config.ts", cwd: "..", env: { NATIVE: "1" }, url: "http://127.0.0.1:4622/browser/index.html", reuseExistingServer: false },
  ],
});
