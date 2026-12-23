import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { test } from "./sign-in";

type Run = { id: string; club_id: string; state: string };
type Debt = { id: string; payer: string; person_id: string | null; due_minor: number; in_flight: boolean };
const get = async <T>(page: Page, path: string) => {
  const answer = await page.request.get(path);
  if (!answer.ok()) throw new Error(`${path} was answered ${answer.status()}: ${await answer.text()}`);
  return (await answer.json()) as T;
};
const runs = (page: Page) => get<Run[]>(page, "/v1/billing/runs");
const debts = async (page: Page) => (await get<{ debts: Debt[] }>(page, "/v1/billing/debts?limit=100")).debts;
const billed = async (page: Page) => (await runs(page)).find((r) => r.state === "done")!;

type Shares = { payer: string; opens_on: string; agreements: { company: string; ends_on: string | null }[]; parts: { ends_on: string | null }[]; bills: { total_minor: number }[]; changes: { what: string }[] };
const shares = (page: Page, id: string) => get<Shares>(page, `/v1/memberships/${id}/shares`);
/** What of these still counts for a bill that comes. */
const counts = <T extends { ends_on: string | null }>(s: Shares, all: T[]) => all.filter((x) => !x.ends_on || x.ends_on >= s.opens_on);

/** The first live membership with a price, of these people, that is what the test needs. */
async function membershipOf(page: Page, people: string[], fits: (s: Shares) => boolean, what: string) {
  for (const person of people) {
    for (const m of await get<{ id: string; state: string; price_minor: number }[]>(page, `/v1/people/${person}/memberships`)) {
      if (m.state !== "active" || m.price_minor <= 0) continue;
      const s = await shares(page, m.id);
      if (s.bills.length && fits(s)) return { id: m.id, shares: s };
    }
  }
  throw new Error(`None of the ${people.length} people looked at in the sample data has ${what}.`);
}

/** A live membership of somebody who owes, for which nobody else pays now or later. */
async function shared(page: Page) {
  const people = (await debts(page)).flatMap((d) => d.person_id ?? []);
  return membershipOf(page, people, (s) => !counts(s, s.agreements).length && !counts(s, s.parts).length, "a live membership that only its own payer pays for");
}

/** A live membership that a company pays a part of by an agreement. */
async function sharedByCompany(page: Page) {
  const companies = await get<{ id: string }[]>(page, "/v1/companies");
  const lists = await Promise.all(companies.map((c) => get<{ people: { person_id: string | null }[] }>(page, `/v1/companies/${c.id}`)));
  const people = lists.flatMap((l) => l.people.flatMap((p) => p.person_id ?? []));
  return membershipOf(page, people, (s) => counts(s, s.agreements).length > 0, "a live membership that a company pays a part of");
}

/** Somebody who can pay a part, and is not the payer already. */
async function somebodyElse(page: Page, payer: string) {
  const { people } = await get<{ people: { first_name: string; last_name: string }[] }>(page, "/v1/people?limit=50");
  return people.map((p) => `${p.first_name} ${p.last_name}`).find((n) => n !== payer)!;
}

async function sound(page: Page, name: string) {
  await expect(page.locator("h1").first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1440, 1024, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}.png`, fullPage: true });
    // Soft, so every width is looked at. The test still fails.
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    if (width === 1024) continue;
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  }
}

/** Billing is done one club at a time. */
async function chooseClub(page: Page) {
  const { club_id } = await billed(page);
  await page.addInitScript((id) => localStorage.setItem("harbor-club", id), club_id);
}

const places: Record<string, (page: Page) => Promise<string>> = {
  "the billing runs": async () => "/billing",
  "a finished run": async (page) => `/billing/${(await billed(page)).id}`,
  "a run to look at": async (page) => `/billing/${(await runs(page)).find((r) => r.state !== "done")!.id}`,
  "who owes": async () => "/owed",
  invoices: async () => "/invoices",
  "an invoice": async (page) => `/invoices/${(await get<{ invoices: { id: string }[] }>(page, "/v1/invoices?limit=1")).invoices[0]!.id}`,
  payments: async () => "/payments",
  "the billing setup": async (page) => { await chooseClub(page); return "/billing-setup"; },
  "the payment provider": async (page) => { await chooseClub(page); return "/billing-setup/provider"; },
  "the steps when somebody owes": async (page) => { await chooseClub(page); return "/billing-setup/debts"; },
  "accounts and tax": async (page) => { await chooseClub(page); return "/billing-setup/accounts"; },
  "bills to companies": async (page) => { await chooseClub(page); return "/billing-setup/companies"; },
  matching: async (page) => { await chooseClub(page); return "/matching"; },
  "who pays for a membership": async (page) => `/billing/share/${(await shared(page)).id}`,
  "the payments of a member": async (page) => `/members/${(await debts(page)).find((d) => d.person_id)!.person_id}/payments`,
};
for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, place] of Object.entries(places)) {
    test(`${name} works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      await page.goto(await place(page));
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      await sound(page, `billing ${name} ${colorScheme}`);
    });
  }
}

test("somebody who owes pays at the desk, and it can be given back", async ({ page }) => {
  const debt = (await debts(page)).find((d) => d.person_id && !d.in_flight)!;
  await page.goto(`/members/${debt.person_id}/payments`);
  await expect(page.getByText(/^Owes /).first()).toBeVisible();
  await page.getByRole("button", { name: "Take payment" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("How").selectOption("cash");
  await dialog.getByRole("button", { name: /^Record / }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByText("Nothing due")).toBeVisible();

  await page.getByRole("button", { name: "Payment by cash" }).first().click();
  await page.getByRole("button", { name: "Refund", exact: true }).click();
  await page.getByLabel("Reason").fill("Paid by mistake");
  await page.getByLabel("Take it off the bill too").uncheck();
  await page.getByRole("dialog").getByRole("button", { name: /^Refund / }).click();
  await expect(page.getByText(/^Owes /).first()).toBeVisible();
});

test("a total opens to what it is made of", async ({ page }) => {
  await page.goto(`/billing/${(await billed(page)).id}`);
  await page.locator("table a, table button.opens").first().click();
  await expect(page.locator(".paper, .facts, .sum").first()).toBeVisible();
});

test("a paid bill gives the money back or keeps it as credit, and never both", async ({ page }) => {
  const { invoices } = await get<{ invoices: { id: string }[] }>(page, "/v1/invoices?state=paid&limit=1");
  await page.goto(`/invoices/${invoices[0]!.id}`);
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Take an amount off" }).click();
  const dialog = page.getByRole("dialog");
  const what = dialog.getByLabel(/was paid already$/);
  await expect(what).toHaveValue("credit");
  await expect(dialog.getByRole("button", { name: "Make a credit note" })).toBeVisible();
  await page.screenshot({ path: "shots/billing-take-an-amount-off.png" });
  await what.selectOption("refund");
  await expect(dialog.getByRole("button", { name: "Make a credit note" })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Go to the refund" }).click();
  await expect(page).toHaveURL(/\/payments\?open=/);
  await expect(page.getByRole("dialog").getByRole("button", { name: /^Refund / })).toBeVisible();
  await page.screenshot({ path: "shots/billing-refund.png" });
});

test("a page to pay on that the desk closed says so, and asks for nothing", async ({ page }) => {
  const debt = (await debts(page)).filter((d) => d.person_id && !d.in_flight).at(-1)!;
  await page.goto(`/members/${debt.person_id}/payments`);
  await page.getByRole("button", { name: "More about this balance" }).first().click();
  await page.getByRole("menuitem", { name: "Make a link to pay" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Make the link" }).click();
  const secret = new URL((await dialog.locator("code").textContent())!).hash;
  // Two tabs come to the same page.
  const other = await page.context().newPage();
  for (const tab of [page, other]) {
    await tab.goto("about:blank");
    await tab.goto(`/pay${secret}`);
    await tab.getByRole("button", { name: /pay$/i }).click();
    await expect(tab).toHaveURL(/pretend-pay/);
  }
  expect(page.url()).toBe(other.url());

  await page.goto(`/members/${debt.person_id}/payments`);
  await page.getByRole("button", { name: "Take payment" }).click();
  await dialog.getByLabel("How").selectOption("cash");
  await dialog.getByRole("button", { name: /^Record / }).click();
  await expect(dialog.getByText(/Harbor is closing it/)).toBeVisible();

  // The payer paid nothing there, and comes back to the link.
  await other.goto(`/pay${secret}`);
  await expect(other.getByRole("heading", { name: "The payment page is closed" })).toBeVisible();
  await expect(other.getByRole("button")).toHaveCount(0);
  await sound(other, "billing a closed page to pay on");
});

test("a payer who comes back while the bank is asked sees that it is on its way", async ({ page }) => {
  let state = "on_its_way";
  const asked: string[] = [];
  await page.route("**/v1/method-links/*", (route) => {
    asked.push(new URL(route.request().url()).pathname.split("/").at(-1)!);
    return route.fulfill({ json: { club: "Tidewater North", what: "pay", kind: "card", state, url: null, amount_minor: 12900, currency: "USD" } });
  });
  await page.goto("/pay#a-secret");
  await expect(page.getByRole("heading", { name: "Your payment is on its way" })).toBeVisible();
  await page.goto("about:blank");
  await page.goto("/pay?something=added");
  await expect(page.getByRole("heading", { name: "Your payment is on its way" })).toBeVisible();
  await expect(page.getByText("$129.00")).toBeVisible();
  await expect(page.getByRole("button")).toHaveCount(0);
  expect(asked).toContain("back");
  await sound(page, "billing a payment on its way");
  state = "done";
  await expect(page.getByRole("heading", { name: "Thank you, this is paid" })).toBeVisible({ timeout: 15_000 });
});

test("whoever may only look sees who can do the rest", async ({ page }) => {
  await chooseClub(page);
  await page.route("**/v1/session", async (route) => {
    const answer = await route.fetch(), session = await answer.json();
    await route.fulfill({ response: answer, json: { ...session, permissions: { "billing.read": null, "people.read": null, "memberships.read": null } } });
  });
  const debt = (await debts(page)).find((d) => d.person_id)!, open = (await runs(page)).find((r) => r.state === "ready")!;
  const { invoices } = await get<{ invoices: { id: string }[] }>(page, "/v1/invoices?state=open&limit=1");
  const tries: [string, string, string[]][] = [
    ["/billing", "Take payments and send bills", ["Compare with another system"]],
    [`/billing/${open.id}`, "Take payments and send bills", ["Start billing", "Approve", "More"]],
    [`/members/${debt.person_id}/payments`, "Take payments and send bills", ["Take payment", "Remove", "Use first"]],
    [`/invoices/${invoices[0]!.id}`, "Take payments and send bills", ["Take payment", "More"]],
    ["/matching", "Take payments and send bills", ["Record a deposit"]],
    [`/billing/share/${(await shared(page)).id}`, "Take payments and send bills", ["Add a payer", "Change", "End", "Remove"]],
    ["/billing-setup", "Change sign-in, API keys and updates", ["Change"]],
    ["/billing-setup/provider", "Change sign-in, API keys and updates", ["Change", "Add a provider"]],
    ["/billing-setup/companies", "Take payments and send bills", []],
  ];
  for (const [n, [at, says, gone]] of tries.entries()) {
    await page.goto(at);
    await expect(page.getByText(`ask somebody whose role has "${says}"`).first(), at).toBeVisible();
    for (const name of gone) await expect(page.getByRole("main").getByRole("button", { name, exact: true }), `${name} at ${at}`).toHaveCount(0);
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/billing-only-looking-${n}-${width}.png`, fullPage: true });
    }
    await page.setViewportSize({ width: 1440, height: 900 });
  }
  await page.goto("/owed");
  await page.locator("table .opens").first().click();
  await expect(page.locator(".drawer").getByText("ask somebody whose role has")).toBeVisible();
  await expect(page.locator(".drawer").getByRole("button", { name: "Take payment" })).toHaveCount(0);
});

for (const width of [1440, 390]) {
  test(`a bill is shared, changed and put back at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    const m = await shared(page), before = m.shares, other = await somebodyElse(page, before.payer);
    const saved: string[] = [];
    page.on("request", (r) => { if (r.method() === "POST" && /splits(\/|$)/.test(r.url()) && !r.url().endsWith("/preview")) saved.push(r.url()); });
    await page.goto(`/billing/share/${m.id}`);
    await page.getByRole("button", { name: "Add a payer" }).click();
    const dialog = page.getByRole("dialog"), save = dialog.getByRole("button", { name: "Add", exact: true });
    await dialog.getByLabel("Person", { exact: true }).fill(other);
    await dialog.getByRole("option", { name: other }).first().click();

    // Parts that come to more than the price are refused in words, and nothing can be pressed.
    await dialog.getByLabel("Amount", { exact: true }).fill("99999");
    await expect(dialog.getByText(/the parts would come to .* Make a part smaller/)).toBeVisible();
    await expect(save).toBeDisabled();
    await page.screenshot({ path: `shots/billing-share-refused-${width}.png` });

    await dialog.getByLabel("How much").selectOption("percent");
    await dialog.getByLabel("Percent", { exact: true }).fill("25");
    await expect(save).toBeEnabled();
    await expect(dialog.locator(".sum").first()).toContainText(other);
    await expect(dialog.locator(".sum").first()).toContainText("Together");
    if (width === 1440) {
      const together = (await dialog.locator(".sum > :last-child").first().boundingBox())!, foot = (await dialog.locator("footer").boundingBox())!;
      expect(together.y + together.height, "the total can be seen without scrolling").toBeLessThanOrEqual(foot.y);
      for (const colorScheme of ["light", "dark"] as const) {
        await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
        for (const across of [1440, 768, 390]) {
          await page.setViewportSize({ width: across, height: 900 });
          await page.screenshot({ path: `shots/billing-share-form-${across}-${colorScheme}.png` });
          expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${across}`).toBeLessThanOrEqual(0);
        }
      }
      await page.emulateMedia({ colorScheme: "light" });
      await page.setViewportSize({ width, height: 900 });
    }
    expect(saved).toEqual([]);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
    expect((await new AxeBuilder({ page }).include("dialog").analyze()).violations.map((v) => v.id)).toEqual([]);
    await save.click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByText("25% of the price").first()).toBeVisible();
    await expect(page.getByText(`${other} added by`).first()).toBeVisible();
    // One line for one addition, beside whatever was done before.
    const history = async () => (await shares(page, m.id)).changes.map((c) => c.what);
    const was = before.changes.map((c) => c.what);
    expect(await history()).toEqual(["added", ...was]);

    await page.getByRole("button", { name: `Change what ${other} pays` }).click();
    await dialog.getByLabel("How much").selectOption("rest");
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(dialog).toHaveCount(0);
    const row = (name: string) => page.locator(".payers .facts > div").filter({ has: page.getByRole("term").filter({ hasText: name }) }).first();
    await expect(row(before.payer)).toContainText("Nothing");
    await expect(row(other)).toContainText(/All of it|What is left after/);
    await expect(row(other)).toContainText(/\$\d.* of the bill of/);
    await page.screenshot({ path: `shots/billing-shared-${width}.png`, fullPage: true });

    await page.getByRole("button", { name: `Remove the part of ${other}` }).click();
    await dialog.getByRole("button", { name: "Remove" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByText(`${other} removed by`).first()).toBeVisible();
    expect(await history()).toEqual(["removed", "changed", "added", ...was]);
    const after = await shares(page, m.id);
    expect(after.bills).toEqual(before.bills);
  });
}

test("a bill that a company pays a part of is not shared as well", async ({ page }) => {
  const m = await sharedByCompany(page), other = await somebodyElse(page, m.shares.payer);
  await page.goto(`/billing/share/${m.id}`);
  await expect(page.getByText("by an agreement").first()).toBeVisible();
  await page.getByRole("button", { name: "Add a payer" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Person", { exact: true }).fill(other);
  await dialog.getByRole("option", { name: other }).first().click();
  await dialog.getByLabel("How much").selectOption("percent");
  await dialog.getByLabel("Percent", { exact: true }).fill("25");
  await expect(dialog.getByRole("alert")).toContainText("a company's agreement and a shared bill would both pay for this membership. End one of them first.");
  await expect(dialog.getByRole("button", { name: "Add", exact: true })).toBeDisabled();
  await page.screenshot({ path: "shots/billing-share-beside-an-agreement.png" });
  const { bills, parts, changes } = await shares(page, m.id);
  expect({ bills, parts, changes }).toEqual({ bills: m.shares.bills, parts: m.shares.parts, changes: m.shares.changes });
});

test("the same amount taken twice in a row is asked about, and only then taken again", async ({ page }) => {
  const debt = (await debts(page)).filter((d) => d.person_id && !d.in_flight).at(-2)!;
  // An amount of its own, so that a second round of the tests is not asked about the first.
  const minor = 100 + (Date.now() % 899), sum = (minor / 100).toFixed(2);
  await page.goto(`/members/${debt.person_id}/payments`);
  const cash = async () => {
    await page.getByRole("button", { name: "Take payment", exact: true }).first().click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("Amount").fill(sum);
    await dialog.getByLabel("How").selectOption("cash");
    await dialog.getByRole("button", { name: `Record $${sum}` }).click();
  };
  const taken = async () => (await get<{ payments: { amount_minor: number }[] }>(page, "/v1/payments?limit=50")).payments.filter((p) => p.amount_minor === minor).length;
  const before = await taken();
  await cash();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await cash();
  await expect(page.getByRole("heading", { name: "Taken a moment ago" })).toBeVisible();
  expect(await taken()).toBe(before + 1);
  await sound(page, "billing taken a moment ago");
  await page.getByRole("button", { name: `Take $${sum} once more` }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await taken()).toBe(before + 2);
});

test("a payment without an answer is let go only by whoever looked at the provider", async ({ page }) => {
  const { payments } = await get<{ payments: { id: string }[] }>(page, "/v1/payments?state=paid&limit=1");
  const id = payments[0]!.id, paid = await get<object>(page, `/v1/payments/${id}`);
  const look = "The card reader no longer knows this payment. Look for it at the provider.";
  await page.route(`**/v1/payments/${id}`, (route) => route.fulfill({ json: { ...paid, state: "unknown", taken_minor: null, paid: [], look } }));
  await page.goto(`/payments?open=${id}`);
  await page.getByRole("button", { name: "What became of it" }).click();
  const dialog = page.getByRole("dialog").last(), go = dialog.getByRole("button", { name: "Let go" });
  await expect(go).toBeDisabled();
  await sound(page, "billing what became of it");
  await dialog.getByLabel("I looked at the provider, and it was not paid").check();
  await expect(go).toBeEnabled();
  await dialog.getByLabel("At the provider", { exact: true }).selectOption("there");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await page.screenshot({ path: "shots/billing-found-at-the-provider.png" });
});
