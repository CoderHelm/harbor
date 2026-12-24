import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { test } from "./sign-in";

type Run = { id: string; club_id: string; state: string };
type Debt = { id: string; payer: string; person_id: string | null; account_id: string; due_minor: number; in_flight: boolean };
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

// The first press reaches Harbor and its answer is lost on the way. The second one is turned away before
// Harbor looks at the payment: by AWS, with too many at once or an address its firewall does not like, or by Harbor because of a role that changed.
// Each takes another amount, because Harbor asks first before it takes the same one again within ten minutes.
for (const [who, cents, turned] of [
  ["the gateway", 137, { status: 429, contentType: "application/json", body: '{"message":"Too Many Requests"}' }],
  ["the firewall", 138, { status: 403, contentType: "text/html", body: "<html><h1>403 Forbidden</h1></html>" }],
  ["Harbor", 139, { status: 403, contentType: "application/problem+json", body: '{"type":"forbidden","status":403,"detail":"Your role does not allow this."}' }],
] as const) {
  test(`a payment whose answer was lost is taken once, also when ${who} turned the second press away`, async ({ page }) => {
    const debt = (await debts(page)).findLast((d) => d.person_id && !d.in_flight && d.due_minor > 1000)!;
    const taken = async () => (await get<{ payments: { id: string; amount_minor: number }[] }>(page, `/v1/payments?account_id=${debt.account_id}&limit=100`)).payments.filter((p) => p.amount_minor === cents).length;
    const before = await taken(), keys: (string | undefined)[] = [];
    await page.route("**/v1/payments", async (route) => {
      if (route.request().method() !== "POST") return route.fallback();
      keys.push(route.request().headers()["idempotency-key"]);
      if (keys.length === 1) {
        expect((await route.fetch()).ok()).toBe(true);
        return route.fulfill({ status: 504, body: "" });
      }
      return keys.length === 2 ? route.fulfill(turned) : route.fallback();
    });
    await page.goto(`/members/${debt.person_id}/payments`);
    await page.getByRole("button", { name: "Take payment" }).click();
    const dialog = page.getByRole("dialog"), record = dialog.getByRole("button", { name: /^Record / });
    await dialog.getByLabel("How").selectOption("cash");
    await dialog.getByLabel("Amount").fill(String(cents / 100));
    for (const press of [1, 2]) {
      await record.click();
      await expect.poll(() => keys.length).toBe(press);
      await expect(record).toBeEnabled();
      await expect(dialog.getByRole("alert")).toContainText(press === 1 || turned.status === 429 ? "Harbor is busy right now" : /./);
    }
    // Harbor knows the key, and answers with the payment it has already taken.
    await record.click();
    await expect(dialog).toBeHidden();
    expect(await taken()).toBe(before + 1);
    expect(keys).toHaveLength(3);
    expect(new Set(keys).size).toBe(1);
  });
}

// The key says that it is the same payment. A new key would be asked whether it is meant once more.
for (const [way, cents] of [["cash", 141], ["what is on file", 142]] as const) {
  test(`a part of one invoice paid by ${way}, whose answer was lost, is taken once`, async ({ page }) => {
    type Account = { methods: { id: string; expired: boolean }[] };
    const { invoices } = await get<{ invoices: { id: string; account_id: string; open_minor: number }[] }>(page, "/v1/invoices?state=open&limit=100");
    const busy = new Set((await debts(page)).filter((d) => d.in_flight).map((d) => d.account_id));
    const taken = async (account: string) => (await get<{ payments: { amount_minor: number; state: string }[] }>(page, `/v1/payments?account_id=${account}&limit=100`)).payments.filter((p) => p.amount_minor === cents && p.state === "paid").length;
    let invoice: (typeof invoices)[number] | undefined;
    for (const i of invoices.filter((x) => x.open_minor > 1000 && !busy.has(x.account_id))) {
      if (way === "cash" || (await get<Account>(page, `/v1/billing/accounts/${i.account_id}`)).methods.some((m) => !m.expired)) { invoice = i; break; }
    }
    const before = await taken(invoice!.account_id), keys: (string | undefined)[] = [];
    await page.route("**/v1/payments", async (route) => {
      if (route.request().method() !== "POST") return route.fallback();
      keys.push(route.request().headers()["idempotency-key"]);
      if (keys.length === 1) {
        const answer = await route.fetch();
        expect(await answer.json()).toMatchObject({ state: "paid", amount_minor: cents });
        return route.fulfill({ status: 504, body: "" });
      }
      return keys.length === 2 ? route.fulfill({ status: 429, contentType: "application/json", body: '{"message":"Too Many Requests"}' }) : route.fallback();
    });
    await page.goto(`/invoices/${invoice!.id}`);
    await page.getByRole("button", { name: "Take payment" }).click();
    const dialog = page.getByRole("dialog"), press = dialog.getByRole("button", { name: /^(Record|Charge) / });
    if (way === "cash") await dialog.getByLabel("How").selectOption("cash");
    await dialog.getByLabel("Amount").fill(String(cents / 100));
    for (const n of [1, 2]) {
      await press.click();
      await expect.poll(() => keys.length).toBe(n);
      await expect(press).toBeEnabled();
    }
    const third = page.waitForResponse((r) => r.url().endsWith("/v1/payments") && r.request().method() === "POST");
    await press.click();
    const said = await third;
    // What was taken comes first, whatever the form says.
    expect(await taken(invoice!.account_id), `the third press was answered ${said.status()} ${await said.text()}`).toBe(before + 1);
    expect(new Set(keys).size).toBe(1);
    await expect(dialog).toBeHidden();
  });
}

test("the same part of one invoice is taken once more only by whoever says so", async ({ page }) => {
  const cents = 143, { invoices } = await get<{ invoices: { id: string; account_id: string; open_minor: number }[] }>(page, "/v1/invoices?state=open&limit=100");
  const busy = new Set((await debts(page)).filter((d) => d.in_flight).map((d) => d.account_id));
  const invoice = invoices.find((i) => i.open_minor > 1000 && !busy.has(i.account_id))!;
  const taken = async () => (await get<{ payments: { amount_minor: number; state: string }[] }>(page, `/v1/payments?account_id=${invoice.account_id}&limit=100`)).payments.filter((p) => p.amount_minor === cents && p.state === "paid").length;
  const before = await taken(), dialog = page.getByRole("dialog");
  const pay = async () => {
    await page.getByRole("button", { name: "Take payment" }).click();
    await dialog.getByLabel("How").selectOption("cash");
    await dialog.getByLabel("Amount").fill("1.43");
    await dialog.getByRole("button", { name: /^Record / }).click();
  };
  await page.goto(`/invoices/${invoice.id}`);
  await pay();
  await expect(dialog).toBeHidden();
  expect(await taken()).toBe(before + 1);

  await pay();
  await expect(page.getByRole("dialog", { name: "Taken a moment ago" })).toContainText("Nothing was taken now.");
  expect(await taken()).toBe(before + 1);
  await dialog.getByRole("button", { name: "Take $1.43 once more" }).click();
  await expect(dialog).toBeHidden();
  expect(await taken()).toBe(before + 2);
});

test("who owes is one number on every page", async ({ page }) => {
  // Again when somebody pays in another test between two answers.
  await expect(async () => {
    const { attention } = await get<{ attention: { code: string; count: number }[] }>(page, "/v1/overview");
    const people = attention.find((a) => a.code === "owes")!.count;
    const owed = await get<{ people: number }>(page, "/v1/billing/debts");
    const members = await get<{ count: number }>(page, "/v1/people?standing=owes");
    expect([owed.people, members.count]).toEqual([people, people]);
    await page.goto("/owed");
    await expect(page.getByText(new RegExp(`^${people} people`))).toBeVisible({ timeout: 3000 });
  }).toPass();
  await expect(page.getByText(/^Pays by invoice, due /).first()).toBeVisible();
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

test("with all clubs chosen the pages of one club open with a line about each", async ({ page }) => {
  for (const [at, says] of [["/billing", "Newest run"], ["/matching", "To look at"], ["/billing-setup", "Status"]] as const) {
    await page.goto(at);
    await page.evaluate(() => localStorage.removeItem("harbor-club"));
    await page.reload();
    const clubs = page.getByRole("table", { name: "Clubs" });
    await expect(clubs.getByRole("columnheader", { name: says })).toBeVisible();
    const first = clubs.locator(".opens").first(), club = await first.innerText();
    await first.click();
    await expect(clubs).toHaveCount(0);
    await expect(page.getByRole("button", { name: /^Club: / })).toHaveAccessibleName(`Club: ${club}. Change`);
  }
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
  await page.getByRole("button", { name: "Enter result" }).click();
  const dialog = page.getByRole("dialog").last(), go = dialog.getByRole("button", { name: "Let go" });
  await expect(go).toBeDisabled();
  await sound(page, "billing payment result");
  await dialog.getByLabel("I looked at the provider, and it was not paid").check();
  await expect(go).toBeEnabled();
  await dialog.getByLabel("At the provider", { exact: true }).selectOption("there");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await page.screenshot({ path: "shots/billing-found-at-the-provider.png" });
});

test("on a phone a payment that is not simply paid says so under its name", async ({ page }) => {
  const says = [{ state: "unknown" }, { state: "declined" }, { refunded_minor: 5000 }, { look: "The amounts differ." }, {}];
  await page.route("**/v1/payments?*", async (route) => {
    const response = await route.fetch(), body = await response.json();
    const plain = { ...body.payments[0], state: "paid", not_taken: false, amount_minor: 5000, taken_minor: 5000, refunded_minor: 0, look: null, decline_text: null };
    return route.fulfill({ response, json: { next: null, payments: says.map((s, n) => ({ ...plain, ...s, id: `${plain.id.slice(0, -1)}${n}` })) } });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/payments");
  const names = page.getByRole("table", { name: "Payments" }).getByRole("rowheader");
  await expect(names).toHaveCount(5);
  for (const [n, word] of ["No answer yet", "Refused", "Refunded", "To check"].entries()) await expect(names.nth(n).locator(".only-small")).toHaveText(word);
  await expect(names.first().getByText("No answer yet")).toBeVisible();
  await expect(names.last().locator(".only-small")).toHaveCount(0);
  await sound(page, "billing payments on a phone");
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(names.first().getByText("No answer yet")).toBeHidden();
  await expect(page.getByRole("cell", { name: "No answer yet" })).toBeVisible();
});

test("after a restore payments are paused until a person has checked the list and resumes them", async ({ page }) => {
  const id = "01a2a01f-e192-768f-9964-65d1eab55ff3", asked = "01a2a01b-365b-7524-9e54-4ee67f35a849", sent: Record<string, unknown> = {};
  const row = { id: asked, is_refund: false, payment_id: null, payer: null, amount_minor: 12900, currency: "USD", asked_at: "2030-01-15T09:30:00Z", was_open: false, state: "by_hand", stands: null, outcome: null };
  let left = [row], paused = true;
  // The server's half is proven in tests/put_back.rs. Here nobody else's billing may be paused, so its answers are given.
  await page.route("**/v1/billing/put-back", (route) => route.fulfill({ json: { put_back: paused ? { id, why: "older", found_at: "2030-01-15T14:00:00Z", knows_until: "2030-01-15T06:02:00Z", all_known: true, before_first: false, waiting: 0, total: left.length, open: left.length, asked: left } : null } }));
  await page.route("**/v1/billing/put-back/asks?*", (route) => route.fulfill({ json: { total: left.length, next: null, asks: left } }));
  await page.route(`**/v1/billing/put-back/asks/${asked}/looked-up`, (route) => {
    sent.result = route.request().postDataJSON();
    left = [];
    return route.fulfill({ json: { ...row, outcome: "done" } });
  });
  await page.route(`**/v1/billing/put-back/${id}/go-on`, (route) => {
    sent.resumed = true;
    paused = false;
    return route.fulfill({ json: { put_back: null } });
  });
  await page.goto("/billing");
  await expect(page.getByText("Payments are paused")).toBeVisible();
  await sound(page, "billing payments paused");
  await page.getByRole("link", { name: "Payments to check" }).click();
  await expect(page.getByRole("heading", { name: "Payments to check after the restore" })).toBeVisible();
  await sound(page, "billing payments to check");
  await page.getByText("Not in this copy").click();
  const result = page.getByRole("dialog", { name: "Payment result" });
  await expect(result.getByLabel("Reference", { exact: true })).toHaveValue(asked);
  await expect(result.getByRole("button", { name: "Save" })).toBeDisabled();
  await result.getByLabel("At the provider", { exact: true }).selectOption("yes");
  await result.getByLabel("The provider's number for it").fill("example-payment-0117");
  await result.getByLabel(/What you found/).fill("It is in their list, with the same amount.");
  await sound(page, "billing result after a restore");
  await result.getByRole("button", { name: "Save" }).click();
  await expect(result).toBeHidden();
  expect(sent.result).toEqual({ there: true, provider_ref: "example-payment-0117", reason: "It is in their list, with the same amount." });
  await expect(page.getByText("Nothing is left to check.")).toBeVisible();
  await page.getByRole("button", { name: "Resume payments" }).click();
  const sure = page.getByRole("dialog", { name: "Resume payments?" });
  expect(sent.resumed).toBeUndefined();
  await sure.getByRole("button", { name: "Resume payments" }).click();
  await expect(page.getByText("Payments are paused")).toHaveCount(0);
  expect(sent.resumed).toBe(true);
});
