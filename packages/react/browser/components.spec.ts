import AxeBuilder from "@axe-core/playwright";
import { type Page, expect, test } from "@playwright/test";
import { readBarcodes } from "zxing-wasm/reader";

const shots = process.env.SHOTS;

test.beforeEach(({ page }) => {
  page.on("pageerror", (e) => {
    throw e;
  });
});

/** Both widths and both themes: nothing scrolls sideways, and axe finds nothing, colors included. */
async function look(page: Page, name: string) {
  for (const [width, height] of [[1440, 900], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["dark", "light"] as const) {
      await page.emulateMedia({ colorScheme });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), `${name} at ${width} scrolls sideways`).toBe(0);
      if (shots) await page.screenshot({ path: `${shots}/${name}-${width}-${colorScheme}.png`, fullPage: true });
      const found = await new AxeBuilder({ page }).analyze();
      expect(found.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`), `${name} at ${width}, ${colorScheme}`).toEqual([]);
    }
  }
}
const open = async (page: Page, show: string, more = "") => {
  await page.goto(`/browser/index.html?show=${show}${more}`);
  await page.evaluate(() => document.fonts.ready);
};

const still: [show: string, until: string][] = [
  ["schedule", "ready"], ["schedule-member", "ready"], ["schedule-loading", "loading"], ["schedule-empty", "ready"], ["schedule-problem", "problem"], ["schedule-old", "ready"], ["schedule-long", "ready"],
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

test("booking while the club checks, refused, and with children", async ({ page }) => {
  await open(page, "schedule-checking");
  await page.getByRole("button", { name: "Book Ride 45, 06:00" }).click();
  await expect(page.getByText(/^The club is checking your booking/)).toBeVisible();
  await look(page, "schedule-checking");
  await open(page, "button-checking");
  await page.getByRole("button", { name: "Book Ride 45, 06:00" }).click();
  await expect(page.locator('[data-state="checking"]')).toBeVisible();
  await look(page, "button-checking");
  await open(page, "schedule-refused");
  await page.getByRole("button", { name: "Book Ride 45, 06:00" }).click();
  await expect(page.getByRole("alert")).toHaveText("Your plan does not include this class.");
  await look(page, "schedule-refused");
  await open(page, "schedule-member");
  await page.getByRole("button", { name: "Book Ride 45, 06:00" }).click();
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

/** What a reader that is not ours finds in a picture of the page. */
async function scan(page: Page): Promise<string[]> {
  return (await readBarcodes(new Uint8Array(await page.screenshot()), { formats: ["QRCode", "Code128"] })).map((r) => r.text);
}

test("a scanner reads the code from the screen: dim, out of focus, turned, dark and mirrored language", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  for (const [show, code] of [["card", /^HB2[A-Z2-7]{135}$/], ["card-barcode", /^0004217$/]] as const) {
    for (const more of ["", "&rtl"]) {
      for (const colorScheme of ["light", "dark"] as const) {
        await page.emulateMedia({ colorScheme });
        await open(page, show, more);
        await expect(page.getByRole("img")).toBeVisible();
        for (const filter of ["none", "brightness(.5)", "brightness(.25)", "contrast(.4)", "blur(1px)", "brightness(.4) blur(1px)"]) {
          await page.evaluate((f) => void (document.body.style.filter = f), filter);
          expect(await scan(page), `${show}${more}, ${colorScheme}, ${filter}`).toEqual([expect.stringMatching(code)]);
        }
      }
    }
  }
  await open(page, "card");
  await expect(page.getByRole("img")).toBeVisible();
  for (const turned of [90, 180, 30]) {
    await page.evaluate((d) => void (document.body.style.transform = `rotate(${d}deg)`), turned);
    expect(await scan(page), `turned by ${turned}`).toHaveLength(1);
  }
});
