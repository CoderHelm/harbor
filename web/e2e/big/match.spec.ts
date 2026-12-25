import { expect, test } from "@playwright/test";
import { world } from "./open";

const id = "0190a000-0000-7000-8000-000000000001", names = ["Member number", "First name", "Family name", "Preferred way to be contacted", "Day they joined the club"];
const field = (name: string, label: string) => ({ name, label, kind: "text", must: false });
const mapping = {
  remembered: false, words: {}, review: { needs: [], unknown: [], examples: [] },
  kinds: [{ subject: "people", label: "Members", about: "One row for each person.", fields: [field("external_id", "Member number"), field("first_name", "First name"), field("last_name", "Last name")] }],
  tables: [{ name: "members.csv", rows: 1200, head: [["4101", "Maren", "Quill", "Phone after six in the evening", "2024-03-11"]], columns: names.map((heading) => ({ heading, filled: 1200, few: [], dates: null })) }],
  recipe: { source: "", tables: [{ name: "members.csv", subject: "people", columns: { [names[0]!]: "external_id", [names[1]!]: "first_name", [names[2]!]: "last_name" } }], values: {} },
};
const delivery = { id, name: "Autumn copy", state: "mapping", mapped: true, whole: true, overwrite: false, source: null, started_by: "Grace Lin", created_at: "2026-12-23T15:00:00Z", counts: [], charged_there: [], held_why: [], rows_done: 0, rows_total: 1200, warnings: 0 };

for (const [width, room] of [[1440, 300], [390, 300]] as const) test(`the names of the columns can be read while they are matched, ${width} wide`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await world(page, { role: "administrator" });
  await page.route(`**/v1/imports/${id}`, (r) => r.fulfill({ json: delivery }));
  await page.route(`**/v1/imports/${id}/mapping`, (r) => r.fulfill({ json: mapping }));
  await page.route(`**/v1/imports/${id}/mapping/try`, (r) => r.fulfill({ json: mapping.review }));
  await page.goto(`/move/${id}`);
  await expect(page.locator(".top p")).toHaveText(/^Grace Lin, /);
  await page.getByText("Harbor did not match").click();
  for (const name of names) {
    const heading = page.getByText(name, { exact: true }).and(page.locator("strong"));
    await expect(heading).toBeVisible();
    const seen = await heading.evaluate((e) => { const words = document.createRange(); words.selectNodeContents(e); return { lines: words.getClientRects().length, cut: e.scrollWidth > e.clientWidth && getComputedStyle(e).overflow !== "visible", room: e.parentElement!.getBoundingClientRect().width }; });
    expect(seen.lines, `${name} is on one line`).toBe(1);
    expect(seen.cut, `${name} is whole`).toBe(false);
    expect(seen.room, `${name} has room`).toBeGreaterThan(room);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
});
