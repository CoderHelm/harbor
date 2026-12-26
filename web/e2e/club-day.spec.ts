import { expect, type Locator, type Page } from "@playwright/test";
import { own } from "./own";
import { test } from "./sign-in";

type Club = { id: string; name: string; time_zone: string };
const get = async <T>(page: Page, path: string) => (await (await page.request.get(path)).json()) as T;
const dayAt = (timeZone: string) => new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone }).format(new Date());

/** What a form sends, without changing anything other tests look at. */
async function sent(page: Page, path: string | RegExp, press: string) {
  await page.route((url) => (typeof path === "string" ? url.pathname === path : path.test(url.pathname)), (route) => (route.request().method() === "POST" ? route.fulfill({ status: 503, json: { title: "Not now" } }) : route.fallback()));
  const asked = page.waitForRequest((r) => r.method() === "POST" && (typeof path === "string" ? new URL(r.url()).pathname === path : path.test(new URL(r.url()).pathname)));
  await page.getByRole("dialog").getByRole("button", { name: press }).click();
  return (await asked).postDataJSON();
}

// At any hour one of these is on another day than the clubs.
for (const timezoneId of ["Pacific/Kiritimati", "Pacific/Pago_Pago"]) {
  test.describe(`with the desk's clock in ${timezoneId}`, () => {
    test.use({ timezoneId });

    async function atTidewater(page: Page) {
      const club = (await get<Club[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!;
      await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club.id);
      return club;
    }

    test("a deposit reached the bank on the club's day", async ({ page }) => {
      const club = await atTidewater(page);
      await page.goto("/matching");
      await page.getByRole("button", { name: "Record a deposit" }).click();
      const box = page.getByRole("dialog");
      await box.getByLabel("What reached the bank").selectOption("wire");
      await box.getByLabel("Amount").fill("70.00");
      expect(await sent(page, "/v1/billing/deposits", "Record $70.00")).toMatchObject({ club_id: club.id, received_on: dayAt(club.time_zone) });
      await box.getByLabel("Reached the bank on").fill("today");
      expect(await sent(page, "/v1/billing/deposits", "Record $70.00")).toMatchObject({ received_on: dayAt(club.time_zone) });
    });

    test("a tax rate begins on the club's day", async ({ page }) => {
      const club = await atTidewater(page);
      await page.goto("/billing-setup/accounts");
      await page.getByRole("button", { name: "Add a rate" }).click();
      const box = page.getByRole("dialog");
      await box.getByLabel("Name", { exact: true }).fill("State");
      await box.getByLabel("Percent").fill("4");
      expect(await sent(page, `/v1/clubs/${club.id}/billing`, "Save")).toMatchObject({ tax_rate: { starts_on: dayAt(club.time_zone) } });
    });

    test("the first part of an invoice is due on the club's day", async ({ page }) => {
      const clubs = await get<Club[]>(page, "/v1/clubs");
      const { invoices } = await get<{ invoices: { id: string; person_id: string | null; open_minor: number }[] }>(page, "/v1/invoices?limit=100");
      const whole = (id: string) => get<{ id: string; club_id: string; state: string; installments: unknown[] }>(page, `/v1/invoices/${id}`);
      const open = await whole((await own(invoices, async (i) => {
        if (i.open_minor <= 0) return false;
        const { state, installments } = await whole(i.id);
        return ["open", "overdue"].includes(state) && !installments.length;
      })).id);
      await page.goto(`/invoices/${open.id}`);
      await page.getByRole("button", { name: "More" }).click();
      await page.getByRole("menuitem", { name: "Pay in parts" }).click();
      const body = await sent(page, `/v1/invoices/${open.id}/installments`, "Agree to these parts");
      expect(body.parts[0].due_on).toBe(dayAt(clubs.find((c) => c.id === open.club_id)!.time_zone));
    });

    test("an agreement for every club begins once the day has begun at each of them", async ({ page }) => {
      const clubs = await get<Club[]>(page, "/v1/clubs"), [company] = await get<{ id: string }[]>(page, "/v1/companies");
      await page.goto(`/companies/${company!.id}`);
      await page.getByRole("button", { name: "Add", exact: true }).click();
      const box = page.getByRole("dialog");
      await box.getByLabel("Name").fill("Staff");
      await box.getByLabel("Who qualifies").fill("Everyone on the payroll");
      expect(await sent(page, /\/agreements$/, "Add agreement")).toMatchObject({ starts_on: clubs.map((c) => dayAt(c.time_zone)).toSorted()[0] });
    });

    test("a season opens at the hour the club's own clock shows", async ({ page }) => {
      const club = await atTidewater(page);
      await page.goto("/programs");
      await page.getByRole("button", { name: "Add a season" }).first().click();
      const box = page.getByRole("dialog");
      await box.getByLabel("Name").fill("Late lessons");
      await box.getByLabel("First day").fill("2031-01-06");
      await box.getByLabel("Last day").fill("2031-03-28");
      await box.getByLabel("Opens for members").fill("2030-12-02");
      const { members_open_at } = await sent(page, "/v1/seasons", "Add season");
      const there = new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "short", timeZone: club.time_zone }).format(new Date(members_open_at));
      expect(there).toBe("2030-12-02 09:00");
    });
  });
}

/** The list of clubs stays away until `arrive`. What a page lets somebody do before that would go by another clock. */
async function withoutClubs(page: Page) {
  let arrive!: () => void;
  const there = new Promise<void>((done) => { arrive = done; });
  await page.route((url) => url.pathname === "/v1/clubs", async (route) => { await there; await route.continue(); });
  const offered = async (what: Locator) => {
    await expect(page.getByRole("navigation", { name: "Menu" }).first()).toBeVisible();
    return what.first().waitFor({ timeout: 3_000 }).then(() => true, () => false);
  };
  /** Presses as early as the page lets somebody. */
  const press = async (button: Locator) => { if (!(await offered(button))) arrive(); await button.first().click(); };
  return { arrive, offered, press };
}

// It is another day there than at a club in New York, at every hour.
const elsewhere = ["Pacific/Kiritimati", "Pacific/Pago_Pago"].find((zone) => dayAt(zone) !== dayAt("America/New_York"))!;

test.describe("before the clubs are known", () => {
  test.describe("on another day", () => {
    test.use({ timezoneId: elsewhere });

    test("a membership begins on the club's day", async ({ page }) => {
      const all = await get<Club[]>(page, "/v1/clubs"), club = all.find((c) => c.name === "Tidewater Harbour")!;
      const made = await page.request.post("/v1/people", { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data: { first_name: "Wren", last_name: `Early ${Date.now()}`, home_club_id: club.id } });
      expect(made.status()).toBe(201);
      await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club.id);
      const clubs = await withoutClubs(page), asked = page.waitForRequest((r) => new URL(r.url()).pathname === "/v1/memberships/preview");
      await page.goto(`/members/join?person=${((await made.json()) as { id: string }).id}`);
      // A day that was chosen stays, so it goes away from today and back.
      await clubs.press(page.locator(".quick button").nth(1));
      await page.getByRole("button", { name: "Today", exact: true }).click();
      clubs.arrive();
      await page.locator(".plans").getByText("One Club", { exact: true }).click();
      expect((await asked).postDataJSON()).toMatchObject({ club_id: club.id, starts_on: dayAt(club.time_zone) });
    });
  });

  test.describe("at another hour", () => {
    test.use({ timezoneId: "Pacific/Pago_Pago" });

    test("a season opens at the hour of the club", async ({ page }) => {
      const club = (await get<Club[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!;
      await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club.id);
      const clubs = await withoutClubs(page);
      await page.goto("/programs");
      await clubs.press(page.getByRole("button", { name: "Add a season" }));
      const box = page.getByRole("dialog");
      await box.getByLabel("Name").fill("Early lessons");
      await box.getByLabel("First day").fill("2031-01-06");
      await box.getByLabel("Last day").fill("2031-03-28");
      await box.getByLabel("Opens for members").fill("2030-12-02");
      const { members_open_at } = await sent(page, "/v1/seasons", "Add season");
      clubs.arrive();
      expect(new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "short", timeZone: club.time_zone }).format(new Date(members_open_at))).toBe("2030-12-02 09:00");
    });

    test("the history of who pays shows the hour of the club", async ({ page }) => {
      const { debts } = await get<{ debts: { person_id: string | null }[] }>(page, "/v1/billing/debts?limit=100");
      const held = (await Promise.all(debts.filter((d) => d.person_id).slice(0, 8).map((d) => get<{ id: string; club_id: string }[]>(page, `/v1/people/${d.person_id}/memberships`)))).flat()[0]!;
      const zone = (await get<Club[]>(page, "/v1/clubs")).find((c) => c.id === held.club_id)!.time_zone, at = "2030-01-08T02:00:00Z";
      const hour = (timeZone: string) => new RegExp(`, ${new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit", timeZone }).format(new Date(at)).slice(0, -3)}`);
      const shares = await get<object>(page, `/v1/memberships/${held.id}/shares`);
      await page.route("**/v1/memberships/*/shares", (route) => route.fulfill({ json: { ...shares, changes: [{ at, what: "added", payer: "Wren Tide", amount_minor: 1000, by: "Grace Lin" }] } }));
      const clubs = await withoutClubs(page);
      await page.goto(`/billing/share/${held.id}`);
      expect(await clubs.offered(page.locator("dt", { hasText: hour("Pacific/Pago_Pago") }))).toBe(false);
      clubs.arrive();
      await expect(page.locator("dt", { hasText: hour(zone) })).toBeVisible();
    });

    test("a browser with other rules shows the hour the server goes by", async ({ page }) => {
      const { debts } = await get<{ debts: { person_id: string | null }[] }>(page, "/v1/billing/debts?limit=100");
      const held = (await Promise.all(debts.filter((d) => d.person_id).slice(0, 8).map((d) => get<{ id: string; club_id: string }[]>(page, `/v1/people/${d.person_id}/memberships`)))).flat()[0]!;
      const { time_zone } = (await get<Club[]>(page, "/v1/clubs")).find((c) => c.id === held.club_id)!;
      const clocks = await get<{ time_zone: string; moments: number[]; offsets: number[] }[]>(page, "/v1/clubs/clocks");
      const known = clocks.find((c) => c.time_zone === time_zone)!;
      expect(known.offsets).toHaveLength(known.moments.length + 1);
      // As if that place changed to nine hours ahead on January 8, 2030, at 01:30 in UTC. No browser knows of it.
      const changes = Date.parse("2030-01-08T01:30:00Z") / 1000, until = known.moments.filter((m) => m < changes);
      await page.route("**/v1/clubs/clocks", (route) => route.fulfill({ json: [{ time_zone, moments: [...until, changes], offsets: [...known.offsets.slice(0, until.length + 1), 9 * 3600] }] }));
      const shares = await get<object>(page, `/v1/memberships/${held.id}/shares`);
      await page.route("**/v1/memberships/*/shares", (route) => route.fulfill({ json: { ...shares, changes: [{ at: "2030-01-08T02:00:00Z", what: "added", payer: "Wren Tide", amount_minor: 1000, by: "Grace Lin" }] } }));
      await page.goto(`/billing/share/${held.id}`);
      await expect(page.locator("dt", { hasText: /Jan 8, 2030.*, 11:00/ })).toBeVisible();
    });

    test("the front desk shows the hour the server goes by", async ({ page }) => {
      const { id, time_zone } = (await get<Club[]>(page, "/v1/clubs")).find((c) => c.name === "Tidewater Harbour")!;
      await page.addInitScript((club) => localStorage.setItem("harbor-club", club), id);
      const known = (await get<{ time_zone: string; moments: number[]; offsets: number[] }[]>(page, "/v1/clubs/clocks")).find((c) => c.time_zone === time_zone)!;
      await page.route("**/v1/clubs/clocks", (route) => route.fulfill({ json: [{ ...known, offsets: known.offsets.map((o) => o + 1800) }] }));
      const hour = () => new Intl.DateTimeFormat("en-US", { timeStyle: "short", timeZone: time_zone }).format(Date.now() + 1_800_000);
      await page.goto("/desk");
      // It moves on every five seconds.
      await expect.poll(async () => (await page.locator(".desk-clock").textContent())?.replace(/\s/g, " ") === hour().replace(/\s/g, " "), { timeout: 15_000 }).toBe(true);
    });

    test("a link to pay ends on the club's day", async ({ page }) => {
      const { debts } = await get<{ debts: { person_id: string | null; in_flight: boolean }[] }>(page, "/v1/billing/debts?limit=100");
      const debt = await own(debts, (d) => !d.in_flight);
      // The evening of January 7 at every club of the demo, and already the next day in UTC.
      await page.route("**/v1/billing/accounts/*/pay-link", (route) => route.fulfill({ status: 201, json: { url: "https://example.com/pay#secret", amount_minor: 4900, currency: "USD", expires_at: "2031-01-08T02:00:00Z" } }));
      const clubs = await withoutClubs(page);
      await page.goto(`/members/${debt.person_id}/payments`);
      await clubs.press(page.getByRole("button", { name: "More about this balance" }));
      await page.getByRole("menuitem", { name: "Make a link to pay" }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Make the link" }).click();
      await expect(page.getByRole("dialog")).toContainText("works until Jan 7, 2031");
      clubs.arrive();
    });
  });
});
