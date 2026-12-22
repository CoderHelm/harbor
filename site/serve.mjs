/** Serves dist/ on this machine the way CloudFront does, headers included. `--watch` builds again on each change. */
import { createServer } from "node:http";
import { existsSync, readFileSync, statSync, watch } from "node:fs";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { CSP } from "./infra/headers.mjs";

const HERE = dirname(fileURLToPath(import.meta.url)), dist = join(HERE, "dist"), port = Number(process.env.PORT ?? 4720);
const TYPES = { ".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript", ".json": "application/json", ".svg": "image/svg+xml", ".png": "image/png", ".webp": "image/webp", ".woff2": "font/woff2", ".xml": "application/xml", ".md": "text/markdown; charset=utf-8", ".jpg": "image/jpeg", ".txt": "text/plain; charset=utf-8" };

if (process.argv.includes("--watch")) {
  const build = () => spawnSync(process.execPath, [join(HERE, "build.mjs")], { stdio: "inherit" });
  build();
  let wait;
  for (const dir of [HERE, join(HERE, "../docs")]) watch(dir, { recursive: true }, (_, file) => {
    if (/^(dist|node_modules|test)/.test(file ?? "")) return;
    clearTimeout(wait);
    wait = setTimeout(build, 80);
  });
}

createServer((request, response) => {
  const path = normalize(decodeURIComponent(new URL(request.url, "http://here").pathname));
  let file = join(dist, path);
  if (existsSync(file) && statSync(file).isDirectory()) {
    if (!path.endsWith("/")) return response.writeHead(301, { Location: `${path}/` }).end();
    file = join(file, "index.html");
  }
  const found = existsSync(file);
  if (!found) file = join(dist, "404.html");
  response.writeHead(found ? 200 : 404, { "Content-Type": TYPES[extname(file)] ?? "application/octet-stream", "Content-Security-Policy": CSP, "Cache-Control": "no-store" }).end(readFileSync(file));
}).listen(port, "127.0.0.1", () => console.log(`http://127.0.0.1:${port}`));
