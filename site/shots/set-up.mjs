/**
 * Takes the pictures of the guide for installing and setting up, in light and dark, for a wide screen and for a phone.
 * The demo has no guide, so they come from your own Harbor at HARBOR_URL, and from the website, which has to be built and is always light.
 */
import { execFileSync, spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { ADDRESS } from "../../infra/lib/releases.mjs";
import { encoder, whole } from "./copy.mjs";

const root = join(import.meta.dirname, "../.."), own = process.env.HARBOR_URL ?? "http://127.0.0.1:4600", program = process.env.HARBOR_BIN ?? join(root, "target/debug/harbor");
const site = "http://127.0.0.1:4721", server = spawn(process.execPath, [join(root, "site/serve.mjs")], { stdio: "ignore", env: { ...process.env, PORT: "4721" } });
const browser = await chromium.launch(), looks = { locale: "en-US", timezoneId: "America/New_York" };
try {
  const door = await browser.newContext(looks), page = await door.newPage();
  await page.goto(execFileSync(program, ["sign-in-link", "grace@example.com", "--name", "Grace Lin", "--url", own]).toString().match(/https?:\/\/\S+/)[0]);
  await page.waitForURL((u) => u.pathname !== "/sign-in");
  const storageState = await door.storageState(), webp = await encoder(browser, .76);
  for (let n = 0; n < 40 && !(await fetch(`${site}/install/`).catch(() => undefined))?.ok; n++) await new Promise((r) => setTimeout(r, 250));

  for (const [name, at, heading, wide, high, phone] of [["set-up", `${own}/set-up`, "Set up Harbor", 880, 820, 760], ["install-page", `${site}/install/`, "Install Harbor", 1100, 980]]) for (const [size, width, height] of [["wide", wide, high], ...(phone ? [["phone", 390, phone]] : [])]) for (const colorScheme of at.startsWith(own) ? ["light", "dark"] : ["light"]) {
    const context = await browser.newContext({ ...looks, storageState, viewport: { width, height: 1000 }, deviceScaleFactor: 2, colorScheme, reducedMotion: "reduce" }), p = await context.newPage();
    // The website shows its button once it knows the newest release.
    await p.route(`${ADDRESS}/latest.json`, (route) => route.fulfill({ json: { version: "v1.2.3" }, headers: { "access-control-allow-origin": "*" } }));
    await p.goto(at);
    await p.getByRole("heading", { level: 1, name: heading }).waitFor();
    await p.waitForLoadState("networkidle");
    // The docs name no version, so the line with it is not in the picture.
    await p.evaluate(() => { document.activeElement?.blur?.(); document.getElementById("state")?.style.setProperty("visibility", "hidden"); scrollTo(0, 0); });
    const top = size === "wide" && at.startsWith(own) ? 0 : await p.evaluate(() => Math.round(document.querySelector("main").getBoundingClientRect().top)), end = await whole(p, top + height);
    await p.setViewportSize({ width, height: end });
    await p.waitForTimeout(300);
    writeFileSync(join(root, "docs/images", `${name}-${size}-${colorScheme}.webp`), await webp(await p.screenshot({ clip: { x: 0, y: top, width, height: end - top } })));
    console.log(`${name}-${size}-${colorScheme}`, width, end - top);
    await context.close();
  }
} finally {
  await browser.close();
  server.kill();
}
