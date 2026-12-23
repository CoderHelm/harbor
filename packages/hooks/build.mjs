import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { build } from "vite";

process.chdir(new URL(".", import.meta.url).pathname);
rmSync("dist", { recursive: true, force: true });
await build({
  configFile: false, logLevel: "warn", publicDir: false,
  build: { minify: false, target: "es2022", outDir: "dist", lib: { entry: { index: "src/index.ts", "words/es": "src/words/es.ts", "words/fr": "src/words/fr.ts" }, formats: ["es"], fileName: (_, name) => `${name}.js` }, rollupOptions: { external: [/^react/, /^@harborforclubs\//, "uqr"] } },
});
// Next and others keep server and browser code apart by this line.
writeFileSync("dist/index.js", `"use client";\n${readFileSync("dist/index.js", "utf8")}`);
execFileSync(process.execPath, [createRequire(import.meta.url).resolve("typescript/bin/tsc"), "-p", "tsconfig.build.json"], { stdio: "inherit" });
