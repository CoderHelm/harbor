import { readdirSync, readFileSync, statSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { base, link } from "./sign-in";

/** Browsers take no passkey for an address that is only numbers. */
const members = base.replace("127.0.0.1", "localhost");
const files = process.env.HARBOR_FILES ?? "../data/files";

/** A picture of a sign-in page at every width, light and dark, with nothing for axe to say. */
async function look(page: Page, name: string) {
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/member-${name}-${width}-${colorScheme}.png`, fullPage: true });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} at ${width} scrolls sideways`).toBeLessThanOrEqual(0);
      const { violations } = await new AxeBuilder({ page }).analyze();
      expect.soft(violations.map((v) => `${name} ${width} ${colorScheme}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
    }
  }
}

/** The newest code Harbor wrote for somebody instead of sending it. */
function codeFor(email: string) {
  const mail = readdirSync(`${files}/mail`).map((f) => `${files}/mail/${f}`).sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
  for (const file of mail) {
    const text = readFileSync(file, "utf8");
    const code = text.startsWith(`To: ${email}\n`) && text.match(/ is (\d{4} \d{4})\./);
    if (code) return code[1]!;
  }
  return "";
}

test("a member adds a passkey and a password, and signs in with each", async ({ page, browser }) => {
  test.slow();
  const email = `ona.${Date.now()}@example.com`;
  const staff = await browser.newPage();
  await staff.goto(link());
  await expect(staff.getByRole("heading", { name: "Needs attention" })).toBeVisible();
  const headers = { "x-harbor-request": "1" };
  expect((await staff.request.post("/v1/people", { headers, data: { first_name: "Ona", last_name: "Field", birth_date: "1990-04-02", email } })).status()).toBe(201);
  const now = (await (await staff.request.get("/v1/member-sign-in")).json()) as { version: number };
  const saved = await staff.request.put("/v1/member-sign-in", { headers: { ...headers, "if-match": `"${now.version}"` }, data: { address: members, passkeys: true, password: "alone" } });
  expect(saved.status(), await saved.text()).toBe(200);
  await staff.close();

  const device = await page.context().newCDPSession(page);
  await device.send("WebAuthn.enable");
  const { authenticatorId } = await device.send("WebAuthn.addVirtualAuthenticator", {
    options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: false },
  });
  const touch = (enabled: boolean) => device.send("WebAuthn.setAutomaticPresenceSimulation", { authenticatorId, enabled });
  const mine = page.getByRole("heading", { level: 1, name: "How you sign in" });
  const start = async () => {
    await page.goto(`${members}/v1/oauth/my-sign-in`);
    await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  };

  await start();
  await expect(page.getByRole("button", { name: "Use a passkey" })).toBeVisible();
  await look(page, "email");
  await page.getByLabel("Email").fill(email);
  await page.getByRole("button", { name: "Continue" }).click();
  await look(page, "password");
  await page.getByRole("button", { name: "Send me a code instead" }).click();
  await look(page, "code");
  await expect.poll(() => codeFor(email)).not.toBe("");
  await page.getByLabel("Code").fill(codeFor(email));
  await page.getByRole("button", { name: "Sign in", exact: true }).click();

  await expect(page.getByRole("heading", { level: 1, name: "Sign in faster next time?" })).toBeVisible();
  await look(page, "passkey-offer");
  await touch(true);
  await page.getByRole("button", { name: "Add a passkey" }).click();
  await expect(mine).toBeVisible();
  await expect(page.getByRole("button", { name: /^Remove: Chrome/ })).toBeVisible();
  await touch(false);

  await page.getByLabel("New password").fill("too short");
  await page.getByRole("button", { name: "Save password" }).click();
  await expect(page.getByRole("alert")).toBeVisible();
  await page.getByLabel("New password").fill("lanterns over quiet water");
  await page.getByRole("button", { name: "Save password" }).click();
  await expect(page.getByRole("status")).toHaveText("Your password is saved.");
  await look(page, "how-you-sign-in");
  await page.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Done" })).toBeVisible();

  await start();
  await touch(true);
  // The browser may have offered it by itself before the button is pressed.
  await page.getByRole("button", { name: "Use a passkey" }).click({ timeout: 5_000 }).catch(() => undefined);
  await expect(mine).toBeVisible();
  await touch(false);
  await page.getByRole("button", { name: /^Remove: Chrome/ }).click();
  await expect(page.getByRole("status")).toHaveText("That passkey no longer works here.");
  await page.getByRole("button", { name: "Sign out everywhere" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "You are signed out everywhere" })).toBeVisible();

  await start();
  await page.getByLabel("Email").fill(email);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByLabel("Password").fill("lanterns over quiet wind");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("do not fit together");
  await page.getByLabel("Password").fill("lanterns over quiet water");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(mine).toBeVisible();
});
