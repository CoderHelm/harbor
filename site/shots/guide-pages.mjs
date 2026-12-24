

import { chromium } from "@playwright/test";
const out = import.meta.dirname;
const b = await chromium.launch();
for (const [w, mode] of [[390,"off"],[1728,"off"],[1728,"ready"],[2560,"ready"],[1100,"cert"],[390,"cert"]]) {
  const c = await b.newContext({ viewport: { width: w, height: 1000 }, bypassCSP: true, deviceScaleFactor: 1 });
  const p = await c.newPage(); p.on("pageerror", e => console.log("ERR", e.message));
  await p.route("https://harborforclubs-releases*/**", r => mode === "off" ? r.fulfill({ status: 403 }) : r.fulfill({ json: { version: "v1.2.3" }, headers: { "access-control-allow-origin": "*" } }));
  await p.goto("http://127.0.0.1:4720/install/");
  if (mode === "cert") { await p.getByText("A domain somewhere else").click(); await p.fill("#host", "https://x"); await p.fill("#certificate", "abc"); await p.getByText("By itself", { exact: true }).click(); await p.locator("#launch-off").click(); }
  if (w === 2560) { await p.getByText("A domain in Route 53").click(); await p.fill("#host", "harbor.example.com"); await p.fill("#zone", "Z0EXAMPLE"); await p.getByText("Keep a standby").click(); }
  await p.evaluate(() => scrollTo(0, 0)); await p.waitForTimeout(300);
  console.log(w, mode, await p.locator("#state").textContent(), await p.locator("#launch").getAttribute("href"));
  await p.screenshot({ path: `${out}/page-${w}-${mode}.png`, fullPage: true });
  await c.close();
}
await b.close();
