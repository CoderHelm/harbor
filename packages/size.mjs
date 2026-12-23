// What a visitor downloads, with gzip. Fails when it grows past the limit without somebody deciding so.
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { build } from "vite";

const kb = (bytes) => (gzipSync(bytes).length / 1024).toFixed(1);
const whole = await build({
  configFile: false, logLevel: "error", publicDir: false,
  build: { write: false, minify: true, target: "es2022", lib: { entry: "react/dist/index.js", formats: ["es"], fileName: "x" }, rollupOptions: { external: [/^react/] } },
});
const client = await build({
  configFile: false, logLevel: "error", publicDir: false,
  build: { write: false, minify: true, target: "es2022", lib: { entry: "client/dist/index.js", formats: ["es"], fileName: "x" } },
});
const rows = [
  ["@harborforclubs/client", client[0].output[0].code, 7],
  ["@harborforclubs/react with the hooks and the client, without React", whole[0].output[0].code, 26],
  ["styles.css", readFileSync("react/dist/styles.css"), 4],
  ["harbor.js, everything for a site without React", readFileSync("react/elements/harbor.js"), 38],
];
let over = false;
for (const [name, bytes, most] of rows) {
  const size = kb(bytes);
  over ||= Number(size) > most;
  console.log(`${size.padStart(6)} kB of ${most}  ${name}`);
}
if (over) process.exit(1);
