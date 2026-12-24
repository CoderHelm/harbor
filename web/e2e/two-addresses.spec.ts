import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { base, members, signIn } from "./sign-in";

async function look(page: Page, name: string) {
  for (const [width, height] of [[1728, 1000], [1440, 900], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    await page.screenshot({ path: `shots/two-addresses-${name}-${width}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} at ${width} scrolls sideways`).toBeLessThanOrEqual(0);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${name} ${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  }
}

test("a member pays at their own address, on pages that carry the club's name", async ({ page }) => {
  let loaded = 0;
  page.on("response", async (r) => { if (r.url().includes("/assets/") && r.url().endsWith(".js")) loaded += (await r.body().catch(() => Buffer.alloc(0))).length; });
  await page.route("**/v1/method-links/*", (route) => route.fulfill({ json: { club: "Tidewater North", what: "pay", kind: "card", state: "new", url: null, amount_minor: 12900, currency: "USD" } }));
  await page.goto(`${members}/pay#a-secret`);
  await expect(page.getByRole("heading", { name: "Pay $129.00" })).toBeVisible();
  await expect(page.getByRole("banner")).toHaveText("Tidewater North");
  await expect(page).toHaveTitle("Pay $129.00 · Tidewater North");
  await expect(page.locator("body")).not.toContainText("Harbor");
  await look(page, "pay");
  // The back office is more than twice this.
  expect(loaded).toBeGreaterThan(0);
  expect(loaded).toBeLessThan(450_000);
});

test("nothing of the back office is at the members' address", async ({ page, request }) => {
  for (const path of ["/", "/sign-in", "/settings/staff", "/for-members/index.html"]) {
    await page.goto(`${members}${path}`);
    await expect(page.getByRole("heading", { name: "There is nothing here" })).toBeVisible();
    await expect(page.locator("body")).not.toContainText("Harbor");
  }
  await look(page, "nothing-here");
  const office = await (await request.get(`${base}/`)).text(), script = office.match(/\/assets\/[^"]+\.js/)![0];
  expect((await request.get(`${base}${script}`)).status()).toBe(200);
  expect((await request.get(`${members}${script}`)).status()).toBe(404);
});

test("an administrator confirms the address for members", async ({ page }) => {
  await signIn(page);
  const now = { on: true, sends_codes: true, here: "https://members.tidewater.example.com", address: "https://old.tidewater.example.com", passkeys_that_end: 214, passkeys: true, password: "off", old_password: false, version: 3 };
  let settings: Record<string, unknown> = now, sent: unknown;
  await page.route("**/v1/member-sign-in", (route) => {
    if (route.request().method() === "PUT") { sent = route.request().postDataJSON(); settings = { ...settings, address: now.here, passkeys_that_end: 0, version: 4 }; }
    return route.fulfill({ json: settings });
  });
  await page.goto("/settings/member-sign-in");
  await expect(page.getByText("Nobody can sign in until you confirm the new address.")).toBeVisible();
  await look(page, "address-changed");
  await page.getByRole("button", { name: "Confirm this address" }).click();
  await expect(page.getByRole("dialog")).toContainText("214 passkeys end");
  await page.getByRole("dialog").getByRole("button", { name: "Confirm", exact: true }).click();
  await expect(page.getByText("Passkeys work at this address only.")).toBeVisible();
  expect(sent).toEqual({ address: now.here });
  await look(page, "address-confirmed");
  settings = { ...now, on: false, here: null, address: null, passkeys_that_end: 0 };
  await page.reload();
  await expect(page.getByRole("link", { name: "Add it to this Harbor" })).toBeVisible();
  await expect(page.getByRole("checkbox", { name: /Members can sign in/ })).toBeDisabled();
  await look(page, "no-address");
});
