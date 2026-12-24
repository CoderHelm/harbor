import AxeBuilder from "@axe-core/playwright";
import { expect } from "@playwright/test";
import { test } from "./sign-in";

type Pack = { id: string; name: string; person_id: string; left: number; sessions: number };

test("a pack is sold, looked at and put right, and its history says all of it", async ({ page }) => {
  const get = async <T>(path: string) => (await (await page.request.get(path)).json()) as T;
  const club = (await get<{ id: string; name: string }[]>("/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  const { packs } = await get<{ packs: Pack[] }>(`/v1/packs?club_id=${club}&limit=1`);
  const person = packs[0]!.person_id;

  const shelf = await get<{ product_id: string; name: string; unit_minor: number; total_minor: number; sessions: number; not_yet: string | null }[]>(`/v1/desk/packs?club_id=${club}&person_id=${person}`);
  const pack = shelf.find((p) => !p.not_yet);
  expect(pack, JSON.stringify(shelf)).toBeTruthy();
  const sold = await page.request.post("/v1/desk/sales", {
    headers: { "X-Harbor-Request": "1", "Idempotency-Key": crypto.randomUUID() },
    data: { club_id: club, person_id: person, lines: [{ product_id: pack!.product_id, quantity: 1, unit_minor: pack!.unit_minor }], payments: [{ method: "on_account", amount_minor: pack!.total_minor, payer_id: person }] },
  });
  expect(sold.status(), await sold.text()).toBe(201);

  await page.goto(`/members/${person}/bookings`);
  const row = page.getByRole("button", { name: pack!.name });
  await expect(row).toBeVisible();
  await row.click();
  const panel = page.getByRole("complementary", { name: pack!.name });
  await expect(panel).toContainText(`${pack!.sessions} of ${pack!.sessions} left`);
  await expect(panel).toContainText(`Bought with ${pack!.sessions} sessions`);

  await panel.getByRole("button", { name: "Correct" }).click();
  const form = page.getByRole("dialog", { name: `Correct ${pack!.name}` });
  await form.getByLabel("Sessions").fill("2");
  await expect(form.getByRole("button", { name: "Save" })).toBeDisabled();
  await form.getByLabel("Reason").fill("Two lessons were called off");
  await form.getByRole("button", { name: "Save" }).click();
  await expect(form).toBeHidden();
  await expect(panel).toContainText(`${pack!.sessions + 2} of ${pack!.sessions + 2} left`);
  await expect(panel).toContainText("2 sessions added");
  await expect(panel).toContainText("Two lessons were called off");
  for (const width of [390, 1440, 1728, 2560]) {
    await page.setViewportSize({ width, height: 1000 });
    await page.screenshot({ path: `shots/pack-history-${width}.png` });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
  }
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => `${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
});
