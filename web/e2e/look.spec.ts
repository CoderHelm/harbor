import { mkdirSync, writeFileSync } from "node:fs";
import { expect, type Page } from "@playwright/test";
import { test } from "./sign-in";

mkdirSync("shots", { recursive: true });
const get = async (page: Page, path: string) => (await page.request.get(path)).json();
const heard: Record<string, unknown> = {};
const hear = (page: Page) => page.on("response", async (r) => { const u = new URL(r.url()); if (u.pathname.startsWith("/v1/") && r.ok()) try { heard[`${r.request().method()} ${u.pathname}${u.search}`] = await r.json(); } catch { /* no body */ } });
test.afterAll(({}, info) => writeFileSync(`shots/api-${info.workerIndex}-${Date.now()}.json`, JSON.stringify(heard)));

async function shoot(page: Page, name: string) {
  for (const [width, height] of [[1440, 900], [1024, 800], [390, 844]] as const) for (const colorScheme of ["light", "dark"] as const) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await page.waitForTimeout(500);
    const [over, tall] = await page.evaluate(() => [document.documentElement.scrollWidth - innerWidth, document.documentElement.scrollHeight]);
    console.log(name, width, "sideways", over, "height", tall);
    await page.screenshot({ path: `shots/${name}-${width}-${colorScheme}.png` });
    if (width === 390) await page.screenshot({ path: `shots/${name}-${width}-${colorScheme}-full.png`, fullPage: true });
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
}
const rule = async (page: Page, title: string) => {
  const all = (await get(page, "/v1/content?kind=freeze_policy")).items as { id: string; title: string }[];
  console.log(all.map((i) => i.title).join(" | "));
  await page.goto(`/rules/freeze_policy/${(all.find((i) => i.title.includes(title)) ?? all[0]!).id}`);
  await expect(page.locator(".rule-says")).toContainText("can freeze");
};
test.beforeEach(async ({ page }) => { hear(page); await page.setViewportSize({ width: 1440, height: 900 }); await page.goto("/"); });

test("the list", async ({ page }) => { await page.goto("/rules/freeze_policy"); await expect(page.locator("tbody tr").first()).toBeVisible(); await shoot(page, "list"); });

test("the form", async ({ page }) => {
  await rule(page, "Annual");
  await shoot(page, "form");
  await page.getByLabel("Limit in a year", { exact: true }).fill("120");
  await page.getByLabel("Fee", { exact: true }).fill("20");
  await expect(page.locator(".rule-says")).toContainText("120 days");
  await shoot(page, "form-typed");
  await page.getByRole("button", { name: "Add a limit" }).click();
  await shoot(page, "form-add");
  await page.getByRole("menuitem", { name: "Not in the first days" }).click();
  await page.getByLabel("Not allowed in the first days").fill("60");
  for (const more of ["Not while a payment is late", "Document needed"]) { await page.getByRole("button", { name: "Add a limit" }).click(); const it = page.getByRole("menuitem", { name: more }); if (await it.count()) await it.click(); else await page.keyboard.press("Escape"); }
  await shoot(page, "form-more");
  await page.getByRole("combobox", { name: "Plans" }).click();
  await shoot(page, "form-plans");
  await page.keyboard.press("Escape");
  const paper = page.getByLabel("Document needed", { exact: true });
  if (await paper.count()) await paper.fill("A letter from a doctor");
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByText("Unsaved changes")).toHaveCount(0);
  await page.getByRole("button", { name: "Send for review" }).click();
  await expect(page.getByRole("dialog").locator(".said")).toContainText("120 days");
  await shoot(page, "review");
});

