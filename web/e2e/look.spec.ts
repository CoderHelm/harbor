import { mkdirSync } from "node:fs";
import { expect, type Page, test } from "@playwright/test";
import { link } from "./sign-in";

mkdirSync("shots", { recursive: true });
const get = async (page: Page, path: string) => (await page.request.get(path)).json();
const people = [["front-desk", "jo.ek", "Jo Ek"], ["coach", "priya.santoro", "Priya Santoro"], ["finance", "ines.duarte", "Ines Duarte"], ["member-services", "sam.okafor", "Sam Okafor"], ["read-only", "petra.novak", "Petra Novak"], ["schedule-manager", "bartholomew.featherstonehaugh", "Bartholomew Featherstonehaugh"], ["club-manager", "maya.lund", "Maya Lund"]] as const;
for (const [role, email, name] of people) test(role, async ({ page }) => {
  const bad: string[] = [];
  page.on("response", (r) => { const u = new URL(r.url()); if (u.pathname.startsWith("/v1/") && r.status() >= 400) bad.push(`${r.status()} ${r.request().method()} ${u.pathname}${u.search}`); });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(link(`${email}@tidewater.example.com`, name));
  await expect(page.getByRole("navigation", { name: "Menu" })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await page.waitForTimeout(1500);
  const shoot = async (what: string) => { await expect(page.locator(".loading")).toHaveCount(0); await page.waitForTimeout(600); await page.screenshot({ path: `shots/${role}-${what}-1440.png` }); };
  console.log(role, "opens", new URL(page.url()).pathname);
  await shoot("first");
  console.log(role, "menu", (await page.getByRole("navigation", { name: "Menu" }).innerText()).split("\n").filter(Boolean).join(" | "));
  if (role !== "coach") {
    const all = (await get(page, "/v1/people?limit=200")).people as { id: string }[];
    let one = all[0]!.id;
    for (const p of all) { const it = await get(page, `/v1/people/${p.id}`); if (it.accounts?.some((a: { owes_minor: number }) => a.owes_minor > 0)) { one = p.id; break; } }
    for (const [what, at] of [["members", "/members"], ["member", `/members/${one}`], ["payments", `/members/${one}/payments`], ["calendar", "/schedule"], ["billing-refused", "/billing"], ["join", `/members/join?person=${one}`]] as const) { await page.goto(at); await shoot(what); }
    if (role === "front-desk") {
      const invoice = page.locator('a[href^="/invoices/"]').first();
      await page.goto(`/members/${one}/payments`);
      await expect(page.locator(".loading")).toHaveCount(0);
      if (await invoice.count()) { await invoice.click(); await shoot("invoice"); }
    }
  }
  console.log(role, "refused", JSON.stringify(bad));
});
