import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import type { components } from "../src/schema";
import { club, openClub, session } from "./full-club";

type S = components["schemas"];

test.use({ timezoneId: "America/New_York", locale: "en-US" });

const school = "00000000-0000-4000-8000-0000000000a1", person = "00000000-0000-4000-8000-0000000000a2", asked = "00000000-0000-4000-8000-0000000000a3";
const turf = "00000002-0000-4000-8000-000000000007";
const id = (n: number) => `00000000-0000-4000-9000-${String(n).padStart(12, "0")}`;
const tuesdays = Array.from({ length: 10 }, (_, n) => new Date(Date.UTC(2027, 0, 19 + 7 * n)).toISOString().slice(0, 10));

function rental(over: Partial<S["RentalAgreement"]> = {}): S["RentalAgreement"] {
  const dates = over.dates ?? tuesdays.map((day, n) => ({ id: id(100 + n), space_id: turf, space: "Turf", starts_local: `${day}T17:00`, minutes: 90, state: "kept", by_hand: false, begun: false }));
  const left = dates.filter((d) => d.state === "kept" && !d.begun);
  return {
    id: id(1), version: 1, number: 12, club_id: club, club: "Tidewater Harbour", company_id: school, renter: "Saltmarsh School", title: "Winter training", people: 28, state: "held", held_until: "2027-01-21T05:00:00Z", held_until_local: "2027-01-21T00:00", bills: "outside", created_at: "2027-01-13T15:00:00Z",
    contact: { person_id: person, name: "Wren Adair", has_email: true, books: true }, ...over, dates, next_local: left[0]?.starts_local, next_space: left[0]?.space, left: left.length, dates_kept: left.length,
  };
}

/** The invented club with one rental in it, and what the page sends about it. */
async function start(page: Page, over: { taken?: string[]; adult?: boolean | null; nobody?: boolean; contacts?: S["CompanyContact"][] } = {}) {
  const contacts = over.contacts ?? [{ id: id(900), version: 1, person_id: person, name: "Wren Adair", email: "sport@saltmarsh.example.com", roles: ["books", "signs"] }];
  await openClub(page);
  const sent: { path: string; body: Record<string, unknown> }[] = [];
  let its = rental(over.nobody ? { contact: null } : {});
  const more = Array.from({ length: 40 }, (_, n) => rental({ id: id(10 + n), number: 13 + n, title: n % 2 ? "Birthday party" : "Choir practice", renter: `Ada Birch ${n}`, person_id: person, company_id: null, state: "confirmed", held_until: null, held_until_local: null }));
  await page.route(/\/v1\/(rental-agreements|rentals|find|people|companies|company-contacts)/, async (route) => {
    const url = new URL(route.request().url()), path = url.pathname, method = route.request().method(), body = (method === "GET" ? {} : route.request().postDataJSON() ?? {}) as Record<string, unknown>;
    if (method !== "GET") sent.push({ path, body });
    const json = (json: unknown, status = 200) => route.fulfill({ status, json });
    if (path === "/v1/rental-agreements/page") return json({ rows: [its, ...more], sums_later: false, total: { count: 41, exact: true } });
    if (path === "/v1/rental-agreements/marks") return json({ marks: [], exact: true });
    if (path === "/v1/rentals") return json([{ id: asked, space_id: turf, space: "Turf", club_id: club, club: "Tidewater Harbour", person_id: person, person: "Wren Adair", purpose: "Sports day", people: 40, starts_local: "2027-01-23T10:00", minutes: 120, state: "asked", created_at: "2027-01-10T15:00:00Z", taken: false }] satisfies S["Rental"][]);
    if (path === "/v1/find/companies") return json({ rows: [{ id: school, name: "Saltmarsh School" }] });
    if (path === `/v1/companies/${school}`) return json({ id: school, version: 1, name: "Saltmarsh School", sort: "school", agreements: 0, employees: 0, members: 0, shares: 0, agreements_list: [], people: [] });
    if (path.startsWith("/v1/compan")) {
      const b = body as S["NewCompanyContact"], at = contacts.findIndex((c) => path.includes(c.id));
      if (method === "POST" && at < 0) {
        if (!b.adult && over.adult === null) return json({ type: "adult_unknown", status: 409, detail: "Is Wren Adair an adult? Only an adult can be a contact." }, 409);
        contacts.push({ id: id(900 + contacts.length), version: 1, person_id: b.person_id, name: "Wren Adair", email: "wren@example.com", roles: b.roles });
      } else if (path.endsWith("/end")) contacts.splice(at, 1);
      else if (method === "PATCH") contacts[at] = { ...contacts[at]!, version: contacts[at]!.version + 1, roles: b.roles };
      return json(contacts, method === "POST" && at < 0 ? 201 : 200);
    }
    if (path === "/v1/people") return json({ people: [{ id: person, first_name: "Wren", last_name: "Adair" }] });
    if (path === "/v1/rental-agreements/preview") {
      const dates = (body as S["RentalLook"]).dates.map((d) => ({ ...d, taken: over.taken?.includes(d.starts_local.slice(0, 10)) ? `Turf is taken by Conditioning, 17:30 to 18:15 on ${d.starts_local.slice(0, 10)}.` : null }));
      return json({ dates, adult: over.adult === undefined ? true : over.adult } satisfies S["RentalPreview"]);
    }
    if (path === "/v1/rental-agreements") {
      const b = body as S["NewRentalAgreement"];
      its = rental({ title: b.title, state: b.held_until ? "held" : "confirmed", ...(b.held_until ? {} : { held_until: null, held_until_local: null }), dates: b.dates.map((d, n) => ({ id: id(200 + n), space_id: d.space_id, space: "Turf", starts_local: d.starts_local, minutes: d.minutes, state: "kept", by_hand: false, begun: false })) });
      return json(its, 201);
    }
    if (method === "POST") {
      const version = its.version + 1, date = path.match(/dates\/([^/]+)/)?.[1];
      if (path.endsWith("/confirm")) its = rental({ ...its, version, state: "confirmed", held_until: null, held_until_local: null });
      else if (path.endsWith("/contact")) its = rental({ ...its, version, contact: { person_id: person, name: "Wren Adair", has_email: true, books: true } });
      else if (path.endsWith("/move")) its = rental({ ...its, version, dates: its.dates.map((d) => (d.id === date ? { ...d, ...(body as S["NewRentalDate"]), by_hand: true } : d)) });
      else if (date) its = rental({ ...its, version, dates: its.dates.map((d) => (d.id === date ? { ...d, state: "cancelled", reason: String(body.reason) } : d)) });
      else if (path.endsWith("/cancel")) its = rental({ ...its, version, state: "cancelled", reason: String(body.reason), dates: its.dates.map((d) => ({ ...d, state: "cancelled" })) });
    }
    return json(its);
  });
  return sent;
}

const fine = async (page: Page) => expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => `${v.id}: ${v.nodes[0]?.html}`)).toEqual([]);
const choose = async (page: Page, label: string, name: string) => {
  await page.getByLabel(label, { exact: true }).click();
  await page.getByRole("option", { name }).first().click();
};

test("a school gets ten Tuesdays, without the one that is taken", async ({ page }) => {
  const sent = await start(page, { taken: ["2027-02-02"] });
  await page.goto("/rentals/new");
  await page.getByRole("radio", { name: "An organization" }).check();
  await choose(page, "Company or school", "Saltmarsh School");
  await expect(page.getByRole("combobox", { name: "Contact" })).toHaveValue(person);
  await expect(page.getByText("Gets the messages about this rental.")).toBeVisible();
  await page.getByLabel("Purpose").fill("Winter training");
  await choose(page, "Room", "Turf");
  await page.getByLabel("Day", { exact: true }).fill("1/19/2027");
  await page.getByRole("radio", { name: "Every week" }).check();
  await page.getByLabel("Last day").fill("3/23/2027");
  await page.getByLabel("From", { exact: true }).fill("17:00");
  await page.getByLabel("Until", { exact: true }).fill("18:30");
  await expect(page.getByRole("heading", { name: "1 of 10 dates taken" })).toBeVisible();
  await expect(page.getByRole("row", { name: /Feb 2, 2027/ })).toContainText("Turf is taken by Conditioning, 5:30");
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  await expect(page.getByRole("button", { name: "Hold 10 dates" })).toBeDisabled();
  await fine(page);
  await page.getByRole("button", { name: "Leave out what is taken" }).click();
  await page.getByRole("button", { name: "Hold 9 dates" }).click();
  await expect(page.getByRole("heading", { name: "Winter training", level: 1 })).toBeVisible();
  await expect(page.getByText("Harbor sends no bill for this.")).toBeVisible();
  const made = sent.find((s) => s.path === "/v1/rental-agreements")!.body as S["NewRentalAgreement"];
  expect(made).toMatchObject({ club_id: club, company_id: school, booked_by_id: person, person_id: null, held_until: "2027-01-20", request_id: null });
  expect(made.dates.map((d) => d.starts_local)).toEqual(tuesdays.filter((d) => d !== "2027-02-02").map((d) => `${d}T17:00`));
  expect(new Set(made.dates.map((d) => d.minutes))).toEqual(new Set([90]));
});

test("a held rental is confirmed, one date moves and one is cancelled", async ({ page }) => {
  const sent = await start(page);
  await page.goto("/rentals");
  await expect(page.getByRole("grid").or(page.getByRole("table")).first()).toContainText("Held until Jan 20, 2027");
  await fine(page);
  await page.goto(`/rentals/${id(1)}`);
  await page.getByRole("button", { name: "Confirm rental" }).click();
  await expect(page.getByRole("button", { name: "Confirm rental" })).toHaveCount(0);
  await page.getByRole("button", { name: "More for Jan 19, 2027" }).click();
  await page.getByRole("menuitem", { name: "Move" }).click();
  const box = page.getByRole("dialog");
  await expect(box.getByRole("button", { name: "Move date" })).toBeDisabled();
  await box.getByLabel("From", { exact: true }).fill("18:00");
  await box.getByLabel("Until", { exact: true }).fill("19:30");
  await expect(box.getByLabel("Tell Wren Adair")).toBeChecked();
  await box.getByLabel("Tell Wren Adair").uncheck();
  await box.getByRole("button", { name: "Move date" }).click();
  await expect(page.getByRole("row", { name: /Jan 19, 2027/ })).toContainText("6:00");
  await page.getByRole("button", { name: "More for Jan 26, 2027" }).click();
  await page.getByRole("menuitem", { name: "Cancel this date" }).click();
  await box.getByLabel("Reason").fill("School holiday");
  await fine(page);
  await box.getByRole("button", { name: "Cancel date" }).click();
  await expect(page.getByRole("row", { name: /Jan 26, 2027/ })).toContainText("School holiday");
  await expect(page.getByRole("heading", { name: "9 dates left" })).toBeVisible();
  await fine(page);
  expect(sent.map((s) => s.path.replace(id(1), "")).map((p) => p.split("/").at(-1))).toEqual(["confirm", "move", "cancel"]);
  expect(sent.map((s) => s.body.tell)).toEqual([undefined, false, true]);
});

test("a request is approved by a rental that is filled in from it, and an unknown age is asked", async ({ page }) => {
  const sent = await start(page, { adult: null });
  await page.goto("/rentals/requests");
  await page.getByRole("button", { name: /Wren Adair/ }).or(page.getByRole("link", { name: /Wren Adair/ })).first().click();
  await page.getByRole("dialog").getByRole("link", { name: "Approve" }).click();
  await expect(page.getByLabel("Purpose")).toHaveValue("Sports day");
  await page.getByRole("radio", { name: "Confirm it" }).check();
  const go = page.getByRole("button", { name: "Confirm 1 date" });
  await expect(page.getByLabel("Wren Adair is an adult")).toBeVisible();
  await expect(go).toBeDisabled();
  await page.getByLabel("Wren Adair is an adult").check();
  await go.click();
  await expect.poll(() => sent.find((s) => s.path === "/v1/rental-agreements")?.body).toMatchObject({ request_id: asked, person_id: person, adult: true, held_until: null, dates: [{ space_id: turf, starts_local: "2027-01-23T10:00", minutes: 120 }] });
});

/** Someone who may change companies as well. */
const asManager = (page: Page) => page.route("**/v1/session", async (route) => {
  await route.fulfill({ json: { ...session, permissions: { ...session.permissions, "people.write": null, "memberships.write": null } } });
});

test("a school gets a contact, and an unknown age is asked", async ({ page }) => {
  const sent = await start(page, { adult: null, contacts: [] });
  await asManager(page);
  await page.goto(`/companies/${school}`);
  await expect(page.getByText("Nobody yet. Messages about a rental go to the contact who books.")).toBeVisible();
  await page.getByRole("button", { name: "Add a contact" }).click();
  const box = page.getByRole("dialog"), add = box.getByRole("button", { name: "Add contact" });
  await expect(add).toBeDisabled();
  await box.getByLabel("Who").fill("Wren");
  await page.getByRole("option", { name: /Wren Adair/ }).click();
  await box.getByLabel("Signs").check();
  await fine(page);
  await add.click();
  await box.getByLabel("Wren Adair is an adult").check();
  await add.click();
  const row = page.getByRole("row", { name: /Wren Adair/ });
  await expect(row).toContainText("Books, Signs");
  await fine(page);
  await row.getByRole("button", { name: "More for Wren Adair" }).click();
  await page.getByRole("menuitem", { name: "Change" }).click();
  await box.getByLabel("Gets the bills").check();
  await box.getByRole("button", { name: "Save" }).click();
  await expect(row).toContainText("Gets the bills");
  await row.getByRole("button", { name: "More for Wren Adair" }).click();
  await page.getByRole("menuitem", { name: "Remove" }).click();
  await expect(row).toHaveCount(0);
  expect(sent.map((s) => s.body)).toEqual([{ person_id: person, roles: ["books", "signs"], adult: false }, { person_id: person, roles: ["books", "signs"], adult: true }, { roles: ["books", "signs", "bills"] }, {}]);
});

test("a rental without a contact says that nobody hears of it, and gets one", async ({ page }) => {
  const sent = await start(page, { nobody: true });
  await page.goto(`/rentals/${id(1)}`);
  await expect(page.getByText("No one gets a message about this rental.")).toBeVisible();
  await page.getByRole("button", { name: "More for Winter training" }).click();
  await page.getByRole("menuitem", { name: "Cancel rental" }).click();
  await expect(page.getByRole("dialog").getByText("Nobody gets a message about it.")).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "Keep rental" }).click();
  await page.getByRole("button", { name: "Choose a contact" }).click();
  await page.getByRole("dialog").getByLabel("Contact").selectOption("Wren Adair");
  await fine(page);
  await page.getByRole("dialog").getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Gets the messages about this rental.")).toBeVisible();
  expect(sent.map((s) => s.body)).toEqual([{ booked_by_id: person }]);
});

test("a child cannot rent", async ({ page }) => {
  await start(page, { adult: false });
  await page.goto(`/rentals/new?request=${asked}`);
  await expect(page.getByText("A child cannot rent. Choose the parent who rents.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Hold 1 date" })).toBeDisabled();
});

for (const width of [390, 1024, 1728]) test(`the rentals fit a screen of ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await start(page);
  for (const to of ["/rentals", `/rentals/${id(1)}`, `/rentals/new?request=${asked}`, "/rentals/requests", `/companies/${school}`]) {
    await page.goto(to);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), to).toBeLessThanOrEqual(0);
  }
});
