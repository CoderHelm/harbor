import { expect, type Page } from "@playwright/test";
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
      const { invoices } = await get<{ invoices: { id: string; open_minor: number }[] }>(page, "/v1/invoices?limit=100");
      const all = await Promise.all(invoices.filter((i) => i.open_minor > 0).slice(0, 12).map((i) => get<{ id: string; club_id: string; state: string; installments: unknown[] }>(page, `/v1/invoices/${i.id}`)));
      const open = all.find((i) => i.state === "open" && !i.installments.length)!;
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
