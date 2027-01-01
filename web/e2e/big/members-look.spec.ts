import { expect, type Page, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { answer, clubs } from "./world";

const shade = (button: string) => ({ button, on_button: "#ffffff", over: "#033f1e", edge: button, link: button, tint: "#e0f7e5", fill: button });
const shades = (button: string) => ({ light: shade(button), dark: { ...shade("#417d54"), over: "#2c6841", link: "#8ecc9f", tint: "#1e3725", fill: button }, deep: "#03381a", like_problem: false, like_news: false, people: [0, 2, 3, 4, 5, 1] });
/** What the server makes of a bright yellow: dark words, a darker line, and links in the ink of the page. */
const yellow = { light: { button: "#ffd100", on_button: "#2f2505", over: "#ffe9a3", edge: "#a48609", link: "#0a1f2c", tint: "#f8f0d6", fill: "#392c00" }, dark: { button: "#ffd100", on_button: "#2f2505", over: "#ffe9a3", edge: "#ffd100", link: "#f1d474", tint: "#383014", fill: "#392c00" }, deep: "#392c00", like_problem: false, like_news: true, people: [0, 1, 2, 3, 4, 5] };
const plain = { color: null as string | null, shades: null as ReturnType<typeof shades> | null, logo: null, picture: null, coaches: false };
const activities = [{ id: "a1", name: "Aqua Fit", group: "Swimming", club_id: null, picture: null }, { id: "a2", name: "Harbour Row", group: "Rowing", club_id: clubs[1]!.id, picture: null }];

async function settings(page: Page, one = false, at = "") {
  const sent: { club_id?: string; look?: { color: string | null }; version: number }[] = [], state = { own: false, look: plain, version: 0 };
  await world(page, { role: one ? "regional-manager" : "administrator" });
  // A role of their own making, for the clubs somebody runs.
  if (one) await page.route("**/v1/session", (r) => {
    const session = answer("GET", "/v1/session", null, "regional-manager").body as { permissions: Record<string, string[] | null> };
    return r.fulfill({ json: { ...session, permissions: { ...session.permissions, "settings.manage": [clubs[0]!.id, clubs[1]!.id] } } });
  });
  await page.route(/\/v1\/members\/look(\?.*)?$/, (r) => {
    if (r.request().method() === "PUT") {
      const body = r.request().postDataJSON() as (typeof sent)[number];
      sent.push(body);
      Object.assign(state, { own: Boolean(body.club_id), version: state.version + 1, look: { ...plain, ...body.look, shades: body.look?.color ? shades(body.look.color) : null } });
    }
    return r.fulfill({ json: { ...state, activities } });
  });
  await page.route("**/v1/members/look/shades?*", (r) => {
    const color = new URL(r.request().url()).searchParams.get("color")!;
    return r.fulfill({ json: color === "#ffd100" ? yellow : shades(color) });
  });
  await page.route("**/v1/members/look/follow", (r) => { Object.assign(state, { own: false, look: plain, version: state.version + 1 }); return r.fulfill({ json: { ...state, activities } }); });
  await page.goto(`/settings/members-look${at}`);
  await expect(field(page)).toBeVisible();
  return { sent };
}
const field = (page: Page) => page.getByLabel("Color of buttons and links"), phone = (page: Page) => page.getByRole("region", { name: "Preview" });
const painted = (page: Page) => phone(page).locator(".m-tabs .m-to-code i").evaluate((e) => getComputedStyle(e).backgroundColor);

/** Every page of the phone, in light and in dark. */
async function readable(page: Page) {
  for (const how of ["Dark", "Light"]) {
    await phone(page).getByText(how, { exact: true }).click();
    for (const name of ["A class", "Membership", "Home"]) {
      await phone(page).getByText(name, { exact: true }).first().click();
      expect(await problems(page), `${name} in ${how}`).toEqual([]);
    }
  }
}

test("a color is seen on the phone before it is saved, and a bright one has dark words", async ({ page }) => {
  const { sent } = await settings(page), save = page.getByRole("button", { name: "Save" });
  expect(await painted(page)).toBe("rgb(0, 98, 168)");
  await field(page).fill("#ffd100");
  await expect.poll(() => painted(page)).toBe("rgb(255, 209, 0)");
  await expect(page.getByText("the words of a button are dark")).toBeVisible();
  await readable(page);
  await field(page).fill("#14532d");
  await expect.poll(() => painted(page)).toBe("rgb(20, 83, 45)");
  await expect(page.getByText("the words of a button are dark")).toHaveCount(0);
  await readable(page);
  await save.click();
  await expect(save).toBeDisabled();
  await expect(field(page)).toHaveValue("#14532d");
  expect(sent).toEqual([{ version: 0, look: { color: "#14532d", logo: null, picture: null, coaches: false }, pictures: {} }]);
});

test("a club has its own look until it follows that of all again", async ({ page }) => {
  const { sent } = await settings(page, false, `?club=${clubs[1]!.id}`);
  await expect(page.getByText("This club has the look of all clubs.")).toBeVisible();
  await field(page).fill("#14532d");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("This club has its own look.")).toBeVisible();
  expect(sent[0]!.club_id).toBe(clubs[1]!.id);
  await page.getByRole("button", { name: "Use the look of all clubs" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Use it" }).click();
  await expect(page.getByText("This club has the look of all clubs.")).toBeVisible();
  await expect(field(page)).toHaveValue("");
});

test("a manager sets the look of their own clubs, and not that of all", async ({ page }) => {
  await settings(page, true);
  await expect(page.getByLabel("Look for").getByRole("option", { name: "All clubs" })).toHaveCount(0);
  // What every club shows is theirs to see and not to change.
  await expect(page.getByRole("button", { name: "Choose an image for Aqua Fit" })).toHaveCount(0);
});

test("a coach agrees to what members see, and staff can't do it for them", async ({ page }) => {
  await world(page, { role: "administrator" });
  const sent: Record<string, unknown>[] = [], card = { instructor_id: "c", name: "Priya S.", text: null as string | null, has_photo: false, adult: null as boolean | null, agreed_at: null as string | null, with_photo: false, signs_in: true, yours: false, club_shows: true, version: 1 };
  await page.route("**/v1/instructors/c/members", (r) => {
    if (r.request().method() === "PUT") {
      const body = r.request().postDataJSON() as { text: string | null; agrees?: boolean; adult?: boolean };
      sent.push(body);
      Object.assign(card, { text: body.text, adult: body.adult ?? card.adult, agreed_at: body.agrees ? "2026-12-20T15:00:00Z" : null, version: card.version + 1 });
    }
    return r.fulfill({ json: card });
  });
  await page.route("**/v1/my-day*", (r) => r.fulfill({ json: { instructor: { id: "c", club_ids: [clubs[0]!.id] }, sessions: [], covers: [], news: [], busy_days: [], date: "2026-12-21" } }));
  await page.goto("/coaches/c/members");
  await page.getByLabel("This coach is 18 or older").check();
  await expect(page.getByRole("button", { name: "Agree and show it" })).toHaveCount(0);
  expect(await problems(page)).toEqual([]);
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Members see the name only").first()).toBeVisible();
  expect(sent[0]).toEqual({ text: null, with_photo: false, adult: true, version: 1 });

  card.yours = true;
  await page.goto("/my-day/members");
  const agree = page.getByRole("button", { name: "Agree and show it" }), seen = page.getByRole("region", { name: "Preview" });
  await expect(agree).toBeDisabled();
  await page.getByLabel("A few words about you").fill("I teach yoga and Pilates.");
  await expect(seen).toContainText("I teach yoga and Pilates.");
  await agree.click();
  await expect(page.getByText("Members see this since Dec 20, 2026")).toBeVisible();
  // It is shown already, so there is nothing to agree to until something changes.
  await expect(agree).toHaveCount(0);
  await page.getByLabel("A few words about you").fill("I teach yoga.");
  await expect(agree).toBeEnabled();
  await page.getByLabel("A few words about you").fill("I teach yoga and Pilates.");
  expect(sent[1]).toEqual({ text: "I teach yoga and Pilates.", agrees: true, with_photo: false, version: 2 });
  expect(await problems(page)).toEqual([]);
  await page.getByRole("button", { name: "Stop showing it" }).click();
  await expect(page.getByText("Members see the name only").first()).toBeVisible();
  expect(sent[2]).toMatchObject({ agrees: false });
});

test("the phone stays a phone, and the page has no more than its width", async ({ page }) => {
  await settings(page);
  for (const width of [390, 1024, 1440, 2560]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `at ${width}`).toBe(true);
    expect((await phone(page).locator(".m-page").boundingBox())!.width, `at ${width}`).toBeLessThanOrEqual(392);
    await expect(phone(page).locator(".m-tabs")).toBeVisible();
  }
});

test("where members have no pages, nothing is shown that would only change those", async ({ page }) => {
  await world(page, { role: "administrator" });
  await page.route("**/v1/session", (r) => r.fulfill({ json: { ...(answer("GET", "/v1/session", null, "administrator").body as object), has: ["bulk", "views"], coach: true } }));
  await page.route("**/v1/my-day*", (r) => r.fulfill({ json: { instructor: { id: "c", club_ids: [clubs[0]!.id] }, sessions: [], covers: [], news: [], busy_days: [], date: "2026-12-21" } }));
  for (const at of ["/coaches/c/members", "/my-day/members"]) {
    await page.goto(at);
    await expect(page.getByText("There is nothing at this address"), at).toBeVisible();
  }
  await page.goto("/settings/members-look");
  await expect(page.getByRole("navigation").first()).toBeVisible();
  await expect(field(page)).toHaveCount(0);
  await expect(page.getByRole("link", { name: "How members see the club" })).toHaveCount(0);
  await page.goto("/my-day");
  await expect(page.getByRole("navigation", { name: "Days" })).toBeVisible();
  await expect(page.getByRole("link", { name: "What members see of you" })).toHaveCount(0);
});
