import { expect, type Page, test } from "@playwright/test";
import { link } from "./sign-in";

test.describe.configure({ mode: "serial" });
let page: Page;
test.beforeAll(async ({ browser }) => {
  page = await browser.newPage();
  await page.goto(link());
  await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
});
test.afterAll(() => page.close());

const saved = () => expect(page.locator(".saving")).toContainText("Saved");
// A name a club could use, and another one the next time.
const title = `Birthdays in ${["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][Date.now() % 12]}`;

test("a message is written beside its preview, published, changed and brought back", async () => {
  await page.goto("/settings/messages");
  await page.getByRole("button", { name: "New automatic message" }).click();
  const asked = page.getByRole("dialog");
  await asked.getByLabel("Name").fill(title);
  await asked.getByLabel("Sent when").selectOption({ label: "It is their birthday" });
  await asked.getByLabel("Subject").fill("Happy birthday");
  await page.getByRole("button", { name: "Start a draft" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(title);

  // What is missing is pointed at, and nothing goes out.
  await page.getByRole("button", { name: "Publish" }).click();
  const text = page.getByRole("textbox", { name: "Text", exact: true });
  await expect(text).toBeFocused();
  await expect(page.locator("[data-field=body] .wrong")).toBeVisible();

  await text.pressSequentially("Bring a friend this week.");
  await expect(page.getByRole("complementary", { name: "Preview" })).toContainText("Bring a friend this week.");
  await saved();

  // Only a link that leads to a page is taken.
  await page.getByRole("button", { name: "Link", exact: true }).click();
  const linking = page.getByRole("dialog");
  for (const bad of ["javascript:alert(1)", "//example.com", "/\\example.com"]) {
    await linking.getByLabel("Address").fill(bad);
    await linking.getByRole("button", { name: "Add link" }).click();
    await expect(linking).toContainText("Write a web address");
  }
  await linking.getByLabel("Address").fill("example.com/lanes");
  await linking.getByRole("button", { name: "Add link" }).click();
  await expect(text.getByRole("link", { name: "example.com/lanes" })).toHaveAttribute("href", "https://example.com/lanes");
  await saved();
  await page.getByRole("button", { name: "Publish" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(page.locator(".top")).toContainText("live");

  await page.getByLabel("Subject").fill("Come by for a cake");
  await saved();
  await page.getByRole("link", { name: /What changed/ }).click();
  await expect(page.locator(".changes")).toContainText("Come by for a cake");
  await page.getByRole("link", { name: "Edit", exact: true }).click();
  await page.getByRole("button", { name: "Publish" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await page.getByRole("link", { name: "History", exact: true }).click();
  // A phone shows less of the row, and still what changed and the way back.
  const wide = page.viewportSize()!;
  await page.setViewportSize({ width: 390, height: 844 });
  await page.locator("tbody summary:visible").first().click();
  await expect(page.locator("tbody .changes:visible")).toContainText("Come by for a cake");
  await page.getByRole("button", { name: "Bring back version 1" }).click();
  await page.getByRole("button", { name: "Bring it back" }).click();
  await page.setViewportSize(wide);
  await expect(page.getByLabel("Subject")).toHaveValue("Happy birthday");
  await expect(page.locator(".top")).toContainText("has a draft");
});

test("what two people type at once is never lost", async ({ browser }) => {
  await page.goto("/paperwork/form");
  await page.getByRole("button", { name: "New form" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("Before the sauna");
  await page.getByRole("button", { name: "Start a draft" }).click();
  const named = (on: Page) => on.getByLabel("Name", { exact: true }), why = (on: Page) => on.getByLabel("Why you ask");
  await page.waitForURL(/\/paperwork\/form\/[^/]+$/);
  await expect(named(page)).toHaveValue("Before the sauna");
  const other = await browser.newPage({ storageState: await page.context().storageState() });
  await other.goto(page.url());
  await expect(named(other)).toHaveValue("Before the sauna");
  await why(other).fill("So nobody faints.");
  await expect(other.locator(".saving")).toContainText("Saved");
  // Both write the same field, and the other's words arrive first, whatever the clock does.
  let arrive = () => {};
  const held = new Promise<void>((done) => { arrive = done; });
  const draft = /\/v1\/content\/[^/]+\/draft$/;
  await page.route(draft, async (route) => { await held; await route.continue(); });
  const sending = page.waitForRequest(draft);
  await named(page).fill("Sauna questions");
  await sending;
  await named(other).fill("Sauna health");
  await expect(other.locator(".saving")).toContainText("Saved");
  arrive();
  // Whoever comes second is told, keeps their words and chooses. The first has nothing to decide.
  const both = page.getByRole("alert");
  await expect(both).toContainText("Theirs: Sauna health");
  await expect(page.locator(".saving")).toContainText("Choose which words to keep.");
  await expect(named(page)).toHaveValue("Sauna questions");
  await expect(other.getByRole("alert")).toHaveCount(0);
  await expect(named(other)).toHaveValue("Sauna health");
  // Another field from the other person comes in by itself.
  await expect(why(page)).toHaveValue("So nobody faints.");
  await both.getByRole("button", { name: "Keep mine" }).click();
  await expect(both).toHaveCount(0);
  await saved();
  await other.reload();
  await expect(named(other)).toHaveValue("Sauna questions");
  await page.unroute(draft);
  await other.close();
});

test("a plan says what it will cost, from when and who has to approve it", async () => {
  await page.goto("/plans");
  await page.getByRole("grid").getByRole("link", { name: "One Club", exact: true }).click();
  await page.getByRole("link", { name: "Edit", exact: true }).click();
  const change = page.locator(".around li").filter({ hasText: "Waits for approval by" });
  await expect(change).toContainText("Live");
  await expect(change).toContainText(/\$134\.00 from .*20\d\d/);
  await expect(change).toContainText("Petra Novak");
});

test("a change waits for a second person, and goes out once it is approved", async () => {
  await page.goto("/changes");
  await page.locator("tbody tr", { hasText: "days" }).or(page.locator("tbody tr", { hasText: "injury" })).first().getByRole("link", { name: /^Review / }).click();
  await expect(page.locator(".changes")).toContainText("Longest freeze");
  await page.getByRole("button", { name: "Approve" }).click();
  await page.getByRole("button", { name: "Publish" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("What changes");
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(page.locator(".top")).toContainText("live since");
});

test("prices, discounts and codes each have one place", async () => {
  const menu = page.getByRole("navigation", { name: "Menu" }), marked = menu.locator("[aria-current]");
  await page.goto("/prices");
  await expect(marked).toHaveText(["Prices"]);
  await page.goto("/prices/offer");
  await expect(page).toHaveURL(/\/discounts$/);
  await expect(marked).toHaveText(["Discounts"]);
  await page.goto("/settings/clubs");
  await page.getByLabel("Find a setting").fill("accounting");
  await menu.getByRole("link", { name: "Tax and account codes" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Tax and account codes");
  const codes = await (await page.request.get("/v1/content?kind=account_map&limit=1")).json();
  await page.goto(`/prices/account_map/${codes.items[0].id}`);
  await expect(page).toHaveURL(/\/settings\/tax-codes\/account_map\//);
});

test("opening hours are found in the settings", async () => {
  const menu = page.getByRole("navigation", { name: "Menu" });
  const session = await (await page.request.get("/v1/session")).json();
  await page.goto("/settings/clubs");
  for (const words of ["opening hours", "holidays"]) {
    await page.getByLabel("Find a setting").fill(words);
    await expect(menu.locator(".settings a")).toHaveText(["Club hours"]);
  }
  await menu.getByRole("link", { name: "Club hours" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Club hours");
  await expect(page.locator(".views")).toHaveCount(0);
  await expect(page.getByRole("grid", { name: "Club hours" }).getByRole("link").first()).toBeVisible();
  // Whoever may only read content finds it too.
  await page.unroute("**/v1/session");
  const reads = JSON.parse(JSON.stringify(session).replaceAll('"content.write"', '"content.read"').replaceAll('"content.publish"', '"content.read"'));
  await page.route("**/v1/session", (r) => r.fulfill({ json: reads }));
  await page.goto("/settings/clubs");
  await expect(menu.getByRole("link", { name: "Club hours" })).toBeVisible();
  await page.unroute("**/v1/session");
});

test("nobody approves what they wrote", async () => {
  await page.goto("/discounts");
  await page.getByRole("button", { name: "New discount" }).click();
  await page.getByLabel("Name").fill("Rowers");
  await page.getByLabel("Percentage off").fill("10");
  await page.getByRole("button", { name: "Start a draft" }).click();
  await page.getByRole("button", { name: "Send for review" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Send" }).click();
  await expect(page.getByRole("region", { name: "Review" })).toContainText("Grace Lin asks for a review");
  await expect(page.getByRole("button", { name: "Approve" })).toHaveCount(0);
});

test("a move leaves prices to look at, and members keep their own", async () => {
  const n = Date.now() % 1e8;
  const file = (name: string, text: string) => ({ name, mimeType: "application/octet-stream", buffer: Buffer.from(text) });
  const billed = new Date().toISOString().slice(0, 10);
  const members = [1, 2, 3].map((m) => [`${n}-s${m},${n}-slow,${n}-c,${n}-${m},active,2024-01-0${m},${billed},49.00,USD`, `${n}-f${m},${n}-fast,${n}-c,${n}-${m},active,2024-01-0${m},${billed},79.00,USD`].join("\n")).join("\n");
  await page.goto("/move");
  await page.getByTestId("files").setInputFiles([
    file("harbor.json", JSON.stringify({ format: "harbor-import", version: 1, source: `prices-${n}` })),
    file("clubs.csv", `id,name,time_zone,currency,country\n${n}-c,Pier Club ${n},America/New_York,USD,US\n`),
    file("plans.csv", `id,name,billing_cadence\n${n}-slow,Slow Lane ${n},monthly\n${n}-fast,Fast Lane ${n},monthly\n`),
    file("people.csv", `id,first_name,last_name,home_club_id\n${[1, 2, 3].map((m) => `${n}-${m},Lane,Pier${m},${n}-c`).join("\n")}\n`),
    file("memberships.csv", `id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n${members}\n`),
  ]);
  await page.getByRole("button", { name: /^Load/ }).click({ timeout: 20_000 });
  await page.getByRole("link", { name: "Look at them" }).click({ timeout: 20_000 });
  await expect(page.locator(".top")).toContainText("Members who came along keep the price they pay");

  const row = (plan: string) => page.locator("tbody tr", { hasText: `${plan} ${n}` });
  await expect(row("Slow Lane")).toContainText("3 of 3 members pay this.");
  const price = page.getByLabel(`Price of Fast Lane ${n} at Pier Club ${n}`);
  await expect(price).toHaveValue("79.00");
  await price.fill("85");
  await price.blur();
  await expect(row("Fast Lane")).toContainText("3 pay $79.00 ($6.00 less)");
  await expect(row("Fast Lane")).toContainText("somebody else has to look at it");

  // What was changed waits for a second person. The rest goes out.
  await page.getByRole("button", { name: /^Ask somebody to approve/ }).click();
  await expect(page.getByRole("button", { name: /^Ask somebody to approve/ })).toHaveCount(0);
  await page.getByRole("button", { name: /^Publish \d+ price/ }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(row("Slow Lane")).toHaveCount(0);
  await expect(row("Fast Lane")).toHaveCount(1);
  await page.goto("/changes");
  await expect(page.locator("tbody tr", { hasText: `Fast Lane ${n}` })).toBeVisible();
});

test("a release says what is left to do, and the calendar shows its day", async () => {
  await page.goto("/changes/releases");
  await page.getByRole("link", { name: "Prices for the new year" }).click();
  // The reason is said once, at the change it is about.
  await expect(page.getByText("A second person has to approve this first.")).toHaveCount(1);
  await expect(page.locator(".inside > li", { hasText: "One Club" })).toContainText("A second person has to approve this first.");
  await expect(page.getByRole("button", { name: "Publish" })).toBeDisabled();
  await page.goto("/changes/calendar");
  await page.getByRole("button", { name: "The month after" }).click();
  await expect(page.getByRole("table")).toContainText("Tennis court");
});

test("an image is described before it is added", async () => {
  await page.goto("/images");
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAIAAAACUFjqAAAAEklEQVR4nGP4z8CAB+GTG8HSALfKY52fTcuYAAAAAElFTkSuQmCC", "base64");
  await page.locator("input[type=file]").setInputFiles({ name: "IMG_2041.png", mimeType: "image/png", buffer: png });
  const dialog = page.getByRole("dialog");
  await expect(dialog.locator("canvas.sending")).toBeVisible();
  expect(await dialog.locator("canvas.sending").evaluate((c: HTMLCanvasElement) => [c.width, c.height, c.getContext("2d")!.getImageData(5, 5, 1, 1).data[3]])).toEqual([10, 10, 255]);
  await dialog.getByRole("button", { name: "Add image" }).click();
  await expect(dialog).toContainText("Say in a few words what it shows.");
  await dialog.getByLabel("What it shows").fill("A red lane marker");
  await dialog.getByRole("button", { name: "Add image" }).click();
  await expect(page.getByRole("complementary", { name: "Image" })).toContainText("Nothing yet");
});

test("a release whose answer was lost is started once", async () => {
  const name = `${title}, all clubs`, keys: (string | undefined)[] = [];
  await page.route("**/v1/content/releases", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    keys.push(route.request().headers()["idempotency-key"]);
    if (keys.length > 1) return route.fallback();
    expect((await route.fetch()).ok()).toBe(true);
    return route.fulfill({ status: 504, body: "" });
  });
  await page.goto("/changes/releases");
  await page.getByRole("button", { name: "New release" }).first().click();
  const dialog = page.getByRole("dialog"), start = dialog.getByRole("button", { name: "Start a release" });
  await dialog.getByLabel("Name").fill(name);
  await start.click();
  await expect(dialog.getByRole("alert")).toContainText("Harbor is busy right now");
  await start.click();
  await expect(page.getByRole("heading", { level: 1 })).toContainText(name);
  await page.unroute("**/v1/content/releases");
  const all = (await (await page.request.get("/v1/content/releases")).json()) as { name: string }[];
  expect(all.filter((r) => r.name === name)).toHaveLength(1);
  expect(new Set(keys).size).toBe(1);
});
