import { defineConfig } from "@playwright/test";

// Harbor has to be running with the demo: `harbor demo` and then `harbor serve --sample-parts --members-listen 127.0.0.1:4601`.
export default defineConfig({
  testDir: "e2e",
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  reporter: process.env.CI ? [["github"], ["list"]] : "list",
  use: { baseURL: "http://127.0.0.1:4620", trace: "retain-on-failure" },
  webServer: { command: "npm run preview", url: "http://127.0.0.1:4620", reuseExistingServer: false },
});
