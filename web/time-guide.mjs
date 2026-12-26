import { chromium } from "@playwright/test";
const link = process.env.LARGE_LINK, base = new URL(link).origin, b = await chromium.launch(), c = await b.newContext(), p = await c.newPage();
await p.goto(link); await p.waitForURL((u) => u.pathname !== "/sign-in");
for (const path of ["/v1/setup", "/v1/session", "/v1/clubs"]) {
  const took = []; let last;
  for (let n = 0; n < 41; n++) { const from = performance.now(), r = await c.request.get(base + path); last = await r.json(); took.push(performance.now() - from); if (!r.ok()) throw new Error(`${path} ${r.status()}`); }
  const [first, ...rest] = took; rest.sort((x, y) => x - y);
  console.log(`TIME ${path}: first ${first.toFixed(0)} ms, usual ${rest[20].toFixed(0)} ms, 95 of 100 within ${rest[37].toFixed(0)} ms`);
  if (path === "/v1/setup") for (const s of last.steps) console.log(`  ${s.code}: ${s.state}. ${s.found}`);
}
await b.close();
