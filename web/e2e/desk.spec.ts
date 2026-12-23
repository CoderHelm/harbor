import AxeBuilder from "@axe-core/playwright";
import { type Browser, type BrowserContext, expect, type Page, test } from "@playwright/test";
import { link, signIn } from "./sign-in";

type Card = { person_id: string; first_name: string; last_name: string; age: number; decision: { allowed: boolean; reason: string } };
let context: BrowserContext;
let page: Page;
let club: string;
let member: Card;
let child: Card;
const trouble: string[] = [];
const get = async <T>(path: string): Promise<T> => (await page.request.get(path)).json();
const field = () => page.getByRole("combobox", { name: "Scan a card or type a name" });
const nameOf = (c: Card) => `${c.first_name} ${c.last_name}`;

async function axe(where = page) {
  const { violations } = await new AxeBuilder({ page: where }).analyze();
  expect(violations.map((v) => `${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
}
const looks = [["light", 1440, 900], ["light", 1024, 768], ["light", 390, 844], ["dark", 1440, 900], ["dark", 390, 844]] as const;
async function openDesk() {
  await page.goto("/desk");
  await expect(field()).toBeFocused();
}
/** Keeps pictures of what is open, in every size and in the dark. */
async function pictures(name: string, of = page, sizes: readonly (readonly ["light" | "dark", number, number])[] = looks) {
  const was = of.viewportSize()!;
  for (const [colorScheme, width, height] of sizes) {
    await of.setViewportSize({ width, height });
    await of.emulateMedia({ colorScheme });
    expect.soft(await of.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${name} moves sideways at ${width}`).toBeLessThanOrEqual(0);
    await of.screenshot({ path: `shots/${name}-${width}-${colorScheme}.png`, fullPage: width === 390 });
  }
  await of.emulateMedia({ colorScheme: "light" });
  await of.setViewportSize(was);
}
/** A scanner is a keyboard that types very fast and ends with Enter. */
async function scan(text: string) {
  await page.keyboard.type(text);
  await page.keyboard.press("Enter");
}

async function start(browser: Browser) {
  context = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
  page = await context.newPage();
  page.on("pageerror", (e) => trouble.push(e.message));
  page.on("console", (m) => { if (m.text().includes("Content Security Policy")) trouble.push(m.text()); });
  await signIn(page);
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
}

test.describe.configure({ timeout: 90_000 });
test.beforeAll(async ({ browser }) => {
  await start(browser);
  club = (await get<{ id: string; name: string }[]>("/v1/clubs")).find((c) => c.name === "Tidewater Foundry")!.id;
  await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
  const seen = new Set<string>();
  for (const e of (await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&limit=100`)).entries) {
    if (!e.person_id || seen.has(e.person_id) || member) continue;
    seen.add(e.person_id);
    const card = await get<Card>(`/v1/desk/people/${e.person_id}?club_id=${club}`);
    if (card.decision.allowed) member = card;
  }
  for (const p of (await get<{ people: { person_id: string }[] }>(`/v1/documents/unsigned?club_id=${club}`)).people) {
    const card = await get<Card>(`/v1/desk/people/${p.person_id}?club_id=${club}`);
    const { relationships } = await get<{ relationships: { rights: string[]; holds: boolean }[] }>(`/v1/people/${p.person_id}`);
    if (card.decision.reason === "unsigned" && relationships.some((r) => !r.holds && r.rights.includes("sign_for"))) { child = card; break; }
  }
  expect(member, "the demo has a member who may come in").toBeTruthy();
});
test.afterAll(async () => { await context.close(); expect(trouble).toEqual([]); });

test("a desk says which club it is in, once", async () => {
  await page.evaluate(() => localStorage.removeItem("harbor-club"));
  await page.goto("/desk");
  await expect(page.getByRole("heading", { name: "Which club is this desk at?" })).toBeVisible();
  await axe();
  await page.getByRole("list").getByRole("button", { name: "Tidewater Foundry" }).click();
  await expect(field()).toBeFocused();
  await expect(page.getByText("Ready to scan")).toBeVisible();
  await pictures("desk-ready");
});

test("a scan shows the person at once, wherever the focus is", async () => {
  await openDesk();
  const { code } = await get<{ code: string }>(`/v1/people/${member.person_id}/entry-code`);
  await page.getByRole("button", { name: "Sell" }).focus();
  await page.keyboard.type(code);
  const before = Date.now();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: nameOf(member) })).toBeVisible();
  const took = Date.now() - before;
  test.info().annotations.push({ type: "scan to name", description: `${took} ms` });
  expect(took).toBeLessThan(1_000);
  await expect(page.getByText("Come in", { exact: true })).toBeVisible();
  await expect(page.getByText(/Checked in at/)).toBeVisible();
  await expect(page.getByRole("complementary", { name: "Latest" }).getByRole("button", { name: nameOf(member), exact: true }).first()).toBeVisible();
  await axe();
  await pictures("desk-come-in");
  // The same person again a moment later is one visit.
  await scan((await get<{ code: string }>(`/v1/people/${member.person_id}/entry-code`)).code);
  await expect(page.getByText(/Already checked in at/)).toBeVisible();
});

test("the desk keeps the clock and the day of its club, wherever the device is", async ({ browser }) => {
  const away = await browser.newContext({ storageState: await context.storageState(), timezoneId: "Pacific/Auckland", viewport: { width: 1440, height: 900 } });
  const desk = await away.newPage();
  await desk.goto("/desk");
  const zone = (await get<{ id: string; time_zone: string }[]>("/v1/clubs")).find((c) => c.id === club)!.time_zone;
  const inside = async (how: Intl.DateTimeFormatOptions, at?: string) => desk.evaluate(([options, moment]) => new Intl.DateTimeFormat(undefined, options).format(moment ? new Date(moment) : new Date()), [{ ...how, timeZone: zone }, at] as const);
  const latest = desk.getByRole("complementary", { name: "Latest" });
  await expect(latest.locator("time").first()).toBeVisible();
  const [first] = (await get<{ entries: { happened_at: string }[] }>(`/v1/desk/entries?club_id=${club}&limit=1`)).entries;
  await expect(latest.locator("time").first()).toHaveText(await inside({ timeStyle: "short" }, first!.happened_at));
  // Somebody just came in, so the list opens with today and says no day above it.
  expect(await inside({ dateStyle: "short" }, first!.happened_at)).toBe(await inside({ dateStyle: "short" }));
  await expect(latest.getByRole("listitem").first().locator("time")).toHaveCount(1);
  await expect(latest.getByText(/^[1-9]\d* in today$/)).toBeVisible();
  await away.close();
});

test("a visit written by mistake is taken back", async () => {
  await openDesk();
  await page.getByRole("button", { name: `Undo ${nameOf(member)}` }).first().click();
  await expect(page.getByText("Undone").first()).toBeVisible();
});

test("somebody without a card is found by name and let in with the keyboard alone", async () => {
  expect(child, "the demo has a child without a waiver").toBeTruthy();
  await openDesk();
  await page.keyboard.type(nameOf(child));
  // Two people may have the same name, and the age tells them apart.
  const found = page.getByRole("option", { name: new RegExp(`${nameOf(child)}.*${child.age} years old`) });
  await expect(found).toBeVisible();
  for (let n = 0; n < 8 && (await found.getAttribute("aria-selected")) !== "true"; n++) await page.keyboard.press("ArrowDown");
  await pictures("desk-found");
  await page.keyboard.press("Enter");
  await expect(page.locator(".desk-word", { hasText: "Ask first" })).toBeVisible();
  // Signing is what puts it right, so that is the one black button, and the paper is named once.
  const now = page.getByRole("article", { name: nameOf(child) });
  await expect(now.locator(".button.main")).toHaveText(["Sign here"]);
  await expect(now.getByRole("button", { name: "Send by email" })).toBeVisible();
  await expect(now.getByText(/is not signed\./)).toHaveCount(1);
  await axe();
  await pictures("desk-ask-first");
  await page.getByRole("button", { name: "Let in anyway" }).press("Enter");
  await page.keyboard.type("A parent is parking the car");
  await pictures("desk-let-in");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(page.getByText("Let in", { exact: true })).toBeVisible();
  await expect(page.getByRole("complementary", { name: "Latest" })).toContainText("A parent is parking the car");
  // Coming in changes nothing about the paper, so it is still there to do.
  await expect(page.getByRole("region", { name: "To do" }).getByRole("button", { name: "Sign here" })).toBeVisible();
});

test("the one black button is what puts it right, and there is none when nothing here does", async () => {
  const id = member.person_id, card = await get<Card & { todos: unknown[]; payers: { person_id: string; name: string }[] }>(`/v1/desk/people/${id}?club_id=${club}`);
  const owes = { code: "owes", text: "Owes 129.00 USD.", about_id: id, amount_minor: 12_900, currency: "USD" }, unsigned = { code: "sign", text: "Pool rules is not signed.", about_id: id };
  const cases = [
    ["desk-owes", "owes", "A bill has not been paid. 129.00 USD is owed.", [owes, unsigned], ["Take payment"], /\$129\.00/],
    ["desk-hours", "outside_hours", "Off peak starts at 14:00 today.", [], [], /Off peak/],
    ["desk-paused", "frozen", "The membership is frozen.", [], [], /is frozen/],
    ["desk-blocked", "blocked", "Blocked from coming in. Unpaid damage.", [], [], /Unpaid damage/],
    ["desk-no-plan", "no_membership", "No membership.", [], ["Sell a membership"], /^No membership\.$/],
  ] as const;
  for (const [name, reason, words, todos, black, once] of cases) {
    await page.route(`**/v1/desk/people/${id}*`, (route) => route.fulfill({ json: { ...card, todos, payers: [{ ...card.payers[0], person_id: id, name: nameOf(member), owes_minor: reason === "owes" ? 12_900 : 0 }], decision: { ...card.decision, allowed: false, reason, words } } }));
    await openDesk();
    await page.keyboard.type(nameOf(member));
    await page.getByRole("option", { name: nameOf(member) }).first().click();
    const now = page.getByRole("article", { name: nameOf(member) });
    await expect(now.getByRole("button", { name: "Turn away" })).toBeVisible();
    await expect(now.locator(".button.main")).toHaveText([...black]);
    await expect(now.getByText(once)).toHaveCount(1);
    await expect(now.getByRole("button", { name: "Let in anyway" })).toHaveCount(reason === "blocked" ? 0 : 1);
    await axe();
    await pictures(name);
    await page.unroute(`**/v1/desk/people/${id}*`);
  }
});

test("a card nobody has is said, and stays in the field", async () => {
  await openDesk();
  await scan("9990001112223");
  await expect(page.getByText("Nothing matches that code.")).toBeVisible();
  await expect(field()).toHaveValue("9990001112223");
  await page.keyboard.press("Escape");
});

test("a guest is added and checked in", async () => {
  await openDesk();
  await page.getByRole("button", { name: "Add a guest" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name", { exact: true }).fill("Wren Osei");
  await dialog.getByLabel("Reason for an extra guest").fill("Looking around");
  await axe();
  await pictures("desk-guest");
  await dialog.getByRole("button", { name: "Add guest" }).click();
  await expect(page.getByRole("heading", { name: "Wren Osei" })).toBeVisible();
  await page.getByRole("button", { name: "Check in" }).click();
  await expect(page.getByText(/Checked in at/)).toBeVisible();
});

test("scanned items are sold for cash, and one comes back", async () => {
  await openDesk();
  await scan("0850001000061");
  await scan("0850001000061");
  const slip = page.getByRole("region", { name: "This sale" });
  await expect(slip.getByText("Swim goggles")).toBeVisible();
  await expect(slip.getByText("$52.26", { exact: true })).toBeVisible();
  await slip.getByRole("radio", { name: "Cash" }).check();
  await slip.getByLabel(/Cash received/).fill("60");
  await expect(slip.getByText("$7.74")).toBeVisible();
  await axe();
  await pictures("desk-sell");
  await slip.getByRole("button", { name: "Take $52.26" }).click();
  await expect(slip.getByRole("heading", { name: "Change $7.74" })).toBeVisible();
  await pictures("desk-change");

  await page.goto("/sales");
  await page.getByRole("table", { name: "Sales" }).getByRole("button").first().click();
  await page.getByRole("button", { name: "Return items" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("How many of Swim goggles").selectOption("1");
  await dialog.getByLabel("Reason").fill("Too small");
  await pictures("sale-return");
  await dialog.getByRole("button", { name: "Give back $26.13" }).click();
  await expect(page.getByText("$26.13 given back.")).toBeVisible();
  // The list and the panel say the same sum, and the return leads to its sale.
  const row = page.getByRole("table", { name: "Sales" }).getByRole("row").filter({ hasText: "Return" }).first();
  await expect(row).toContainText("$26.13Given back");
  await row.getByRole("button").click();
  await expect(page.getByRole("complementary").getByText("Given back", { exact: true })).toBeVisible();
  await pictures("sale-returned");
  await page.getByRole("button", { name: /^Receipt \d+$/ }).click();
  await expect(page.getByRole("heading", { name: /^Sale \d+$/ })).toBeVisible();
  await axe();
});

test("a drawer that does not add up asks what happened", async () => {
  await page.goto("/sales?show=drawers");
  await page.getByRole("button", { name: "Count and close" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Total cash in the drawer").fill("1");
  await expect(dialog.getByText("Short", { exact: true })).toBeVisible();
  await pictures("drawer-count");
  await dialog.getByRole("button", { name: "Close drawer" }).click();
  await expect(dialog.getByRole("button", { name: "Close drawer" })).toBeVisible();
  await dialog.getByLabel("What happened").fill("Banked at noon");
  await dialog.getByRole("button", { name: "Close drawer" }).click();
  await expect(page.getByRole("table", { name: "Counted drawers" })).toContainText("short");
});

test("a parent signs for a child on a phone, with nobody to help", async ({ browser }) => {
  expect(child, "the demo has a child without a waiver").toBeTruthy();
  const made = await page.request.post(`/v1/people/${child.person_id}/sign-links`, { headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID() }, data: { address: new URL(page.url()).origin, club_id: club } });
  expect(made.status(), await made.text()).toBe(201);
  const { url } = (await made.json()) as { url: string };
  const mobile = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, reducedMotion: "reduce" });
  const phone = await mobile.newPage();
  await phone.goto(url);
  await expect(phone.getByRole("heading", { level: 1 })).toBeVisible();
  expect(phone.url()).not.toContain("#");
  await axe(phone);
  const onPhone = [["light", 390, 844], ["dark", 390, 844], ["light", 1024, 768]] as const;
  await pictures("sign-first", phone, onPhone);
  await phone.getByRole("button", { name: "Sign on paper instead" }).click();
  await expect(phone.getByRole("heading", { name: "Sign on paper" })).toBeVisible();
  await phone.getByRole("button", { name: "Sign here instead" }).click();
  await phone.getByRole("button", { name: "Agree and continue" }).click();
  await expect(phone.getByLabel("Your full name")).toBeVisible();
  await axe(phone);
  await pictures("sign", phone, onPhone);
  const first = (await phone.getByRole("button", { name: /^Sign for / }).textContent())!.replace("Sign for ", "");
  const sign = phone.getByRole("button", { name: `Sign for ${first}` });
  // Left empty, it says all that is missing at once and signs nothing.
  await sign.click();
  await expect(phone.locator(".wrong")).toHaveCount(5);
  await axe(phone);
  await pictures("sign-wrong", phone, onPhone);
  await phone.getByRole("radio", { name: "Several lengths" }).check();
  await phone.getByRole("radio", { name: "Yes" }).check();
  await phone.getByLabel("Your full name").fill("Robin Tidewell");
  await phone.getByRole("button", { name: "Draw your signature too" }).click();
  const box = (await phone.getByRole("img", { name: "Draw your signature here" }).boundingBox())!;
  await phone.mouse.move(box.x + 30, box.y + 90);
  await phone.mouse.down();
  await phone.mouse.move(box.x + 120, box.y + 40, { steps: 6 });
  await phone.mouse.move(box.x + 220, box.y + 110, { steps: 6 });
  await phone.mouse.up();
  await phone.getByRole("checkbox", { name: `I am ${first}'s parent or guardian` }).check();
  await phone.getByRole("checkbox", { name: "I have read this and I agree" }).check();
  // What was put right is not called wrong any more.
  await expect(phone.locator(".wrong")).toHaveCount(0);
  await pictures("sign-filled", phone, onPhone);
  await axe(phone);
  await sign.click();
  await expect(sign).toBeHidden();
  // The same link asks for the other children too, one after the other.
  const done = phone.getByRole("heading", { name: "Signed. Thank you." }), next = phone.getByRole("button", { name: /^Sign for / });
  while (await done.or(next).first().waitFor().then(() => next.isVisible())) {
    const name = (await next.textContent())!.replace("Sign for ", ""), other = phone.getByRole("button", { name: `Sign for ${name}` });
    await expect(phone.getByLabel("Your full name")).toHaveValue("");
    await phone.getByRole("radio", { name: "Several lengths" }).check();
    await phone.getByRole("radio", { name: "Yes" }).check();
    await phone.getByLabel("Your full name").fill("Robin Tidewell");
    await phone.getByRole("checkbox", { name: `I am ${name}'s parent or guardian` }).check();
    await phone.getByRole("checkbox", { name: "I have read this and I agree" }).check();
    await other.click();
    await expect(other).toBeHidden();
  }
  await expect(done).toBeVisible();
  await pictures("signed", phone, onPhone);
  const [file] = await Promise.all([phone.waitForEvent("download"), phone.getByRole("button", { name: "Save a copy" }).first().click()]);
  expect(file.suggestedFilename()).toMatch(/\.pdf$/);
  await axe(phone);
  await mobile.close();
  await page.goto(`/members/${child.person_id}/documents`);
  await expect(page.getByRole("table", { name: "Documents" })).toContainText("Robin Tidewell");
});

/** Ada, who may do everything too, and a link that signs them in. Whoever hands out a role has just signed in. */
async function colleague(browser: Browser) {
  const email = "ada.brandt@example.com", way = link(email, "Ada Brandt"), fresh = await browser.newContext(), boss = await fresh.newPage();
  await signIn(boss);
  const all = async <T>(path: string): Promise<T> => (await boss.request.get(path)).json();
  const ada = (await all<{ id: string; email: string; version: number }[]>("/v1/staff")).find((s) => s.email === email)!;
  const role = (await all<{ roles: { id: string; name: string }[] }>("/v1/roles")).roles.find((r) => r.name === "Administrator")!;
  const given = await boss.request.patch(`/v1/staff/${ada.id}`, { headers: { "x-harbor-request": "1", "Idempotency-Key": crypto.randomUUID(), "If-Match": `"${ada.version}"` }, data: { roles: [{ role_id: role.id }] } });
  expect(given.ok(), await given.text()).toBe(true);
  await fresh.close();
  return way;
}

test("a paper says who signed it, stops counting when somebody says so, and a hold keeps it", async ({ browser }) => {
  await colleague(browser);
  await page.goto(`/members/${child.person_id}/documents`);
  await page.getByRole("button", { name: /^Open / }).first().click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("Robin Tidewell")).toBeVisible();
  await expect(dialog.getByText("Fingerprint")).toBeVisible();
  await axe();
  await pictures("paper");
  await dialog.getByRole("button", { name: "Mark as not valid" }).click();
  await dialog.getByRole("button", { name: "Mark as not valid" }).click();
  await expect(dialog.locator(".wrong")).toBeVisible();
  await dialog.getByLabel("Why").fill("The other parent does not agree");
  await dialog.getByRole("button", { name: "Mark as not valid" }).click();
  await expect(page.getByText("The last signature is no longer valid")).toBeVisible();
  await page.getByRole("button", { name: "Hold", exact: true }).click();
  await dialog.getByLabel("Why").fill("Claim about a fall in the pool");
  await dialog.getByRole("button", { name: "Hold", exact: true }).click();
  await expect(page.getByText("Records are on hold", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await dialog.getByLabel("Who asked for it, and when").fill("Asked at the desk");
  await dialog.getByRole("button", { name: "Request deletion" }).click();
  await expect(dialog.getByRole("heading", { name: "Nothing can be deleted yet" })).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(page.getByText("You asked, so another person has to approve")).toBeVisible();
  await expect(page.getByRole("button", { name: "Approve", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Withdraw" })).toBeVisible();
  await axe();
  await pictures("member-papers");
  const [zip] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Prepare" }).click().then(() => page.getByRole("link", { name: "Download", exact: true }).click({ timeout: 30_000 }))]);
  expect(zip.suggestedFilename()).toMatch(/\.zip$/);
});

test("a club chooses how its papers are signed and how long they are kept", async () => {
  await page.goto("/documents/rules");
  await page.getByRole("heading", { name: /^Signing at/ }).locator("xpath=ancestor::section").getByRole("button", { name: "Change" }).click();
  const dialog = page.getByRole("dialog");
  await axe();
  await pictures("signing-rules");
  await dialog.getByRole("checkbox", { name: /Guardians can sign only after/ }).check();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Only after staff record proof")).toBeVisible();
  await expect(page.getByText("Waivers", { exact: true })).toBeVisible();
});

test("a new text says who has to sign again before it is published", async () => {
  await page.goto("/documents/texts");
  await page.getByRole("link", { name: "Waiver for juniors" }).click();
  await page.getByLabel("Title").fill("Waiver for juniors and their parents");
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByText("Draft saved.")).toBeVisible();
  await pictures("editor");
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText("Version 2 is in use.")).toBeVisible();
  await axe();
});

const inDays = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);

test("a text begins on a day, is called off before it, and an earlier one is taken up again", async () => {
  const body = page.getByLabel("Text", { exact: true }), was = await body.inputValue();
  await body.fill(`${was}\n\n# In the pool\n\nJuniors swim **only with an adult** beside them.`);
  const reads = page.getByRole("region", { name: "Preview" });
  await expect(reads.getByRole("strong").filter({ hasText: "only with an adult" })).toBeVisible();
  await expect(reads.getByRole("heading", { name: "In the pool" })).toBeVisible();
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByRole("button", { name: "Publish", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  const dialog = page.getByRole("dialog");
  // A day that has come somewhere is refused, and the dialog says why.
  await dialog.getByLabel("Start date").fill(inDays(-3));
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(dialog.locator(".wrong")).toBeVisible();
  await dialog.getByLabel("Start date").fill(inDays(10));
  await axe();
  await pictures("text-publish");
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText(/Version 2 is in use since .+ Version 3 starts on /)).toBeVisible();
  await axe();
  await pictures("text-waits");
  await page.getByRole("button", { name: "Cancel version" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel version" }).click();
  await expect(page.getByText(/^Cancelled before it started/)).toBeVisible();
  await page.getByRole("button", { name: "Read version 1" }).click();
  await expect(dialog.getByRole("heading", { name: "Waiver for juniors", exact: true })).toBeVisible();
  await axe();
  await pictures("text-earlier");
  await dialog.getByRole("button", { name: "Start a draft from this version" }).click();
  await expect(page.getByLabel("Title")).toHaveValue("Waiver for juniors");
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByText("This draft is", { exact: false })).toBeVisible();
});

test("where a club wants it, a second person reads a text before it is published", async ({ browser }) => {
  const other = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" }), second = await other.newPage();
  const way = await colleague(browser);
  await second.goto(way);
  await expect(second.getByRole("heading", { level: 1 })).toBeVisible();
  const text = page.url();
  await page.goto("/documents/texts");
  const rule = (on: Page) => on.getByRole("heading", { name: "Before a text is published" }).locator("xpath=ancestor::section");
  await rule(page).getByRole("button", { name: "Change" }).click();
  await axe();
  await pictures("second-person");
  await page.getByRole("dialog").getByRole("button", { name: "Require a second person" }).click();
  await expect(rule(page).getByText("A second person has to approve it.")).toBeVisible();
  await page.goto(text);
  await expect(page.getByRole("button", { name: "Publish", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Ask for approval" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(/Note for them/).fill("Back to the shorter one");
  await axe();
  await dialog.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(page.getByText("Someone else has to approve this")).toBeVisible();
  await expect(page.getByRole("button", { name: "Approve" })).toHaveCount(0);
  await expect(page.getByText("This draft is waiting for approval.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Ask for approval" })).toHaveCount(0);
  await pictures("text-asked");
  await second.goto(text);
  await expect(second.getByText("Grace Lin asks you to approve this")).toBeVisible();
  await axe(second);
  await pictures("text-review", second);
  await second.getByRole("button", { name: "Approve" }).click();
  await expect(second.getByText("Ada Brandt approved this text")).toBeVisible();
  await page.reload();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText("Version 4 is in use.")).toBeVisible();
  // Switching it off asks for somebody who signed in a moment ago, and Ada just did.
  await second.goto("/documents/texts");
  await rule(second).getByRole("button", { name: "Change" }).click();
  await second.getByRole("dialog").getByRole("button", { name: "Let one person publish" }).click();
  await expect(rule(second).getByText("Anyone who can edit texts can publish them without approval.")).toBeVisible();
  await other.close();
});

test("the words of a message are changed, seen, published and brought back", async () => {
  await page.goto("/messages/texts");
  await page.getByRole("link", { name: "Booking confirmed" }).click();
  const look = page.getByRole("region", { name: "How it looks" });
  await expect(look.locator(".mailbox strong")).toBeVisible();
  await pictures("message-editor");
  const subject = page.getByLabel("Subject");
  await subject.fill("See you at {{clas}}");
  await expect(page.locator(".mail-form .wrong")).toBeVisible();
  await subject.fill("See you at ");
  await page.getByRole("button", { name: "Insert a field" }).click();
  await page.getByRole("menuitem", { name: /^Class, / }).click();
  await expect(subject).toHaveValue("See you at {{class}}");
  await expect(look.locator(".mailbox > p strong")).toHaveText(/^See you at \w/);
  await look.getByRole("button", { name: "Phone" }).click();
  await look.getByRole("button", { name: "Dark" }).click();
  await axe();
  await look.getByRole("button", { name: "Text message" }).click();
  await expect(look.locator(".sms")).toBeVisible();
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByText("Draft saved.")).toBeVisible();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText("Your own text")).toBeVisible();
  await page.getByRole("button", { name: "Go back to Harbor's standard text" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Use it" }).click();
  await expect(page.getByText("Harbor's standard text", { exact: true })).toBeVisible();
});

test("a message begins on a day, and is called off before it", async () => {
  await page.goto("/messages/texts/welcome");
  await page.getByLabel("Subject").fill("Good to have you with us");
  await page.getByRole("button", { name: "Save draft" }).click();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Start date").fill(inDays(10));
  await axe();
  await pictures("message-publish");
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText(/^Starts on /)).toBeVisible();
  await expect(page.getByLabel("Subject")).not.toHaveValue("Good to have you with us");
  await expect(page.getByText("You have changes that are not saved.")).toHaveCount(0);
  await pictures("message-waits");
  await page.getByRole("button", { name: "Cancel version" }).click();
  await dialog.getByRole("button", { name: "Cancel version" }).click();
  await expect(page.getByText(/^Cancelled, published /)).toBeVisible();
  await axe();
});

test("eight finished emails, on a phone and a computer, light and dark", async () => {
  test.setTimeout(180_000);
  const shown = await context.newPage();
  for (const kind of ["welcome", "membership_started", "price_will_change", "receipt", "payment_method_finished", "booking_made", "course_starts_soon", "guardian_asked"]) {
    for (const dark of [false, true]) {
      const answer = await page.request.post(`/v1/message-kinds/${kind}/preview`, { data: { language: "en", dark }, headers: { "x-harbor-request": "1" } });
      expect(answer.ok(), `${kind}: ${answer.status()}`).toBe(true);
      const { mail, wrongs } = await answer.json() as { mail: { html: string; text: string }; wrongs: unknown[] };
      expect(wrongs).toEqual([]);
      expect(mail.text).not.toContain("{{");
      await shown.setContent(mail.html);
      for (const width of [1440, 390]) {
        await shown.setViewportSize({ width, height: 900 });
        expect(await shown.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${kind} moves sideways at ${width}`).toBeLessThanOrEqual(0);
        await shown.screenshot({ path: `shots/mail-${kind}-${width}-${dark ? "dark" : "light"}.png`, fullPage: true });
      }
    }
  }
  await shown.close();
});

test("a link that is not whole says so without signing in", async ({ browser }) => {
  const other = await browser.newContext({ viewport: { width: 390, height: 844 } });
  const phone = await other.newPage();
  await phone.goto(`${new URL(page.url()).origin}/stop#nothing`);
  await expect(phone.getByRole("heading", { name: "This link is not complete" })).toBeVisible();
  await axe(phone);
  await other.close();
});

test("what opens beside a list reads well", async () => {
  test.setTimeout(120_000);
  const open: [name: string, path: string, press: string][] = [
    ["sale-panel", "/sales", ".opens"], ["stock-panel", "/stock", ".opens"], ["machine-panel", "/access/machines", ".opens"], ["message-panel", "/messages", ".opens"],
    ["stock-add", "/stock", ".top .button.main"], ["sign-rule", "/documents/rules", ".top .button.main"], ["message-new", "/messages/texts", ".top .button.main"], ["plan-times", "/access", ".lines .button"],
  ];
  for (const [name, path, press] of open) {
    await page.goto(path);
    await page.locator(press).first().click();
    await expect(page.locator(".drawer, dialog[open]")).toBeVisible();
    await expect(page.locator(".loading")).toHaveCount(0);
    await axe();
    await pictures(name);
  }
  await page.goto(`/webhooks/${(await get<{ id: string }[]>("/v1/webhooks"))[0]!.id}`);
  await page.locator(".opens").first().click();
  await expect(page.getByRole("complementary").getByText("What was sent")).toBeVisible();
  await axe();
  await pictures("delivery");
});

test("messages about prices planned before a club began to send wait for a person", async () => {
  const write = async (method: "post" | "put", path: string, data: object, more = {}) => {
    const reply = await page.request[method](path, { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID(), ...more }, data });
    expect(reply.ok(), `${path}: ${await reply.text()}`).toBeTruthy();
    return (await reply.json()) as { version: number };
  };
  const day = (days: number) => new Date(Date.now() + days * 86_400_000).toISOString().slice(0, 10);
  const { entries } = await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&limit=100`);
  let planned = 0;
  for (const id of new Set(entries.flatMap((e) => e.person_id ?? []))) {
    if (planned === 4) break;
    const own = (await get<{ id: string; club_id: string; state: string; plan: string }[]>(`/v1/people/${id}/memberships`)).find((m) => m.club_id === club && m.state === "active");
    if (!own) continue;
    const change = { kind: "price", price_minor: 9900 + planned * 1000, price_reason: "promotion", on: day(planned ? 60 : 12), reason: "New prices" };
    const seen = await page.request.post(`/v1/memberships/${own.id}/changes/preview`, { headers: { "x-harbor-request": "1" }, data: change });
    if (!seen.ok()) continue;
    await write("post", `/v1/memberships/${own.id}/changes`, change, { "If-Match": `"${((await seen.json()) as { version: number }).version}"` });
    planned++;
  }
  expect(planned).toBeGreaterThan(1);
  const rules = `/v1/message-rules?club_id=${club}`;
  await write("put", "/v1/message-rules", { ...(await get<object>(rules)), sends_from: undefined });
  await write("put", "/v1/message-rules", { ...(await get<object>(rules)), sends_from: new Date().toISOString() });

  await page.goto("/messages");
  const box = page.getByRole("region", { name: "Coming prices at Tidewater Foundry" });
  await expect(box.getByRole("heading", { name: /^\d+ messages about coming prices wait for you$/ })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  await axe();
  await pictures("old-prices");
  await box.getByRole("button", { name: "Look at them" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("table", { name: "Coming prices" })).toContainText("$99.00");
  await axe();
  await pictures("old-prices-open");
  await dialog.getByRole("button", { name: "Send them" }).click();
  await expect(page.getByText("The messages are on their way.")).toBeVisible();
  await expect(box).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("table", { name: "Messages" })).toBeVisible();
  await expect(box).toHaveCount(0);
});

test("a webhook is added, and its secret is shown once", async () => {
  await page.goto("/webhooks");
  await page.getByRole("button", { name: "Add an address" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Door screen");
  await dialog.getByLabel("Address").fill("https://10.0.0.8/hook");
  await dialog.getByRole("button", { name: "Add address" }).click();
  await expect(dialog.locator(".wrong")).toBeVisible();
  await dialog.getByLabel("Address").fill("https://doors.example.com/hook");
  await dialog.getByRole("button", { name: "Add address" }).click();
  await expect(page.getByRole("heading", { name: "Save this secret now" })).toBeVisible();
  await page.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Door screen" })).toBeVisible();
});

const pages = ["/entries", "/sales", "/sales?show=ways", "/stock", "/documents", "/documents/rules", "/documents/texts", "/documents/letters", "/access", "/access/doors", "/access/machines", "/messages", "/messages/texts", "/messages/texts/booking_made", "/messages/texts/receipt", "/messages/setup", "/webhooks"];
for (const colorScheme of ["light", "dark"] as const) {
  test(`every page of the desk works for everyone on any screen, ${colorScheme}`, async () => {
    test.setTimeout(240_000);
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    for (const path of [...pages, "/desk", `/members/${member.person_id}/visits`, `/members/${member.person_id}/documents`, `/members/${member.person_id}/messages`]) {
      await page.goto(path);
      // The picture of an email has a heading of its own.
      await expect.poll(() => page.evaluate(() => document.querySelectorAll("h1").length)).toBe(1);
      await page.waitForLoadState("networkidle");
      await expect(page.locator(".loading")).toHaveCount(0);
      for (const width of [1440, 1024, 390]) {
        await page.setViewportSize({ width, height: 900 });
        expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${path} moves sideways at ${width}`).toBeLessThanOrEqual(0);
        await page.screenshot({ path: `shots/at${path.split("?").join("-").replace(member.person_id, "one").replaceAll(/[/=]/g, "-")}-${width}-${colorScheme}.png`, fullPage: true });
        if (width !== 1024) await axe();
      }
    }
    await page.setViewportSize({ width: 1440, height: 900 });
  });
}
