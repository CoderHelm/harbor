import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "e2e",
  workers: 3,
  forbidOnly: Boolean(process.env.CI),
  reporter: process.env.CI ? [["github"], ["list"]] : "list",
  use: { baseURL: process.env.HARBOR_URL ?? "http://127.0.0.1:4600", trace: "retain-on-failure" },
});
