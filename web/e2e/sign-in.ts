import { execFileSync } from "node:child_process";
import { type BrowserContext, expect, type Page, test as plain } from "@playwright/test";

export const base = process.env.HARBOR_URL ?? "http://127.0.0.1:4600";
/** Where members open the same Harbor. Browsers take no passkey for an address that is only numbers. */
export const members = process.env.HARBOR_MEMBERS_URL ?? "http://localhost:4601";
export const harbor = process.env.HARBOR_BIN ?? "../target/debug/harbor";

/** A link that signs a made-up member of staff in once. */
export const link = (email = "grace@example.com", name = "Grace Lin") => execFileSync(harbor, ["sign-in-link", email, "--name", name, "--url", base]).toString().match(/https?:\/\/\S+/)![0];

/** Signs somebody in with a new link. The page leaves the sign-in address only once there is a session. */
export async function signIn(page: Page, email?: string, name?: string) {
  await page.goto(link(email, name));
  await expect(page).not.toHaveURL((url) => url.pathname === "/sign-in");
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
