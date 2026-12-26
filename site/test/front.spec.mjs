import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { DEMO } from "../config.mjs";

const WIDTHS = [2560, 1728, 1440, 1024, 390];
const high = (width) => (width < 500 ? 844 : 1000);
const seeAll = async (page) => {
  for (const img of await page.locator("main img").all()) { await img.scrollIntoViewIfNeeded(); await expect.poll(() => img.evaluate((i) => i.complete && i.naturalWidth > 0)).toBe(true); }
  await page.evaluate(() => scrollTo(0, 0));
};

/** What a reader sees: which pictures are shown, and the page around them. Two shots of one photograph are not always equal, so its address stands for it. */
const look = async (page) => {
  await page.evaluate(() => document.fonts.ready);
  const pictures = await page.locator("img").evaluateAll((all) => all.filter((i) => i.checkVisibility()).map((i) => [i.currentSrc, getComputedStyle(i).filter, getComputedStyle(i).opacity].join(" ")));
  await page.locator("img").evaluateAll((all) => { for (const i of all) i.style.visibility = "hidden"; });
  // `fullPage` makes the window 1 pixel wide for a moment, and the pictures change to those of a phone. A window as high as the page keeps its width.
  const { width, height } = page.viewportSize();
  await page.setViewportSize({ width, height: await page.evaluate(() => document.documentElement.scrollHeight) });
  const shot = await page.screenshot();
  await page.setViewportSize({ width, height });
  return { pictures, page: shot };
};

test("the front page fits, is accessible and stands still at every width", async ({ page }) => {
  test.setTimeout(180_000);
  for (const width of WIDTHS) {
    await page.setViewportSize({ width, height: high(width) });
    await page.goto("/");
    await page.evaluate(() => { window.moved = 0; new PerformanceObserver((l) => { for (const e of l.getEntries()) window.moved += e.value; }).observe({ type: "layout-shift", buffered: true }); });
    const before = await page.evaluate(() => document.body.scrollHeight);
    await seeAll(page);
    expect(await page.evaluate(() => [document.documentElement.scrollWidth <= innerWidth, document.body.scrollHeight]), `${width}`).toEqual([true, before]);
    expect(await page.evaluate(() => window.moved), `${width}`).toBeLessThan(0.02);
    const { violations } = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"]).analyze();
    expect(violations.map((v) => `${v.id}: ${v.nodes[0].target}`), `${width}`).toEqual([]);
  }
});

test("the first screen says what Harbor is, has two buttons and shows the product", async ({ page }) => {
  for (const width of WIDTHS) {
    await page.setViewportSize({ width, height: high(width) });
    await page.goto("/");
    const buttons = page.locator(".opening .button"), product = await page.locator(".stage .screen").boundingBox(), heading = await page.getByRole("heading", { level: 1 }).boundingBox();
    await expect(buttons).toHaveText(["Open the demo", "Read the docs"]);
    for (const words of [page.getByRole("heading", { level: 1 }), page.locator(".opening .lead")]) await expect(words, `${width}: white on the photograph`).toHaveCSS("color", "rgb(255, 255, 255)");
    if (DEMO.live) await expect(buttons.first()).toHaveAttribute("href", DEMO.url);
    for (const b of await buttons.all()) await expect(b, `${width}`).toBeInViewport({ ratio: 1 });
    expect(product.y, `${width}`).toBeLessThan(high(width) - 200);
    expect(Math.abs(product.x - heading.x), `${width}`).toBeLessThanOrEqual(1);
  }
});

test("the front page has one look, whatever the system says", async ({ page }) => {
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: high(width) });
    const looks = [];
    for (const colorScheme of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      await page.goto("/");
      await seeAll(page);
      looks.push(await look(page));
    }
    expect(looks[0].pictures.length, `${width}`).toBeGreaterThan(5);
    expect(looks[1].pictures, `${width}`).toEqual(looks[0].pictures);
    expect(looks[0].page.equals(looks[1].page), `${width}`).toBe(true);
    await expect(page.getByRole("button", { name: /light|dark|theme|system|appearance/i })).toHaveCount(0);
  }
});

test("a picture on the front page has its own size, words, and enough points for a sharp screen", async ({ browser, baseURL }) => {
  for (const width of [1728, 390]) {
    const context = await browser.newContext({ baseURL, viewport: { width, height: 1000 }, deviceScaleFactor: 2 }), page = await context.newPage();
    await page.goto("/");
    await seeAll(page);
    const wrong = await page.locator(".screen img").evaluateAll(async (all) => {
      const out = [];
      for (const i of all) {
        // An `img` with a `srcset` counts its width in the points of the page, so the file itself is asked.
        const { width } = await createImageBitmap(await (await fetch(i.currentSrc)).blob());
        if (!i.alt || !i.getAttribute("width") || !i.getAttribute("height") || width < i.clientWidth * 1.9) out.push(`${i.currentSrc} is ${width} wide, shown at ${i.clientWidth}`);
      }
      return out;
    });
    expect(wrong, `${width}`).toEqual([]);
    await context.close();
  }
});
