import { expect, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer } from "./world";

const id = "club-0-3";
const fixed = { id, state: "open", country: "US", time_zone: "America/New_York", currency: "USD" };

test("the row of a club shows what is known of it, and its name and address can be changed", async ({ page }) => {
  await world(page, { role: "administrator" });
  let now = { ...fixed, name: "Tidewater North Shore", address: null as string | null, version: 3 };
  const sent: { tag?: string; body: unknown }[] = [];
  await page.route((url) => url.pathname === `/v1/clubs/${id}`, async (route) => {
    if (route.request().method() === "PATCH") {
      const body = route.request().postDataJSON() as { name: string; address: string };
      sent.push({ tag: route.request().headers()["if-match"], body });
      if (body.name === "Tidewater Foundry") return route.fulfill({ status: 409, json: { type: "conflict", status: 409, detail: "There is already a club with that name." } });
      now = { ...now, ...body, version: 4 };
    }
    return route.fulfill({ json: now });
  });
  await page.goto("/settings/clubs?own=1&search=north+shore");
  await page.getByRole("link", { name: "Tidewater North Shore" }).click();
  const panel = page.getByRole("complementary", { name: "Tidewater North Shore" });
  await expect(panel).toContainText("None yet");
  await expect(panel).toContainText("United States");
  await expect(panel).toContainText("These stay as they were when the club was added");
  await expect(panel.getByRole("link")).toHaveText(["Members", "Calendar", "Club hours", "Billing setup"]);

  await panel.getByRole("button", { name: "Edit name and address" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Tidewater Foundry");
  await dialog.getByLabel("Address").fill("1 Quay Street\nHarbour Point");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog.getByRole("alert")).toContainText("already a club with that name");
  await dialog.getByLabel("Name").fill("Tidewater North Quay");
  expect(await problems(page)).toEqual([]);
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("complementary", { name: "Tidewater North Quay" })).toContainText("1 Quay Street");
  expect(sent.at(-1)).toEqual({ tag: '"3"', body: { name: "Tidewater North Quay", address: "1 Quay Street\nHarbour Point" } });
});

test("whoever has the settings of another club sees no button to change this one", async ({ page }) => {
  await world(page, { role: "administrator" });
  const said = answer("GET", "http://x/v1/session", null, "administrator").body as { permissions: Record<string, string[] | null> };
  await page.route("**/v1/session", (route) => route.fulfill({ json: { ...said, permissions: { ...said.permissions, "settings.manage": ["club-0-1"] } } }));
  const asked: string[] = [];
  page.on("request", (r) => { if (new URL(r.url()).pathname === `/v1/clubs/${id}`) asked.push(r.url()); });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/settings/clubs?own=1&search=north+shore");
  await page.getByRole("link", { name: "Tidewater North Shore" }).click();
  const panel = page.getByRole("complementary", { name: "Tidewater North Shore" });
  await expect(panel).toContainText("United States");
  await expect(panel.getByRole("button", { name: "Edit name and address" })).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  expect(asked).toEqual([]);
});
