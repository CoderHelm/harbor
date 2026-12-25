/** One copy of the public demo for every picture, so that they show the same people and use up one visit. */
import { existsSync } from "node:fs";
import { DEMO } from "../config.mjs";

/** HARBOR_DEMO names a demo of your own, such as `harbor serve --demo` on this machine. */
const BASE = process.env.HARBOR_DEMO ?? DEMO.url, KEPT = process.env.HARBOR_STATE;

/**
 * Comes in as the administrator. With HARBOR_STATE set to a file, the copy is kept there and used again as long as it lives.
 * `fresh` says whether nobody has been in this copy before.
 */
export async function copy(browser, looks) {
  const again = Boolean(KEPT && existsSync(KEPT)), context = await browser.newContext({ ...looks, baseURL: BASE, storageState: again ? KEPT : undefined }), page = await context.newPage();
  page.setDefaultTimeout(20_000);
  await page.goto("/");
  const door = page.getByRole("list", { name: "Start as" }).getByRole("button", { name: /^Administrator/ }), inside = page.getByRole("region", { name: "About this demo" });
  await door.or(inside).first().waitFor();
  if (await door.isVisible()) {
    if (again) throw new Error(`The copy in ${KEPT} is gone. Remove the file to open another one.`);
    await door.click();
    const no = page.getByText(/Too many copies are open|You have opened/);
    await inside.or(no).first().waitFor({ timeout: 120_000 });
    if (await no.isVisible()) throw new Error(await page.locator("main").innerText());
  }
  const keep = () => context.storageState(KEPT ? { path: KEPT } : {});
  await keep();
  const get = async (path) => { const a = await context.request.get(BASE + path); if (!a.ok()) throw new Error(`${path} answers ${a.status()}`); return a.json(); };
  return { page, get, keep, fresh: !again, base: BASE };
}

/** The line that says it is a demo. Your own Harbor does not have it. */
export const withoutDemoLine = (page) => page.getByRole("region", { name: "About this demo" }).evaluate((e) => e.style.setProperty("display", "none"));
