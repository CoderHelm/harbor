import AxeBuilder from "@axe-core/playwright";
import { type Browser, expect, type Page } from "@playwright/test";
import { link, signIn, test } from "./sign-in";

test.describe.configure({ mode: "serial", timeout: 90_000 });
const mark = Date.now().toString(36);
let person: string;
/** A new window has the cookies of the one before it, and signing in there would end that session. */
const ALONE = { storageState: { cookies: [], origins: [] } };

/** Pictures in every size, light and dark, with nothing for axe and no sideways scroll. */
async function look(page: Page, name: string) {
  const was = page.viewportSize()!;
  for (const [width, height] of [[1728, 1000], [390, 844]] as const) for (const colorScheme of ["light", "dark"] as const) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await page.screenshot({ path: `shots/privacy-${name}-${width}-${colorScheme}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${name} ${width} ${colorScheme}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  }
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize(was);
}
const send = async <T>(page: Page, method: string, path: string, data: unknown, more = {}): Promise<T> => {
  const r = await page.request.fetch(path, { method, headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID(), ...more }, data });
  expect(r.ok(), await r.text()).toBe(true);
  return r.json();
};

/** Another administrator, who can agree. */
async function second(browser: Browser) {
  const email = `rowan.${mark}@example.com`, way = link(email, "Rowan Pell");
  const context = await browser.newContext(ALONE), boss = await context.newPage();
  await signIn(boss);
  const them = ((await (await boss.request.get("/v1/staff")).json()) as { id: string; email: string; version: number }[]).find((s) => s.email === email)!;
  const role = ((await (await boss.request.get("/v1/roles")).json()) as { roles: { id: string; name: string }[] }).roles.find((r) => r.name === "Administrator")!;
  await send(boss, "PATCH", `/v1/staff/${them.id}`, { roles: [{ role_id: role.id }] }, { "If-Match": `"${them.version}"` });
  await context.close();
  const theirs = await browser.newContext(ALONE), page = await theirs.newPage();
  await page.goto(way);
  await expect(page).not.toHaveURL((url) => url.pathname === "/sign-in");
  return page;
}

test("a request is written down, given to someone and answered", async ({ page }) => {
  await page.goto("/members");
  person = (await send<{ id: string }>(page, "POST", "/v1/people", { first_name: "Orla", last_name: `Saltmarsh${mark}` })).id;
  await page.goto("/settings/privacy");
  await page.getByRole("button", { name: "Add a request" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Add request" }).click();
  await expect(dialog.locator(".wrong").first()).toBeVisible();
  await dialog.getByRole("combobox", { name: "Who is asking" }).fill(`Saltmarsh${mark}`);
  await page.getByRole("option", { name: /Orla/ }).click();
  await dialog.getByLabel("Request").selectOption({ label: "Copy of their data" });
  await dialog.getByLabel("In their words").fill("Please send me what you have about me.");
  await dialog.getByRole("checkbox", { name: "Stop news and offers now" }).check();
  await expect(dialog.getByText("Find them, or write who they are.")).toHaveCount(0);
  const today = await dialog.getByLabel("Received on").inputValue();
  await look(page, "new-request");
  await dialog.getByRole("button", { name: "Add request" }).click();
  const row = page.getByRole("table", { name: "Privacy requests" }).getByRole("row", { name: new RegExp(`Saltmarsh${mark}`) });
  await expect(row).toBeVisible();
  await look(page, "requests");
  await row.getByRole("button").click();
  const panel = page.getByRole("complementary", { name: "Copy of their data" });
  await expect(panel.getByText("Not checked yet")).toBeVisible();
  await look(page, "one-request");
  await panel.getByRole("button", { name: "Edit details" }).click();
  await dialog.getByLabel("How it was checked").fill("Showed an ID at the desk");
  await dialog.getByLabel("Identity checked on").fill(today);
  await dialog.getByRole("button", { name: "Save changes" }).click();
  await expect(panel.getByText(/Showed an ID at the desk/)).toBeVisible();
  await panel.getByRole("button", { name: "Record the answer" }).click();
  await dialog.getByLabel("What you told them").fill("Given the copy at the desk.");
  await dialog.getByRole("button", { name: "Record answer" }).click();
  await expect(row).toHaveCount(0);
  await page.getByRole("link", { name: "Answered" }).click();
  await expect(row).toBeVisible();
});

test("a copy leaves out a note, and the use of data is restricted and ended", async ({ page }) => {
  await page.goto(`/members/${person}/privacy`);
  await expect(page.getByText("No news or offers")).toBeVisible();
  await page.getByRole("button", { name: "Restrict", exact: true }).click();
  const dialog = page.getByRole("dialog");
  for (const box of await dialog.getByRole("checkbox").all()) await expect(box).not.toBeChecked();
  await dialog.getByLabel("Reason").fill("Says the birth date is wrong");
  await look(page, "restrict");
  await dialog.getByRole("button", { name: "Restrict" }).click();
  await expect(page.getByRole("heading", { name: "Their data is kept but not used" })).toBeVisible();
  await look(page, "person");
  await page.getByRole("button", { name: "End restriction" }).click();
  await dialog.getByRole("button", { name: "End restriction" }).click();
  await expect(page.getByRole("heading", { name: "Their data is kept but not used" })).toHaveCount(0);
  await page.getByRole("group", { name: "Photos" }).getByRole("button", { name: "Yes" }).click();
  await dialog.getByLabel("How they said so").fill("Told staff at the desk");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText(/^Agreed, Told staff at the desk/)).toBeVisible();
  await page.getByRole("button", { name: "Prepare" }).click();
  // Whatever staff wrote is there to be checked, and all of it goes with the copy until somebody unticks it.
  const note = dialog.getByRole("checkbox", { name: /Says the birth date is wrong$/ });
  await expect(note).toBeChecked();
  await note.uncheck();
  await look(page, "copy");
  await dialog.getByRole("button", { name: "Prepare copy" }).click();
  const [zip] = await Promise.all([page.waitForEvent("download"), page.getByRole("link", { name: "Download", exact: true }).click({ timeout: 30_000 })]);
  expect(zip.suggestedFilename()).toMatch(/\.zip$/);
});

test("a person is erased only once a second member of staff has approved", async ({ page, browser }) => {
  const other = await second(browser);
  await page.goto(`/members/${person}/privacy`);
  await page.getByRole("button", { name: "Review", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Deleted" })).toBeVisible();
  await look(page, "erase");
  await dialog.getByLabel("Who asked for it, and when").fill("Asked at the desk");
  await dialog.getByRole("button", { name: "Request erasure" }).click();
  await expect(page.getByText(/You asked, so another person has to approve/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Review and approve" })).toHaveCount(0);
  await other.goto(`/members/${person}/privacy`);
  await other.getByRole("button", { name: "Review and approve" }).click();
  await other.getByRole("dialog").getByRole("button", { name: "Approve and erase" }).click();
  await expect(other.getByText(/^Erased on /)).toBeVisible({ timeout: 30_000 });
  await look(other, "erased");
  await other.goto(`/members?search=Saltmarsh${mark}`);
  await expect(other.getByText(`Saltmarsh${mark}`)).toHaveCount(0);
  await other.context().close();
});

test("nothing is deleted before somebody has chosen, and the club's own page is filled in", async ({ page }) => {
  await page.goto("/settings/privacy/keeping");
  await expect(page.getByText("Not chosen yet").first()).toBeVisible();
  await look(page, "keeping");
  await page.getByRole("button", { name: /^Choose: / }).first().click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("status")).toContainText("would be deleted");
  await expect(dialog.getByRole("checkbox", { name: "Delete automatically after that" })).not.toBeChecked();
  await look(page, "period");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await page.goto("/settings/privacy/consent");
  await expect(page.getByText("Health questions")).toBeVisible();
  await look(page, "consent");
  await page.goto("/settings/privacy/club");
  await page.getByRole("button", { name: "Edit" }).click();
  await dialog.getByLabel("Legal name").fill("Tidewater Clubs Ltd");
  await look(page, "club-form");
  await dialog.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("Tidewater Clubs Ltd")).toBeVisible();
  await look(page, "club");
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("link", { name: "Download" }).click()]);
  expect(file.suggestedFilename()).toMatch(/\.csv$/);
});

test("a breach is recorded with its 72 hours, and names the people concerned", async ({ page }) => {
  await page.goto("/settings/privacy/breaches");
  await page.getByRole("button", { name: "Add a breach" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill(`Lost laptop ${mark}`);
  await dialog.getByLabel("What happened").fill("A laptop of the front desk was left on a train.");
  await dialog.getByLabel("Started").fill(new Date(Date.now() - 86_400_000).toISOString().slice(0, 16));
  await dialog.getByRole("button", { name: "Add breach" }).click();
  const row = page.getByRole("table", { name: "Data breaches" }).getByRole("row", { name: new RegExp(`Lost laptop ${mark}`) });
  await expect(row).toContainText("Inform by");
  await row.getByRole("button").click();
  await expect(page.getByText(/in the activity log/)).toBeVisible();
  await look(page, "breach");
});
