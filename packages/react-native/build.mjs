import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { createRequire } from "node:module";
import { build } from "vite";

process.chdir(new URL(".", import.meta.url).pathname);
rmSync("dist", { recursive: true, force: true });
await build({
  configFile: false, logLevel: "warn", publicDir: false,
  build: { minify: false, target: "es2022", outDir: "dist", lib: { entry: "src/index.ts", formats: ["es"], fileName: () => "index.js" }, rollupOptions: { external: [/^react/, /^@harborforclubs\//] } },
});
execFileSync(process.execPath, [createRequire(import.meta.url).resolve("typescript/bin/tsc"), "-p", "tsconfig.build.json"], { stdio: "inherit" });
