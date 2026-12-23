import { type Page, expect, test } from "@playwright/test";
import { look, open } from "./look.ts";
import { CODES, glare, scan, seen } from "./scan.ts";

test.beforeEach(({ page }) => {
  page.on("pageerror", (e) => {
    throw e;
  });
});

const still: [show: string, until: string][] = [
  ["schedule", "ready"], ["schedule-britain", "ready"], ["schedule-member", "ready"], ["schedule-loading", "loading"], ["schedule-empty", "ready"], ["schedule-problem", "problem"], ["schedule-old", "ready"], ["schedule-long", "ready"],
  ["button", "book"], ["button-waitlist", "wait"], ["button-closed", "none"],
  ["card", "code"], ["card-family", "code"], ["card-barcode", "code"], ["card-signed-out", "signed_out"], ["card-elsewhere", "elsewhere"], ["card-none", "none"], ["card-again", "again"], ["card-problem", "problem"], ["card-long", "code"],
];
for (const [show, until] of still) {
  test(`${show} in both widths and themes`, async ({ page }) => {
    await open(page, show);
    await expect(page.locator(`[data-state="${until}"]`)).toBeVisible();
    await look(page, show);
  });
}

for (const [show, until] of [["schedule", "ready"], ["card-family", "code"], ["card-elsewhere", "elsewhere"], ["card-long", "code"]] as const) {
  test(`${show} from right to left`, async ({ page }) => {
    await open(page, show, "&rtl");
    await expect(page.locator(`[data-state="${until}"][dir="rtl"]`)).toBeVisible();
    await look(page, `${show}-rtl`);
  });
}

test("hours of 24 when the site asks for them", async ({ page }) => {
  await open(page, "schedule", "&hours=24");
  await expect(page.getByText("18:30")).toBeVisible();
  await look(page, "schedule-24");
});

test("booking while the club checks, refused, and with children", async ({ page }) => {
  await open(page, "schedule-checking");
  await page.getByRole("button", { name: "Book Ride 45, 6:00 AM" }).click();
  await expect(page.getByText(/^The club is checking your booking/)).toBeVisible();
  await look(page, "schedule-checking");
  await open(page, "button-checking");
  await page.getByRole("button", { name: "Book Ride 45, 6:00 AM" }).click();
  await expect(page.locator('[data-state="checking"]')).toBeVisible();
  await look(page, "button-checking");
  await open(page, "schedule-refused");
  await page.getByRole("button", { name: "Book Ride 45, 6:00 AM" }).click();
  await expect(page.getByRole("alert")).toHaveText("Your plan does not include this class.");
  await look(page, "schedule-refused");
  await open(page, "schedule-member");
  await page.getByRole("button", { name: "Book Ride 45, 6:00 AM" }).click();
  await expect(page.getByRole("group", { name: "Who is it for?" })).toBeVisible();
  await look(page, "schedule-who");
});

test("the card goes on without a network", async ({ page, context }) => {
  await open(page, "card");
  await expect(page.getByRole("img")).toBeVisible();
  await context.setOffline(true);
  await expect(page.getByText("No connection. Your code still works.")).toBeVisible();
  await look(page, "card-offline");
});

test("a scanner reads the code from the screen: dim, out of focus, turned, dark and mirrored language", async ({ page }) => {
  test.setTimeout(90_000);
  await page.setViewportSize({ width: 390, height: 844 });
  for (const [show, code] of CODES) {
    for (const more of ["", "&rtl"]) {
      for (const colorScheme of ["light", "dark"] as const) {
        await page.emulateMedia({ colorScheme });
        await open(page, show, more);
        await expect(page.getByRole("img")).toBeVisible();
        for (const filter of ["none", "brightness(.5)", "brightness(.25)", "brightness(.1)", "contrast(.4)", "blur(1px)", "brightness(.4) blur(1px)"]) {
          await seen(page, filter);
          expect(await scan(page), `${show}${more}, ${colorScheme}, ${filter}`).toEqual([expect.stringMatching(code)]);
        }
      }
    }
  }
  await page.emulateMedia({ colorScheme: "light" });
  await open(page, "card");
  await expect(page.getByRole("img")).toBeVisible();
  for (const turned of [90, 180, 30]) {
    await page.evaluate((d) => void (document.body.style.transform = `rotate(${d}deg)`), turned);
    expect(await scan(page), `turned by ${turned}`).toHaveLength(1);
  }
});

test("in a glaring page our bar code is read wherever a standard one is", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "card-barcode");
  await expect(page.getByRole("img")).toBeVisible();
  await glare(page, ".hb-code");
});
