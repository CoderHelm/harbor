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
    "contacts.csv": `id,person_id,kind,value,is_primary\nC1,P1,email,ines.${now}@example.com,true\n`,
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
  await expect(row.getByText("born Aug 11, 2019, new with this import")).toBeVisible();
  await expect(row.getByText(`Nobody has decided yet that ines.${now}@example.com is theirs`)).toBeVisible();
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

test("an email nobody decided about is confirmed before it gives rights", async ({ page, playwright }) => {
  const now = Date.now(), last = `Hale ${now}`, email = `noor.${now}@example.com`;
  const staff = () => ({ headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() } });
  const made = await page.request.post("/v1/keys", { ...staff(), data: { name: `Adds people ${now}`, permissions: ["people.read", "people.write"] } });
  expect(made.ok(), await made.text()).toBe(true);
  const { key: secret } = (await made.json()) as { key: string };
  const key = await playwright.request.newContext({ baseURL: base, extraHTTPHeaders: { "x-api-key": secret } });
  const add = async (person: object) => {
    const r = await key.post("/v1/people", { headers: { "idempotency-key": crypto.randomUUID() }, data: { last_name: last, ...person } });
    expect(r.ok(), await r.text()).toBe(true);
    return ((await r.json()) as { id: string }).id;
  };
  const noor = await add({ first_name: "Noor", birth_date: "1985-04-01", email }), pia = await add({ first_name: "Pia", birth_date: "2018-02-03" });
  await key.dispose();

  await page.goto(`/members/${pia}/household`);
  await page.getByRole("button", { name: "Add", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Other person").fill(`Noor ${last}`);
  await page.getByRole("option", { name: new RegExp(`Noor ${last}`) }).click();
  await dialog.getByRole("button", { name: "Add" }).click();
  const tick = dialog.getByLabel(`${email} is the email of Noor ${last}`);
  await expect(tick).not.toBeChecked();
  await look(page, "rights-need-the-email");
  await tick.check();
  await dialog.getByRole("button", { name: "Add" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("row", { name: new RegExp(`Noor ${last}`) })).toBeVisible();
  await page.goto(`/members/${noor}`);
  await expect(page.getByText(email)).toBeVisible();
  await expect(page.getByText("Nobody has confirmed that it is theirs")).toHaveCount(0);
});

test("staff look through the emails nobody has confirmed and confirm several", async ({ page, playwright }) => {
  test.slow();
  const now = Date.now(), last = `Tarn ${now}`;
  const staff = () => ({ headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() } });
  const made = await page.request.post("/v1/keys", { ...staff(), data: { name: `Adds families ${now}`, permissions: ["people.read", "people.write", "imports.run"] } });
  const { key: secret } = (await made.json()) as { key: string };
  const key = await playwright.request.newContext({ baseURL: base, extraHTTPHeaders: { "x-api-key": secret } });
  const add = async (person: object) => {
    const r = await key.post("/v1/people", { headers: { "idempotency-key": crypto.randomUUID() }, data: { last_name: last, ...person } });
    expect(r.ok(), await r.text()).toBe(true);
    return ((await r.json()) as { id: string }).id;
  };
  const child = await add({ first_name: "Pia", birth_date: "2018-02-03" });
  const plans = (await (await page.request.get("/v1/plans")).json()) as { id: string; people_covered: number }[];
  const clubs = (await (await page.request.get("/v1/clubs")).json()) as { id: string }[];
  // Each pays for a membership the child is on.
  const parents: Record<string, string> = {};
  for (const first of ["Ines", "Otis"]) {
    const parent = (parents[first] = await add({ first_name: first, birth_date: "1985-04-01", email: `${first.toLowerCase()}.${now}@example.com` }));
    const sold = await page.request.post("/v1/memberships", { ...staff(), data: { plan_id: plans.find((p) => p.people_covered > 1)!.id, club_id: clubs[0]!.id, holder_id: parent, payer_id: parent, covers: [child], reason: "Walked in" } });
    expect(sold.ok(), await sold.text()).toBe(true);
  }

  // Another email of Otis, from the script.
  const brings = async (which: string) => {
    const files = {
      "harbor.json": JSON.stringify({ format: "harbor-import", version: 1, source: "harbor" }),
      "contacts.csv": `id,person_id,kind,value\n${crypto.randomUUID()},${parents.Otis},email,${which}.${now}@example.com\n`,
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
  };

  await page.goto("/developers/new");
  await page.getByRole("link", { name: "Confirm them" }).click();
  await expect(page.getByRole("heading", { name: "Emails and rights" })).toBeVisible();
  const ines = page.getByLabel(`ines.${now}@example.com`), otis = page.getByLabel(`otis.${now}@example.com`);
  await expect(ines).not.toBeChecked();
  await expect(page.getByRole("row").filter({ has: ines }).getByText(`Pays for Pia ${last}.`)).toBeVisible();
  await expect(page.getByRole("button", { name: "Confirm" })).toBeDisabled();
  await look(page, "emails-to-confirm");
  await ines.check();
  await otis.check();
  // Another email behind the open page: nobody has looked at that one, so the tick goes, and what is asked is what was seen.
  await page.getByRole("button", { name: "Confirm 2" }).click();
  const dialog = page.getByRole("dialog"), asked = dialog.getByRole("list", { name: "What you confirm" });
  await expect(asked).toContainText(`ines.${now}@example.com is the email of Ines ${last}.`);
  await brings("second");
  const read = page.waitForResponse((r) => r.url().includes("/v1/emails-to-confirm") && r.request().method() === "GET");
  await page.clock.install();
  await page.clock.fastForward(20_000);
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange", { bubbles: true })));
  await read;
  await expect(asked).not.toContainText("Otis");
  await expect(asked).not.toContainText("second.");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  const both = page.getByLabel(new RegExp(`second.${now}@example.com`));
  await expect(both).not.toBeChecked();
  await expect(page.getByRole("row").filter({ has: both }).getByText("This changed since you ticked it. Look at it again.")).toBeVisible();
  await both.check();
  await page.getByRole("button", { name: "Confirm 2" }).click();
  await dialog.getByRole("button", { name: "This is right" }).click();
  await expect(dialog.getByText("Say how you know, in up to 200 characters.")).toBeVisible();
  await dialog.getByLabel("How do you know?").fill("Compared with the signed forms");
  // One more email that the open page has not read. Only that member is refused, by name and with the reason.
  await brings("third");
  await dialog.getByRole("button", { name: "This is right" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText("1 person confirmed, 1 not.")).toBeVisible();
  const not = page.getByRole("group", { name: "Not confirmed" }), otisNow = not.getByRole("listitem").filter({ hasText: `Otis ${last}` });
  await expect(not.getByRole("heading", { name: "1 person was not confirmed" })).toBeVisible();
  await expect(not.getByRole("listitem")).toHaveCount(1);
  await expect(otisNow).toContainText(`third.${now}@example.com`);
  await expect(ines).toHaveCount(0);
  const all = page.getByLabel(new RegExp(`third.${now}@example.com`));
  await expect(all).not.toBeChecked();
  await look(page, "not-confirmed");

  // Made one with another record behind the open page, so no longer on the list, and still named.
  await all.check();
  await page.getByRole("button", { name: "Confirm 1" }).click();
  await dialog.getByLabel("How do you know?").fill("Compared with the signed forms");
  const una = await add({ first_name: "Una", birth_date: "1985-04-01" });
  const pair = (await (await page.request.get(`/v1/people/${una}/merge/${parents.Otis}`)).json()) as { keep: { version: number }; other: { version: number }; undecided: string[] };
  const { headers } = staff();
  const joined = await page.request.post(`/v1/people/${una}/merge`, { headers: { ...headers, "if-match": `"${pair.keep.version}"` }, data: { other_id: parents.Otis, other_version: pair.other.version, reason: "Same card", emails: pair.undecided } });
  expect(joined.ok(), await joined.text()).toBe(true);
  await dialog.getByRole("button", { name: "This is right" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(otisNow).toContainText("Their record was made one with another. Look at them again.");
  await expect(all).toHaveCount(0);
  await expect(page.getByText("Everything is confirmed")).toHaveCount(0);
  await expect(page.getByText("1 person confirmed.")).toHaveCount(0);
  await key.dispose();
});

test("a right at a club that another system runs ends here only when it was given here", async ({ page }) => {
  const now = Date.now(), last = `Brook ${now}`;
  const staff = () => ({ headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() } });
  const add = async (first_name: string, birth_date: string) => ((await (await page.request.post("/v1/people", { ...staff(), data: { first_name, last_name: last, birth_date } })).json()) as { id: string }).id;
  const child = await add("Pia", "2018-02-03");
  for (const first of ["Ines", "Otis"]) {
    const made = await page.request.post("/v1/relationships", { ...staff(), data: { from_person_id: await add(first, "1985-04-01"), to_person_id: child, kind: "guardian", rights: ["view"] } });
    expect(made.ok(), await made.text()).toBe(true);
  }
  await page.route(`**/v1/people/${child}/family`, async (route) => {
    const answer = await route.fetch(), family = (await answer.json()) as { ties: { name: string; here: string }[] };
    for (const t of family.ties) t.here = t.name.startsWith("Ines") ? "nothing" : "end";
    await route.fulfill({ response: answer, json: family });
  });
  await page.goto(`/members/${child}/household`);
  const ines = page.getByRole("row", { name: new RegExp(`Ines ${last}`) }), otis = page.getByRole("row", { name: new RegExp(`Otis ${last}`) });
  await expect(ines.getByText("Your current system has this right. Change or end it there, and it comes with the next load.")).toBeVisible();
  await expect(ines.getByRole("button")).toHaveCount(0);
  await expect(otis.getByRole("button")).toHaveCount(1);
  await look(page, "rights-at-a-followed-club");
  await otis.getByRole("button", { name: `End what Otis ${last} may do for Pia ${last}` }).click();
  await expect(page.getByRole("dialog").getByText("New rights are given in your current system.")).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "End it now" }).click();
  await expect(otis).toHaveCount(0);
  await expect(ines).toBeVisible();
});

test("what is left on a closed account is moved by a person who looked at it", async ({ page }) => {
  const [account_id, kept_id] = [crypto.randomUUID(), crypto.randomUUID()];
  const done = ((await (await page.request.get("/v1/imports")).json()) as { id: string; state: string }[]).find((i) => i.state === "done");
  expect(done).toBeDefined();
  const left = { account_id, kept_id, payer: "Cal Moss", kept_payer: "Ada Moss", club: "Tidewater North", currency: "USD", owed_minor: -1250 };
  await page.route(`**/v1/imports/${done!.id}`, async (route) => {
    const answer = await route.fetch(), i = (await answer.json()) as { reconcile: object };
    await route.fulfill({ response: answer, json: { ...i, reconcile: { ...i.reconcile, agrees: false, left_over: [left] } } });
  });
  const sent: unknown[] = [];
  await page.route(`**/v1/billing/accounts/${account_id}/move-rest`, async (route) => { sent.push(route.request().postDataJSON()); await route.fulfill({ json: {} }); });
  await page.goto(`/move/${done!.id}`);
  const row = page.getByRole("row", { name: /Ada Moss/ });
  await expect(row.getByText("Asked for $12.50 too much")).toBeVisible();
  await look(page, "left-on-a-closed-account");
  await row.getByRole("button", { name: "Move it: what is left for Ada Moss" }).click();
  await expect(page.getByRole("dialog").getByText("Moving it makes what Ada Moss owes $12.50 less.")).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "Move it" }).click();
  await expect(row.getByText("Moved")).toBeVisible();
  expect(sent).toEqual([{ owed_minor: -1250 }]);
});
