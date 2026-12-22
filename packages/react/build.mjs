// Two outputs from the same source: the package for React, and one script for sites without it.
import { execFileSync } from "node:child_process";
import { copyFileSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { build } from "vite";

const here = new URL(".", import.meta.url).pathname;
process.chdir(here);
const quiet = { configFile: false, logLevel: "warn", publicDir: false };
const minify = { minify: true, target: "es2022", copyPublicDir: false };

rmSync("dist", { recursive: true, force: true });
await build({
  ...quiet,
  build: { ...minify, outDir: "dist", lib: { entry: "src/index.ts", formats: ["es"], fileName: () => "index.js" }, rollupOptions: { external: [/^react/, /^@harborforclubs\/(client|hooks)/] } },
});
// Next and others keep server and browser code apart by this line.
writeFileSync("dist/index.js", `"use client";\n${readFileSync("dist/index.js", "utf8")}`);
const tsc = createRequire(import.meta.url).resolve("typescript/bin/tsc");
execFileSync(process.execPath, [tsc, "-p", "tsconfig.build.json"], { stdio: "inherit" });
copyFileSync("src/styles.css", "dist/styles.css");
copyFileSync("src/font.css", "dist/font.css");
copyFileSync("../../crates/harbor-server/src/developer/figtree.woff2", "dist/figtree.woff2");

await build({
  ...quiet,
  define: { "process.env.NODE_ENV": '"production"' },
  resolve: { alias: { "react/jsx-runtime": "preact/jsx-runtime", react: "preact/compat" } },
  build: { ...minify, outDir: "elements", emptyOutDir: true, lib: { entry: "src/elements.tsx", formats: ["iife"], name: "HarborElements", fileName: () => "harbor.js" } },
});
