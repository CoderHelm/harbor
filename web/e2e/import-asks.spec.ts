import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { base, test } from "./sign-in";

const accessible = async (page: Page, name: string) => expect.soft((await new AxeBuilder({ page }).analyze()).violations.map((v) => `${name}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);

async function look(page: Page, name: string) {
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/${name}-${width}-${colorScheme}.png`, fullPage: true });
      expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} at ${width} scrolls sideways`).toBeLessThanOrEqual(0);
      await accessible(page, `${name} ${width} ${colorScheme}`);
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
}

test("what a key may not decide waits on the page of the import", async ({ page, playwright }) => {
  const now = Date.now(), source = `asks-${now}`, last = `Reed ${now}`;
  const staff = { "x-harbor-request": "1" };
  const made = await page.request.post("/v1/keys", { headers: { ...staff, "idempotency-key": crypto.randomUUID() }, data: { name: `Loads files ${now}`, permissions: ["imports.run", "people.read", "people.write"] } });
  expect(made.ok(), await made.text()).toBe(true);
  const { key: secret } = (await made.json()) as { key: string };
  const key = await playwright.request.newContext({ baseURL: base, extraHTTPHeaders: { "x-api-key": secret } });

  const files = {
    "harbor.json": JSON.stringify({ format: "harbor-import", version: 1, source }),
    "people.csv": `id,first_name,last_name,birth_date\nP1,Ines,${last},1984-03-02\nP2,Milo,${last},2019-08-11\nP3,Tessa,${last},2021-05-04\n`,
    "relationships.csv": "id,from_person_id,to_person_id,kind,rights\nR1,P1,P2,guardian,book_for view\nR2,P1,P3,guardian,book_for view\n",
  };
  const started = await key.post("/v1/imports", { data: { files: Object.entries(files).map(([name, text]) => ({ name, size: text.length })) } });
  expect(started.status(), await started.text()).toBe(201);
  const { id, files: places } = (await started.json()) as { id: string; files: { url: string }[] };
  for (const [n, text] of Object.values(files).entries()) expect((await key.put(places[n]!.url, { data: Buffer.from(text) })).ok()).toBe(true);
  const state = async () => ((await (await key.get(`/v1/imports/${id}`)).json()) as { state: string }).state;
  await key.post(`/v1/imports/${id}/check`);
  await expect.poll(state).toBe("ready");
  await key.post(`/v1/imports/${id}/load`, { data: {} });
  await expect.poll(state).toBe("done");

  await page.goto("/move");
  await expect(page.getByRole("row").filter({ has: page.locator(`a[href="/move/${id}"]`) }).getByText("2 to allow")).toBeVisible();
  await page.goto(`/move/${id}`);
  await expect(page.getByRole("heading", { name: "2 rows for a person to allow" })).toBeVisible();
  const milo = page.getByLabel(`Ines ${last} can book for and see the details of Milo ${last}.`);
  await expect(milo).not.toBeChecked();
  const row = page.getByRole("row").filter({ has: milo });
  await expect(row.getByRole("link", { name: `Ines ${last}` })).toHaveAttribute("href", /^\/members\//);
  await expect(row.getByText("born 11 August 2019, new with this import")).toBeVisible();
  await expect(page.getByRole("button", { name: "Allow" })).toBeDisabled();
  await look(page, "import-to-allow");
  const tessa = page.getByLabel(`Ines ${last} can book for and see the details of Tessa ${last}.`);
  await tessa.check();
  await page.getByRole("button", { name: "Allow 1" }).click();
  await expect(page.getByRole("heading", { name: "1 row for a person to allow" })).toBeVisible();
  await milo.check();
  await page.getByRole("button", { name: "Leave out 1" }).click();
  await expect(page.getByRole("heading", { name: /for a person to allow/ })).toHaveCount(0);
  await key.dispose();
});
