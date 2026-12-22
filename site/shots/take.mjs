/**
 * Takes every product picture on the site from Harbor itself, light and dark, wide and phone.
 *
 *   python3 shots/old_system.py /tmp/old
 *   HARBOR_BIN=../target/debug/harbor HARBOR_URL=http://127.0.0.1:4711 node shots/take.mjs /tmp/old
 *
 * Harbor has to be running there on an empty database, with the same DATABASE_URL set here.
 */
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";

const from = process.argv[2];
const base = process.env.HARBOR_URL ?? "http://127.0.0.1:4711";
const bin = process.env.HARBOR_BIN ?? "../target/debug/harbor";
const out = new URL("../static/shots/", import.meta.url).pathname;
mkdirSync(out, { recursive: true });

const browser = await chromium.launch();
const context = await browser.newContext({ deviceScaleFactor: 2, locale: "en-US", timezoneId: "America/New_York", reducedMotion: "reduce", bypassCSP: true });
const page = await context.newPage();
const press = await context.newPage();

async function webp(png) {
  return press.evaluate(async (data) => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    canvas.getContext("2d").drawImage(bitmap, 0, 0);
    const bytes = new Uint8Array(await (await canvas.convertToBlob({ type: "image/webp", quality: 0.86 })).arrayBuffer());
    let text = "";
    for (const b of bytes) text += String.fromCharCode(b);
    return btoa(text);
  }, png.toString("base64"));
}

/** One picture, four ways. `parts` are the elements it spans. `tall` cuts it off after so many pixels. */
async function shot(name, parts, { wide = 1100, phone = 390, tall = {}, pad = 0 } = {}) {
  for (const [size, width] of [["wide", wide], ["phone", phone]]) {
    if (!width) continue;
    await page.setViewportSize({ width, height: size === "wide" ? 900 : 844 });
    for (const colorScheme of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme });
      await page.evaluate(() => { document.activeElement?.blur(); window.scrollTo(0, 0); });
      await page.waitForTimeout(250);
      const boxes = [];
      for (const part of parts) boxes.push(await (typeof part === "string" ? page.locator(part).first() : part).boundingBox());
      const x = Math.min(...boxes.map((b) => b.x)) - pad, y = Math.min(...boxes.map((b) => b.y)) - pad;
      const clip = { x, y, width: Math.max(...boxes.map((b) => b.x + b.width)) + pad - x, height: Math.min(tall[size] ?? Infinity, Math.max(...boxes.map((b) => b.y + b.height)) + pad - y) };
      writeFileSync(join(out, `${name}-${size}-${colorScheme}.webp`), Buffer.from(await webp(await page.screenshot({ clip, fullPage: true, animations: "disabled" })), "base64"));
    }
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  console.log(name);
}

const signIn = async (email, name) => {
  await page.goto("about:blank");
  await page.goto(execFileSync(bin, ["sign-in-link", email, "--name", name, "--url", base]).toString().match(/https?:\/\/\S+/)[0]);
  await page.waitForURL(`${base}/`);
};
const panel = (title) => page.locator(".panel", { has: page.getByRole("heading", { name: title }) });
/** One of the questions beside the files. */
const answer = (label, value) => page.getByLabel(label).selectOption(value);

await page.setViewportSize({ width: 1280, height: 900 });
await signIn("odile@example.com", "Odile Marchetti");

await page.goto(`${base}/move`);
await shot("drop", [panel("Bring data in")], { wide: 1000 });
await page.getByTestId("files").setInputFiles(["Members.xlsx", "Agreements.csv", "Balances due.csv", "Staff notes.csv"].map((f) => join(from, f)));
await page.getByText("What the files do not say").waitFor();
await page.getByLabel("What do you call the old system?").fill("Old system");
await answer("Currency", "USD");
await answer(/A balance of/, "owed");
await page.waitForTimeout(900);
await page.addStyleTag({ content: ".finish { opacity: 0 !important; } .beside { position: static !important; } .example, .example * { max-height: none !important; }" });
await shot("match-members", [panel("Members.xlsx")], { wide: 1100, tall: { wide: 654, phone: 620 } });
await shot("match-questions", [panel("What the files do not say")], { wide: 560 });
// The one column it left that matters: whose child is whose.
await panel("Members.xlsx").locator("summary").click();
await answer("Parent No is", "guardian_id");
await answer(/Winter pause/, "frozen");
await page.waitForTimeout(900);
await shot("match-example", [panel("How they will look in Harbor")], { wide: 1100 });
await page.getByRole("button", { name: "Check every row" }).evaluate((b) => b.click());
await page.getByRole("button", { name: /^Load / }).waitFor({ timeout: 60_000 });
await page.waitForTimeout(400);
await shot("refused", [panel("Rows to look at")], { wide: 1000 });
await page.getByRole("button", { name: /^Load / }).click();
await page.getByText("Every row is accounted for").waitFor({ timeout: 120_000 });
await page.waitForTimeout(400);
await shot("proof", [".standing", panel("Money, in your files and in Harbor")], { wide: 1040 });

execFileSync(bin, ["import", "run", `${from}-later`]);
await signIn("omar@example.com", "Omar Haddad");
await page.waitForTimeout(500);
await shot("overview", ["#main"], { wide: 1280, tall: { wide: 745, phone: 900 } });
await signIn("odile@example.com", "Odile Marchetti");
await page.goto(`${base}/move`);
await page.getByRole("button", { name: "Make a copy" }).click();
await page.getByText("Download the zip").waitFor({ timeout: 60_000 });
await shot("copy", [panel("Take data out")], { wide: 560 });

await browser.close();
