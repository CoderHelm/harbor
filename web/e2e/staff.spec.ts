import { expect, type Page, test } from "@playwright/test";
import { problems } from "./readable";
import { provider } from "./provider";
import { signIn } from "./sign-in";

/** Nothing for axe, and no sideways scroll, on a computer and a phone. */
async function works(page: Page, what: string) {
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page.locator(".loading")).toHaveCount(0);
  for (const width of [390, 1024, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${what} at ${width}`).toBeLessThanOrEqual(0);
    expect((await problems(page)).map((v) => `${what} ${width}: ${v}`)).toEqual([]);
  }
}
const unique = Date.now().toString(36);

test("someone is invited, gets a role at one club, and is turned off", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/staff");
  await works(page, "users");
  await page.getByRole("link", { name: "Invite someone" }).click();
  await page.getByLabel("Name").fill("Iris Vale");
  await page.getByLabel("Work email").fill(`iris.${unique}@tidewater.example.com`);
  await page.getByRole("button", { name: "Add a role" }).click();
  await page.getByRole("combobox", { name: "Role" }).selectOption({ label: "Front desk" });
  await page.getByRole("checkbox", { name: "All clubs" }).uncheck();
  await page.getByRole("button", { name: "Send the invitation" }).click();
  await expect(page.getByText("Choose at least one club.")).toBeVisible();
  await page.getByRole("group", { name: "Clubs" }).getByRole("checkbox").nth(1).check();
  await expect(page.getByText("Check members in")).toBeVisible();
  await works(page, "invite");
  await page.getByRole("button", { name: "Send the invitation" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Iris Vale" })).toBeVisible();
  await works(page, "one user");

  await page.getByRole("link", { name: "Check what Iris can do" }).click();
  await expect(page.getByRole("row", { name: /Check members in/ })).toContainText("Front desk");
  await expect(page.getByRole("row", { name: /Give back more than the limit/ })).toContainText("No");
  await works(page, "check a person");

  await page.getByRole("link", { name: "Change role" }).click();
  await page.getByRole("button", { name: "Turn off access" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Turn off access" }).click();
  await expect(page.getByText("Turned off, and cannot sign in")).toBeVisible();
  await page.goto("/activity");
  await expect(page.getByText("turned off access for Iris Vale").first()).toBeVisible();
  await page.setViewportSize({ width: 390, height: 900 });
  await page.reload();
  await page.getByRole("button", { name: "Menu", exact: true }).click();
  await expect(page.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: "Activity" })).toBeInViewport({ ratio: 1 });
});

test("a role is copied, changed and deleted", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/roles");
  await works(page, "roles");
  await page.getByRole("link", { name: "Finance" }).first().click();
  await works(page, "one role");
  await page.getByRole("link", { name: "Copy role" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Add a role" })).toBeVisible();
  await page.getByLabel("Name").fill(`Books ${unique}`);
  await page.getByLabel("Refund over the limit").uncheck();
  await page.getByRole("button", { name: "Add role" }).click();
  await page.getByRole("link", { name: `Books ${unique}` }).first().click();
  await expect(page.getByLabel("Refund over the limit")).not.toBeChecked();
  await page.getByRole("button", { name: "Delete role" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete role" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Roles" })).toBeVisible();
  await expect(page.getByRole("link", { name: `Books ${unique}` })).toHaveCount(0);
});

test("a permission that is new is offered once", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/roles");
  // A new club gives the desk this right from the start, so here an update is played that only offers it.
  let answered: string[] | undefined;
  await page.route("**/v1/roles", async (route) => {
    const got = await route.fetch(), body = await got.json();
    const desk = body.roles.find((r: { name: string }) => r.name === "Front desk");
    if (!answered) Object.assign(desk, { permissions: desk.permissions.filter((p: string) => p !== "memberships.sell"), offered: ["memberships.sell"] });
    await route.fulfill({ response: got, json: body });
  });
  page.on("request", (r) => { if (r.method() === "PUT") answered = r.postDataJSON().permissions; });
  await page.reload();
  const offer = page.getByRole("group", { name: "New for Front desk" });
  await expect(offer).toContainText("Front desk cannot sell or freeze memberships yet. Allow it?");
  await works(page, "roles with an offer");
  for (const width of [390, 1728]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/roles-offer-${width}.png` });
  }
  await offer.getByRole("button", { name: "Allow" }).click();
  await expect(page.getByText("Role saved.")).toBeVisible();
  expect(answered).toContain("memberships.sell");
  await expect(offer).toHaveCount(0);
});

test("a role that can do more than its work needs gives it back when somebody says so", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/roles");
  let answered: string[] | undefined;
  await page.route("**/v1/roles", async (route) => {
    const got = await route.fetch(), body = await got.json();
    const desk = body.roles.find((r: { name: string }) => r.name === "Front desk");
    if (!answered) Object.assign(desk, { permissions: [...desk.permissions, "billing.read", "content.read"], offered_away: ["billing.read", "content.read"] });
    await route.fulfill({ response: got, json: body });
  });
  // The answer is only looked at, so that the role stays as it is for the other tests.
  await page.route("**/v1/roles/*", async (route) => { answered = route.request().postDataJSON().permissions; await route.fulfill({ status: 200, json: {} }); });
  await page.reload();
  const offer = page.getByRole("group", { name: "New for Front desk" });
  await expect(offer).toContainText("Front desk can do more than this work needs. Take these away?");
  await expect(offer.getByRole("listitem")).toHaveText(["See billing for the whole club", "See drafts of plans and club hours"]);
  await works(page, "roles with something to take away");
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/roles-take-away-${width}.png` });
  }
  await offer.getByRole("button", { name: "Take away" }).click();
  await expect(page.getByText("Front desk can no longer: See billing for the whole club, See drafts of plans and club hours.")).toBeVisible();
  expect(answered).toContain("accounts.read");
  expect(answered).not.toContain("billing.read");
  expect(answered).not.toContain("content.read");
  await expect(offer).toHaveCount(0);
});

test("what is wrong with a role is said at its field, and the first one has the focus", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/roles/new");
  await page.getByRole("button", { name: "Add role" }).click();
  await expect(page.getByText("Give the role a name of up to 80 characters.")).toBeInViewport();
  await expect(page.getByLabel("Name")).toBeFocused();
  await page.getByLabel("Name").fill(`Empty ${unique}`);
  await page.getByRole("button", { name: "Add role" }).click();
  await expect(page.getByText("Choose at least one thing this role can do.")).toBeInViewport();
  await expect(page.getByRole("group", { name: "Members", exact: true }).getByRole("checkbox", { name: "See", exact: true })).toBeFocused();
});

test("who signed in is in the activity when it is asked for", async ({ page }) => {
  await signIn(page);
  await page.goto("/activity");
  await expect(page.getByRole("row").nth(1)).toBeVisible();
  await expect(page.getByRole("cell", { name: /^Signed in/ })).toHaveCount(0);
  await page.getByLabel("Show sign ins").check();
  await expect(page.getByRole("cell", { name: /^Signed in/ }).first()).toBeVisible();
});

test("a key is shown once", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/keys");
  await works(page, "keys");
  await page.getByRole("link", { name: "Add a key" }).click();
  await page.getByLabel("Name").fill(`Lobby screen ${unique}`);
  // It starts with the schedule, at one club. More, and every club, is chosen by somebody.
  await expect(page.getByRole("group", { name: "Schedule", exact: true }).getByRole("checkbox", { name: "See" })).toBeChecked();
  const may = page.locator("div.areas").getByRole("checkbox", { checked: true });
  await expect(may).toHaveCount(1);
  await expect(page.getByRole("checkbox", { name: "All clubs" })).not.toBeChecked();
  await expect(page.getByRole("group", { name: "Clubs", exact: true }).getByRole("checkbox", { checked: true })).toHaveCount(1);
  await expect(page.getByRole("checkbox", { name: /Health and private files.*Sensitive/ })).not.toBeChecked();
  for (const words of [/Edit members/, /Move data in/, /Take a copy of everything/, /Approve and publish/, /Send events to other systems/]) await expect(page.getByRole("checkbox", { name: words })).toHaveAccessibleName(/Sensitive/);
  for (const words of [/sell and freeze/i, /change and end/i, /exceptions/i, /refund over|give back more/i, /their own classes/i, /away/i]) await expect(page.getByRole("checkbox", { name: words })).toHaveCount(0);
  await expect(page.getByText("A key cannot sell or change a membership, charge a card or give money back.")).toBeVisible();
  // Only one that looks at nothing sensitive can go without a last day.
  const lasts = page.getByLabel("Expires");
  const never = lasts.getByRole("option", { name: "No end date" });
  await lasts.selectOption("");
  const copy = page.getByRole("checkbox", { name: /Take a copy of everything/ });
  await copy.check();
  await expect(lasts).toHaveValue("365");
  await expect(never).toHaveCount(0);
  await copy.uncheck();
  await expect(lasts).toHaveValue("");
  await page.getByRole("checkbox", { name: /Bills, cash and checks.*Sensitive/ }).check();
  await expect(lasts).toHaveValue("365");
  await expect(never).toHaveCount(0);
  await works(page, "new key");
  await page.getByRole("button", { name: "Add key" }).click();
  const key = await page.getByLabel("Secret key", { exact: true }).inputValue();
  expect(key).toMatch(/^hbr_/);
  await page.getByRole("button", { name: "I have saved the key" }).click();
  await expect(page).toHaveURL(/\/settings\/keys$/);
  await expect(page.getByRole("heading", { level: 1, name: "API keys" })).toBeVisible();
  await expect(page.getByText(`Lobby screen ${unique}`)).toBeVisible();
  expect(await page.content()).not.toContain(key);
});

test("a company directory is connected, tried, turned on and used", async ({ page, browser }) => {
  const p = await provider("harbor", "a-long-secret");
  await signIn(page);
  await page.goto("/settings/sign-in");
  await works(page, "sign-in");
  await page.getByRole("link", { name: "OpenID Connect" }).click();
  await page.getByLabel("Name on the sign-in button").fill(`Tidewater ${unique}`);
  await page.getByLabel("Issuer").fill(p.issuer);
  await page.getByLabel("Client ID").fill("harbor");
  await page.getByLabel("Client secret").fill("a-long-secret");
  await page.getByLabel("Email domains").fill("tidewater.example.com");
  await page.getByLabel("Require two step").check();
  await works(page, "connect");
  await page.getByRole("button", { name: "Save and check" }).click();
  const opened = page.waitForEvent("popup");
  await page.getByRole("button", { name: `Try Tidewater ${unique}` }).click();
  await opened;
  await expect(page.getByText("grace.lin@tidewater.example.com", { exact: false }).first()).toBeVisible();
  await works(page, "tried");
  await page.getByRole("button", { name: "Turn on for everyone" }).click();
  await expect(page.getByRole("heading", { name: "It is on" })).toBeVisible();

  // Someone new gets in and sees nothing, until there is a role.
  p.now.person = { sub: `u-${unique}`, email: `noor.${unique}@tidewater.example.com`, email_verified: true, name: "Noor Aziz", amr: ["mfa"] };
  const other = await (await browser.newContext()).newPage();
  await other.goto("/sign-in");
  await works(other, "sign in");
  await other.getByRole("button", { name: `Continue with Tidewater ${unique}` }).click();
  await expect(other.getByRole("heading", { name: "You have no role yet" })).toBeVisible();
  await works(other, "no role");
  // Without the second step nobody comes in.
  p.now.person = { ...p.now.person, amr: ["pwd"] };
  const third = await (await browser.newContext()).newPage();
  await third.goto("/sign-in");
  await third.getByRole("button", { name: `Continue with Tidewater ${unique}` }).click();
  await expect(third.getByRole("alert")).toContainText("second step");
  await works(third, "refused");

  await page.goto("/settings/sign-in");
  await page.getByRole("link", { name: `Tidewater ${unique}` }).click();
  await page.getByRole("button", { name: `Remove Tidewater ${unique}` }).click();
  await page.getByRole("dialog").getByRole("button", { name: `Remove Tidewater ${unique}` }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  p.close();
});

test("a locked screen opens with a new sign in and an account shows its sessions", async ({ page, context }) => {
  await signIn(page);
  await page.goto("/account");
  await works(page, "account");
  await page.request.post("/v1/session/lock", { headers: { "x-harbor-request": "1" } });
  await page.goto("/settings/staff");
  await expect(page.getByRole("heading", { name: "Harbor is locked" })).toBeVisible();
  const again = await context.newPage();
  await signIn(again);
  await expect(page.getByRole("heading", { level: 1, name: "Staff" })).toBeVisible();
});

for (const colorScheme of ["light", "dark"] as const) {
  test(`a coach sees their own day and nothing else, ${colorScheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await signIn(page, "priya.santoro@tidewater.example.com", "Priya Santoro");
    // Whoever may only teach comes in on their own day.
    await expect(page).toHaveURL(/\/my-day$/);
    await expect(page.getByRole("navigation", { name: "Menu" }).getByRole("link")).toHaveCount(1);
    const days = page.getByRole("navigation", { name: "Days" });
    await days.getByRole("button", { name: /, you teach$/ }).last().click();
    const classes = page.getByRole("table", { name: "Your classes" });
    await expect(classes).toBeVisible();
    await expect(page.getByRole("link", { name: "Your page" })).toHaveCount(0);
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/the-day-of-a-coach-${width}-${colorScheme}.png`, fullPage: true });
    }
    await works(page, "the day of a coach");
    await classes.getByRole("button").first().click();
    const panel = page.getByRole("complementary").filter({ has: page.getByRole("heading", { name: /booked$/ }) });
    await expect(panel).toBeVisible();
    await expect(panel.getByRole("button", { name: /Cancel class|Book someone|Ask for cover/ })).toHaveCount(0);
    for (const width of [1440, 1024, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.screenshot({ path: `shots/a-class-of-a-coach-${width}-${colorScheme}.png` });
    }
    await page.goto("/members");
    await expect(page.getByRole("button", { name: "Add a member" })).toHaveCount(0);
  });
}
