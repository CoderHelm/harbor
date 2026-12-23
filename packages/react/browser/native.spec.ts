import { expect, test } from "@playwright/test";
import { look, open } from "./look.ts";
import { CODES, glare, scan, seen } from "./scan.ts";

// The React Native components, drawn by react-native-web. It shows layout, colors and names, and not what a real phone adds.
const phone: [number, number][] = [[390, 844]];
test.beforeEach(({ page }) => {
  page.on("pageerror", (e) => {
    throw e;
  });
});

for (const [show, until] of [
  ["schedule", "ready"], ["schedule-britain", "ready"], ["schedule-problem", "problem"], ["schedule-old", "ready"], ["schedule-long", "ready"], ["button", "book"],
  ["card", "code"], ["card-family", "code"], ["card-barcode", "code"], ["card-signed-out", "signed_out"], ["card-elsewhere", "elsewhere"], ["card-none", "none"], ["card-long", "code"],
] as const) {
  test(`native ${show}`, async ({ page }) => {
    await open(page, show);
    await expect(page.getByTestId(`harbor-${until}`)).toBeVisible();
    await look(page, `native-${show}`, phone);
  });
}

for (const show of ["schedule", "card-family", "card-long"]) {
  test(`native ${show} from right to left`, async ({ page }) => {
    await open(page, show, "&rtl");
    await expect(page.getByTestId(show === "schedule" ? "harbor-ready" : "harbor-code")).toBeVisible();
    await look(page, `native-${show}-rtl`, phone);
  });
}

test("native booking while the club checks", async ({ page }) => {
  await open(page, "schedule-checking");
  await page.getByRole("button", { name: "Book Ride 45, 6:00 AM" }).click();
  await expect(page.getByText(/^The club is checking your booking/)).toBeVisible();
  await look(page, "native-schedule-checking", phone);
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
