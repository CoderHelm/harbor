import { expect, type Page } from "@playwright/test";
import { problems } from "./readable";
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
  plans: "/plans", prices: "/prices", discounts: "/discounts", "club hours": "/settings/club-hours", "tax codes": "/settings/tax-codes", "automatic messages": "/settings/messages", rules: "/rules", paperwork: "/paperwork", images: "/images",
  "waiting for review": "/changes", "a review with a code in its name": "/changes", releases: "/changes/releases", calendar: "/changes/calendar",
  "a release": async (get) => `/changes/releases/${((await get("/v1/content/releases")) as Row[])[0]!.id}`,
  "a plan": record("plan", "/plans"), "a discount": record("offer", "/discounts"), "a freeze rule": record("freeze_policy", "/rules"), "a document": record("document", "/paperwork"), "a form": record("form", "/paperwork"),
  "a message": record("message", "/settings/messages"), "a club": record("club_details", "/settings/club-hours"), "the versions of a plan": record("plan", "/plans", "/history"), "a change to look at": record("freeze_policy", "/rules", "/changes"),
  "signing in": "/sign-in", "signing in with a company account": "/sign-in",
  clubs: "/settings/clubs", "adding a club": "/settings/clubs/new", users: "/settings/staff", "inviting someone": "/settings/staff/invite", roles: "/settings/roles", "adding a role": "/settings/roles/new", "sign-in": "/settings/sign-in",
  "connecting microsoft": "/settings/sign-in/new/microsoft", "api keys": "/settings/keys", "adding a key": "/settings/keys/new", "your account": "/account",
  "a website that is let in": async (get) => `/developers/${((await get("/v1/apps")) as Row[])[0]!.id}`,
  "a user": async (get) => `/settings/staff/${((await get("/v1/staff")) as Row[])[1]!.id}`,
  "a role": async (get) => `/settings/roles/${((await get("/v1/roles")) as { roles: Row[] }).roles[2]!.id}`,
  "what someone can do": async (get) => `/settings/roles/check?person=${((await get("/v1/staff")) as Row[])[1]!.id}`,
  "how members sign in": "/settings/member-sign-in", "an account members have": "/settings/member-sign-in/new", "an account that needs a fix": "/settings/member-sign-in/00000000-0000-7000-8000-000000000011", "changed emails": "/changed-emails",
  "an import": async (get) => `/move/${((await get("/v1/imports")) as Row[]).at(-1)!.id}`,
};

test("the page fits when the clubs come late", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 900 });
  await page.route("**/v1/clubs", async (route) => { await new Promise((r) => setTimeout(r, 1500)); await route.continue(); });
  await page.goto("/activity");
  await expect(page.getByRole("button", { name: /^Shown: / })).toBeVisible();
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
});

/** What opens on top of a page. */
const opened: Record<string, [on: string, open: (page: Page) => Promise<void>]> = {
  "a new discount": ["/discounts", (page) => page.getByRole("button", { name: "New discount" }).click()],
  "about an image": ["/images", async (page) => {
    await page.getByRole("button", { name: "A row of blue tennis courts with white benches" }).click();
    await expect(page.getByRole("complementary", { name: "Image" })).toBeVisible();
  }],
  "adding a member": ["/members", (page) => page.getByRole("button", { name: "Add a member" }).click()],
  "settling an email somebody objected to": ["/changed-emails", async (page) => {
    await page.getByRole("button", { name: "Settle Lena Ortiz" }).click();
    await expect(page.getByRole("dialog").getByLabel("I checked with them in person. The new email is theirs.")).not.toBeChecked();
  }],
  "apps with members signed in": ["/developers", (page) => expect(page.getByText("3 not tied to a device")).toBeVisible()],
  "choosing a club": ["/members", async (page) => {
    await page.getByRole("button", { name: /^Shown: / }).click();
    await expect(page.getByRole("option", { name: /^All \d+ clubs$/ })).toBeVisible();
  }],
  searching: ["/members", async (page) => {
    await page.getByRole("button", { name: "Search members and pages" }).click();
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

const ways = { on: true, sends_codes: true, address: "https://harbor.tidewater.example.com", passkeys: true, password: "off", old_password: false, version: 2 };
const accounts = ["on", "problem"].map((state, n) => ({
  id: `00000000-0000-7000-8000-00000000001${n}`, name: n ? "Example Workplace" : "Example Mail", issuer: `https://accounts-${n}.example.com`, client_id: "tidewater-harbor", state,
  problem: n ? "Example Workplace does not know this client ID." : null, return_address: `${ways.address}/v1/oauth/back`, people: n ? 0 : 214,
}));
const emails = [true, false, false].map((objected, n) => ({
  id: `00000000-0000-7000-8000-00000000002${n}`, person_id: `00000000-0000-7000-8000-00000000003${n}`, name: ["Lena Ortiz", "Theo Marsh", "Ona Field"][n], email: `${["lena", "theo", "ona"][n]}.new@example.com`, before: [`${["lena", "theo", "ona"][n]}@example.com`],
  made_at: "2030-03-02T15:04:00Z", told_at: n === 2 ? null : "2030-03-02T15:05:00Z", not_sent: n === 2, proved_at: null, objected_at: objected ? "2030-03-02T16:10:00Z" : null, still_there: true, changes: n === 1 ? 2 : 1,
}));

/** What the server would say, for pictures of a Harbor that is set up in another way. */
const said: Record<string, Record<string, object>> = {
  "signing in with a company account": { "**/v1/session/options": { links: false, not_answering: [], ways: [{ id: "microsoft", kind: "microsoft", name: "Microsoft" }, { id: "password", kind: "password", name: "Email and password" }] } },
  "a review with a code in its name": { "**/v1/content/reviews": coded },
  "activity with long addresses": { "**/v1/audit-log*": { entries: refused, next: null } },
  "how members sign in": { "**/v1/member-sign-in": ways, "**/v1/member-sign-in/providers": accounts },
  "an account members have": { "**/v1/member-sign-in": ways, "**/v1/member-sign-in/providers": accounts },
  "an account that needs a fix": { "**/v1/member-sign-in": ways, "**/v1/member-sign-in/providers": accounts },
  "changed emails": { "**/v1/email-changes": emails },
  "settling an email somebody objected to": { "**/v1/email-changes": emails },
  "apps with members signed in": { "**/v1/apps": ["website", "phone app"].map((name, n) => ({
    id: `00000000-0000-7000-8000-00000000004${n}`, name: `Tidewater ${name}`, key: `hbp_0000000000000000example${n}`, origins: n ? [] : ["https://www.tidewater.example.com"], redirects: [], scopes: ["profile"], clubs: null, may_join: false, version: 1, created_at: "2030-01-02T15:00:00Z", signed_in: n ? 48 : 214, not_tied: n ? 3 : 0,
  })) },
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
      for (const [path, json] of Object.entries(said[name] ?? {})) await page.route(path, (route) => route.fulfill({ json }));
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      await expect(page.locator(".loading")).toHaveCount(0);
      await opened[name]?.[1](page);
      // What opens beside a list leaves the list where it was, which can be further down.
      await page.evaluate(() => window.scrollTo(0, 0));
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        // The open page and the open view are in sight, also where their line scrolls.
        await expect.soft(async () => {
          for (const open of await page.locator(":is(.side, .views) [aria-current]").filter({ visible: true }).all()) await expect(open).toBeInViewport({ ratio: 1, timeout: 500 });
        }).toPass({ timeout: 5000 });
        await page.screenshot({ path: `shots/${name.replaceAll(" ", "-")}-${width}-${colorScheme}.png`, fullPage: true });
        // Soft, so every width is looked at. The test still fails.
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
        expect.soft(await page.evaluate(broken), `broken words at ${width}`).toEqual([]);
        if (width === 1024) continue;
        expect.soft((await problems(page)).map((v) => `${width}: ${v}`)).toEqual([]);
      }
    });
  }
}
