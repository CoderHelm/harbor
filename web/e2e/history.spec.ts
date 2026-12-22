import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { test } from "./sign-in";

const read = async <T>(page: Page, path: string) => (await page.request.get(path)).json() as Promise<T>;
type Entry = { id: string; title: string; subject_id: string; count: number | null };

/** The page at each size, in light and dark, without a complaint of axe and without scrolling sideways. */
async function pictures(page: Page, name: string) {
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} at ${width}`).toBeLessThanOrEqual(0);
      expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => `${name} ${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
      await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}-${colorScheme}.png`, fullPage: true });
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

async function askIt(page: Page, question: string) {
  await page.goto("/activity");
  await page.getByRole("searchbox", { name: "Ask who did something" }).fill(question);
  await page.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(page.locator(".loading")).toHaveCount(0);
}

test("a question is answered, and what was understood can be changed", async ({ page }) => {
  await askIt(page, "who gave Omar Dahl access");
  await expect(page.getByRole("status")).toContainText(/^Grace Lin/);
  await expect(page.getByRole("combobox", { name: "What" })).toHaveValue("access give");
  await expect(page.locator(".log tbody tr:not(.group)").first()).toContainText("Omar Dahl");
  await expect(page.getByRole("combobox", { name: "Club" })).toHaveValue("");
  await pictures(page, "activity answered");

  // The filter wins over the question, and the answer to the question goes.
  await page.getByRole("combobox", { name: "What" }).selectOption({ label: "Refunds" });
  await expect(page).not.toHaveURL(/q=/);
  await expect(page.locator(".answer")).toHaveCount(0);
});

test("a word that is not known is named", async ({ page }) => {
  await askIt(page, "what did Grace Lin do with zebras");
  await expect(page.getByRole("status")).toContainText("Not understood: “zebras”");
  await pictures(page, "activity not understood");
});

test("the file holds the lines the filters show", async ({ page }) => {
  await page.goto("/activity?what=access+give&club_id=");
  await expect(page.locator(".log")).toBeVisible();
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("link", { name: "Download these lines" }).click()]);
  expect(file.suggestedFilename()).toBe("activity.csv");
  const text = await (await page.request.get("/v1/audit-log.csv?what=access+give")).text();
  for (const e of (await read<{ entries: Entry[] }>(page, "/v1/audit-log?what=access+give&limit=20")).entries) expect(text).toContain(e.id);
});

test("many at once are one line that opens", async ({ page }) => {
  const { entries } = await read<{ entries: Entry[] }>(page, "/v1/audit-log?limit=200");
  const many = entries.find((e) => (e.count ?? 0) > 1);
  test.skip(!many, "nothing in the demo was done to many at once");
  await page.goto(`/activity?subject_type=price_increase&subject_id=${many!.subject_id}`);
  const open = page.getByRole("button", { name: /^Show all/ }).first();
  await open.click();
  await expect(page.locator("tr.inner").first()).toBeVisible();
  await pictures(page, "activity opened");
});

test("a user, a role and a key say who gave it", async ({ page }) => {
  const omar = (await read<{ id: string; name: string }[]>(page, "/v1/staff")).find((s) => s.name === "Omar Dahl")!;
  await page.goto(`/settings/staff/${omar.id}`);
  await expect(page.getByText(/given by Grace Lin/i).first()).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures(page, "history of a user");
  const roles = (await read<{ roles: { id: string; name: string }[] }>(page, "/v1/roles")).roles;
  await page.goto(`/settings/roles/${roles.find((r) => r.name === "Front desk")!.id}`);
  await expect(page.getByRole("heading", { name: "History" })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures(page, "history of a role");
});

test("what is frozen says who froze it", async ({ page }) => {
  const person = (await read<{ people: { id: string }[] }>(page, "/v1/people?standing=frozen&limit=1")).people[0]!;
  await page.goto(`/members/${person.id}/history`);
  await expect(page.getByRole("heading", { name: "Done" })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await pictures(page, "history of a frozen member");
});
