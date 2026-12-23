import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { signIn, test } from "./sign-in";

const read = async <T>(page: Page, path: string) => (await page.request.get(path)).json() as Promise<T>;
type Entry = { id: string; title: string; subject_id: string; count: number | null };

test.use({ timezoneId: "America/New_York" });

/** The page at each size, in light and dark, without a complaint of axe and without scrolling sideways. */
async function pictures(page: Page, name: string) {
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} at ${width}`).toBeLessThanOrEqual(0);
      expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => `${name} ${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
      await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}-${colorScheme}.png`, fullPage: true });
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

async function askIt(page: Page, question: string) {
  await page.goto("/activity");
  await page.getByRole("searchbox", { name: "Ask who did something" }).fill(question);
  await page.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(page.locator(".loading")).toHaveCount(0);
}

test("a question is answered, and what was understood can be changed", async ({ page }) => {
  await askIt(page, "who gave Omar Dahl access");
  await expect(page.getByRole("status", { name: "Answer" })).toContainText(/^Grace Lin/);
  await expect(page.getByRole("combobox", { name: "What" })).toHaveValue("access give");
  await expect(page.locator(".log tbody tr:not(.group)").first()).toContainText("Omar Dahl");
  await expect(page.getByRole("combobox", { name: "Club" })).toHaveValue("");
  await pictures(page, "activity answered");

  // The filter wins over the question, and the answer to the question goes.
  await page.getByRole("combobox", { name: "What" }).selectOption({ label: "Refunds" });
  await expect(page).not.toHaveURL(/q=/);
  await expect(page.locator(".answer")).toHaveCount(0);
});

test("a word that is not known is named", async ({ page }) => {
  await askIt(page, "what did Grace Lin do with zebras");
  await expect(page.getByRole("status", { name: "Answer" })).toContainText("Not understood: “zebras”");
  await pictures(page, "activity not understood");
});

test("the file holds the lines the filters show", async ({ page }) => {
  await page.goto("/activity?what=access+give&club_id=");
  await expect(page.locator(".log")).toBeVisible();
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("link", { name: "Download these lines" }).click()]);
  expect(file.suggestedFilename()).toBe("activity.csv");
  const text = await (await page.request.get("/v1/audit-log.csv?what=access+give")).text();
  for (const e of (await read<{ entries: Entry[] }>(page, "/v1/audit-log?what=access+give&limit=20")).entries) expect(text).toContain(e.id);
});

test("many at once are one line that opens", async ({ page }) => {
  const { entries } = await read<{ entries: Entry[] }>(page, "/v1/audit-log?limit=200");
  const many = entries.find((e) => (e.count ?? 0) > 1);
  test.skip(!many, "nothing in the demo was done to many at once");
  await page.goto(`/activity?subject_type=price_increase&subject_id=${many!.subject_id}`);
  const open = page.getByRole("button", { name: /^Show all/ }).first();
  await open.click();
  await expect(page.locator("tr.inner").first()).toBeVisible();
  await pictures(page, "activity opened");
});

test("a user, a role and a key say who gave it", async ({ page }) => {
  const omar = (await read<{ id: string; name: string }[]>(page, "/v1/staff")).find((s) => s.name === "Omar Dahl")!;
  await page.goto(`/settings/staff/${omar.id}`);
  await expect(page.getByText(/given by Grace Lin/i).first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures(page, "history of a user");
  const roles = (await read<{ roles: { id: string; name: string }[] }>(page, "/v1/roles")).roles;
  await page.goto(`/settings/roles/${roles.find((r) => r.name === "Front desk")!.id}`);
  await expect(page.getByRole("heading", { name: "History" })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures(page, "history of a role");
  await page.goto(`/settings/roles/${roles.find((r) => r.name === "Administrator")!.id}`);
  await expect(page.getByRole("heading", { name: "History" })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures(page, "history of a role that stays as it is");
});

test("what is frozen says who froze it", async ({ page }) => {
  const person = (await read<{ people: { id: string }[] }>(page, "/v1/people?standing=frozen&limit=1")).people[0]!;
  await page.goto(`/members/${person.id}/history`);
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures(page, "history of a frozen member");
});

test("a record says who published and who approved it, to those who may know", async ({ page, browser }) => {
  const signedIn = async (address: string, name: string) => {
    // Without the cookie of this test, whose session would end when somebody else signs in.
    const own = await (await browser.newContext({ baseURL: test.info().project.use.baseURL, timezoneId: "America/New_York", storageState: { cookies: [], origins: [] } })).newPage();
    await signIn(own, `${address}@tidewater.example.com`, name);
    return own;
  };
  const kofi = await signedIn("kofi.mensah", "Kofi Mensah"), petra = await signedIn("petra.novak", "Petra Novak");
  const name = `Rowers ${Date.now() % 100000}`;
  await kofi.goto("/prices/offer");
  await kofi.getByRole("button", { name: "New price rule or offer" }).click();
  await kofi.getByLabel("Name").fill(name);
  await kofi.getByLabel("Percentage off").fill("10");
  await kofi.getByRole("button", { name: "Start a draft" }).click();
  await kofi.getByRole("button", { name: "Send for review" }).click();
  await kofi.getByRole("dialog").getByRole("button", { name: "Send" }).click();
  await expect(kofi.getByRole("region", { name: "Review" })).toContainText("Kofi Mensah asks for a review");
  const record = new URL(kofi.url()).pathname, id = record.split("/").at(-1);

  await petra.goto(record);
  await petra.getByRole("button", { name: "Approve" }).click();
  await expect(petra.getByText("Approved.", { exact: true })).toBeVisible();
  // Read before it is published, so that the new line has to come by itself.
  await page.goto(`${record}/history`);
  const done = page.locator(".section").filter({ has: page.getByRole("heading", { name: "Who did what" }) });
  const line = (what: string) => done.locator(".log tbody tr").filter({ hasText: what });
  await expect(line(`Approved the price rule ${name}`)).toContainText("Petra Novak");
  await page.getByRole("button", { name: "Publish" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(line(`Published the price rule ${name}`)).toContainText("Grace Lin");
  await expect(line(`Approved the price rule ${name}`)).toContainText("Petra Novak");
  await expect(line(`Asked for a review of the price rule ${name}`)).toContainText("Kofi Mensah");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(done).toHaveCount(1);
  await pictures(page, "who did what to a record");
  await page.setViewportSize({ width: 390, height: 900 });
  await expect(line(`Published the price rule ${name}`).getByText("By Grace Lin")).toBeVisible();
  await expect(line(`Approved the price rule ${name}`).getByText("By Petra Novak")).toBeVisible();

  // The desk of two clubs reads the record, and what was done to it at every club is not theirs to know.
  const jo = await signedIn("jo.ek", "Jo Ek");
  const answered = jo.waitForResponse((r) => r.url().includes(`subject_id=${id}`));
  await jo.goto(`${record}/history`);
  expect((await (await answered).json()).entries).toEqual([]);
  await expect(jo.getByRole("table").first()).toBeVisible();
  await expect(jo.locator(".loading")).toHaveCount(0);
  await expect(jo.getByRole("heading", { name: "Who did what" })).toHaveCount(0);

  // Without the right to read what the club sells, there is no answer at all.
  const priya = await signedIn("priya.santoro", "Priya Santoro");
  expect((await priya.request.get(`/v1/audit-log?subject_type=content&subject_id=${id}`)).status()).toBe(403);
  await Promise.all([kofi, petra, jo, priya].map((p) => p.context().close()));
});

test("the filters stand in one row, and behind one button on a phone", async ({ page }) => {
  await page.goto("/activity");
  await expect(page.locator(".log")).toBeVisible();
  for (const width of [1440, 1024]) {
    await page.setViewportSize({ width, height: 900 });
    const middles = await page.locator(".filters > *").evaluateAll((all) => all.map((e) => e.getBoundingClientRect()).map((r) => Math.round(r.top + r.height / 2)));
    expect(middles.length).toBe(5);
    expect(Math.max(...middles) - Math.min(...middles), `at ${width}`).toBeLessThanOrEqual(2);
  }
  await page.setViewportSize({ width: 390, height: 900 });
  await expect(page.getByRole("combobox", { name: "When" })).toBeHidden();
  await page.getByRole("button", { name: "Filter" }).click();
  await expect(page.getByRole("combobox", { name: "When" })).toBeVisible();
});

test("what a member did before Harbor lines up with what was done since, also on a phone", async ({ page }) => {
  const person = (await read<{ people: { id: string }[] }>(page, "/v1/people?standing=frozen&limit=1")).people[0]!;
  await page.goto(`/members/${person.id}/history`);
  await expect(page.getByRole("heading", { name: "From your former system" })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    const lefts = await page.locator(".log tbody tr > td:nth-child(2)").evaluateAll((all) => all.map((e) => Math.round(e.getBoundingClientRect().left)));
    expect(new Set(lefts).size, `${lefts} at ${width}`).toBe(1);
    await expect(page.getByText(/^Started: /).first()).toBeVisible();
  }
});

test.describe("late in the evening, far from the clubs", () => {
  test.use({ timezoneId: "America/Los_Angeles" });
  const id = (n: number) => `0000000${n}-0000-7000-8000-000000000000`;
  const line = (n: number, occurred_at: string, title: string, club?: { club: string; time_zone: string }) => ({ id: id(n), occurred_at, title, details: [], by: "Grace Lin", links: [], action: "person.created", actor: { name: "Grace Lin" }, subject_type: "person", subject_id: id(9), ...club });
  const harbour = { club: "Tidewater Harbour", time_zone: "America/New_York" };

  test("every line goes by one clock", async ({ page }) => {
    const clubs = await read<{ id: string; name: string; time_zone: string }[]>(page, "/v1/clubs");
    const east = clubs.find((c) => c.time_zone === "America/New_York")!;
    // Half past eleven in the evening here, half past two the next morning at the club.
    await page.clock.setFixedTime("2030-01-16T07:30:00Z");
    await page.route("**/v1/audit-log?*", (route) => route.fulfill({ json: { next: null, entries: [
      line(1, "2030-01-16T07:20:00Z", "Added Wren Holt", harbour),
      line(2, "2030-01-16T07:10:00Z", "Signed in"),
      line(3, "2030-01-16T04:00:00Z", "Added Sage Moss", harbour),
      line(4, "2030-01-15T07:50:00Z", "Signed in"),
    ] } }));
    const rows = page.locator(".log tbody tr");
    await page.goto("/activity");
    await expect(page.getByRole("columnheader", { name: "When (PT)" })).toBeVisible();
    await expect(rows).toHaveText([/^Today$/, /^11:20.PM.*Jan 16, 2030, 2:20.AM at Tidewater Harbour/, /^11:10.PMSigned in(?!.* at )/, /^8:00.PM.*11:00.PM at Tidewater Harbour/, /^Yesterday$/, /^11:50.PMSigned in/]);
    await pictures(page, "activity late in the evening");

    // The same lines by the clock of the club, once it is chosen at the top.
    await page.evaluate((club) => localStorage.setItem("harbor-club", club), east.id);
    await page.reload();
    await expect(page.getByRole("columnheader", { name: "When (ET)" })).toBeVisible();
    await expect(rows).toHaveText([/^Today$/, /^2:20.AM(?!.* at )/, /^2:10.AM/, /^Yesterday$/, /^11:00.PM/, /^2:50.AM/]);
  });

  test("the answer has the time of its line", async ({ page }) => {
    await askIt(page, "who gave Omar Dahl access");
    await expect(page.getByRole("columnheader", { name: "When (PT)" })).toBeVisible();
    const at = await page.locator(".log time").first().getAttribute("datetime");
    const time = new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit", timeZone: "America/Los_Angeles" }).format(new Date(at!)).replace(/\s/g, ".");
    await expect(page.getByRole("status", { name: "Answer" })).toHaveText(new RegExp(`at.${time}`));
    await expect(page.locator(".log time").first()).toHaveText(new RegExp(time));
  });
});
