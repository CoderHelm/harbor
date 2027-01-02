import { expect, test } from "@playwright/test";
import { world } from "./open";
import { NOW } from "./world";

const id = "move-1", at = `${NOW}T22:50:00Z`;
const move = (state: string) => ({
  id, name: "Tidewater Harbour", club_id: "club-0-3", source: "old", size: "large", state: state === "switched" ? "switched" : "preparing", switch_on: "2027-01-14", billing_day: 1, lead: "Rosa", sample: 20, keep_files: false, version: 1,
  steps: [], gates: [], dates: [], notes: [], next: null,
  turns: [{ id: "turn-1", what: "club", name: "Tidewater Harbour", state, rehearsal: false, activities: [], people: 0, open_changes: 0, started_at: at, started_by: "Grace Lin", switched_at: state === "switched" ? at : null, confirmed_at: null, returned_at: null, failure: null, why_back: null }],
});

test("a switch whose state cannot be read is not called under way, and the page goes on by itself", async ({ page }) => {
  let works = true, state = "switching", asked = 0;
  await world(page, { role: "administrator" });
  await page.route((url) => url.pathname.startsWith(`/v1/moves/${id}`), (route) => {
    const { pathname } = new URL(route.request().url());
    if (pathname.endsWith("/staff")) return route.fulfill({ json: [] });
    if (pathname.includes("/sheet")) return route.fulfill({ json: [] });
    asked++;
    return works ? route.fulfill({ json: move(state) }) : route.fulfill({ status: 500, json: { title: "Something went wrong", status: 500 } });
  });
  await page.goto(`/move/club/${id}/switch`);
  const stands = page.getByRole("region", { name: "Where it stands" });
  await expect(stands).toContainText("This takes a few seconds.");
  works = false;
  await expect(page.getByText("Harbor cannot read how this move stands right now.")).toBeVisible({ timeout: 20_000 });
  await expect(stands.getByRole("heading")).toHaveText("The switch was started");
  await expect(stands).not.toContainText("a few seconds");
  // It asks again without anybody pressing anything, and never says that all is well in between.
  const before = asked;
  await expect.poll(() => asked, { timeout: 20_000 }).toBeGreaterThan(before + 3);
  await expect(page.getByText("Harbor cannot read how this move stands right now.")).toBeVisible();
  works = true;
  state = "switched";
  await expect(page.getByRole("heading", { name: "Switched to Harbor. Billing is not active yet." })).toBeVisible({ timeout: 20_000 });
  await expect(page.getByText("Harbor cannot read")).toHaveCount(0);
});

test("whoever lets Harbor charge says there whether it bills the club by itself", async ({ page }) => {
  const sent: unknown[] = [];
  await world(page, { role: "administrator" });
  await page.route((url) => url.pathname.startsWith("/v1/clubs/club-0-3/moving/ready"), (route) => route.fulfill({ json: { blockers: [], ready: true } }));
  await page.route((url) => url.pathname.startsWith(`/v1/moves/${id}`), (route) => {
    const { pathname } = new URL(route.request().url()), m = move("switched");
    if (pathname.endsWith("/confirm")) sent.push(route.request().postDataJSON());
    if (pathname.endsWith("/who-pays")) return route.fulfill({ json: { compared_with: { id: "import-1", name: "the last files", taken_at: at, time_known: true }, old: null, memberships: [], left_out: [], refused: [] } });
    if (pathname.endsWith("/turns/turn-1/payers")) return route.fulfill({ json: [{ id: "p-0", person_id: "p-0", name: "Ada Abara", old_id: "104", plans: "All Clubs Plus", stays: null }] });
    if (pathname !== `/v1/moves/${id}`) return route.fulfill({ json: pathname.endsWith("/confirm") ? m.turns[0] : [] });
    return route.fulfill({ json: { ...m, turns: [{ ...m.turns[0], off_at: at, off_by: "Grace Lin" }] } });
  });
  await page.goto(`/move/club/${id}/switch/turn-1`);
  const dialog = page.getByRole("dialog", { name: "Start charging in Harbor" });
  for (const itself of [true, false]) {
    await page.getByRole("button", { name: "Start charging in Harbor" }).first().click();
    const tick = dialog.getByRole("checkbox", { name: "Harbor bills this club by itself after the first run" });
    if (itself) await expect(dialog).toContainText("A person starts the first run with a small group.");
    else await tick.uncheck();
    if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/begin-${itself}.png` });
    await dialog.getByRole("button", { name: "Start charging in Harbor" }).click();
    await expect(dialog).toHaveCount(0);
  }
  expect(sent).toEqual([true, false].map((bills_by_itself) => ({ payers: 1, made_at: null, settled: null, bills_by_itself })));
});

test("whoever asks for an address of their own reads that AWS charges for it, and where the price is", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.route((url) => url.pathname.startsWith(`/v1/moves/${id}`), (route) => route.fulfill({ json: move("switching") }));
  await page.route("**/v1/connections", (route) => route.fulfill({ json: [] }));
  await page.route("**/v1/connections/address", (route) => route.fulfill({ json: { can: true, changing: false, address: null, problem: null } }));
  await page.goto(`/move/club/${id}/files/database`);
  await page.getByRole("button", { name: "Get an address" }).click();
  const asks = page.getByRole("dialog");
  await expect(asks).toContainText("AWS charges for it by the hour for as long as you have it.");
  await expect(asks).not.toContainText("$");
  await expect(asks.getByRole("link", { name: "What AWS charges for" })).toHaveAttribute("href", "https://harborforclubs.com/docs/costs/#only-while-you-read-another-system");
  for (const width of [390, 1440, 1728]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
    if (process.env.ADDRESS_PICTURES) await page.screenshot({ path: `${process.env.ADDRESS_PICTURES}/address-${width}.png` });
  }
});
