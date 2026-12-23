import { expect, test } from "@playwright/test";
import { MEMBER, look, open } from "./look.ts";
import { CODES, glare, scan, seen } from "./scan.ts";

// The React Native components, drawn by react-native-web. It shows layout, colors and names, and not what a real phone adds.
const phone: [number, number][] = [[390, 844]];
test.beforeEach(({ page }) => {
  page.on("pageerror", (e) => {
    throw e;
  });
});

for (const [show, until] of [
  ...MEMBER,
  ["schedule", "ready"], ["schedule-britain", "ready"], ["schedule-problem", "problem"], ["schedule-old", "ready"], ["schedule-long", "ready"], ["button", "book"],
  ["card", "code"], ["card-family", "code"], ["card-barcode", "code"], ["card-signed-out", "signed_out"], ["card-elsewhere", "elsewhere"], ["card-none", "none"], ["card-long", "code"],
] satisfies [string, string][]) {
  test(`native ${show}`, async ({ page }) => {
    await open(page, show);
    await expect(page.getByTestId(`harbor-${until}`)).toBeVisible();
    await look(page, `native-${show}`, phone);
  });
}

for (const show of ["schedule", "card-family", "card-long", "account"]) {
  test(`native ${show} from right to left`, async ({ page }) => {
    await open(page, show, "&rtl");
    await expect(page.getByTestId(show === "schedule" || show === "account" ? "harbor-ready" : "harbor-code")).toBeVisible();
    await look(page, `native-${show}-rtl`, phone);
  });
}

test("native account in Spanish and French", async ({ page }) => {
  for (const language of ["es", "fr"]) {
    await open(page, "account", `&in=${language}`);
    await expect(page.getByTestId("harbor-ready")).toBeVisible();
    await look(page, `native-account-${language}`, phone);
  }
});

test("native booking while the club checks", async ({ page }) => {
  await open(page, "schedule-checking");
  await page.getByRole("button", { name: "Book Ride 45, 6:00 AM" }).click();
  await expect(page.getByText(/^The club is checking your booking/)).toBeVisible();
  await look(page, "native-schedule-checking", phone);
});

test("native questions: a day from a calendar, joining, and what the club checks", async ({ page }) => {
  await open(page, "plans");
  await page.getByRole("button", { name: "Join Family" }).click();
  await expect(page.getByRole("button", { name: "Join and pay $149.00" })).toBeVisible();
  await look(page, "native-plans-join", phone);
  await open(page, "memberships");
  await page.getByRole("button", { name: "Freeze" }).click();
  await page.getByRole("button", { name: "Last day, Choose a day" }).click();
  await look(page, "native-memberships-calendar", phone);
  await page.getByRole("button", { name: "Later month" }).click();
  await page.getByRole("button", { name: "1", exact: true }).click();
  await page.getByRole("button", { name: "Freeze" }).last().click();
  await expect(page.getByText("Frozen from January 8 to February 1.")).toBeVisible();
  await look(page, "native-memberships-freeze", phone);
  await open(page, "memberships-checking");
  await page.getByRole("button", { name: "Cancel membership" }).click();
  await page.getByRole("button", { name: "Cancel membership" }).last().click();
  await page.getByRole("button", { name: "Cancel the membership" }).click();
  await expect(page.getByText(/^The club is checking your change/).last()).toBeVisible();
  await look(page, "native-memberships-checking", phone);
  await open(page, "profile");
  await page.getByRole("button", { name: "Edit contact details" }).click();
  await look(page, "native-profile-edit", phone);
});

test("a scanner reads the native code, dim and out of focus", async ({ page }) => {
  test.setTimeout(90_000);
  for (const [show, code] of CODES) {
    for (const more of ["", "&rtl"]) {
      await open(page, show, more);
      await expect(page.getByRole("img").first()).toBeVisible();
      for (const filter of ["none", "brightness(.25)", "brightness(.1)", "blur(1px)"]) {
        await seen(page, filter);
        expect(await scan(page), `${show}${more} ${filter}`).toEqual([expect.stringMatching(code)]);
      }
    }
  }
});

test("in a glaring page the native bar code is read wherever a standard one is", async ({ page }) => {
  await open(page, "card-barcode");
  await expect(page.getByRole("img").first()).toBeVisible();
  await glare(page, '[role="img"]');
});
