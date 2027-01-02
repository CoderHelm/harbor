import { expect, type Locator, type Page } from "@playwright/test";
import { own } from "./own";
import { problems } from "./readable";
import { test } from "./sign-in";

type Run = { by_itself: boolean; total_minor: number; not_billed_payers: number; charged_minor: number | null; period_start: string; id: string; club_id: string; club: string; state: string };
type Debt = { id: string; payer: string; person_id: string | null; account_id: string; due_minor: number; in_flight: boolean };
const get = async <T>(page: Page, path: string) => {
  const answer = await page.request.get(path);
  if (!answer.ok()) throw new Error(`${path} was answered ${answer.status()}: ${await answer.text()}`);
  return (await answer.json()) as T;
};
const runs = (page: Page) => get<Run[]>(page, "/v1/billing/runs");
const debts = async (page: Page) => (await get<{ debts: Debt[] }>(page, "/v1/billing/debts?limit=100")).debts;
const billed = async (page: Page) => (await runs(page)).find((r) => r.state === "done")!;

type Shares = { payer: string; opens_on: string; agreements: { company: string; ends_on: string | null }[]; parts: { ends_on: string | null }[]; bills: { on: string; total_minor: number; payers: { tax_minor: number }[] }[]; changes: { what: string }[] };
const shares = (page: Page, id: string) => get<Shares>(page, `/v1/memberships/${id}/shares`);
/** What of these still counts for a bill that comes. */
const counts = <T extends { ends_on: string | null }>(s: Shares, all: T[]) => all.filter((x) => !x.ends_on || x.ends_on >= s.opens_on);

/** Nobody else pays for it now or later. */
const alone = (s: Shares) => !counts(s, s.agreements).length && !counts(s, s.parts).length;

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
  return membershipOf(page, people, alone, "a live membership that only its own payer pays for");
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
/** The same for a test that changes it. */
async function ownShared(page: Page, fits: (s: Shares) => boolean = () => true) {
  let found: { id: string; shares: Shares } | undefined;
  await own(await debts(page), async (d) => {
    for (const m of await get<{ id: string; state: string; price_minor: number }[]>(page, `/v1/people/${d.person_id}/memberships`)) {
      if (m.state !== "active" || m.price_minor <= 0) continue;
      const s = await shares(page, m.id);
      if (s.bills.length && alone(s) && fits(s)) { found = { id: m.id, shares: s }; return true; }
    }
    return false;
  });
  return found!;
}

/** Tax is rounded on each bill, so the parts can come to a cent more or less than one bill. Each bill that is shown says so for itself. */
async function saysWhatIsRounded(dialog: Locator, before: Shares["bills"]) {
  const bills = dialog.locator(".outcome > .part");
  await expect(bills).toHaveCount(before.length);
  const says: boolean[] = [];
  for (const [n, one] of before.entries()) {
    const total = await bills.nth(n).locator(".sum > :last-child").innerText(), other = Math.round(Number(total.replace(/[^0-9.]/g, "")) * 100) !== one.total_minor;
    await expect(bills.nth(n).getByText("Tax is rounded on each bill")).toHaveCount(other ? 1 : 0);
    says.push(other);
  }
  return says;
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
    expect.soft((await problems(page)).map((v) => `${width}: ${v}`)).toEqual([]);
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
  const debt = await own(await debts(page), (d) => !d.in_flight);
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
    const debt = await own(await debts(page), (d) => !d.in_flight && d.due_minor > 1000);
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

/** Stores a card that always pays, and says which it is. */
async function goodCard(page: Page, account: string) {
  const methods = async () => (await get<{ methods: { id: string }[] }>(page, `/v1/billing/accounts/${account}`)).methods.map((m) => m.id);
  const send = async (path: string, data: object) => {
    const answer = await page.request.post(path, { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data });
    expect(answer.ok(), await answer.text()).toBe(true);
    return (await answer.json()) as { id: string };
  };
  const before = await methods(), { id } = await send(`/v1/billing/accounts/${account}/methods`, { kind: "card" });
  await send(`/v1/billing/setups/${id}/pretend`, { behaves: "good" });
  let added: string | undefined;
  await expect.poll(async () => (added = (await methods()).find((m) => !before.includes(m)))).toBeTruthy();
  return added!;
}

// The key says that it is the same payment. A new key would be asked whether it is meant once more.
for (const [way, cents] of [["cash", 141], ["what is on file", 142]] as const) {
  test(`a part of one invoice paid by ${way}, whose answer was lost, is taken once`, async ({ page }) => {
    const { invoices } = await get<{ invoices: { id: string; account_id: string; person_id: string | null; open_minor: number }[] }>(page, "/v1/invoices?state=open&limit=100");
    const busy = new Set((await debts(page)).filter((d) => d.in_flight).map((d) => d.account_id));
    const taken = async (account: string) => (await get<{ payments: { amount_minor: number; state: string }[] }>(page, `/v1/payments?account_id=${account}&limit=100`)).payments.filter((p) => p.amount_minor === cents && p.state === "paid").length;
    const invoice = await own(invoices, (i) => i.open_minor > 1000 && !busy.has(i.account_id));
    // Most who owe in the demo have a card that is declined, so this is a good one of its own.
    const card = way === "cash" ? "cash" : await goodCard(page, invoice.account_id);
    const before = await taken(invoice.account_id), keys: (string | undefined)[] = [];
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
    await page.goto(`/invoices/${invoice.id}`);
    await page.getByRole("button", { name: "Take payment" }).click();
    const dialog = page.getByRole("dialog"), press = dialog.getByRole("button", { name: /^(Record|Charge) / });
    await dialog.getByLabel("How").selectOption(card);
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
    expect(await taken(invoice.account_id), `the third press was answered ${said.status()} ${await said.text()}`).toBe(before + 1);
    expect(new Set(keys).size).toBe(1);
    await expect(dialog).toBeHidden();
  });
}

test("the same part of one invoice is taken once more only by whoever says so", async ({ page }) => {
  const cents = 143, { invoices } = await get<{ invoices: { id: string; account_id: string; person_id: string | null; open_minor: number }[] }>(page, "/v1/invoices?state=open&limit=100");
  const busy = new Set((await debts(page)).filter((d) => d.in_flight).map((d) => d.account_id));
  const invoice = await own(invoices, (i) => i.open_minor > 1000 && !busy.has(i.account_id));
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

test("after a restore staff read which payment Harbor knew last before they take one", async ({ page }) => {
  const { invoices } = await get<{ invoices: { id: string; account_id: string; person_id: string | null; open_minor: number }[] }>(page, "/v1/invoices?state=open&limit=100");
  const busy = new Set((await debts(page)).filter((d) => d.in_flight).map((d) => d.account_id));
  const invoice = await own(invoices, (i) => i.open_minor > 1000 && !busy.has(i.account_id)), asked: boolean[] = [];
  // The other tests take payments at the same time, so only this page hears that the database was put back.
  await page.route("**/v1/payments", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const { despite_restore } = route.request().postDataJSON() as { despite_restore: boolean };
    asked.push(despite_restore);
    if (despite_restore) return route.continue();
    await route.fulfill({ status: 422, contentType: "application/problem+json", json: { type: "invalid", title: "Check this", status: 422, field: "despite_restore", detail: "The database was put back to an earlier state, so they may already have made an earlier payment that is missing here. The last payment Harbor knows of is 129.00 USD on January 3, 2030. Ask them first. Nothing was taken." } });
  });
  await page.goto(`/invoices/${invoice.id}`);
  await page.getByRole("button", { name: "Take payment" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("How").selectOption("cash");
  await dialog.getByLabel("Amount").fill("1.47");
  await dialog.getByRole("button", { name: /^Record / }).click();
  await expect(page.getByRole("dialog", { name: "They may have paid already" })).toContainText("The last payment Harbor knows of");
  await page.screenshot({ path: "shots/after-a-restore-take.png" });
  await dialog.getByRole("button", { name: "Take $1.47 all the same" }).click();
  await expect(dialog).toBeHidden();
  expect(asked).toEqual([false, true]);
});

test("who owes is one number on every page", async ({ page }) => {
  // Again when somebody pays in another test between two answers.
  await expect(async () => {
    const { attention } = await get<{ attention: { code: string; count: number }[] }>(page, "/v1/overview");
    const payers = attention.find((a) => a.code === "owes")!.count;
    const owed = await get<{ people: number; companies: number }>(page, "/v1/billing/debts");
    const members = await get<{ count: number }>(page, "/v1/people?standing=owes");
    const clubs = await get<{ debts: number }[]>(page, "/v1/billing/clubs");
    expect(owed.companies).toBeGreaterThan(0);
    expect([owed.people + owed.companies, members.count + owed.companies]).toEqual([payers, payers]);
    // Somebody who owes two clubs counts at both.
    expect(clubs.reduce((n, c) => n + c.debts, 0)).toBeGreaterThanOrEqual(payers);
    await page.goto("/owed");
    await expect(page.getByRole("main").getByText(`${payers} payers`, { exact: true })).toBeVisible({ timeout: 3000 });
  }).toPass();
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
  for (const [at, says] of [["/billing", "What to look at first"], ["/matching", "To look at"], ["/billing-setup", "Status"]] as const) {
    await page.goto(at);
    await page.evaluate(() => localStorage.removeItem("harbor-club"));
    await page.reload();
    const clubs = page.locator("[role=grid]");
    await expect(clubs.getByRole("columnheader", { name: says })).toBeVisible();
    const first = clubs.locator(".row .lead a").first(), club = await first.innerText();
    await first.click();
    await expect(clubs).toHaveCount(0);
    await expect(page.getByRole("button", { name: /^Shown: / })).toHaveAccessibleName(`Shown: ${club}. Change`);
  }
});

test("a gift card pays what is owed, and the rest stays on it unless the whole card is chosen", async ({ page }) => {
  const debt = await own(await debts(page), (d) => !d.in_flight);
  const { owes_minor: owes } = await get<{ owes_minor: number }>(page, `/v1/billing/accounts/${debt.account_id}`);
  const sold = await page.request.post("/v1/billing/gift-cards", { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data: { account_id: debt.account_id, amount_minor: owes + 2000, how: "cash" } });
  expect(sold.status()).toBe(201);
  const { code } = (await sold.json()) as { code: string };
  const use = async () => {
    await page.goto(`/members/${debt.person_id}/payments`);
    await page.getByRole("button", { name: "More about this balance" }).first().click();
    await page.getByRole("menuitem", { name: "Use a gift card" }).click();
    await page.getByRole("dialog").getByLabel("Code on the card").fill(code);
  };
  await use();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("radio", { name: /^What is owed now/ })).toBeChecked();
  await sound(page, "billing a gift card");
  await dialog.getByRole("button", { name: "Use it" }).click();
  await expect(page.getByText(/20\.00 is still on the card/)).toBeVisible();

  // Nothing is owed any more, so only the whole card is offered, and somebody has to choose it.
  await use();
  await expect(dialog.getByRole("radio")).toHaveCount(1);
  await expect(dialog.getByRole("button", { name: "Use it" })).toBeDisabled();
  await dialog.getByRole("radio", { name: /^The whole card/ }).check();
  await dialog.getByRole("button", { name: "Use it" }).click();
  await expect(page.getByText(/Nothing is left on the card/)).toBeVisible();
});

test("a gift card is offered for all that is owed when the credit of a payer waits for a person", async ({ page }) => {
  const debt = await own(await debts(page), (d) => !d.in_flight);
  await page.route(/\/v1\/billing\/accounts\?/, async (route) => {
    const accounts = (await (await route.fetch()).json()) as { id: string }[];
    await route.fulfill({ json: accounts.map((a) => (a.id === debt.account_id ? { ...a, owes_minor: 5000, credit_minor: 12900, still_owed_minor: 5000 } : a)) });
  });
  await page.goto(`/members/${debt.person_id}/payments`);
  await page.getByRole("button", { name: "More about this balance" }).first().click();
  await page.getByRole("menuitem", { name: "Use a gift card" }).click();
  await expect(page.getByRole("dialog").getByRole("radio", { name: /^What is owed now, \$50\.00/ })).toBeChecked();
});

test("a page to pay on that the desk closed says so, and asks for nothing", async ({ page }) => {
  const debt = await own(await debts(page), (d) => !d.in_flight);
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
  await expect(dialog.getByText(/The page to pay this is closed/)).toBeVisible();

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

test("the next month is billed by itself, and nobody has to press anything", async ({ page }) => {
  await chooseClub(page);
  await page.goto("/billing");
  const next = page.getByRole("region", { name: "Next run" });
  await expect(next.getByRole("heading", { name: /^Next run: / })).toBeVisible();
  await expect(next.getByText("Automatic. The amounts are worked out again at that hour.")).toBeVisible();
  // Where credit pays a part, the page says what is billed and what is charged.
  const ready = (await runs(page)).find((r) => r.by_itself && r.state === "ready")!;
  const sums = ready.charged_minor === ready.total_minor ? ["Total"] : ["Billed", "Charged"];
  for (const says of ["Payers", ...sums, "Difference to last month", "Needs attention"]) await expect(next.getByText(says, { exact: true })).toBeVisible();
  await expect(next.getByText("Not yet known")).toHaveCount(0);
  const table = page.getByRole("table", { name: "Runs" });
  await expect(table.getByRole("cell", { name: /^Starts [A-Z][a-z]+ \d+, 6:00.AM ?Automatic$/ })).toBeVisible();
  await expect(table.getByText("Ready to look at")).toHaveCount(0);
  await sound(page, "billing by itself");
  await page.setViewportSize({ width: 1440, height: 900 });
  await next.getByRole("button", { name: "More" }).click();
  await expect(page.getByRole("menuitem", { name: "Compare with another system" })).toBeVisible();
  await page.keyboard.press("Escape");
  await next.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByRole("heading", { name: "Nothing is billed by itself" })).toBeVisible();
  await page.getByRole("button", { name: "Go on" }).click();
  await expect(next).toBeVisible();
  await expect(next.getByRole("button")).toHaveText(["Pause", "More"]);
  await expect(next.getByRole("link", { name: "Run now" })).toHaveCount(0);

  // The page of the run says it as well, and has no button to start it.
  await next.getByRole("link").first().click();
  await expect(page.getByText(/^[A-Z][a-z]+ \d{4} at Tidewater Harbour\. \$[\d,.]+ is charged to cards and bank accounts\. Billed automatically on [A-Z][a-z]+ \d+, 6:00.AM\.$/)).toBeVisible();
  await expect(page.getByRole("button", { name: "More", exact: true })).toBeVisible();
  for (const name of ["Run now", "Start billing", "Switch it on"]) await expect(page.getByRole("button", { name })).toHaveCount(0);
  await sound(page, "a run that is billed by itself");
  await page.goBack();

  await next.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Run now" }).click();
  const dialog = page.getByRole("dialog");
  // Whoever waits for an answer is named, and is not in the sum on the button.
  const waits = (await runs(page)).find((r) => r.by_itself && r.state === "ready")!;
  await expect(dialog.getByRole("button", { name: `Bill ${(waits.total_minor / 100).toLocaleString("en-US", { style: "currency", currency: "USD" })}`, exact: true })).toBeVisible();
  await expect(dialog.getByText(/^Not billed in this run: /)).toHaveCount(waits.not_billed_payers > 0 ? 1 : 0);
  await dialog.getByRole("button", { name: "Cancel" }).click();

  await page.goto("/billing-setup");
  await expect(page.getByText(/^On the 1st at 6:00.AM Harbor bills [A-Z][a-z]+ and charges the cards and bank accounts on file\.$/)).toBeVisible();
  await page.getByRole("button", { name: "Change", exact: true }).first().click();
  await dialog.getByLabel("Day of the month").fill("31");
  await expect(dialog.getByText("From 1 to 28.")).toBeVisible();
  await dialog.getByLabel("Day of the month").fill("5");
  await expect(dialog.getByText(/^On the 5th at 6:00/)).toBeVisible();
  await page.screenshot({ path: "shots/billing-by-itself-choice.png" });
  await dialog.getByRole("button", { name: "Cancel" }).click();
});

test("after one question is answered the other one is still named", async ({ page }) => {
  await chooseClub(page);
  const run = (await runs(page)).find((r) => r.by_itself && r.state === "ready")!, about = crypto.randomUUID();
  const price = { kind: "plan", about_id: about, name: "Off Peak", price_minor: 79000, was_minor: 7100, was_most_minor: 7900, was_prices: 2, first_day: run.period_start, members: 8, waits_with: 2, changed_by: "Petra Holm", changed_at: null, wrong_by: null };
  let answered = false;
  const now = (body: object) => ({ ...body, prices: answered ? [] : [price], asked_one_by_one: { payers: 1, first: [{ id: about, payer: "Ada Fenwick" }] } });
  await page.route(`**/v1/billing/runs/${run.id}`, async (route) => { const answer = await route.fetch(); await route.fulfill({ response: answer, json: now(await answer.json()) }); });
  await page.route(`**/v1/billing/runs/${run.id}/prices`, async (route) => {
    answered = true;
    await route.fulfill({ json: now(await get(page, `/v1/billing/runs/${run.id}`)) });
  });
  for (const at of ["/billing", `/billing/${run.id}`]) {
    answered = false;
    await page.goto(at);
    await expect(page.getByRole("heading", { name: "Off Peak went from $71.00 or $79.00 to $790.00 at 8 members. Is that right?" })).toBeVisible();
    await expect(page.getByText("These 8 are not billed until somebody answers. 2 payers who share a membership with them wait too.")).toBeVisible();
    await expect(page.getByRole("heading", { name: "1 more question: is the amount right for Ada Fenwick?" })).toBeVisible();
    await page.getByRole("button", { name: "Yes", exact: true }).click();
    await expect(page.getByRole("heading", { name: /^Off Peak went from/ })).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "1 question: is the amount right for Ada Fenwick?" })).toBeVisible();
    await page.getByRole("link", { name: "See the question", exact: true }).click();
    await expect(page).toHaveURL(new RegExp(`/billing/${run.id}\\?waits=1#payers$`));
    await expect(page.getByRole("heading", { name: "Waits for an answer" })).toBeVisible();
  }
});

test("a run says what it waits for when Harbor does not start it by itself", async ({ page }) => {
  await chooseClub(page);
  const run = (await runs(page)).find((r) => r.state === "ready" && r.club === "Tidewater Harbour")!;
  let change: Record<string, unknown> = {};
  await page.route("**/billing/by-itself", async (route) => {
    const answer = await route.fetch();
    await route.fulfill({ response: answer, json: { ...(await answer.json()), ...change } });
  });
  await page.route(`**/v1/billing/runs/${run.id}`, async (route) => {
    const answer = await route.fetch();
    await route.fulfill({ response: answer, json: { ...(await answer.json()), by_itself: false, due_at: null } });
  });
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  change = { bills: null, decided_by: null };
  await page.goto(`/billing/${run.id}`);
  await expect(button("Switch it on")).toBeVisible();
  await expect(button("Start billing")).toHaveCount(0);
  await button("More").click();
  await expect(page.getByRole("menuitem", { name: "Start billing" })).toBeVisible();
  await page.keyboard.press("Escape");
  change = { bills: false };
  await page.reload();
  await expect(button("Start billing")).toBeVisible();
  await expect(button("Switch it on")).toBeVisible();
  change = { paused_at: "2030-01-02T10:00:00Z", paused_by: "Petra Holm", paused_why: null };
  await page.reload();
  await expect(page.getByRole("heading", { name: "Nothing is billed by itself" })).toBeVisible();
  await expect(button("Go on")).toBeVisible();
  await expect(button("Start billing")).toHaveCount(0);
  await expect(page.getByText(/Billed automatically/)).toHaveCount(0);
  change = { not_yet: "first_run" };
  await page.reload();
  await expect(button("Start billing")).toBeVisible();
});

test.describe("looked at from another clock", () => {
  test.use({ timezoneId: "Europe/London" });
  test("a run in which something went wrong says when it is tried again, and can be tried at once", async ({ page }) => {
    await chooseClub(page);
    const run = (await runs(page)).find((r) => r.state === "ready" && r.club === "Tidewater Harbour")!;
    // Everybody in the run is done but three, and the list says the same as the page above it.
    type Item = { state: string; how: string; total_minor: number };
    const all: Item[] = [];
    for (let more = true; more; ) {
      const part = await get<{ items: Item[]; count: number }>(page, `/v1/billing/runs/${run.id}/items?limit=200&offset=${all.length}`);
      all.push(...part.items);
      more = part.items.length > 0 && all.length < part.count;
    }
    const open = all.filter((i) => i.how === "card" && i.total_minor > 0).slice(3, 6);
    for (const i of all) i.state = open.includes(i) ? "new" : i.total_minor <= 0 ? "nothing" : i.how === "invoice" ? "billed" : i.how === "none" ? "declined" : "paid";
    open[2]!.state = "invoiced";
    const sum = (of: Item[]) => of.reduce((s, i) => s + i.total_minor, 0);
    const by_state = [...new Set(all.map((i) => i.state))].map((key) => { const of = all.filter((i) => i.state === key); return { key, count: of.length, amount_minor: sum(of) }; });
    await page.route(`**/v1/billing/runs/${run.id}/items*`, (route) => {
      const asked = new URL(route.request().url()).searchParams, state = asked.get("state");
      const of = all.filter((i) => !state || i.state === state || (state === "left" && open.includes(i)));
      return route.fulfill({ json: { items: of.slice(0, Number(asked.get("limit"))), count: of.length, total_minor: sum(of), charged_minor: null } });
    });
    const payers = page.getByRole("table", { name: "Payers" }).getByRole("row");
    const three = async (link: string) => {
      await page.getByRole("button", { name: link, exact: true }).click();
      await expect(page.getByRole("heading", { name: "Not done yet", exact: true })).toBeVisible();
      await expect(page.getByLabel("Status", { exact: true })).toHaveValue("left");
      await expect(payers).toHaveCount(4);
    };
    let now: Record<string, unknown> = { state: "running", failure: "3 payers are not done yet. The connection to the database was lost.", tries_again_at: "2030-01-02T17:20:00Z", by_state };
    const asked: unknown[] = [];
    await page.route(`**/v1/billing/runs/${run.id}`, async (route) => {
      const post = route.request().method() === "POST";
      if (post) {
        asked.push(route.request().postDataJSON());
        now = { state: "running", failure: null, tries_again_at: null, by_state };
        return route.fulfill({ json: { ...(await get<object>(page, `/v1/billing/runs/${run.id}`)), ...now } });
      }
      const answer = await route.fetch();
      await route.fulfill({ response: answer, json: { ...(await answer.json()), ...now } });
    });
    await page.goto(`/billing/${run.id}`);
    await expect(page.getByRole("heading", { name: "Not everybody is done yet" })).toBeVisible();
    // By the clock of the club, which is named to whoever has another one.
    await expect(page.getByText(/^3 payers are not done yet\. The connection to the database was lost\. Trying again at 12:20.PM EST\.$/)).toBeVisible();
    await expect(page.getByText(`${(all.length - 3).toLocaleString("en-US")} of ${all.length.toLocaleString("en-US")} payers done.`)).toBeVisible();
    await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeVisible();
    await expect(payers).toHaveCount(51);
    await sound(page, "a run that is tried again");
    for (const width of [1728, 2560]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.screenshot({ path: `shots/a-run-that-is-tried-again-${width}.png`, fullPage: true });
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await three("3 payers are not done yet");
    await expect(payers.last()).toBeInViewport({ ratio: 1 });
    await page.screenshot({ path: "shots/a-run-and-who-is-left-1440.png" });
    await page.getByRole("button", { name: "Try now", exact: true }).click();
    await expect(page.getByText("Trying again now.")).toBeVisible();
    expect(asked).toEqual([{ action: "resume", first_accounts: [] }]);
    await expect(page.getByRole("button", { name: "Try now", exact: true })).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "Not everybody is done yet" })).toHaveCount(0);

    now = { state: "paused", failure: "Harbor tried 5 times, and 3 payers are not done yet. The connection to the database was lost. See who is waiting, and then go on.", tries_again_at: null, by_state };
    await page.reload();
    await expect(page.getByRole("heading", { name: "Harbor paused this run" })).toBeVisible();
    await expect(page.getByText(/Trying again at/)).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Go on billing" })).toBeVisible();
    await three("See who is waiting");
    await page.goto(`/billing/${run.id}`);
    await expect(payers).toHaveCount(51);
    await page.screenshot({ path: "shots/a-run-that-harbor-paused-1440.png", fullPage: true });
  });
});

test("whoever may only look sees who can do the rest", async ({ page }) => {
  await chooseClub(page);
  await page.route("**/v1/session", async (route) => {
    const answer = await route.fetch(), session = await answer.json();
    await route.fulfill({ response: answer, json: { ...session, permissions: { "billing.read": null, "accounts.read": null, "people.read": null, "memberships.read": null } } });
  });
  const debt = (await debts(page)).find((d) => d.person_id)!, open = (await runs(page)).find((r) => r.state === "ready")!;
  const { invoices } = await get<{ invoices: { id: string }[] }>(page, "/v1/invoices?state=open&limit=1");
  const tries: [string, string, string[]][] = [
    ["/billing", "Take payments, send bills and refund up to the club's limit", ["More", "Pause", "Run now"]],
    [`/billing/${open.id}`, "Take payments, send bills and refund up to the club's limit", ["Start billing", "Run now", "Approve", "More"]],
    [`/members/${debt.person_id}/payments`, "Take payments, send bills and refund up to the club's limit", ["Take payment", "Remove", "Use first"]],
    [`/invoices/${invoices[0]!.id}`, "Take payments, send bills and refund up to the club's limit", ["Take payment", "More"]],
    ["/matching", "Take payments, send bills and refund up to the club's limit", ["Record a deposit"]],
    [`/billing/share/${(await shared(page)).id}`, "Take payments, send bills and refund up to the club's limit", ["Add a payer", "Change", "End", "Remove"]],
    ["/billing-setup", "Change sign-in, API keys, websites and updates", ["Change"]],
    ["/billing-setup/provider", "Change sign-in, API keys, websites and updates", ["Change", "Add a provider"]],
    ["/billing-setup/companies", "Take payments, send bills and refund up to the club's limit", []],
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
  await page.locator(".row .lead a").first().click();
  await expect(page.locator(".panel").getByText("ask somebody whose role has")).toBeVisible();
  await expect(page.locator(".panel").getByRole("button", { name: "Take payment" })).toHaveCount(0);
});

for (const width of [1440, 390]) {
  test(`a bill is shared, changed and put back at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    const m = await ownShared(page), before = m.shares, other = await somebodyElse(page, before.payer);
    const saved: string[] = [];
    page.on("request", (r) => { if (r.method() === "POST" && /splits(\/|$)/.test(r.url()) && !r.url().endsWith("/preview")) saved.push(r.url()); });
    await page.goto(`/billing/share/${m.id}`);
    await page.getByRole("button", { name: "Add a payer" }).click();
    const dialog = page.getByRole("dialog"), save = dialog.getByRole("button", { name: "Add", exact: true });
    await dialog.getByLabel("Person", { exact: true }).fill(other);
    await dialog.getByRole("option", { name: other }).first().click();

    // Parts that come to more than the price are refused in words, and nothing can be pressed.
    await dialog.getByLabel("Amount a month").fill("99999");
    await expect(dialog.getByText(/the parts would come to .* Make a part smaller/)).toBeVisible();
    await expect(save).toBeDisabled();
    await page.screenshot({ path: `shots/billing-share-refused-${width}.png` });

    await dialog.getByLabel("How much").selectOption("percent");
    await dialog.getByLabel("Percent", { exact: true }).fill("25");
    await expect(save).toBeEnabled();
    await expect(dialog.locator(".sum").first()).toContainText(other);
    await expect(dialog.locator(".sum").first()).toContainText("Total");
    await saysWhatIsRounded(dialog, before.bills);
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
    expect(await problems(page, "dialog")).toEqual([]);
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

test("with a new price planned, each of the two bills says what its own parts come to", async ({ page }) => {
  const m = await ownShared(page, (s) => s.bills.length === 1 && s.bills[0]!.payers.some((p) => p.tax_minor > 0));
  const ask = async <T>(path: string, data: object, more = {}) => {
    const answer = await page.request.post(path, { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID(), ...more }, data });
    expect(answer.ok(), `${path}: ${await answer.text()}`).toBe(true);
    return (await answer.json()) as T;
  };
  const from = new Date(Date.parse(m.shares.bills[0]!.on) + 86_400_000).toISOString().slice(0, 10), path = `/v1/memberships/${m.id}/changes`;
  const change = { kind: "price", price_minor: 14_699, price_reason: "promotion", on: from, reason: "A new price" };
  const { version } = await ask<{ version: number }>(`${path}/preview`, change);
  await ask(path, change, { "If-Match": `"${version}"` });
  const before = await shares(page, m.id);
  expect(before.bills).toHaveLength(2);

  // The percents at which both bills come to another sum, and at which only one of them does.
  const { people } = await get<{ people: { id: string; first_name: string; last_name: string }[] }>(page, "/v1/people?limit=50");
  const other = people.find((p) => `${p.first_name} ${p.last_name}` !== before.payer)!, name = `${other.first_name} ${other.last_name}`;
  const both: number[] = [], one: number[] = [];
  for (let percent = 1; percent < 100 && !(both.length && one.length); percent++) {
    const add = { membership_id: m.id, person_id: other.id, starts_on: before.opens_on, share_ppm: percent * 10_000 };
    const shown = await ask<Shares>("/v1/billing/splits/preview", { add });
    const apart = shown.bills.filter((b, n) => b.total_minor !== before.bills[n]!.total_minor).length;
    if (apart) (apart === 2 ? both : one).push(percent);
  }

  await page.goto(`/billing/share/${m.id}`);
  await page.getByRole("button", { name: "Add a payer" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Person", { exact: true }).fill(name);
  await dialog.getByRole("option", { name }).first().click();
  await dialog.getByLabel("How much").selectOption("percent");
  for (const [percent, bills] of [[both[0], 2], [one[0], 1]]) {
    expect(percent, `a percent at which the parts of ${bills} of the bills come to another sum`).toBeDefined();
    await dialog.getByLabel("Percent", { exact: true }).fill(String(percent));
    await expect(dialog.getByRole("button", { name: "Add", exact: true })).toBeEnabled();
    expect((await saysWhatIsRounded(dialog, before.bills)).filter(Boolean)).toHaveLength(bills!);
    await page.screenshot({ path: `shots/billing-share-two-bills-${bills}.png` });
  }
});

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
  const debt = await own(await debts(page), (d) => !d.in_flight);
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
  const taken = async () => (await get<{ payments: { amount_minor: number }[] }>(page, `/v1/payments?account_id=${debt.account_id}&limit=50`)).payments.filter((p) => p.amount_minor === minor).length;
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
  await page.route(`**/v1/payments/${id}`, (route) => route.fulfill({ json: { ...paid, state: "unknown", standing: "unknown", taken_minor: null, paid: [], look } }));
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
