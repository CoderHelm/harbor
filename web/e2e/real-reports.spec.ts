import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { signIn } from "./sign-in";

// The pages of the reports against a real server, with the invented organization that `harbor demo` makes.
test.setTimeout(120_000);
const big = (s: string | null | undefined) => Number((s ?? "").replace(/[^\d]/g, ""));
const failed: string[] = [];
const watch = (page: Page) => { failed.length = 0; page.on("response", (r) => { const u = new URL(r.url()); if (r.status() >= 400 && u.pathname.startsWith("/v1/") && u.pathname !== "/v1/regions") failed.push(`${r.status()} ${u.pathname}${u.search}`); }); page.on("pageerror", (e) => failed.push(e.message)); };
const read = async (page: Page, path: string) => { const r = await page.request.get(path); expect(r.status(), path).toBe(200); return r.json(); };
const add = (day: string, n: number) => new Date(Date.parse(day) + n * 86_400_000).toISOString().slice(0, 10);

test("the overview says what the server says, and opens the rows", async ({ page }) => {
  await signIn(page);
  watch(page);
  let day = (await read(page, "/v1/reports/overview")).day as string, said;
  // A day on which something happened.
  for (let n = 0; n < 60; n++) { said = await read(page, `/v1/reports/overview?day=${day}`); if (said.numbers.every((x: { value: number }) => x.value > 0)) break; day = add(day, -1); }
  console.log(day, JSON.stringify(said.numbers.map((x: { code: string; value: number }) => [x.code, x.value])), said.clubs.length);
  await page.goto(`/?day=${day}`);
  for (const n of said.numbers) {
    const name = ({ joined: "Joined", cancelled: "Cancelled", attendance: "Class attendance" } as Record<string, string>)[n.code]!, tile = page.locator("button.tile").filter({ hasText: name });
    await expect(tile.locator("b").first()).toHaveText(n.value.toLocaleString("en-US"));
    if (!n.value) continue;
    await tile.click();
    const rows = await read(page, `/v1/reports/rows/page?number=${n.code}&day=${day}`);
    await expect(page.locator("#beside .panel tbody tr")).toHaveCount(rows.rows.length);
    expect(rows.total.value).toBe(n.value);
    await page.keyboard.press("Escape");
  }
  await page.screenshot({ path: "shots/real-overview.png" });
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  expect(failed).toEqual([]);
});

test("attendance adds up in every split and shows the classes behind a row", async ({ page }) => {
  await signIn(page);
  watch(page);
  await page.goto("/reports/attendance");
  const said = await read(page, "/v1/reports/attendance?days=28");
  console.log(JSON.stringify(said.total), said.found, said.clubs, said.clubs_compared);
  expect(said.total.came).toBeGreaterThan(0);
  const all = page.getByRole("button", { name: /^All together/ });
  await expect(all.locator("b").first()).toHaveText(said.total.came.toLocaleString("en-US"));
  for (const name of ["Room", "Hour", "Weekday", "Club", "Coach", "Class"]) {
    const tab = page.getByRole("navigation", { name: "Split by" }).getByRole("button", { name, exact: true });
    if (!(await tab.count())) { expect(name).toBe("Club"); continue; }
    await tab.click();
    await expect(page.locator("[role=columnheader]").first()).toContainText(name);
    await expect.poll(async () => (await page.locator(".row b").allTextContents()).reduce((n, x) => n + big(x), 0)).toBe(said.total.came);
    await page.screenshot({ path: `shots/real-attendance-${name.toLowerCase()}.png` });
  }
  const row = page.locator(".row").first(), its = big(await row.locator("b").textContent());
  await row.click();
  const panel = page.locator("#beside .panel");
  await expect(panel.locator("tbody tr").first()).toBeVisible();
  await expect(panel.locator("table[aria-busy=false]")).toBeVisible();
  // The last page takes the button away, so it is pressed only when it is there and at rest.
  for (let had = 0; ; ) {
    await expect.poll(async () => (await panel.locator("tbody tr").count()) > had).toBe(true);
    had = await panel.locator("tbody tr").count();
    if (!/ of /.test((await panel.getByRole("status").last().textContent()) ?? "")) break;
    await panel.getByRole("button", { name: "Show more" }).click();
  }
  await expect(panel.getByRole("status").last()).toContainText(`${its.toLocaleString("en-US")} came`);
  await page.screenshot({ path: "shots/real-attendance-row.png" });
  await page.getByRole("button", { name: "vs last year" }).click();
  await page.getByRole("button", { name: /^Dates/ }).click();
  await page.getByRole("menuitemradio", { name: "Last 52 weeks" }).click();
  await expect(page.getByRole("heading", { name: "People who came, by week" })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  expect(failed).toEqual([]);
});

test("the members report adds up, and its rows are as many as it says", async ({ page }) => {
  await signIn(page);
  watch(page);
  for (const by of ["plan", "club"]) {
    const said = await read(page, `/v1/reports/members?by=${by}&days=84&sort=-members`);
    console.log(by, JSON.stringify(said.total), said.rows.length);
    expect(said.total.members).toBeGreaterThan(0);
    await page.goto(`/reports/members?by=${by}&days=84`);
    await expect(page.getByRole("button", { name: /^All together/ }).locator("b").first()).toHaveText(said.total.members.toLocaleString("en-US"));
    if (said.rows.length < 15) await expect.poll(async () => (await page.locator(".row [role=gridcell]:nth-of-type(2) b").allTextContents()).reduce((n, x) => n + big(x), 0)).toBe(said.total.members);
    const it = said.rows.find((r: { sums: { joined: number } }) => r.sums.joined > 0) ?? said.rows[0];
    await page.goto(`/reports/members?by=${by}&days=84&open=${it.id}`);
    for (const [name, n] of [["Joined", it.sums.joined], ["Left", it.sums.left]] as const) {
      const panel = page.locator("#beside .panel");
      await panel.getByRole("navigation", { name: "Who" }).getByRole("button", { name }).click();
      if (!n) { await expect(panel.getByText("Nobody")).toBeVisible(); continue; }
      await expect(panel.getByRole("status").last()).toContainText(new RegExp(`(^|of )${n.toLocaleString("en-US")}`));
    }
    await page.screenshot({ path: `shots/real-members-${by}.png` });
  }
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  expect(failed).toEqual([]);
});

test("how long they stay is what the server says", async ({ page }) => {
  await signIn(page);
  watch(page);
  await page.goto("/reports/members?by=stay");
  const said = await read(page, "/v1/reports/staying");
  console.log(JSON.stringify(said.rows.slice(0, 4)), said.brought_in);
  await expect(page.getByRole("heading", { name: said.rows.some((r: { joined: number }) => r.joined) ? "Still members after" : "Nobody has joined through Harbor yet" }).first()).toBeVisible();
  await page.screenshot({ path: "shots/real-staying.png" });
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  expect(failed).toEqual([]);
});
