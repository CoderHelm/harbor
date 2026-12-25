/**
 * One visit to a demo that is up, as somebody who has never been there. A deploy of the demo ends with this.
 *
 *   HOST=demo.example.com VERSION=v0.1.0 node visit.mjs
 */
import { chromium } from "@playwright/test";

const { HOST, VERSION } = process.env;
const base = `https://${HOST}`;
const said = (text) => console.log(text.replaceAll(HOST, "the demo"));
const browser = await chromium.launch();
try {
  const { version } = await (await fetch(`${base}/v1/health`)).json();
  if (VERSION && version !== VERSION) throw new Error(`It runs ${version} and not ${VERSION}.`);

  const page = await browser.newPage();
  page.setDefaultTimeout(60_000);
  const trouble = [];
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("response", (r) => { if (r.status() >= 500) trouble.push(`${r.status()} from ${new URL(r.url()).pathname}`); });

  await page.goto(`${base}/members`);
  await page.getByRole("list", { name: "Start as" }).getByRole("button", { name: /^Administrator/ }).click();
  // A database that was asleep and a first copy take a while.
  await page.getByRole("region", { name: "About this demo" }).waitFor({ timeout: 180_000 });
  await page.getByRole("heading", { name: "Members", level: 1 }).waitFor();
  await page.getByRole("main").getByRole("link").first().waitFor();
  const menu = page.getByRole("navigation", { name: "Menu" });
  await menu.getByRole("button", { name: "Calendar", exact: true }).click();
  await menu.getByRole("link", { name: "Calendar", exact: true }).click();
  await page.getByRole("main").getByRole("table").getByRole("rowheader").first().waitFor();
  if (trouble.length) throw new Error(`The pages came, but with trouble:\n${trouble.join("\n")}`);
  said(`${version} opens, has members and has a schedule.`);
} catch (e) {
  said(`The visit did not go well. ${e.message}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
