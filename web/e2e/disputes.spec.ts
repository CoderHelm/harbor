import { execFileSync } from "node:child_process";
import { createHmac, randomUUID } from "node:crypto";
import { type Browser, expect, type Page } from "@playwright/test";
import { claim } from "./own";
import { problems } from "./readable";
import { signIn, test } from "./sign-in";

// What a person says about the end of a dispute needs a fresh sign in, so nobody here shares one.
test.use({ storageState: { cookies: [], origins: [] } });
test.setTimeout(240_000);

type Paid = { payment: string; person: string; ref: string; amount: number; account: string; key: string };
const sql = (text: string) => execFileSync("psql", [process.env.DATABASE_URL ?? "postgres://harbor:harbor@127.0.0.1:5432/harbor", "-qAtc", text]).toString().trim();
const change = (data: object) => ({ headers: { "x-harbor-request": "1", "idempotency-key": randomUUID() }, data });

/** A card payment of somebody that no other test has. */
function paid(): Paid {
  const all = JSON.parse(sql(`SELECT json_agg(x) FROM (SELECT p.id AS payment, a.person_id AS person, p.provider_ref AS ref, p.taken_minor AS amount, o.id AS account, o.pretend_key AS key
    FROM billing.payment p JOIN billing.account a ON a.id = p.account_id JOIN billing.provider_account o ON o.id = p.provider_account_id
    WHERE p.how = 'card' AND p.state = 'paid' AND p.look IS NULL AND p.provider_ref IS NOT NULL AND o.pretend_key <> '' AND a.person_id IS NOT NULL
      AND EXISTS (SELECT 1 FROM billing.settlement s WHERE s.source_id = p.id)
      AND NOT EXISTS (SELECT 1 FROM billing.refund r WHERE r.payment_id = p.id) AND NOT EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id)
    ORDER BY p.id DESC LIMIT 200) x`) || "[]") as Paid[];
  const one = all.find((p) => claim(p.person));
  if (!one) throw new Error(`None of the ${all.length} card payments belongs to somebody who is free.`);
  return one;
}

/** The pretend provider says something about the dispute, signed as it signs. */
async function says(page: Page, p: Paid, state: string, days?: number) {
  const answer_by = days === undefined ? null : new Date(Date.now() - days * 86_400_000).toISOString();
  const about = { dispute: { payment_ref: p.ref, provider_ref: `dp_${p.payment}`, amount_minor: p.amount, state, reason: "not recognized", code: null, answer_by } };
  const data = Buffer.from(JSON.stringify({ id: randomUUID(), kind: "test", about }));
  const answer = await page.request.post(`/v1/payments/notices/${p.account}`, { headers: { "content-type": "application/json", "x-demo-signature": createHmac("sha256", p.key).update(data).digest("hex") }, data });
  expect(answer.ok(), await answer.text()).toBe(true);
}

/** The payment beside the list of what waits for a decision. */
async function open(page: Page, p: Paid) {
  await page.goto(`/payments?open=${p.payment}`);
  const panel = page.locator(".panel");
  await expect(panel.getByRole("heading", { name: "Disputed" })).toBeVisible();
  return panel;
}

const buttons = ["The club won", "The club lost"];
async function pictures(page: Page, name: string) {
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      expect.soft((await problems(page)).map((v) => `${name} ${width} ${colorScheme}: ${v}`)).toEqual([]);
      await page.screenshot({ path: `shots/disputes-${name}-${width}-${colorScheme}.png` });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll of ${name} at ${width}`).toBeLessThanOrEqual(0);
      expect.soft(await page.locator('.table [data-col="status"]').evaluateAll((all) => all.filter((c) => c.scrollWidth > c.clientWidth).map((c) => c.textContent)), `a status that is cut, ${name} at ${width}`).toEqual([]);
    }
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
}

/** Somebody who sees payments and may not give money back. */
async function looker(page: Page, browser: Browser) {
  const n = Date.now().toString(36), email = `bookkeeper.${n}@tidewater.example.com`;
  const role = await page.request.post("/v1/roles", change({ name: `Bookkeeper ${n}`, permissions: ["people.read", "memberships.read", "accounts.read", "billing.read"] }));
  expect(role.status(), await role.text()).toBe(201);
  const invited = await page.request.post("/v1/staff", change({ name: "Ines Falk", email, way: "link", roles: [{ role_id: (await role.json()).id, clubs: null }] }));
  expect(invited.status(), await invited.text()).toBe(201);
  const theirs = await (await browser.newContext({ storageState: { cookies: [], origins: [] }, viewport: { width: 1440, height: 900 } })).newPage();
  await signIn(theirs, email, "Ines Falk");
  return theirs;
}

test("before its time nobody says how a dispute ended, and the provider is still waited for", async ({ page }) => {
  await signIn(page);
  const p = paid();
  await says(page, p, "open", 2);
  const panel = await open(page, p);
  await expect(panel.getByRole("heading", { name: "Waits for a decision" })).toBeVisible();
  for (const name of buttons) await expect(panel.getByRole("button", { name })).toHaveCount(0);
  for (const action of ["won", "lost"]) {
    const answer = await page.request.post(`/v1/billing/failures/${p.payment}`, change({ action, reason: "It says so at the provider" }));
    expect(answer.status(), action).toBe(409);
    expect(await answer.text()).toContain("The provider still tells Harbor.");
  }
  await pictures(page, "before-its-time");
});

test("a dispute whose end the provider never told is listed, and a person says that the club lost it", async ({ page }) => {
  await signIn(page);
  const p = paid();
  await says(page, p, "open", 5);
  await page.goto("/owed?filter=decide");
  const list = page.getByRole("table", { name: "Payments to decide on" });
  await expect(list.getByText(/^The time to answer ended on .+ and the provider has not said how it ended\.$/).filter({ visible: true }).first()).toBeVisible();
  await pictures(page, "to-decide");

  const panel = await open(page, p);
  await expect(panel.getByText(/the provider has not said how it ended\. Look there and say how it ended\.$/)).toBeVisible();
  await pictures(page, "waits-for-a-person");
  await panel.getByRole("button", { name: "The club lost" }).click();
  const dialog = page.getByRole("dialog", { name: "Did the club lose the dispute?" }), save = dialog.getByRole("button", { name: "The club lost" });
  await expect(save).toBeDisabled();
  await dialog.getByLabel("Reason").fill("The provider shows it as lost since Monday");
  await pictures(page, "the-club-lost");
  await save.click();
  await expect(dialog).toHaveCount(0);
  await expect(panel.getByText(/^Lost/)).toBeVisible();
  await expect(panel.getByText(/^Your bank gave this payment back to you, so .+ is owed again\. We do not charge this way to pay until we have talked\.$/)).toBeVisible();
  for (const name of buttons) await expect(panel.getByRole("button", { name })).toHaveCount(0);
  await expect(page.getByText("Saved.")).toHaveCount(0, { timeout: 20_000 });
  await pictures(page, "lost");
  const { disputes } = (await (await page.request.get(`/v1/payments/${p.payment}`)).json()) as { disputes: { state: string }[] };
  expect(disputes.map((d) => d.state)).toEqual(["lost"]);
});

test("a dispute that was answered while somebody decided is refused, and later the provider has the last word", async ({ page }) => {
  await signIn(page);
  const p = paid();
  await says(page, p, "open", 5);
  const panel = await open(page, p);
  await panel.getByRole("button", { name: "The club won" }).click();
  const dialog = page.getByRole("dialog", { name: "Did the club win the dispute?" }), save = dialog.getByRole("button", { name: "The club won" });
  await dialog.getByLabel("Reason").fill("The provider shows it as won");
  await pictures(page, "the-club-won");
  // The provider has the answer now, so its own word is waited for again.
  await says(page, p, "answered");
  await save.click();
  await expect(dialog.getByText("The provider still tells Harbor.")).toBeVisible();
  await pictures(page, "too-early");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  for (const name of buttons) await expect(panel.getByRole("button", { name })).toHaveCount(0);

  const other = paid();
  await says(page, other, "open", 5);
  const its = await open(page, other);
  await its.getByRole("button", { name: "The club won" }).click();
  await dialog.getByLabel("Reason").fill("The provider shows it as won");
  await save.click();
  await expect(dialog).toHaveCount(0);
  await expect(its.getByText(/^Won/)).toBeVisible();
  await expect(its.getByText("Your bank decided that the payment stands. Nothing is owed for it.")).toBeVisible();
  await expect(page.getByText("Saved.")).toHaveCount(0, { timeout: 20_000 });
  await pictures(page, "won");
  await says(page, other, "lost");
  await page.reload();
  await expect(page.locator(".panel").getByText(/ recorded won on .+ The provider says lost\./)).toBeVisible();
  await pictures(page, "the-provider-says-otherwise");
});

test("whoever may not give money back does not say how a dispute ended", async ({ page, browser }) => {
  await signIn(page);
  const p = paid();
  await says(page, p, "open", 5);
  const theirs = await looker(page, browser), panel = await open(theirs, p);
  await expect(panel.getByText(/the provider has not said how it ended/)).toBeVisible();
  await expect(panel.getByText(/^To decide about this, ask somebody whose role has/)).toBeVisible();
  for (const name of buttons) await expect(panel.getByRole("button", { name })).toHaveCount(0);
  const answer = await theirs.request.post(`/v1/billing/failures/${p.payment}`, change({ action: "won", reason: "It says so at the provider" }));
  expect(answer.status()).toBe(403);
  await pictures(theirs, "without-the-right");
  await theirs.context().close();
});
