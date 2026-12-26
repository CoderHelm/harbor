import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { type Browser, expect, type Page, test } from "@playwright/test";
import { provider } from "./provider";
import { harbor } from "./sign-in";

/** An install of its own, because the rule signs out everybody who came in with a link, which is how the other tests come in. */
const base = "http://127.0.0.1:4637";
const main = process.env.DATABASE_URL ?? "postgres://harbor:harbor@127.0.0.1:5432/harbor";
const name = `harbor_staff_${Date.now().toString(36)}`;
const DATABASE_URL = Object.assign(new URL(main), { pathname: `/${name}` }).href;
const files = mkdtempSync(join(tmpdir(), "harbor-staff-"));
const env = { ...process.env, DATABASE_URL, HARBOR_FILES: files, HARBOR_URL: base };
let server: ChildProcess;
let directory: Awaited<ReturnType<typeof provider>>;

test.describe.configure({ mode: "serial", timeout: 120_000 });
test.beforeAll(async () => {
  execFileSync("psql", [main, "-qc", `CREATE DATABASE ${name}`]);
  server = spawn(harbor, ["serve", "--listen", "127.0.0.1:4637"], { env, stdio: "ignore" });
  await expect.poll(() => fetch(`${base}/v1/health`).then((r) => r.status, () => 0), { timeout: 60_000 }).toBe(200);
  directory = await provider("harbor", "a-long-secret");
});
test.afterAll(() => {
  server?.kill();
  directory?.close();
  rmSync(files, { recursive: true, force: true });
});

const link = (email: string, who: string) => execFileSync(harbor, ["sign-in-link", email, "--name", who, "--url", base], { env }).toString().match(/https?:\/\/\S+/)![0];
const someone = async (browser: Browser) => (await browser.newContext({ baseURL: base })).newPage();
async function withLink(page: Page, email: string, who: string) {
  await page.goto(link(email, who));
  await expect(page).not.toHaveURL((url) => url.pathname === "/sign-in");
}
async function withDirectory(page: Page, who: string) {
  const first = who.split(" ")[0]!.toLowerCase();
  directory.now.person = { sub: `d-${first}`, email: `${first}@tidewater.example.com`, email_verified: true, name: who, amr: ["mfa"] };
  await page.goto("/sign-in");
  await page.getByRole("button", { name: "Continue with Tidewater" }).click();
  await expect(page).not.toHaveURL((url) => url.pathname === "/sign-in");
}

/** Looks at the page on every screen, and keeps a picture of it. */
async function works(page: Page, what: string) {
  await expect(page.locator("h1").first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [1728, 1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/staff-directory-${what}-${width}.png`, fullPage: true });
    expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect.soft(violations.map((v) => `${what} ${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}
const section = (page: Page) => page.locator("section").filter({ has: page.getByRole("heading", { name: "Who can sign in" }) });

test("the company directory is asked of everyone, and the emergency administrator can still repair it", async ({ browser }) => {
  const [grace, iris, other] = [await someone(browser), await someone(browser), await someone(browser)];
  await withLink(grace, "grace@tidewater.example.com", "Grace Lin");
  await grace.goto("/settings/sign-in");
  await expect(section(grace).getByRole("radio", { name: /With the company directory only/ })).toBeDisabled();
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

  // A role that needs the directory waits for somebody who came in another way.
  link("iris@tidewater.example.com", "Iris Vale");
  await grace.goto("/settings/staff");
  await grace.getByRole("link", { name: "Iris Vale" }).click();
  await grace.getByRole("link", { name: "Change role or access" }).click();
  await grace.getByRole("button", { name: "Add a role" }).click();
  await grace.getByRole("combobox", { name: "Role" }).selectOption({ label: "Finance" });
  await grace.getByRole("button", { name: "Save role" }).click();
  await expect(grace.getByRole("button", { name: "Save role" })).toHaveCount(0);
  await grace.goto("/settings/roles");
  await grace.getByRole("link", { name: "Finance" }).first().click();
  await grace.getByRole("checkbox", { name: /Needs the company directory/ }).check();
  await expect(grace.getByText("One person who has this role signs in another way")).toBeVisible();
  await works(grace, "role");
  await grace.getByLabel("What it is for").fill("Follows the money.");
  await grace.getByRole("button", { name: "Save role" }).click();
  await expect(grace.getByText("Role saved.")).toBeVisible();
  await grace.goto("/settings/staff");
  await expect(grace.getByRole("gridcell", { name: "Finance waits for directory" })).toBeVisible();
  await grace.goto("/settings/staff?view=directory");
  await expect(grace.getByText("1 person", { exact: true })).toBeVisible();
  await works(grace, "users");
  await withLink(iris, "iris@tidewater.example.com", "Iris Vale");
  await expect(iris.getByRole("heading", { name: "Sign in with the company directory" })).toBeVisible();
  await works(iris, "role-waits");

  // It cannot be switched on with a link, and with the directory it can.
  await withDirectory(grace, "Grace Lin");
  await grace.goto("/settings/sign-in");
  await section(grace).getByRole("radio", { name: /With the company directory only/ }).check();
  await section(grace).getByRole("combobox", { name: "Emergency administrator" }).selectOption({ label: "Grace Lin, grace@tidewater.example.com" });
  await works(grace, "rule");
  await grace.getByRole("button", { name: "See who" }).click();
  await expect(grace.getByRole("dialog")).toContainText("Iris Vale");
  await grace.getByRole("searchbox", { name: "Search people with only a password" }).fill("nobody of this name");
  await expect(grace.getByRole("dialog")).toContainText("Nobody matches.");
  await grace.getByRole("searchbox", { name: "Search people with only a password" }).fill("iris");
  await expect(grace.getByRole("dialog")).toContainText("Iris Vale");
  await works(grace, "see-who");
  await grace.getByRole("dialog").getByRole("button", { name: "Invite Iris Vale to Tidewater" }).click();
  await expect(grace.getByRole("dialog")).toContainText("Everyone can sign in with the directory.");
  await grace.getByRole("dialog").getByRole("button", { name: "Close" }).last().click();
  await section(grace).getByRole("button", { name: "Save changes" }).click();
  await expect(grace.getByText("Changes saved.")).toBeVisible();
  await iris.reload();
  await expect(iris).toHaveURL(/\/sign-in/);
  await works(iris, "sign-in");
  await withDirectory(iris, "Iris Vale");
  await expect(iris.getByRole("navigation", { name: "Menu" })).toBeVisible();

  // The way back in opens the repair and nothing else, and is told to the administrators.
  await withLink(other, "grace@tidewater.example.com", "Grace Lin");
  await expect(other.getByRole("region", { name: "Emergency sign in" })).toBeVisible();
  await other.goto("/settings/sign-in");
  await works(other, "emergency");
  await expect(other.getByRole("link", { name: "Members" })).toHaveCount(0);
  await expect(other.getByRole("link", { name: "API keys" })).toHaveCount(0);
  await expect(other.getByRole("button", { name: /Search members/ })).toHaveCount(0);
  await grace.goto("/settings/sign-in");
  const told = grace.getByRole("region", { name: "About the emergency administrator" });
  await expect(told).toContainText("Grace Lin signed in as the emergency administrator");
  await works(grace, "told");
  await told.getByRole("button", { name: "I have read this" }).click();
  await expect(told).toHaveCount(0);
  await other.getByRole("button", { name: "Let staff use a password again" }).click();
  await expect(other.getByText("Staff sign in with the company directory or a password.")).toBeVisible();
});
