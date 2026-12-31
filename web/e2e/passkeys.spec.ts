import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { type Browser, expect, type Page, test } from "@playwright/test";
import { provider } from "./provider";
import { harbor } from "./sign-in";

/** An install of its own, open at a name, because no browser has passkeys for an address of only numbers. */
const base = "http://localhost:4641";
const main = process.env.DATABASE_URL ?? "postgres://harbor:harbor@127.0.0.1:5432/harbor";
const name = `harbor_passkeys_${Date.now().toString(36)}`;
const DATABASE_URL = Object.assign(new URL(main), { pathname: `/${name}` }).href;
const files = mkdtempSync(join(tmpdir(), "harbor-passkeys-"));
const env = { ...process.env, DATABASE_URL, HARBOR_FILES: files, HARBOR_URL: base };
let server: ChildProcess;
let directory: Awaited<ReturnType<typeof provider>>;

test.describe.configure({ mode: "serial", timeout: 120_000 });
test.beforeAll(async () => {
  execFileSync("psql", [main, "-qc", `CREATE DATABASE ${name}`]);
  server = spawn(harbor, ["serve", "--listen", "127.0.0.1:4641"], { env, stdio: "ignore" });
  await expect.poll(() => fetch("http://127.0.0.1:4641/v1/health").then((r) => r.status, () => 0), { timeout: 60_000 }).toBe(200);
  directory = await provider("harbor", "a-long-secret");
});
test.afterAll(() => {
  server?.kill();
  directory?.close();
  rmSync(files, { recursive: true, force: true });
});

/** A browser on a machine that knows its owner by the finger. */
async function someone(browser: Browser) {
  const page = await (await browser.newContext({ baseURL: base })).newPage();
  const machine = await page.context().newCDPSession(page);
  await machine.send("WebAuthn.enable");
  await machine.send("WebAuthn.addVirtualAuthenticator", { options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true } });
  return page;
}

/** Looks at the page on a big screen and on a phone, and keeps a picture of it. */
async function works(page: Page, what: string) {
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1728, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/passkeys-${what}-${width}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${what} ${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}
const bar = (page: Page) => page.getByRole("region", { name: "About a new passkey" });
const sql = (text: string) => execFileSync("psql", [DATABASE_URL, "-qc", text]);

test("somebody whose directory does not say when they signed in adds a passkey, and shows with it who they are", async ({ browser }) => {
  const [grace, iris] = [await someone(browser), await someone(browser)];
  await grace.goto(execFileSync(harbor, ["sign-in-link", "grace@tidewater.example.com", "--name", "Grace Lin", "--url", base], { env }).toString().match(/https?:\/\/\S+/)![0]);
  await expect(grace).not.toHaveURL((url) => url.pathname === "/sign-in");
  await grace.goto("/settings/sign-in");
  await grace.getByRole("link", { name: "OpenID Connect" }).click();
  await grace.getByLabel("Name on the sign-in button").fill("Tidewater");
  await grace.getByLabel("Issuer").fill(directory.issuer);
  await grace.getByLabel("Client ID").fill("harbor");
  await grace.getByLabel("Client secret").fill("a-long-secret");
  await grace.getByLabel("Email domains").fill("tidewater.example.com");
  await grace.getByRole("button", { name: "Save and check" }).click();
  directory.now.person = { sub: "d-grace", email: "grace@tidewater.example.com", email_verified: true, name: "Grace Lin", amr: ["mfa"] };
  const opened = grace.waitForEvent("popup");
  await grace.getByRole("button", { name: "Try Tidewater" }).click();
  await opened;
  await grace.getByRole("button", { name: "Turn on for everyone" }).click();
  await expect(grace.getByRole("heading", { name: "It is on" })).toBeVisible();

  directory.now.person = { sub: "d-iris", email: "iris@tidewater.example.com", email_verified: true, name: "Iris Vale", amr: ["mfa"], auth_time: undefined };
  await iris.goto("/sign-in");
  await iris.getByRole("button", { name: "Continue with Tidewater" }).click();
  await expect(iris).not.toHaveURL((url) => url.pathname === "/sign-in");
  sql("INSERT INTO platform.role_grant (staff_user_id, role_id) SELECT u.id, r.id FROM platform.staff_user u, platform.role r WHERE u.email = 'iris@tidewater.example.com' AND r.everything");

  await iris.goto("/account");
  await iris.getByRole("button", { name: "Add a passkey" }).click();
  await expect(iris.getByText(/^Passkey added\. You can use it from /)).toBeVisible();
  await expect(bar(iris)).toContainText("You added a passkey on");
  await works(iris, "waits");
  // One that was somebody else's goes with one press, and nothing is asked before.
  await bar(iris).getByRole("button", { name: "Remove passkey" }).click();
  await expect(iris.getByText("Passkey removed.")).toBeVisible();
  await expect(bar(iris)).toHaveCount(0);
  await iris.getByRole("button", { name: "Add a passkey" }).click();
  await bar(iris).getByRole("button", { name: "It was me" }).click();
  await expect(bar(iris)).toHaveCount(0);
  await iris.reload();
  await expect(iris.getByRole("heading", { name: "Passkeys" })).toBeVisible();
  await expect(bar(iris)).toHaveCount(0);

  // Whoever looks after all staff reads it too: about one by name, and about several in one line.
  await grace.goto("/settings/staff");
  await expect(bar(grace)).toContainText("Iris Vale added a passkey on");
  sql(`WITH u AS (INSERT INTO platform.staff_user (id, email, name) SELECT gen_random_uuid(), 'person' || n || '@tidewater.example.com', 'Person ' || n FROM generate_series(1, 30) n RETURNING id)
    INSERT INTO platform.staff_passkey (id, staff_user_id, credential_id, passkey, address, device, counts_from) SELECT gen_random_uuid(), id, id::text, '{}', '${base}', 'Safari on Mac', now() + interval '1 day' FROM u`);
  await grace.reload();
  await expect(bar(grace)).toContainText("31 new staff passkeys can't be used yet.");
  await works(grace, "many");
  await bar(grace).getByRole("link", { name: "View passkeys" }).click();
  await expect(grace.getByRole("heading", { name: "New passkeys" })).toBeVisible();
  await works(grace, "list");
  await grace.getByRole("link", { name: "Iris Vale" }).click();
  await grace.getByRole("button", { name: /^Allow the passkey of / }).click();
  await works(grace, "allow");
  await grace.getByRole("dialog").getByRole("button", { name: "Allow now" }).click();
  await expect(grace.getByText("Iris Vale can use it now.")).toBeVisible();

  // A serious action asks for it, and goes on where it was.
  await iris.reload();
  await iris.getByRole("button", { name: /^Remove the passkey of / }).click();
  await iris.getByRole("dialog").getByRole("button", { name: "Remove" }).click();
  await expect(iris.getByRole("heading", { name: "Confirm it's you" })).toBeVisible();
  await iris.getByRole("button", { name: "Use a passkey" }).click();
  await expect(iris.getByText("Passkey removed.")).toBeVisible();
});
