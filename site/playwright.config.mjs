import { defineConfig } from "@playwright/test";
const port = Number(process.env.PORT ?? 4721);
export default defineConfig({
  testDir: "test", testMatch: "*.spec.mjs", workers: 1, timeout: 90_000, reporter: "list",
  use: { baseURL: `http://127.0.0.1:${port}`, contextOptions: { reducedMotion: "reduce" } },
  webServer: { command: "node build.mjs && node serve.mjs", port, env: { PORT: String(port) }, reuseExistingServer: false },
});
