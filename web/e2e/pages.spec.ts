import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { test } from "./sign-in";

test.describe.configure({ mode: "parallel" });

type Row = { id: string };
type Get = (path: string) => Promise<unknown>;
const record = (kind: string, page: string, view = "") => async (get: Get) => `${page}/${kind}/${((await get(`/v1/content?kind=${kind}&limit=1`)) as { items: Row[] }).items[0]!.id}${view}`;
const places: Record<string, string | ((get: Get) => Promise<string>)> = {
  today: "/", members: "/members", "move data": "/move", activity: "/activity", "activity with long addresses": "/activity", updates: "/updates", developers: "/developers", "a new website": "/developers/new", "a wrong address": "/nowhere",
  "a member who owes": async (get) => `/members/${((await get("/v1/people?standing=owes&limit=1")) as { people: Row[] }).people[0]!.id}`,
  "a frozen member": async (get) => `/members/${((await get("/v1/people?standing=frozen&limit=1")) as { people: Row[] }).people[0]!.id}`,
  "the history of a member": async (get) => `/members/${((await get("/v1/people?limit=1")) as { people: Row[] }).people[0]!.id}/history`,
  plans: "/plans", prices: "/prices", "price rules": "/prices/offer", rules: "/rules", website: "/website", images: "/images",
  "waiting for review": "/changes", "a review with a code in its name": "/changes", releases: "/changes/releases", calendar: "/changes/calendar",
  "a release": async (get) => `/changes/releases/${((await get("/v1/content/releases")) as Row[])[0]!.id}`,
  "a plan": record("plan", "/plans"), "a price rule": record("offer", "/prices"), "a freeze rule": record("freeze_policy", "/rules"),
  "a page": record("page", "/website"), "a club": record("club_details", "/website"), "the versions of a plan": record("plan", "/plans", "/history"), "a change to look at": async (get) => `/rules/freeze_policy/${((await get("/v1/content?kind=freeze_policy")) as { items: (Row & { live: boolean; draft?: string })[] }).items.find((r) => r.live && r.draft)!.id}/changes`, "a rule without a change": async (get) => `/rules/freeze_policy/${((await get("/v1/content?kind=freeze_policy")) as { items: (Row & { live: boolean; draft?: string })[] }).items.find((r) => !r.draft)!.id}/changes`,
  "signing in": "/sign-in", "signing in with a company account": "/sign-in",
  clubs: "/settings/clubs", "adding a club": "/settings/clubs/new", users: "/settings/staff", "inviting someone": "/settings/staff/invite", roles: "/settings/roles", "adding a role": "/settings/roles/new", "sign-in": "/settings/sign-in",
  "connecting microsoft": "/settings/sign-in/new/microsoft", "api keys": "/settings/keys", "adding a key": "/settings/keys/new", "your account": "/account",
  "a website that is let in": async (get) => `/developers/${((await get("/v1/apps")) as Row[])[0]!.id}`,
  "a user": async (get) => `/settings/staff/${((await get("/v1/staff")) as Row[])[1]!.id}`,
  "a role": async (get) => `/settings/roles/${((await get("/v1/roles")) as { roles: Row[] }).roles[2]!.id}`,
  "what someone can do": async (get) => `/settings/roles/check?person=${((await get("/v1/staff")) as Row[])[1]!.id}`,
  "an import": async (get) => `/move/${((await get("/v1/imports")) as Row[]).at(-1)!.id}`,
};

/** What opens on top of a page. */
const opened: Record<string, [on: string, open: (page: Page) => Promise<void>]> = {
  "a new price rule": ["/prices/offer", (page) => page.getByRole("button", { name: "New price rule or offer" }).click()],
  "about an image": ["/images", async (page) => {
    await page.getByRole("button", { name: "A row of blue tennis courts with white benches" }).click();
    await expect(page.getByRole("complementary", { name: "Image" })).toBeVisible();
  }],
  "adding a member": ["/members", (page) => page.getByRole("button", { name: "Add a member" }).click()],
  "choosing a club": ["/members", async (page) => {
    await page.getByRole("button", { name: /^Club: / }).click();
    await expect(page.getByRole("listbox", { name: "Club" })).toBeVisible();
  }],
  searching: ["/members", async (page) => {
    await page.getByRole("button", { name: "Search", exact: true }).click();
    await page.keyboard.type("Almeida");
    await expect(page.getByRole("listbox", { name: "Results" }).getByRole("option").first()).toContainText("Almeida");
  }],
};

/** One letter longer each, so that a line that ends anywhere ends inside a word of one of them. */
const refused = ["omar", "grace", "nadine"].map((name, n) => {
  const email = `${name}@reservations.tidewater.example.com`;
  return { id: `0000000${n}-0000-7000-8000-000000000000`, occurred_at: `2030-03-0${n + 1}T15:04:00Z`, action: "sign_in.refused", actor: { name: email }, subject_type: "session", subject_id: "00000000-0000-7000-8000-000000000009", after: { email, why: "this account is turned off" } };
});

/** Codes are pasted into names, from a till or an old system. */
const coded = [{ id: "00000000-0000-7000-8000-000000000031", kind: "offer", title: "Rowers 4006381333931", summary: ["10 %", "Every club"], draft: {
  version: 1, values: {}, retires: false, status: "asked", problems: [], changes: [{ field: "name", label: "Name", after: "Rowers 4006381333931", long: false }], writers: [],
  asked: { by: { kind: "staff", name: "Kofi Mensah" }, at: "2030-03-01T15:04:00Z", note: "The code is the one on the voucher, so the desk can scan it." }, outdated: false, updated_at: "2030-03-01T15:04:00Z" } }];

/** What the server would say, for pictures of a Harbor that is set up in another way. */
const said: Record<string, [path: string, answer: object]> = {
  "signing in with a company account": ["**/v1/session/options", { links: false, ways: [{ id: "microsoft", kind: "microsoft", name: "Microsoft" }, { id: "password", kind: "password", name: "Email and password" }] }],
  "a review with a code in its name": ["**/v1/content/reviews", coded],
  "activity with long addresses": ["**/v1/audit-log*", { entries: refused, next: null }],
};

/** Words that are split over two lines. */
const broken = () => {
  const seen = new Set<string>();
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT), range = document.createRange();
  const hidden = (e: Element | null) => { for (let x = e; x; x = x.parentElement) if (getComputedStyle(x).clipPath !== "none") return true; return false; };
  for (let node = walk.nextNode(); node; node = walk.nextNode()) {
    for (const { 0: word, index } of node.textContent!.matchAll(/[\p{L}\p{N}:]+/gu)) {
      range.setStart(node, index); range.setEnd(node, index + word.length);
      const lines = new Set([...range.getClientRects()].filter((r) => r.width > 0).map((r) => Math.round(r.top)));
      if (lines.size > 1 && !hidden(node.parentElement)) seen.add(word);
    }
  }
  return [...seen];
};

for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, place] of [...Object.entries(places), ...Object.entries(opened).map(([name, [on]]) => [name, on] as const)]) {
    test(`${name} works for everyone on any screen, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      const path = typeof place === "string" ? place : await place(async (p) => (await page.request.get(p)).json());
      const answer = said[name];
      if (answer) await page.route(answer[0], (route) => route.fulfill({ json: answer[1] }));
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      await expect(page.locator(".loading")).toHaveCount(0);
      await opened[name]?.[1](page);
      // What opens beside a list leaves the list where it was, which can be further down.
      await page.evaluate(() => window.scrollTo(0, 0));
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        // The open page and the open view are in sight, also where their line scrolls.
        for (const open of await page.locator(":is(.pages nav, .views) [aria-current]").all()) await expect.soft(open).toBeInViewport({ ratio: 1 });
        await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}-${colorScheme}.png`, fullPage: true });
        // Soft, so every width is looked at. The test still fails.
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
        expect.soft(await page.evaluate(broken), `broken words at ${width}`).toEqual([]);
        if (width === 1024) continue;
        const { violations } = await new AxeBuilder({ page }).analyze();
        expect.soft(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
      }
    });
  }
}

test("the pages of settings keep to one line when the clubs come late", async ({ page }) => {
  await page.route("**/v1/clubs", async (route) => { await page.evaluate(() => document.fonts.ready); await new Promise((done) => setTimeout(done, 500)); await route.continue(); });
  for (const width of [821, 840, 860, 880, 900, 920]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/settings/roles");
    await expect(page.locator(".pages").getByRole("button", { name: /^Club: / })).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), { message: `sideways scroll at ${width}` }).toBeLessThanOrEqual(0);
  }
});

test("the club stays in the row when another one is chosen and the window changes", async ({ page }) => {
  const long = "Tidewater Harbour Swimming and Racquets";
  await page.route("**/v1/clubs", async (route) => {
    const answer = await route.fetch(), clubs = await answer.json() as { name: string }[];
    await route.fulfill({ response: answer, json: clubs.map((c, n) => (n === 0 ? { ...c, name: long } : c)) });
  });
  const row = page.locator(".pages > .wide"), club = row.getByRole("button", { name: /^Club: / });
  const seen = () => row.locator("nav > a").evaluateAll((all) => all.filter((a) => getComputedStyle(a).visibility !== "hidden").map((a) => a.textContent).join(", "));
  // How far the last page in sight, or More, reaches into the room of the club.
  const into = () => row.evaluate((r) => Math.max(...[...r.querySelectorAll("nav > *")].filter((e) => getComputedStyle(e).visibility !== "hidden").map((e) => e.getBoundingClientRect().right)) - r.querySelector(":scope > .club")!.getBoundingClientRect().left);
  const fits = async (when: string) => {
    // Not for a moment, so nothing waits here.
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll ${when}`).toBeLessThanOrEqual(0);
    await expect.poll(into, { message: `the pages reach into the club ${when}` }).toBeLessThanOrEqual(0);
    await expect(club, when).toBeInViewport({ ratio: 1 });
    await expect(row.locator("nav > [aria-current]"), when).toBeInViewport({ ratio: 1 });
  };
  await page.setViewportSize({ width: 1024, height: 900 });
  await page.goto("/settings/roles");
  await expect(club).toHaveText("All clubs");
  await fits("with all clubs");
  const all = await seen();
  await club.click();
  await page.getByRole("option", { name: long }).click();
  await expect(club).toHaveText(long);
  await fits("with a long name");
  const few = await seen();
  for (const width of [1440, 1024, 1440, 821, 1024]) {
    await page.setViewportSize({ width, height: 900 });
    await fits(`at ${width}`);
    // The narrowest has no room for every page beside a long name, however few the area has.
    if (width === 821) expect((await seen()).length).toBeLessThan(all.length);
  }
  await expect.poll(seen).toBe(few);
  await club.click();
  await page.getByRole("option", { name: "All clubs" }).click();
  await expect.poll(seen).toBe(all);
  await fits("with all clubs again");
});
