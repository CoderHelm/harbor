import { expect, type Page } from "@playwright/test";
import { own, toLookAt } from "./own";
import { problems } from "./readable";
import { choosePlan, test } from "./sign-in";

type Row = { id: string; first_name: string; last_name: string };
const read = async <T>(page: Page, path: string) => (await page.request.get(path)).json() as Promise<T>;
async function accessible(page: Page) {
  // Right after going somewhere there is nothing on the page yet.
  await expect(page.locator("main h1").first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  expect.soft(await problems(page)).toEqual([]);
}

/** Adds something, or fails with what Harbor answered. */
async function add<T>(page: Page, path: string, data: object) {
  const reply = await page.request.post(path, { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data });
  expect(reply.status(), `POST ${path}: ${await reply.text()}`).toBe(201);
  return (await reply.json()) as T;
}
/** A club by its name, because other tests add clubs of their own. */
async function clubCalled(page: Page, name: string) {
  const clubs = await read<{ id: string; name: string }[]>(page, "/v1/clubs"), club = clubs.find((c) => c.name === name);
  if (!club) throw new Error(`There is no ${name}, only ${clubs.map((c) => c.name).join(", ")}.`);
  return club.id;
}
/** Somebody new without a past, so a test never meets what another one did. */
const someone = async (page: Page, last: string) => add<Row>(page, "/v1/people", { first_name: "Wren", last_name: `${last} ${Date.now()}`, home_club_id: await clubCalled(page, "Tidewater Harbour") });
/** A published class of its own with room for everybody, so that no day of the year and no other test can fill it. */
async function ownClass(page: Page) {
  const { activities } = await read<{ activities: { id: string; name: string }[] }>(page, "/v1/schedule/setup"), boxing = activities.find((a) => a.name === "Boxing Basics");
  if (!boxing) throw new Error(`There is no Boxing Basics, only ${activities.map((a) => a.name).join(", ")}.`);
  const day = new Date(Date.now() + 3 * 86_400_000).toISOString().slice(0, 10);
  return add<{ id: string; name: string }>(page, "/v1/schedule/sessions", { activity_id: boxing.id, club_id: await clubCalled(page, "Tidewater Foundry"), starts_local: `${day}T12:00`, title: `Trial hour ${Date.now()}`, publish: true });
}
async function sell(page: Page, person: Row) {
  await page.goto(`/members/join?person=${person.id}`);
  await choosePlan(page, "One Club");
  await page.getByLabel("Why they join").fill("Walked in");
  await expect(page.getByText("First payment")).toBeVisible();
  await page.getByRole("button", { name: "Start the membership" }).click();
  await expect(page.getByRole("heading", { level: 1, name: person.last_name })).toBeVisible();
  await expect(page.getByRole("button", { name: "Freeze", exact: true })).toBeVisible();
}

test("a price that changed while selling is shown before anything is sold", async ({ page }) => {
  const person = await someone(page, "Price");
  await page.goto(`/members/join?person=${person.id}`);
  await choosePlan(page, "One Club");
  await page.getByLabel("Why they join").fill("Walked in");
  const start = page.getByRole("button", { name: "Start the membership" });
  await expect(start).toBeEnabled();
  // The page still has a price from before the newest version.
  await page.route("**/v1/memberships", async (route) => {
    const body = route.request().postDataJSON() as { shown: { price_minor: number } };
    body.shown.price_minor -= 100;
    await route.continue({ postData: body });
  }, { times: 1 });
  await start.click();
  await expect(page.getByText("The price is not the one that was shown any more.")).toBeVisible();
  await expect(start).toBeEnabled();
  await start.click();
  await expect(page.getByRole("heading", { level: 1, name: person.last_name })).toBeVisible();
});

test("a plan without a published price is not for sale, and its page is a click away", async ({ page }) => {
  const n = Date.now(), name = `Mornings ${n}`;
  const file = (name: string, text: string) => ({ name, mimeType: "text/csv", buffer: Buffer.from(text) });
  await page.goto("/move");
  await page.getByTestId("files").setInputFiles([
    file("harbor.json", JSON.stringify({ format: "harbor-import", version: 1, source: "browser-test" })),
    file("plans.csv", `id,name,billing_cadence\n${n}-p,${name},monthly\n`),
  ]);
  await page.getByRole("button", { name: /^Load 1 row/ }).click();
  await expect(page.getByText("Every row is accounted for")).toBeVisible({ timeout: 20_000 });
  await page.goto(`/members/join?person=${(await someone(page, "Early")).id}`);
  await expect(page.getByText(`${name} has no published price at`)).toBeVisible();
  await expect(page.locator(".plans").getByRole("radio", { name: new RegExp(name) })).toHaveCount(0);
  await accessible(page);
  await page.getByRole("link", { name: `Open ${name}` }).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
});

// One of these is on another day than the club at any hour.
for (const timezoneId of ["Pacific/Kiritimati", "Pacific/Pago_Pago"]) {
  test.describe(() => {
    test.use({ timezoneId });
    test(`a membership begins on the club's own day when the desk's clock is in ${timezoneId}`, async ({ page }) => {
      const person = await someone(page, "Tide");
      const club = (await read<{ name: string; time_zone: string }[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!;
      const sold = page.waitForRequest((r) => r.method() === "POST" && new URL(r.url()).pathname === "/v1/memberships");
      await sell(page, person);
      const day = new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone: club.time_zone }).format(new Date());
      expect(((await sold).postDataJSON() as { starts_on: string }).starts_on).toBe(day);
    });
  });
}

test("a membership is sold, frozen, seen ahead and the freeze is undone", async ({ page }) => {
  const person = await someone(page, "Holt");
  await sell(page, person);

  await page.getByRole("button", { name: "Freeze", exact: true }).click();
  const box = page.getByRole("dialog");
  await box.getByLabel("Kind").selectOption({ label: "Medical" });
  await box.getByRole("button", { name: "2 months" }).click();
  await expect(box.getByRole("heading", { name: "What changes" })).toBeVisible();
  await expect(box.getByText(/^Frozen, /).first()).toBeVisible();
  await accessible(page);
  // A reason is always asked for.
  await box.getByRole("button", { name: /^Freeze until/ }).click();
  await expect(box.getByLabel("Reason")).toHaveAttribute("aria-invalid", "true");
  await box.getByLabel("Reason").selectOption("Health");
  await box.getByLabel("Note").fill("Broken wrist");
  await box.getByRole("button", { name: /^Freeze until/ }).click();
  await expect(box).toBeHidden();
  await expect(page.locator(".facts").getByText(/^Frozen until/)).toBeVisible();

  await page.getByRole("button", { name: "Undo", exact: true }).first().click();
  await expect(page.getByText(/^Active since/)).toBeVisible();
  await page.getByRole("navigation", { name: "Member", exact: true }).getByRole("button", { name: /^More/ }).click();
  await page.getByRole("menuitemradio", { name: "History", exact: true }).click();
  await expect(page.getByText("Reason: Health. Broken wrist")).toBeVisible();
  await expect(page.getByText(/^Undone by Grace Lin/)).toBeVisible();
});

test("whoever freezes by the rules at the desk cannot check in, and the answer says until when", async ({ page }) => {
  const person = await someone(page, "Firth");
  await sell(page, person);
  const club = await clubCalled(page, "Tidewater Harbour");
  await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
  await page.goto("/desk");
  await page.getByRole("combobox", { name: "Scan a card or type a name" }).fill(person.last_name);
  await page.getByRole("option", { name: person.last_name }).click();
  const card = page.getByRole("article", { name: `Wren ${person.last_name}` }), answer = card.locator(".answer-said");
  // Only a photo is missing before the freeze, so nothing else stops them.
  await expect(answer).toHaveText(/^Photo needed/);
  await card.getByRole("button", { name: /^Freeze/ }).click();
  const box = page.getByRole("dialog");
  await box.getByRole("group", { name: "Reason" }).getByRole("radio").first().check();
  await box.getByRole("button", { name: /^Freeze to / }).click();
  await expect(box).toBeHidden();
  await expect(answer).toHaveText(/^Not checked in yetOne Club is frozen until .+\.$/);
  await expect(card.getByRole("button", { name: /^Check in(?! anyway)/ })).toHaveCount(0);
  await accessible(page);
  await card.getByRole("button", { name: /^End the freeze/ }).click();
  await expect(box.getByRole("heading", { name: "What changes" })).toBeVisible();
  await page.evaluate(() => localStorage.removeItem("harbor-club"));
});

test("the terms are said before somebody leaves early", async ({ page }) => {
  await sell(page, await someone(page, "Marsh"));
  await page.getByRole("button", { name: "End", exact: true }).click();
  const box = page.getByRole("dialog");
  await box.getByRole("button", { name: "Today" }).click();
  await box.getByLabel("Reason").selectOption("Moved away");
  const terms = box.getByLabel("Do it anyway, against the terms");
  await expect(terms).toBeVisible();
  await box.getByRole("button", { name: "End the membership" }).click();
  await expect(box.getByText("Tick this to go ahead.")).toBeVisible();
  await terms.check();
  await box.getByRole("button", { name: "End the membership" }).click();
  await expect(box).toBeHidden();
  await expect(page.getByText(/^Leaving/).or(page.getByText(/: Leaving/)).first()).toBeVisible();
});

test("nobody goes against the terms at the front desk, and a manager can on the member's page", async ({ page }) => {
  const person = await someone(page, "Reed");
  await sell(page, person);
  const club = await clubCalled(page, "Tidewater Harbour");
  await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
  await page.goto("/desk");
  await page.getByRole("combobox", { name: "Scan a card or type a name" }).fill(person.last_name);
  await page.getByRole("option", { name: person.last_name }).click();
  await page.getByRole("article", { name: `Wren ${person.last_name}` }).getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "End the membership", exact: true }).click();
  const box = page.getByRole("dialog"), anyway = box.getByLabel("Do it anyway, against the terms");
  await box.getByRole("button", { name: "Today" }).click();
  await box.getByLabel("Reason").selectOption("Moved away");
  await expect(box.getByText("You can do it against the terms on the member's page.")).toBeVisible();
  await expect(anyway).toHaveCount(0);
  await expect(box.getByRole("button", { name: "End the membership" })).toBeDisabled();
  await accessible(page);
  await box.getByRole("link", { name: "the member's page" }).click();
  await expect(page.getByRole("heading", { level: 1, name: person.last_name })).toBeVisible();
  await page.getByRole("button", { name: "End", exact: true }).click();
  await box.getByRole("button", { name: "Today" }).click();
  await expect(anyway).toBeVisible();
  await page.evaluate(() => localStorage.removeItem("harbor-club"));
});

test("a household is started, somebody joins it and gets rights", async ({ page }) => {
  const parent = await someone(page, "Alder"), child = await someone(page, "Birch");
  await page.goto(`/members/${parent.id}/household`);
  await page.getByRole("button", { name: "Start a household" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Start" }).click();
  await page.getByRole("button", { name: "Add a person" }).click();
  let box = page.getByRole("dialog");
  await box.getByLabel("Who").fill(child.last_name);
  await page.getByRole("option", { name: child.last_name }).click();
  await box.getByRole("button", { name: /^Add Wren/ }).click();
  await expect(page.getByRole("link", { name: `Wren ${child.last_name}` })).toBeVisible();
  await page.getByRole("button", { name: "Add", exact: true }).click();
  box = page.getByRole("dialog");
  await box.getByLabel("Other person").click();
  await page.getByRole("option", { name: child.last_name }).click();
  await box.getByLabel("Who gets the rights").selectOption("own");
  await box.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByText(new RegExp(`Wren ${parent.last_name} may .* for Wren ${child.last_name}`))).toBeVisible();
  await accessible(page);
});

test("two records of one person become one and the old address still works", async ({ page }) => {
  const keep = await someone(page, "Dell"), gone = await someone(page, "Dell");
  await page.goto(`/members/${keep.id}/merge?with=${gone.id}`);
  await accessible(page);
  await page.getByLabel("How do you know it is one person?").fill("Same card");
  await page.getByRole("button", { name: "Make one record" }).click();
  await expect(page.getByRole("heading", { level: 1, name: keep.last_name })).toBeVisible();
  await page.goto(`/members/${gone.id}`);
  await expect(page.getByRole("heading", { level: 1, name: keep.last_name })).toBeVisible();
});

test("two places in one class are said before the records become one", async ({ page }) => {
  const keep = await someone(page, "Wren"), gone = await someone(page, "Wren");
  const session = await ownClass(page);
  for (const person of [keep, gone]) await add(page, "/v1/bookings", { session_id: session.id, person_id: person.id, reason: "Trial class" });
  await page.goto(`/members/${keep.id}/merge?with=${gone.id}`);
  await expect(page.getByText(`Both are booked into ${session.name} on`)).toBeVisible();
  await accessible(page);
  await page.getByLabel("How do you know it is one person?").fill("Same card");
  await page.getByRole("button", { name: "Make one record" }).click();
  await expect(page.getByRole("heading", { level: 1, name: keep.last_name })).toBeVisible();
  await page.getByRole("link", { name: "Bookings", exact: true }).click();
  await expect(page.getByRole("link", { name: session.name })).toHaveCount(1);
});

test("what is out of sight below the buttons is named there", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(await active(page));
  await opened.freezing!(page);
  const box = page.getByRole("dialog"), more = box.getByRole("button", { name: /^More below: .*lost/ });
  await more.click();
  await expect(box.getByText("Nobody on it can come in while it is frozen.")).toBeInViewport({ ratio: 1 });
  await expect(more).toBeHidden();
  await expect(box.locator("footer .main")).toBeInViewport({ ratio: 1 });
});

test("somebody is blocked and the block is lifted", async ({ page }) => {
  const person = await someone(page, "Thorn");
  await page.goto(`/members/${person.id}`);
  await page.getByRole("button", { name: /^More for / }).click();
  await page.getByRole("menuitem", { name: "Block" }).click();
  await page.getByRole("dialog").getByLabel("Reason").fill("Unpaid damage");
  await page.getByRole("dialog").getByRole("button", { name: "Block", exact: true }).click();
  await expect(page.getByRole("heading", { name: /^Blocked from/ })).toBeVisible();
  await accessible(page);
  await page.getByRole("button", { name: "Lift the block" }).click();
  await expect(page.getByRole("heading", { name: /^Blocked from/ })).toBeHidden();
});

/** Blocks somebody on their page, from one thing only. */
async function blockFrom(page: Page, person: Row, what: string) {
  await page.goto(`/members/${person.id}`);
  await page.getByRole("button", { name: /^More for / }).click();
  await page.getByRole("menuitem", { name: "Block" }).click();
  const box = page.getByRole("dialog");
  for (const each of ["Coming in", "Booking", "Buying", "Signing in online"]) await box.getByLabel(each, { exact: true }).setChecked(each === what);
  await box.getByLabel("Reason").fill("Unpaid damage");
  await box.getByRole("button", { name: "Block", exact: true }).click();
  await expect(page.getByRole("heading", { name: `Blocked from ${what.toLowerCase()}`, exact: true })).toBeVisible();
}
async function liftBlock(page: Page, person: Row) {
  await page.goto(`/members/${person.id}`);
  await page.getByRole("button", { name: "Lift the block" }).click();
  await expect(page.getByRole("heading", { name: /^Blocked from/ })).toBeHidden();
}
/** What each part of Harbor says to somebody who has no membership yet, and whether the block is what it says. */
const asks = {
  async "Coming in"(page: Page, person: Row, blocked: boolean) {
    const club = await clubCalled(page, "Tidewater Harbour");
    await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
    await page.goto("/desk");
    await page.getByRole("combobox", { name: "Scan a card or type a name" }).fill(person.last_name);
    await page.getByRole("option", { name: person.last_name }).click();
    const card = page.getByRole("article", { name: `Wren ${person.last_name}` });
    await expect(card.getByText(blocked ? "Can’t check in" : /^(Can’t check in|Not checked in yet)$/)).toBeVisible();
    // Why is between them and the club, so it is said once a manager asks for it.
    await expect(card.getByText("Unpaid damage")).toHaveCount(0);
    if (blocked) {
      await expect(card.getByText("Please ask a manager.")).toBeVisible();
      await card.getByRole("button", { name: "Why", exact: true }).click();
      await expect(card.getByText("Unpaid damage")).toBeVisible();
    }
    // Whoever is blocked is not let in with a reason either.
    await expect(card.getByRole("button", { name: "Check in anyway" })).toHaveCount(blocked ? 0 : 1);
    await page.evaluate(() => localStorage.removeItem("harbor-club"));
  },
  async Booking(page: Page, person: Row, blocked: boolean) {
    const session = await ownClass(page), day = new Date(Date.now() + 3 * 86_400_000).toISOString().slice(0, 10);
    const club = await clubCalled(page, "Tidewater Foundry");
    await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
    await page.goto(`/schedule?day=${day}&class=${session.id}`);
    await page.getByRole("button", { name: "Book someone" }).click();
    const box = page.getByRole("dialog", { name: `Book ${session.name}` });
    await box.getByRole("combobox", { name: "Person" }).fill(person.last_name);
    await page.getByRole("option", { name: person.last_name }).click();
    await expect(box.locator(".standing")).toBeVisible();
    await expect(box.getByText("may not book: Unpaid damage")).toHaveCount(blocked ? 1 : 0);
    await expect(box.getByLabel("Let them in anyway because")).toHaveCount(blocked ? 0 : 1);
    await expect(box.getByRole("button", { name: "Book", exact: true })).toBeDisabled();
    await page.evaluate(() => localStorage.removeItem("harbor-club"));
  },
  async Buying(page: Page, person: Row, blocked: boolean) {
    await page.goto(`/members/join?person=${person.id}`);
    await choosePlan(page, "One Club");
    await page.getByLabel("Why they join").fill("Walked in");
    const start = page.getByRole("button", { name: "Start the membership" });
    if (blocked) {
      await expect(page.getByText("is blocked from buying: Unpaid damage")).toBeVisible();
      await expect(start).toBeDisabled();
    } else await expect(start).toBeEnabled();
  },
};
for (const what of ["Coming in", "Booking", "Buying"] as const) {
  test(`a block from ${what.toLowerCase()} stops that and nothing else, until it is lifted`, async ({ page }) => {
    test.setTimeout(90_000);
    const person = await someone(page, "Thorn");
    await blockFrom(page, person, what);
    for (const each of ["Coming in", "Booking", "Buying"] as const) await asks[each](page, person, each === what);
    await liftBlock(page, person);
    await asks[what](page, person, false);
  });
}

test("a price increase is looked at, one member is left out, and it is planned", async ({ page }) => {
  test.setTimeout(150_000);
  await page.goto("/price-increases");
  await page.getByRole("button", { name: "Add a price increase" }).click();
  const box = page.getByRole("dialog");
  const plan = box.getByLabel("Plan", { exact: true });
  // Until the plans are here it is a short, empty list, also where there are many.
  await expect(box.locator("button.picker").or(plan.locator("option").nth(1)).first()).toBeAttached();
  if (await plan.evaluate((e) => e.tagName === "SELECT")) await plan.selectOption({ index: 1 });
  else { await plan.click(); await page.getByRole("listbox").getByRole("option").first().click(); }
  await box.getByLabel("How").selectOption("percent");
  await box.getByLabel("Percent").fill("5");
  await box.getByRole("button", { name: /20\d\d/ }).last().click();
  await box.getByLabel("Reason").fill("Costs went up");
  await box.getByRole("button", { name: "See who it is for" }).click();
  await expect(page.getByRole("heading", { name: "Who pays what" })).toBeVisible();
  const sum = page.getByText(/will pay more from their next payment/), before = (await sum.textContent())!;
  await page.getByRole("button", { name: /^Leave out/ }).first().click();
  await expect(page.getByRole("button", { name: /^Put back/ })).toHaveCount(1);
  await expect(sum).not.toHaveText(before);
  await accessible(page);
  await page.getByRole("button", { name: "Plan the increase" }).click();
  await expect(page.getByText(/^Planned, from/)).toBeVisible({ timeout: 120_000 });
});

test("a company is added with an agreement and its people", async ({ page }) => {
  const name = `Heron Rope Works ${Date.now()}`;
  await page.goto("/companies");
  await page.getByRole("button", { name: "Add a company" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill(name);
  await page.getByRole("dialog").getByRole("button", { name: "Add company" }).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("Staff");
  await page.getByRole("dialog").getByLabel("Who qualifies").fill("Everyone on the payroll");
  await page.getByRole("dialog").getByRole("button", { name: "Add agreement" }).click();
  await expect(page.getByText("50% of any plan")).toBeVisible();
  await page.getByRole("button", { name: "Add people" }).click();
  await page.getByRole("dialog").getByLabel("One person on each line").fill("Dana Whitlock, dana.whitlock@example.com, 1042\nOla Fenn, 1043");
  await page.getByRole("dialog").getByRole("button", { name: "Add 2 people" }).click();
  await expect(page.getByText("Ola Fenn")).toBeVisible();
  await accessible(page);
});

const places: Record<string, string | ((page: Page) => Promise<string>)> = {
  "coming changes": "/coming", companies: "/companies", "price increases": "/price-increases", "selling a membership": "/members/join",
  "a household": async (page) => `/members/${await first(page, async (p) => (await read<{ homes: unknown[] }>(page, `/v1/people/${p.id}/family`)).homes.length > 0)}/household`,
  "a history with plans": async (page) => `/members/${await first(page, async (p) => (await read<{ ahead: unknown[] }>(page, `/v1/people/${p.id}/timeline`)).ahead.length > 0)}/history`,
  "a company": async (page) => `/companies/${(await read<Row[]>(page, "/v1/companies"))[0]!.id}`,
  "a price increase": async (page) => `/price-increases/${(await read<Row[]>(page, "/v1/price-increases"))[0]!.id}`,
  "making two records one": async (page) => { const [a, b] = (await read<{ people: Row[] }>(page, "/v1/people?standing=none&limit=2")).people; return `/members/${a!.id}/merge?with=${b!.id}`; },
  "freezing": active, "changing the plan": active, "ending a membership": active,
};

/** The first active member who has what the page is about. */
async function first(page: Page, has: (person: Row) => Promise<boolean>) {
  for (const person of (await read<{ people: Row[] }>(page, "/v1/people?standing=active&limit=200")).people) if (await has(person)) return person.id;
  throw new Error("nobody has it");
}

/** An active member who pays for themselves, owes nothing and is billed for today, so that a freeze gives something back. */
async function active(page: Page) {
  return `/members/${await toLookAt(async () => {
    const { people } = await read<{ people: (Row & { owes_minor: number })[] }>(page, "/v1/people?standing=active&limit=200");
    const all = people.filter((p) => p.owes_minor === 0).map((p) => ({ ...p, person_id: p.id }));
    return (await own(all, async (p) => {
      const its = await read<{ state: string; payer_id: string; today: string; billed_through: string | null; freezes: unknown[] }[]>(page, `/v1/people/${p.id}/memberships`), one = its[0];
      return its.length === 1 && one!.state === "active" && one!.payer_id === p.id && !one!.freezes.length && (one!.billed_through ?? "") >= one!.today;
    })).id;
  })}`;
}

/** What opens on top of a page. */
const opened: Record<string, (page: Page) => Promise<void>> = {
  "freezing": async (page) => {
    await page.getByRole("button", { name: "Freeze", exact: true }).first().click();
    await expect(page.getByRole("dialog").getByRole("heading", { name: "What changes" })).toBeVisible();
    await expect(page.getByRole("dialog").getByText(/for days (billed already|that another system billed)/)).toBeVisible();
  },
  "changing the plan": async (page) => {
    await page.getByRole("button", { name: "Change plan" }).first().click();
    await page.getByRole("dialog").getByLabel(/^From .* to$/).selectOption({ index: 1 });
    await expect(page.getByRole("dialog").locator('.outcome[aria-busy="false"]')).toBeVisible();
  },
  "ending a membership": async (page) => {
    await page.getByRole("button", { name: "End", exact: true }).first().click();
    await expect(page.getByRole("dialog").locator('.outcome[aria-busy="false"]')).toBeVisible();
  },
};
for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, place] of Object.entries(places)) {
    test(`${name} works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      await page.goto(typeof place === "string" ? place : await place(page));
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      await expect(page.locator(".loading")).toHaveCount(0);
      await opened[name]?.(page);
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}-${colorScheme}.png`, fullPage: true });
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
        // The button that saves is there without a scroll, and a stacked row is as wide as its table.
        if (opened[name]) await expect.soft(page.getByRole("dialog").locator("footer .main")).toBeInViewport({ ratio: 1 });
        const narrow = await page.locator("table.headed").evaluateAll((all) => (all as HTMLTableElement[]).filter((t) => t.tBodies[0]!.rows[0]!.offsetWidth < t.offsetWidth - 1).length);
        expect.soft(narrow, `tables with narrow rows at ${width}`).toBe(0);
        if (width !== 1024) await accessible(page);
      }
    });
  }
}
