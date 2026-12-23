import { execFileSync } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { expect, type Page } from "@playwright/test";
import { sound } from "./pictures";
import { test } from "./sign-in";

// A whole purchase with real bills. It needs `harbor serve --sample-shop`, and PSQL to sign a member in and to let time go by.
const psql = process.env.PSQL?.split(" ");
const sql = (text: string) => execFileSync(psql![0]!, [...psql!.slice(1), "-v", "ON_ERROR_STOP=1", "-Atqc", text]).toString().trim();
const site = "https://www.example.com";

test.skip(!psql, "needs PSQL and harbor serve --sample-shop");

type Bought = { id: string; url: string; club: string; person: string };

/** Ada Moss is signed in on the club's site and joins. Comes back with the address of the page to pay. */
async function joins(page: Page, more: { starts_on?: string } = {}): Promise<Bought> {
  const [person, session, token] = [randomUUID(), randomUUID(), `hbm_a_${randomBytes(32).toString("hex")}`];
  const hash = createHash("sha256").update(token).digest("hex");
  sql(`INSERT INTO members.app (id, name, key, origins, redirects, scopes, may_join, made_by) VALUES ('${randomUUID()}', 'Website', 'hbp_paying_online', '{${site}}', '{${site}/account}', '{profile,membership,billing}', true, '{}') ON CONFLICT (key) DO NOTHING;
    INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ('${person}', 'Ada', 'Moss', '1985-04-02');
    INSERT INTO members.session (id, app_id, person_id, email, scopes, code_hash, code_expires_at, redirect, challenge, expires_at)
      SELECT '${session}', id, '${person}', 'ada.moss@example.com', scopes, '${session}', now(), '', '', now() + interval '1 day' FROM members.app WHERE key = 'hbp_paying_online';
    INSERT INTO members.token (hash, session_id, kind, expires_at) VALUES ('${hash}', '${session}', 'access', now() + interval '1 hour')`);
  const club = sql("SELECT id FROM platform.club WHERE name = 'Tidewater Harbour'"), plan = sql("SELECT id FROM catalog.plan WHERE name = 'One Club'");
  const joined = await page.request.post("/v1/me/memberships", {
    headers: { origin: site, authorization: `Bearer ${token}`, "idempotency-key": randomUUID() },
    data: { plan_id: plan, club_id: club, return_url: `${site}/account`, ...more },
  });
  expect(joined.status(), await joined.text()).toBe(201);
  const { membership_id: id, pay_url } = await joined.json();
  const { hash: secret } = new URL(pay_url);
  return { id, url: `/pay${secret}`, club, person };
}

/** At the pretend provider, and back. */
async function answers(page: Page, choice: string) {
  await expect(page).toHaveURL(/\/billing\/pretend-pay\//);
  await page.getByRole("button", { name: choice, exact: true }).click();
}

const heading = (page: Page, name: string | RegExp) => expect(page.getByRole("heading", { level: 1, name })).toBeVisible();

for (const colorScheme of ["light", "dark"] as const) {
  test.describe(colorScheme, () => {
    test.beforeEach(({ page }) => page.emulateMedia({ colorScheme, reducedMotion: "reduce" }));

    test("what is agreed is shown, a card is refused, and another one pays", async ({ page }) => {
      const { id, url, person } = await joins(page);
      await page.goto(url);
      await heading(page, /^Pay \$\d+\.\d\d$/);
      await expect(page.getByRole("banner")).toHaveText("Tidewater Harbour");
      await expect(page).toHaveTitle(/^Pay \$.* · Tidewater Harbour$/);
      const due = (await page.getByRole("heading", { level: 1 }).textContent())!.replace("Pay ", "");
      const said = sql(`SELECT (due_minor / 100.0)::numeric(12,2) FROM members.waiting_membership WHERE id = '${id}'`);
      expect(due.replace(/[$,]/g, "")).toBe(said);
      const rows = await page.locator(".to-pay > div").allTextContents();
      expect(rows[0]).toMatch(/^One Club, [A-Z][a-z]{2} \d+( to \d+)?\$/);
      expect(rows.at(-1)).toBe(`To pay now${due}`);
      const cents = (t: string) => Math.round(Number(t.replace(/^.*\$/, "").replaceAll(",", "")) * 100);
      expect(rows.slice(0, -1).reduce((sum, r) => sum + cents(r), 0), "the rows come to the total").toBe(cents(due));
      const words = page.locator(".agree");
      await expect(words).toHaveText(/^From [A-Z][a-z]{2} 1, \d{4} Tidewater Harbour charges the card you pay with now \$[\d.]+ a month, until you leave\. .* To leave, tell Tidewater Harbour \d+ days before\./);
      expect(sql(`SELECT agreed #>> '{words,text}' FROM members.waiting_membership WHERE id = '${id}'`), "what is read is what is kept").toBe(await words.textContent());
      await expect(page.getByText("Your membership begins when the payment has arrived. Until then you owe nothing.")).toBeVisible();
      await expect(page.getByText("Paid by")).toHaveCount(0);
      await sound(page, `page to pay before paying ${colorScheme}`);

      await page.getByRole("button", { name: /^Pay \$/ }).click();
      await answers(page, "Try a card without money");
      await expect(page.getByText("The bank said no.")).toBeVisible();
      await page.goto("/pay");
      await heading(page, "Your card was refused");
      await expect(page.getByText("Nothing was taken. You can try again or use another card.")).toBeVisible();
      expect(sql(`SELECT count(*) FROM memberships.membership WHERE id = '${id}'`)).toBe("0");
      await sound(page, `page to pay refused ${colorScheme}`);

      await page.getByRole("button", { name: "Try again" }).click();
      await answers(page, "Pay");
      await page.getByRole("link", { name: "Back to the link" }).click();
      await heading(page, "Thank you, this is paid");
      await expect(page.getByText(`You paid ${due} for One Club at Tidewater Harbour on `)).toContainText("with Visa ending 4242. Your membership has begun.");
      await expect(page.getByText(/^Tidewater Harbour charges your Visa ending 4242 \$[\d.]+ a month, next on [A-Z][a-z]{2} 1, \d{4}\.$/)).toBeVisible();
      await expect(page.getByRole("button")).toHaveCount(0);
      await sound(page, `page to pay paid ${colorScheme}`);
      // Staff read the same words on the membership.
      const read = sql(`SELECT agreed #>> '{words,text}' FROM members.waiting_membership WHERE id = '${id}'`);
      await page.goto(`/members/${person}`);
      await expect(page.getByText(read)).toBeVisible();
      await expect(page.getByText(/Version \d{4}-\d\d-\d\d$/)).toBeVisible();
      await sound(page, `member who joined online ${colorScheme}`);
      expect(sql(`SELECT m.state || ' ' || count(p.id) FROM memberships.membership m JOIN billing.payment p ON p.account_id = m.account_id AND p.state = 'paid' WHERE m.id = '${id}' GROUP BY m.state`)).toBe("active 1");
    });

    test("a payment without its card says where to add one", async ({ page }) => {
      const { id, url } = await joins(page);
      await page.goto(url);
      await page.getByRole("button", { name: /^Pay \$/ }).click();
      await answers(page, "Pay");
      await expect(page.getByRole("link", { name: "Back to the link" })).toBeVisible();
      const cards = `billing.payment_method WHERE account_id = (SELECT account_id FROM members.waiting_membership WHERE id = '${id}')`;
      await expect.poll(() => sql(`SELECT count(*) FROM ${cards}`)).toBe("1");
      // As if no card had been stored with it.
      sql(`UPDATE ${cards.replace(" WHERE", " SET is_default = false, ended_at = now() WHERE")}`);
      await page.getByRole("link", { name: "Back to the link" }).click();
      await heading(page, "Thank you, this is paid");
      await expect(page.getByText(/^The next \$[\d.]+ is due on [A-Z][a-z]{2} 1, \d{4}\. If the club's site asks you for a card, add one there before then\.$/)).toBeVisible();
      await sound(page, `page to pay paid without a card ${colorScheme}`);
    });

    test("a start next month says for which days the payment is, and who pays for somebody else", async ({ page }) => {
      const { id, url } = await joins(page, { starts_on: sql("SELECT (date_trunc('month', now()) + interval '1 month')::date") });
      sql(`UPDATE members.waiting_membership SET made_by = made_by || '{"id": "somebody else"}' WHERE id = '${id}'`);
      await page.goto(url);
      await heading(page, /^Pay \$/);
      await expect(page.locator(".to-pay > div").nth(1)).toHaveText(/^One Club, [A-Z][a-z]{2} 1 to \d+/);
      await expect(page.getByText(/Your membership begins on [A-Z][a-z]{2} 1, \d{4}, if the payment has arrived by then\. If it has not, you owe nothing\./)).toBeVisible();
      await expect(page.locator(".to-pay > div").first()).toHaveText("Paid byAda M.");
      await sound(page, `page to pay for next month ${colorScheme}`);
      await page.getByRole("button", { name: /^Pay \$/ }).click();
      await answers(page, "Pay");
      await page.getByRole("link", { name: "Back to the link" }).click();
      await expect(page.getByText(/Your membership begins on [A-Z][a-z]{2} 1, /)).toBeVisible();
      expect(sql(`SELECT state FROM memberships.membership WHERE id = '${id}'`)).toBe("pending");
    });

    test("money that comes too late begins nothing and is not lost", async ({ page }) => {
      const { id, url } = await joins(page);
      await page.goto(url);
      await page.getByRole("button", { name: /^Pay \$/ }).click();
      await expect(page).toHaveURL(/\/billing\/pretend-pay\//);
      sql(`UPDATE billing.payment SET created_at = created_at - interval '26 hours' WHERE id = (SELECT payment_id FROM members.waiting_membership WHERE id = '${id}')`);
      await answers(page, "Pay");
      await page.getByRole("link", { name: "Back to the link" }).click();
      await heading(page, "Your payment came too late");
      await expect(page.getByText(/One Club has not begun, .* You did not lose the money\. .* is your credit at Tidewater Harbour\./)).toBeVisible();
      await expect(page.getByText("The club has been told. It gives the money back or starts the membership.")).toBeVisible();
      expect(sql(`SELECT (SELECT count(*) FROM memberships.membership WHERE id = w.id) || ' ' || (p.look LIKE '%has not begun%') FROM members.waiting_membership w JOIN billing.payment p ON p.id = w.payment_id WHERE w.id = '${id}'`)).toBe("0 true");
      await sound(page, `page to pay paid too late ${colorScheme}`);
    });

    test("a bank payment says that it takes days, that it is on its way and why it was refused", async ({ page }) => {
      const accounts = "billing.provider_account WHERE club_id = (SELECT id FROM platform.club WHERE name = 'Tidewater Harbour') AND state = 'on'";
      const kinds = sql(`SELECT string_agg(id || '=' || kinds::text, ';') FROM ${accounts}`).split(";").map((k) => k.split("=") as [string, string]);
      sql(`UPDATE billing.provider_account SET kinds = '{bank}' WHERE id = (SELECT id FROM ${accounts} LIMIT 1)`);
      try {
        const { id, url } = await joins(page);
        await page.goto(url);
        await heading(page, /^Pay \$/);
        await expect(page.getByText("begins when the payment has arrived. A payment from a bank account takes some days. Until it has arrived you owe nothing.")).toBeVisible();
        await expect(page.locator(".agree")).toContainText("it begins on the day the payment arrives and is billed from then.");
        await sound(page, `page to pay by bank ${colorScheme}`);
        await page.getByRole("button", { name: /^Pay \$/ }).click();
        await expect(page).toHaveURL(/\/billing\/pretend-pay\//);
        // As if the provider had said that the payer is done.
        const payment = `(SELECT payment_id FROM members.waiting_membership WHERE id = '${id}')`;
        sql(`UPDATE billing.payment SET state = 'pending' WHERE id = ${payment}; UPDATE billing.method_link SET page_state = 'paying' WHERE payment_id = ${payment}`);
        await page.goto(url);
        await heading(page, "Your payment is on its way");
        await expect(page.getByText("Please do not pay again.")).toBeVisible();
        await expect(page.getByRole("button")).toHaveCount(0);
        await sound(page, `page to pay by bank on its way ${colorScheme}`);
        sql(`UPDATE members.waiting_membership SET state = 'ended', refused = 'R01', settled_at = now(), why_ended = 'The bank refused the payment. Nothing was taken.' WHERE id = '${id}'; UPDATE billing.payment SET state = 'missed' WHERE id = ${payment}`);
        await page.goto(url);
        await heading(page, "Your payment was refused");
        await expect(page.getByText("There was not enough money in the account. One Club has not begun, and you owe nothing for it.")).toBeVisible();
        await sound(page, `page to pay by bank refused ${colorScheme}`);
      } finally {
        for (const [id, k] of kinds) sql(`UPDATE billing.provider_account SET kinds = '${k}' WHERE id = '${id}'`);
      }
    });

    test("what no longer agrees is said, and nothing can be paid", async ({ page }) => {
      const { id, url } = await joins(page);
      sql(`UPDATE members.waiting_membership SET due_minor = due_minor + 100 WHERE id = '${id}'`);
      await page.goto(url);
      await heading(page, "You cannot pay for this any more");
      await expect(page.getByText("Nothing was taken, and you owe nothing for One Club.")).toBeVisible();
      await expect(page.getByRole("button")).toHaveCount(0);
      await sound(page, `page to pay changed ${colorScheme}`);
    });

    test("staff see on the member's page what waits for its first payment", async ({ page }) => {
      const { person, url } = await joins(page);
      await page.goto(url);
      await page.getByRole("button", { name: /^Pay \$/ }).click();
      await expect(page).toHaveURL(/\/billing\/pretend-pay\//);
      await page.goto(`/members/${person}`);
      await heading(page, "Ada Moss");
      await expect(page.getByRole("heading", { name: "Membership bought online" })).toBeVisible();
      await expect(page.getByText(/^\$[\d.]+\. The page to pay is open$/)).toBeVisible();
      await sound(page, `member ${colorScheme}`);
    });
  });
}
