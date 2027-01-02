import { execFileSync } from "node:child_process";
import { type BrowserContext, expect, type Page, test as plain } from "@playwright/test";

export const base = process.env.HARBOR_URL ?? "http://127.0.0.1:4600";
export const harbor = process.env.HARBOR_BIN ?? "../target/debug/harbor";

/** A link that signs a made-up member of staff in once. */
export const link = (email = "grace@example.com", name = "Grace Lin") => execFileSync(harbor, ["sign-in-link", email, "--name", name, "--url", base]).toString().match(/https?:\/\/\S+/)![0];

/** Signs somebody in with a new link. The page leaves the sign-in address only once there is a session. */
export async function signIn(page: Page, email?: string, name?: string) {
  await page.goto(link(email, name));
  await expect(page).not.toHaveURL((url) => url.pathname === "/sign-in");
}

/** Stops a story that needs the invented app, with the reason, when Harbor was started without it. */
export async function needsTheInventedApp(page: Page) {
  const all: { code: string }[] = await (await page.request.get("/v1/connectors")).json();
  if (!all.some((c) => c.code === "harbour-cloud")) throw new Error("Harbor was started without the invented app. Start it from the top folder with HARBOR_CONNECTORS=crates/harbor-core/src/connectors/pretend, as .github/workflows/ci.yml does.");
}

/** Chooses a plan where it is sold: from the few that are shown, or by its name where there are many. */
export async function choosePlan(page: Page, name: string) {
  const few = page.locator(".plans").getByText(name, { exact: true }), many = page.getByLabel("Plan", { exact: true });
  await few.or(many).first().waitFor();
  if (await few.count()) return few.click();
  await many.click();
  await page.getByRole("combobox", { name: "Find: Plan" }).fill(name);
  await page.getByRole("option").filter({ has: page.getByText(name, { exact: true }) }).click();
}

/** Goes to a page as somebody does with the mouse: opens its part of the menu, and presses its name. */
export async function goTo(page: Page, area: string, name: string) {
  const menu = page.getByRole("navigation", { name: "Menu" }), its = menu.getByRole("link", { name, exact: true });
  await expect(menu.getByRole("link").first()).toBeVisible();
  if (!(await its.isVisible())) await menu.getByRole("button", { name: area, exact: true }).click();
  await its.click();
}

/** Each worker signs in once and keeps the session for its tests. */
export const test = plain.extend<object, { session: Awaited<ReturnType<BrowserContext["storageState"]>> }>({
  session: [async ({ browser }, use) => {
    const page = await browser.newPage();
    await signIn(page);
    await use(await page.context().storageState());
    await page.close();
  }, { scope: "worker" }],
  storageState: ({ session }, use) => use(session),
});
