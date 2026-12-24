// Reads the metadata from a page of another origin in a real browser.
import { createServer } from "node:http";
import { createRequire } from "node:module";
const { chromium } = createRequire(process.cwd() + "/web/package.json")("@playwright/test");
const site = createServer((_, r) => r.writeHead(200, { "content-type": "text/html" }).end("<p>elsewhere")).listen(45991, "127.0.0.1");
const b = await chromium.launch(), p = await b.newPage();
await p.goto("http://127.0.0.1:45991/");
const ask = (path, credentials) => p.evaluate(async ([u, credentials]) => { try { const r = await fetch(u, { credentials }); return [r.status, (await r.text()).slice(0, 60)]; } catch (e) { return String(e); } }, [process.env.HARBOR_URL + path, credentials]);
const about = "/.well-known/oauth-authorization-server";
console.log("metadata", await ask(about, "omit"));
console.log("metadata with cookies", await ask(about, "include"));
console.log("session", await ask("/v1/session", "omit"));
await b.close(); site.close();
