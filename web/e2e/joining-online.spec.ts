import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import type { components } from "../src/schema";
import { test } from "./sign-in";

type Schemas = components["schemas"];

const id = (n: number) => `0190a000-0000-7000-8000-${String(n).padStart(12, "0")}`;
const link = (state: string): Schemas["LinkPage"] => ({ club: "Tidewater Harbour", what: "pay", kind: "card", state, amount_minor: 6_244, currency: "USD" });
const words = (name: string) => name.replaceAll(" ", "-");

async function sound(page: Page, name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/joining-online-${words(name)}-${width}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  }
}

/** What the page to pay says at every end of a payment. Expired is a link that Harbor answers for no more. */
const ends: Record<string, { answer: Schemas["LinkPage"] | null; title: string; says: RegExp; also?: RegExp; choose?: number; button?: string }> = {
  "before paying": { answer: link("new"), title: "Pay $62.44", says: /first payment for One Club .* Until then you owe nothing/, button: "Pay" },
  paid: { answer: link("done"), title: "Thank you, this is paid", says: /One Club at Tidewater Harbour has begun/ },
  "paid too late": { answer: link("done"), title: "Thank you, this is paid", says: /One Club has not begun. The money is yours/ },
  "on its way": { answer: link("on_its_way"), title: "Your payment is on its way", says: /Please do not pay again/ },
  closing: { answer: link("closing"), title: "The payment page is closed", says: /If you did not, you owe nothing/, also: /After that you can choose again on/ },
  closed: { answer: link("closing"), title: "The payment page is closed", says: /If you did not, you owe nothing/, also: /You can choose again on the club's own site at \d+:\d\d [AP]M\./, choose: 36 },
  refused: { answer: link("failed"), title: "Pay $62.44", says: /could not be opened. Try again/, button: "Pay" },
  expired: { answer: null, title: "This link no longer works", says: /The time to pay for One Club is over/ },
};

for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, { answer, title, says, also, choose, button }] of Object.entries(ends)) {
    test(`the page to pay for a membership, ${name}, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      await page.route("**/v1/method-links/way-back", (route) => route.fulfill({ json: { url: "https://www.example.com/account", buys: "One Club", begun: name === "paid", choose_at: choose ? new Date(Date.now() + choose * 60_000).toISOString() : null } }));
      await page.route("**/v1/method-links/read", (route) =>
        answer ? route.fulfill({ json: answer }) : route.fulfill({ status: 404, json: { type: "not_found", status: 404, detail: "There is no link with that id." } }));
      await page.goto("/pay#a-secret");
      await expect(page.getByRole("heading", { level: 1, name: title })).toBeVisible();
      await expect(page.getByText(says)).toBeVisible();
      if (also) await expect(page.getByText(also)).toBeVisible();
      await expect(page.getByRole("link", { name: "Back to www.example.com" })).toHaveAttribute("href", "https://www.example.com/account");
      if (button) await expect(page.getByRole("button", { name: button, exact: true })).toBeVisible();
      else await expect(page.getByRole("button")).toHaveCount(0);
      expect(page.url()).not.toContain("secret");
      await sound(page, `page to pay ${name} ${colorScheme}`);
    });
  }

  test(`a member who has not paid yet, as staff see it, ${colorScheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    const { people } = (await (await page.request.get("/v1/people?limit=1")).json()) as { people: { id: string }[] };
    const person = people[0]!.id;
    const waiting = (more: Partial<Schemas["WaitingMembership"]>): Schemas["WaitingMembership"] => ({
      id: id(1), plan: "One Club", billing_cadence: "monthly", club_id: id(2), club: "Tidewater Harbour", starts_on: "2030-01-15", covers: ["Ada", "Ben"], price_minor: 12_900, due_minor: 6_244, currency: "USD",
      payer_id: id(3), payer_name: "Ada Moss", opened: true, since: "2030-01-15T10:00:00Z", ...more,
    });
    await page.route(`**/v1/people/${person}`, async (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      const real = await route.fetch();
      return route.fulfill({ response: real, json: { ...(await real.json()), waiting: [waiting({})] } });
    });
    await page.goto(`/members/${person}`);
    await expect(page.getByRole("heading", { name: "Membership bought online" })).toBeVisible();
    await expect(page.getByText("Waiting for the first payment")).toBeVisible();
    await expect(page.getByText("$62.44. The page to pay is open")).toBeVisible();
    await expect(page.getByRole("link", { name: "Ada Moss" })).toHaveAttribute("href", `/members/${id(3)}`);
    await sound(page, `member ${colorScheme}`);
  });
}
