import { expect, type Page } from "@playwright/test";
import type { components } from "../src/schema";
import { problems } from "./readable";
import { test } from "./sign-in";

type Schemas = components["schemas"];

const id = (n: number) => `0190a000-0000-7000-8000-${String(n).padStart(12, "0")}`;
const people = ["Ada Moss", "Bernadette Okonkwo-Fairweather", "Cy Lund", "Di Reed"];
const payer = (n: number) => ({ payer: people[n % people.length]!, account_id: id(100 + n), person_id: id(200 + n) });

const runBy: Schemas["RunBy"] = { club_id: id(1), area: "payments", name: "Payments", runner: "there", since: "2030-01-02T09:00:00Z", late: false, waits_to_charge: false };
const ready: Schemas["PaymentsReady"] = {
  ready: false, memberships: 1_204, payers: 987, proven: 961,
  rules: [{ rule: "named", count: 310 }, { rule: "usual", count: 871 }, { rule: "invoice", count: 23 }],
  notices: { heard: 1_812, no_payer: 14, no_how: 3, still: true },
  blockers: [{ problem: "old_charges_unseen", count: 1, accepted: 0 }, { problem: "expiring", count: 19, accepted: 4 }, { problem: "not_found", count: 6, accepted: 6 }, { problem: "missed", count: 2, accepted: 0 }],
};
const holds: Schemas["Listed"][] = [
  { token: "8416038790273850", kind: "card", label: "Visa ending 4242", last_four: "4242", expires_on: "2031-08-31", recurring: true },
  { token: "8416038790273999", kind: "card", label: "Mastercard ending 4444", last_four: "4444", expires_on: "2030-02-28", recurring: false },
];
const method = (n: number, finding: string, more: Partial<Schemas["ProvedMethod"]> = {}): Schemas["ProvedMethod"] => ({
  ...payer(n), method_id: id(300 + n), kind: "card", label: `Visa ending 424${n}`, is_default: true, token_ref: `84160387902738${50 + n}`, payer_ref: `member-${7_000 + n}`, expires_on: "2031-08-31", finding, holds: [], ...more,
});
const methods = [
  method(0, "matched"), method(1, "several", { holds, token_ref: "agreement-000000000000000000000000000000000000-41" }), method(2, "expiring", { expires_on: "2030-01-31" }),
  method(3, "wrong_account", { found_in: "TidewaterBankDebits" }), method(4, "not_for_subscriptions"), method(5, "new", { kind: "bank", label: "Bank account ending 6789" }),
];
const proving: Schemas["Proving"] = {
  last: { id: id(400), state: "running", next_run: "2030-02-01", created_at: "2030-01-20T10:00:00Z", total: 1_002, done: 640 },
  findings: methods.map((m, n) => ({ finding: m.finding, count: n ? n * 3 : 940 })),
};
const lastRun: Schemas["LastRunCompared"] = {
  month: "2030-01-01", currency: "USD", there_minor: 12_731_300, here_minor: 12_709_900, same: 978, explained: 1, unexplained: 2,
  differences: [
    { ...payer(0), kind: "only_there", plan: "One Club", membership_id: id(500), there_minor: 12_900, here_minor: 0, there_method: "Visa ending 4242", payments: [] },
    { ...payer(1), kind: "other_amount", plan: "All Clubs with a very long name", membership_id: id(501), there_minor: 18_445, here_minor: 9_945, there_method: "Visa ending 4241", here_method: "Visa ending 4241", payments: [] },
    { ...payer(2), kind: "only_there", plan: "One Club", membership_id: id(502), there_minor: 12_900, here_minor: 0, reason: { frozen: { from: "2030-01-01", to: "2030-01-31" } }, payments: [] },
  ],
};
const open: Schemas["Open"][] = [
  { problem: "old_charges_unseen", note: "Harbor does not see at Adyen whom another system charges. Turn on the shopper details in the webhook." },
  { ...payer(0), problem: "expiring", plan: "One Club", membership_id: id(500) },
  { ...payer(1), problem: "not_found", plan: "All Clubs", membership_id: id(501), accepted_by: "Petra Holm", note: "Will pay at the desk" },
];
const exceptions: Schemas["SwitchException"][] = [{ id: id(600), problem: "not_found", covers: "club", payer: people[1], account_id: id(101), membership_id: id(501), note: "Will pay at the desk", accepted_by: "Petra Holm", created_at: "2030-01-19T10:00:00Z" }];
const oldPayment = (n: number, more: Partial<Schemas["OldPayment"]> = {}): Schemas["OldPayment"] => ({
  ...payer(n), id: id(700 + n), paid_on: "2030-01-01", period_from: "2030-01-01", period_to: "2030-01-31", kind: "card", cause: "recurring", result: "paid", amount_minor: 12_900, refunded_minor: 0, currency: "USD", heard_by: "file", plan: "One Club", method: "Visa ending 4242", payment_ref: `PSP00000000000${n}`, ...more,
});
const oldPayments: Schemas["OldPayments"] = {
  count: 3, paid_minor: 25_800, refunded_minor: 12_900, declined: 1, last_heard: "2030-01-20T09:00:00Z",
  payments: [oldPayment(0), oldPayment(1, { refunded_minor: 12_900, dispute: "open" }), oldPayment(2, { result: "declined" })],
};
const links: Schemas["LinkRow"][] = ["made", "opened", "done", "expired"].map((state, n) => ({ ...payer(n), id: id(800 + n), kind: n ? "card" : "bank", state, created_at: "2030-01-18T10:00:00Z", expires_at: "2030-02-17T10:00:00Z" }));

const unseen: Schemas["Unseen"][] = [{
  id: id(601), club_id: id(1), club: "Tidewater North", covers: "people", group: "The first 25", size: 25, note: "I compare the payouts", accepted_by: "Petra Holm", created_at: "2030-01-19T10:00:00Z",
  said: "Harbor will not notice when the old system charges somebody too. Compare the payouts of both every day for the first month.",
}];
const paidThere: Schemas["PaidThere"][] = [
  { ...payer(0), id: id(900), club_id: id(1), taken_at: "2030-02-01T09:00:00Z", amount_minor: 12_900, refunded_minor: 0, fits: [], fits_elsewhere: false, currency: "USD", payment_ref: "PSP000000000021", harbor_payment_id: id(901), harbor_amount_minor: 12_900 },
  { ...payer(1), id: id(902), club_id: id(1), taken_at: "2030-02-01T09:00:00Z", amount_minor: 18_445, refunded_minor: 0, fits: [], fits_elsewhere: false, currency: "USD", payment_ref: "PSP000000000022" },
  { id: id(903), taken_at: "2030-02-01T09:00:00Z", amount_minor: 8_900, refunded_minor: 0, currency: "USD", payment_ref: "PSP000000000023", fits_elsewhere: true, fits: [
    { ...payer(2), club_id: id(1), club: "Tidewater North" }, { ...payer(2), account_id: id(904), club_id: id(2), club: "Tidewater South" },
  ] },
];
const failures: Schemas["Failure"][] = [
  { ...payer(2), payment_id: id(910), club_id: id(1), amount_minor: 12_900, currency: "USD", kind: "dispute", code: "10.4", cause: "disputed", next: "stop", happened_at: "2030-02-03T09:00:00Z", answer_by: "2030-02-17T09:00:00Z", to_answer: true, held: true, waits_long: false, to_say: "The bank asked for the money back.", method: "Visa ending 4242" },
  { ...payer(3), payment_id: id(911), club_id: id(1), amount_minor: 12_900, currency: "USD", kind: "returned", code: "R10", cause: "no_permission", next: "stop", happened_at: "2030-02-04T09:00:00Z", to_answer: false, held: true, waits_long: false, to_say: "The bank took the payment back.", method: "Bank account ending 6789" },
];

const saidPaid: Schemas["SaidPaid"] = { count: 2, days: [
  { id: id(921), membership_id: id(922), club_id: id(1), account_id: id(923), payer: "Priya Nolan", person_id: id(924), person: "Priya Nolan", plan: "One Club", source: "tidewater", paid_to: "2030-02-28", settled_to: "2030-01-31", not_billed: true, billed_too: null, differs: [{ what: "price", before: "129.00 USD", now: "139.00 USD" }], first_day: "2030-02-01", prices_minor: [12900], currency: "USD", import_id: id(925), told_at: "2030-02-02T09:00:00Z" },
  { id: id(931), membership_id: id(932), club_id: id(1), account_id: id(933), payer: "Omar Reyes", person_id: id(934), person: "Sam Reyes", plan: "One Club", source: "tidewater", paid_to: "2030-01-31", settled_to: "2030-01-31", not_billed: false, billed_too: "closed", differs: [], first_day: null, prices_minor: [], currency: "USD", import_id: id(925), told_at: "2030-02-02T09:00:00Z" },
] };

/** What Harbor answers, by the end of the address. No club in the demo has all of this at once. */
const answers: [path: string, json: unknown][] = [
  ["**/v1/run-by?*", [runBy]], ["**/moving/ready*", ready], ["**/proving", proving], ["**/proving/methods?*", methods], ["**/moving/last-run", lastRun], ["**/moving/open?*", open], ["**/moving/exceptions", exceptions],
  ["**/moving/payments?*", oldPayments], ["**/clubs/*/method-links", links], ["**/v1/billing/unseen*", unseen], ["**/v1/billing/paid-there*", paidThere], ["**/v1/billing/said-paid*", saidPaid], ["**/v1/billing/failures?*", failures],
];

async function told(page: Page, change: [path: string, json: unknown][] = []) {
  const clubs = (await (await page.request.get("/v1/clubs")).json()) as Schemas["Club"][];
  await page.addInitScript((club) => localStorage.setItem("harbor-club", club), clubs[0]!.id);
  for (const [path, json] of [...answers, ...change]) await page.route(path, (route) => (route.request().method() === "GET" ? route.fulfill({ json }) : route.fallback()));
}

async function sound(page: Page, name: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1440, 1024, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/moving-payments-${name.replaceAll(" ", "-")}-${width}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    if (width === 1024) continue;
    expect.soft((await problems(page)).map((v) => `${width}: ${v}`)).toEqual([]);
  }
}

const pages: Record<string, [address: string, shows: string]> = {
  overview: ["/moving-payments", "Your old system still charges this club"],
  "cards on file": ["/moving-payments/cards", "Looking them up"],
  "last run": ["/moving-payments/last-run", "2 memberships do not agree"],
  "to look at": ["/moving-payments/open", "Harbor may not see whom the old system still charges"],
  "new cards": ["/moving-payments/new-cards", "Links to add a card"],
  "old payments": ["/moving-payments/payments", "Made in the old system"],
  "to decide": ["/owed?filter=decide", "Charged by the old system too"],
};
for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, [address, shows]] of Object.entries(pages)) {
    test(`moving payments, ${name}, works on any screen, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      await told(page);
      await page.goto(address);
      await expect(page.getByText(shows).filter({ visible: true }).first()).toBeVisible();
      await sound(page, `${name} ${colorScheme}`);
    });
  }
}

test("a risk is taken on by name, with a reason", async ({ page }) => {
  await told(page);
  let sent: unknown;
  await page.route("**/moving/exceptions", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    sent = route.request().postDataJSON();
    return route.fulfill({ status: 201, json: exceptions });
  });
  await page.goto("/moving-payments/open");
  await page.getByRole("checkbox", { name: /^Take on Ada Moss/ }).check();
  await page.getByRole("button", { name: "Take this one on" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Why it is fine, or who takes care of it").fill("Has a new card, and brings it on Monday");
  await page.screenshot({ path: "shots/moving-payments-taking-on.png" });
  await dialog.getByRole("button", { name: "Take on", exact: true }).click();
  await expect(dialog).toBeHidden();
  expect(sent).toMatchObject({ note: "Has a new card, and brings it on Monday", accept: [{ problem: "expiring", account_id: id(100), membership_id: id(500) }] });
});

test("one of several cards is chosen by a person", async ({ page }) => {
  await told(page, [["**/proving", { ...proving, last: { ...proving.last, state: "done", done: 1_002, finished_at: "2030-01-20T10:20:00Z" } }]]);
  await page.goto("/moving-payments/cards");
  await page.getByRole("button", { name: "Choose", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: "Use this one" })).toBeDisabled();
  await dialog.getByRole("radio", { name: /Visa ending 4242/ }).check();
  await expect(dialog.getByRole("button", { name: "Use this one" })).toBeEnabled();
  await page.screenshot({ path: "shots/moving-payments-which-card.png" });
});

test("a payment of the old system waits for somebody to say what it was for", async ({ page }) => {
  await told(page);
  await page.goto("/owed?filter=decide");
  await page.getByRole("button", { name: /^Ada Moss/ }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "What was $129.00 for?" })).toBeVisible();
  await expect(dialog.getByText("Harbor charged Ada Moss as well.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await page.screenshot({ path: "shots/moving-payments-what-it-was-for.png" });
});

test("days that a file calls paid wait for somebody to say who is right", async ({ page }) => {
  await told(page);
  let sent: unknown;
  await page.route("**/v1/clubs/*/billing/said-paid", (route) => {
    sent = route.request().postDataJSON();
    return route.fulfill({ json: { answered: 1 } });
  });
  await page.goto("/owed?filter=decide");
  const list = page.getByLabel("Days that files call paid");
  await expect(list.getByText("Billed and paid here too")).toBeVisible();
  await sound(page, "said paid list");
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: /^Priya Nolan/ }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Has Priya Nolan paid up to Feb 28, 2030?" })).toBeVisible();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toContainText("Choose who is right.");
  await expect(dialog).toContainText("Say how you know.");
  await expect(dialog.getByText("$129.00 in Harbor, $139.00 in the files")).toBeVisible();
  await expect(dialog.getByText("Your answer here is only about the days.")).toBeVisible();
  await dialog.getByLabel("How you know").fill("Their last bill was for February");
  await dialog.getByLabel("Who is right").selectOption("harbor");
  await expect(dialog.getByLabel("Bill February 2030 at $129.00, the price before this change")).not.toBeChecked();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("Tick this to bill these days at that price.");
  expect(sent).toBeUndefined();
  await dialog.getByLabel("Bill February 2030 at $129.00, the price before this change").check();
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await page.screenshot({ path: "shots/moving-payments-said-paid-old-price.png" });
  await dialog.getByLabel("Who is right").selectOption("files");
  await page.screenshot({ path: "shots/moving-payments-said-paid.png" });
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toBeHidden();
  expect(sent).toEqual({ ids: [id(921)], harbor_is_right: false, reason: "Their last bill was for February" });
});

test("a dispute shows its last day to answer, or that the provider did not say it", async ({ page }) => {
  const { answer_by: _, ...unsaid } = failures[0]!;
  await told(page, [["**/v1/billing/failures?*", [failures[0]!, { ...unsaid, ...payer(1), payment_id: id(912) }, failures[1]!]]]);
  await page.goto("/owed?filter=decide");
  const list = page.getByLabel("Payments to decide on");
  await expect(list.getByText("Feb 17, 2030").filter({ visible: true })).toHaveCount(1);
  await expect(list.getByText("Last day not reported by the provider").filter({ visible: true })).toHaveCount(1);
  await sound(page, "a dispute without a last day");
});
