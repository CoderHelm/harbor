import { expect, test } from "@playwright/test";
import { readBarcodes } from "zxing-wasm/reader";
import { look, open } from "./look.ts";

// The React Native components, drawn by react-native-web. It shows layout, colors and names, and not what a real phone adds.
const phone: [number, number][] = [[390, 844]];
test.beforeEach(({ page }) => {
  page.on("pageerror", (e) => {
    throw e;
  });
});

for (const [show, until] of [
  ["schedule", "ready"], ["schedule-problem", "problem"], ["schedule-old", "ready"], ["schedule-long", "ready"], ["button", "book"],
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
  await page.getByRole("button", { name: "Book Ride 45, 06:00" }).click();
  await expect(page.getByText(/^The club is checking your booking/)).toBeVisible();
  await look(page, "native-schedule-checking", phone);
});

test("a scanner reads the native code, dim and out of focus", async ({ page }) => {
  for (const [show, code] of [["card", /^HB2[A-Z2-7]{135}$/], ["card-barcode", /^0004217$/]] as const) {
    for (const more of ["", "&rtl"]) {
      await open(page, show, more);
      await expect(page.getByRole("img").first()).toBeVisible();
      for (const filter of ["none", "brightness(.25)", "blur(1px)"]) {
        await page.evaluate((f) => void (document.body.style.filter = f), filter);
        const read = await readBarcodes(new Uint8Array(await page.screenshot()), { formats: ["QRCode", "Code128"] });
        expect(read.map((r) => r.text), `${show}${more} ${filter}`).toEqual([expect.stringMatching(code)]);
      }
    }
  }
});
