import { expect, type Page } from "@playwright/test";
import { problems } from "./readable";
import { test } from "./sign-in";

type Row = { id: string; name: string };
type Person = { id: string; first_name: string; last_name: string };
type Quote = { payer_id: string; agreement: string | null; why_not: string | null; credit_minor: number; total_minor: number };
const day = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
const get = async <T>(page: Page, path: string) => {
  const answer = await page.request.get(path);
  if (!answer.ok()) throw new Error(`${path} was answered ${answer.status()}: ${await answer.text()}`);
  return (await answer.json()) as T;
};
const send = async <T>(page: Page, path: string, data: object) => {
  const answer = await page.request.post(path, { headers: { "X-Harbor-Request": "1", "Idempotency-Key": crypto.randomUUID() }, data });
  if (!answer.ok()) throw new Error(`${path} was answered ${answer.status()}: ${await answer.text()}`);
  return (await answer.json()) as T;
};

/** A picture at every width there is a design for, and nothing that hides or cannot be read. */
async function look(page: Page, name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  const dialog = await page.locator("dialog[open]").count();
  for (const width of [390, 1024, 1440, 1728, 2560]) {
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate(() => window.scrollTo(0, 0));
    await page.screenshot({ path: `shots/prices-${name}-${width}.png`, fullPage: !dialog });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name}: sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    if (width === 390 || width === 1440) expect.soft((await problems(page)).map((v) => `${name} ${width}: ${v}`)).toEqual([]);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

/** No column of a list is cut, whatever stands beside it. Nothing scrolls sideways there, so a cut one could not be reached. */
async function whole(page: Page, name: string) {
  const check = async (at: string) => expect.soft(await page.evaluate(() => {
    const end = document.querySelector("main")!.getBoundingClientRect().right;
    return [...document.querySelectorAll("main .list :is(td, tbody th)")].filter((c) => c.scrollWidth > c.clientWidth + 1 || c.getBoundingClientRect().right > end).map((c) => c.textContent);
  }), `${name}: cut ${at}`).toEqual([]);
  for (const width of [390, 821, 1024, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await check(`at ${width}`);
  }
  // The room that is left of a window of 1440 with the phone of a member beside the page, and less.
  for (const room of [950, 800]) {
    await page.evaluate((w) => { document.querySelector("main")!.style.width = `${w}px`; }, room);
    await check(`with a room of ${room}`);
    await page.screenshot({ path: `shots/prices-${name}-beside-${room}.png` });
  }
  await page.evaluate(() => { document.querySelector("main")!.style.width = ""; });
}

const dialog = (page: Page) => page.locator("dialog[open]");
async function choose(page: Page, person: Person) {
  await page.getByRole("button", { name: "Enroll someone" }).click();
  const name = `${person.first_name} ${person.last_name}`;
  await dialog(page).getByRole("combobox", { name: "Person" }).fill(name);
  await dialog(page).getByRole("option", { name }).first().click();
}

test("a program gets a price, and whoever is enrolled gets one bill", async ({ page }) => {
  test.setTimeout(240_000);
  const wrong: string[] = [];
  page.on("pageerror", (e) => wrong.push(e.message));
  await page.emulateMedia({ reducedMotion: "reduce" });
  const club = (await get<Row[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  const mark = Date.now().toString(36), season = `Winter ${mark}`, name = `Junior Sailing ${mark}`;
  await send(page, "/v1/seasons", { club_id: club, kind: "term", name: season, starts_on: day(7), ends_on: day(70), state: "published" });

  // Whoever adds a program is asked for its price next.
  await page.goto("/programs");
  await page.getByRole("button", { name: `Change ${season}` }).click();
  await page.getByRole("menuitem", { name: "Add a program" }).click();
  await dialog(page).getByLabel("Name").fill(name);
  await dialog(page).getByLabel("Class", { exact: true }).selectOption({ index: 1 });
  await dialog(page).getByLabel("Places", { exact: true }).fill("2");
  await dialog(page).getByRole("button", { name: "Add program" }).click();
  await expect(dialog(page).getByRole("heading", { name: `Price of ${name}` })).toBeVisible();
  await dialog(page).getByLabel("Price").fill("400");
  await look(page, "setting");
  await dialog(page).getByRole("button", { name: "Save price" }).click();
  await expect(page.getByText("Price saved.")).toBeVisible();
  await look(page, "programs");
  await whole(page, "programs");
  const listed = page.getByRole("row").filter({ hasText: name });
  await expect(listed.getByText("$400.00").filter({ visible: true })).toHaveCount(1);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(listed.getByRole("rowheader")).toContainText("$400.00");
  await expect(listed.getByText("$400.00").filter({ visible: true })).toHaveCount(1);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("link", { name }).click();
  await expect(page.getByRole("complementary", { name: "Details" })).toContainText("$400.00");
  const program = page.url().split("/").at(-1)!;

  // People with a card on file, whom Harbor may charge.
  const people: Person[] = [];
  for (const p of (await get<{ people: Person[] }>(page, "/v1/people?limit=50")).people) {
    const answer = await page.request.get(`/v1/programs/${program}/quote?person_id=${p.id}`);
    if (!answer.ok()) continue;
    const q = (await answer.json()) as Quote;
    if (q.payer_id === p.id && !q.why_not && !q.credit_minor && q.agreement?.includes("ending in")) people.push(p);
    if (people.length === 3) break;
  }
  expect(people, "three people of the sample data who pay by card").toHaveLength(3);
  const [first, second, third] = people as [Person, Person, Person];
  // The price and the tax of the club on it.
  const total = ((await get<Quote>(page, `/v1/programs/${program}/quote?person_id=${first.id}`)).total_minor / 100).toFixed(2);

  // Nothing is billed before the payer agreed.
  await choose(page, first);
  await expect(dialog(page).getByText("$400.00").first()).toBeVisible();
  const pays = dialog(page).getByRole("button", { name: "Enroll and take payment" });
  await expect(pays).toBeDisabled();
  await dialog(page).getByRole("checkbox", { name: /^The payer agrees to pay/ }).check();
  await look(page, "enrolling");
  await pays.click();
  await expect(dialog(page).getByRole("heading", { name: /^Take payment for / })).toBeVisible();
  await expect(dialog(page).getByLabel("Amount")).toHaveValue(total);
  await look(page, "paying");
  await dialog(page).getByRole("combobox", { name: "How" }).selectOption("cash");
  await dialog(page).getByRole("button", { name: `Record $${total}` }).click();
  await expect(dialog(page)).toHaveCount(0);
  const row = (p: Person) => page.getByRole("listitem").or(page.getByRole("row")).filter({ hasText: `${p.first_name} ${p.last_name}` }).first();
  await expect(row(first)).toContainText("Paid");

  // Somebody who pays later, and the last place is gone.
  await choose(page, second);
  await dialog(page).getByRole("checkbox", { name: /^The payer agrees to pay/ }).check();
  await dialog(page).getByRole("button", { name: "Enroll, pay later" }).click();
  await expect(row(second)).toContainText("Not paid");
  await choose(page, third);
  await expect(dialog(page).getByText("$400.00")).toHaveCount(0);
  await dialog(page).getByRole("checkbox", { name: "Add to the waitlist when it is full" }).check();
  await dialog(page).getByRole("button", { name: "Enroll", exact: true }).click();
  await expect(page.getByRole("heading", { name: "1 waiting" })).toBeVisible();
  await look(page, "program");

  // The place ends and the bill stays, which is said before and after.
  await page.getByRole("button", { name: `More for ${second.first_name} ${second.last_name}` }).click();
  await page.getByRole("menuitem", { name: "End enrollment" }).click();
  await expect(dialog(page)).toContainText("stays as it is, and nothing more on it is charged automatically");
  await look(page, "ending");
  const bill = await dialog(page).getByRole("link", { name: /^bill for/ }).getAttribute("href");
  await dialog(page).getByRole("button", { name: "End enrollment" }).click();
  await expect(dialog(page)).toHaveCount(0);

  // The place is kept for whoever waits. The page says so, and staff can give it on with a reason.
  await expect(page.getByText(/1 kept for the waitlist, 0 places left/)).toBeVisible();
  await expect(page.getByText(/^Kept/).filter({ visible: true }).first()).toBeVisible();
  await look(page, "kept");
  // Nobody else waits, which the question says before anything is done.
  await page.getByRole("button", { name: `More for ${third.first_name} ${third.last_name}` }).click();
  await page.getByRole("menuitem", { name: "Free the place" }).click();
  await expect(dialog(page)).toContainText("Nobody else is waiting who can join. The place becomes free for everyone.");
  await expect(dialog(page).getByRole("button", { name: "Free the place" })).toBeDisabled();
  await look(page, "give-on");
  await dialog(page).getByRole("button", { name: "Keep it" }).click();

  // They get it when staff enroll them, with a bill of their own.
  await page.getByRole("button", { name: "Enroll", exact: true }).click();
  await dialog(page).getByRole("checkbox", { name: /^The payer agrees to pay/ }).check();
  await look(page, "from-the-waitlist");
  await dialog(page).getByRole("button", { name: "Enroll, pay later" }).click();
  await expect(row(third)).toContainText("Not paid");

  // The list of bills that wait for a decision, and the decision.
  await page.goto("/invoices?view=undecided");
  await expect(page.getByText(/^Place ended/).first()).toBeVisible();
  await look(page, "undecided");
  await page.goto(bill!);
  await expect(page.getByRole("heading", { name: `The place in ${name} ended on` })).toBeVisible();
  await look(page, "bill");
  await page.getByRole("button", { name: "Take an amount off" }).click();
  await dialog(page).getByLabel("Reason").fill("Moves away");
  await dialog(page).getByRole("button", { name: "Make a credit note" }).click();
  await expect(page.getByText("Taken off the invoice.")).toBeVisible();
  await expect(page.getByRole("heading", { name: `The place in ${name} ended on` })).toHaveCount(0);
  expect(wrong).toEqual([]);
});

test("a full week has a waitlist of its own, and the price form shows what is so", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const club = (await get<Row[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  const mark = Date.now().toString(36);
  const season = await send<Row>(page, "/v1/seasons", { club_id: club, kind: "camp", name: `Summer ${mark}`, starts_on: day(7), ends_on: day(70), state: "published" });
  const all = (await get<{ activities: (Row & { state: string; club_id: string | null })[] }>(page, "/v1/schedule/setup")).activities;
  const activity = all.find((a) => a.state === "offered" && (!a.club_id || a.club_id === club))!.id;
  const program = (await send<Row>(page, "/v1/programs", { season_id: season.id, activity_id: activity, name: `Sailing Camp ${mark}`, capacity: 10, waitlist_size: 3, state: "published" })).id;
  await send(page, `/v1/programs/${program}/parts`, { name: "Week 1", starts_on: day(7), ends_on: day(11), capacity: 1 });
  await send(page, `/v1/programs/${program}/parts`, { name: "Week 2", starts_on: day(14), ends_on: day(18), capacity: 5 });

  await page.goto(`/programs/${program}`);
  await page.getByRole("button", { name: `More for Sailing Camp ${mark}` }).click();
  await page.getByRole("menuitem", { name: "Change price" }).click();
  await expect(dialog(page).getByLabel("Payment")).toHaveValue("outside");
  await dialog(page).getByLabel("Payment").selectOption("here");
  await dialog(page).getByLabel("Price").fill("250");
  await dialog(page).getByRole("button", { name: "Save price" }).click();
  await expect(page.getByRole("complementary", { name: "Details" })).toContainText("$250.00");

  const people: Person[] = [];
  for (const p of (await get<{ people: Person[] }>(page, "/v1/people?limit=50")).people) {
    const answer = await page.request.get(`/v1/programs/${program}/quote?person_id=${p.id}`);
    if (!answer.ok()) continue;
    const q = (await answer.json()) as Quote;
    if (!q.why_not && q.agreement && !people.some((x) => x.first_name === p.first_name)) people.push(p);
    if (people.length === 2) break;
  }
  const [first, second] = people as [Person, Person];
  await choose(page, first);
  await dialog(page).getByRole("checkbox", { name: "Week 1" }).check();
  await dialog(page).getByRole("checkbox", { name: /^The payer agrees to pay/ }).check();
  await dialog(page).getByRole("button", { name: "Enroll, pay later" }).click();
  await expect(page.getByRole("heading", { name: "1 of 10 enrolled" })).toBeVisible();

  // The program has places, the week has none. The other week can still be sold.
  await choose(page, second);
  const waits = dialog(page).getByRole("checkbox", { name: "Add to the waitlist when it is full" });
  await expect(waits).toHaveCount(0);
  await dialog(page).getByRole("checkbox", { name: "Week 2" }).check();
  await expect(waits).toHaveCount(0);
  await dialog(page).getByRole("checkbox", { name: "Week 2" }).uncheck();
  await dialog(page).getByRole("checkbox", { name: "Week 1" }).check();
  await waits.check();
  await expect(dialog(page).getByText("$250.00")).toHaveCount(0);
  await look(page, "full-week");
  await dialog(page).getByRole("button", { name: "Enroll", exact: true }).click();
  await expect(page.getByRole("heading", { name: "1 waiting" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "1 of 10 enrolled" })).toBeVisible();
});

test("how it is paid outside Harbor and why somebody is let in are two things", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const club = (await get<Row[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!.id;
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
  const mark = Date.now().toString(36), cash = `In cash ${mark}`, asked = `Asked in person ${mark}`;
  const season = await send<Row>(page, "/v1/seasons", { club_id: club, kind: "term", name: `Spring ${mark}`, starts_on: day(7), ends_on: day(70), state: "published" });
  const all = (await get<{ activities: (Row & { state: string; club_id: string | null })[] }>(page, "/v1/schedule/setup")).activities;
  const activity = all.find((a) => a.state === "offered" && (!a.club_id || a.club_id === club))!.id;
  // Everybody is too young for it.
  const program = await send<Row & { version: number }>(page, "/v1/programs", { season_id: season.id, activity_id: activity, name: `Masters Sailing ${mark}`, capacity: 5, min_age: 110, state: "published" });
  const priced = await page.request.put(`/v1/programs/${program.id}/price`, { headers: { "X-Harbor-Request": "1", "Idempotency-Key": crypto.randomUUID(), "If-Match": `"${program.version}"` }, data: { money: "here", amount_minor: 25_000 } });
  expect(priced.status()).toBe(200);
  let person: Person | undefined;
  for (const p of (await get<{ people: Person[] }>(page, "/v1/people?limit=50")).people) {
    if (!(await get<{ birth_date: string | null }>(page, `/v1/people/${p.id}`)).birth_date) continue;
    const answer = await page.request.get(`/v1/programs/${program.id}/quote?person_id=${p.id}`);
    if (answer.ok() && !((await answer.json()) as Quote).why_not) { person = p; break; }
  }
  expect(person, "somebody of the sample data with a birth date").toBeTruthy();

  await page.goto(`/programs/${program.id}`);
  await choose(page, person!);
  const outside = dialog(page).getByRole("checkbox", { name: "Paid outside Harbor" }), how = dialog(page).getByLabel("How it is paid"), why = dialog(page).getByLabel("Let them in anyway because"), enroll = dialog(page).getByRole("button", { name: "Enroll", exact: true });
  await outside.check();
  await expect(why).toHaveCount(0);
  await expect(enroll).toBeDisabled();
  await how.fill(cash);
  await enroll.click();
  // The rule is said, with the tick on as well, and the payment note stays what it is.
  await expect(dialog(page).getByText(/outside the ages/)).toBeVisible();
  await expect(why).toHaveValue("");
  await expect(how).toHaveValue(cash);
  await why.fill(asked);
  await look(page, "let-in");
  await outside.uncheck();
  await expect(how).toHaveCount(0);
  await expect(why).toHaveValue(asked);
  await outside.check();
  await expect(how).toHaveValue(cash);
  await expect(why).toHaveValue(asked);
  await enroll.click();
  await expect(dialog(page)).toHaveCount(0);
  const row = page.getByRole("row").filter({ hasText: `${person!.first_name} ${person!.last_name}` }).first();
  await expect(row.getByRole("rowheader")).toContainText(`let in: ${asked}`);
  await expect(row.getByRole("cell").filter({ hasText: "Paid outside Harbor" }).first()).toContainText(cash);
  await look(page, "let-in-program");
  await page.goto("/activity");
  await expect(page.getByText(`Let in: ${asked}`)).toBeVisible();
  await expect(page.getByText(`How it is paid: ${cash}`)).toBeVisible();
  await look(page, "let-in-activity");
});
