import { readFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { ADDRESS } from "../../infra/lib/releases.mjs";
import { SITE } from "../config.mjs";
import { DRAWINGS } from "../drawings.mjs";
import { inline } from "../lib/draw.mjs";
import { PAGES } from "../lib/pages.mjs";

const all = ["/", "/install/", "/docs/", "/privacy/", "/nowhere/", ...PAGES.map((p) => p.path)];
/** The pages of the API come from one mold and are many. Each is read once in each look, on a screen of another size, and must fit at every width. */
const mold = new Set(PAGES.filter((p) => p.api).map((p) => p.path)), WIDTHS = [390, 1024, 1440, 1728, 2560];

/** In parts, so that a slow machine does not run out of time and a fault is found sooner. */
const PART = 16, parts = Array.from({ length: Math.ceil(all.length / PART) }, (_, n) => all.slice(n * PART, (n + 1) * PART));
for (const colorScheme of ["light", "dark"]) for (const [n, some] of parts.entries()) test(`every page is accessible and fits, ${colorScheme}, part ${n + 1}`, async ({ browser, baseURL }) => {
  test.setTimeout(400_000);
  const context = await browser.newContext({ baseURL, colorScheme, reducedMotion: "reduce" }), page = await context.newPage();
  const wrong = [], asked = new Set();
  // The one address outside this site that a page reads: the number of the newest release.
  await page.route(`${ADDRESS}/latest.json`, (route) => route.fulfill({ json: { version: "v1.2.3" }, headers: { "access-control-allow-origin": "*" } }));
  page.on("request", (r) => asked.add(new URL(r.url()).origin));
  page.on("pageerror", (e) => wrong.push(e.message));
  page.on("console", (m) => m.type() === "error" && !m.location().url.includes("/nowhere/") && wrong.push(m.text()));
  for (const path of some) for (const [n, width] of WIDTHS.entries()) {
    await page.setViewportSize({ width, height: 900 });
    if (!n) await page.goto(path);
    if (await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)) wrong.push(`${path} scrolls sideways at ${width}`);
    if (mold.has(path) ? width !== (colorScheme === "light" ? 1728 : 390) : width === 1728 || width === 2560) continue;
    const { violations } = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"]).analyze();
    for (const v of violations) wrong.push(`${path} at ${width}: ${v.id}, ${v.nodes.slice(0, 3).map((n) => `${n.target} ${n.any[0]?.message ?? ""}`).join(" | ")}`);
  }
  expect(wrong).toEqual([]);
  expect([...asked].sort()).toEqual([baseURL, ...(some.includes("/install/") ? [ADDRESS] : [])].sort());
  await context.close();
});

/** The typeface of many Linux machines, and the widest of the three. It comes with the tests, so every machine finds the same. */
const WIDE = [400, 700].map((weight) => [String(weight), readFileSync(new URL(`../node_modules/@fontsource/dejavu-sans/files/dejavu-sans-latin-${weight}-normal.woff2`, import.meta.url)).toString("base64")]);

test("in a drawing no line runs through words or a card, and no words leave their card", async ({ page }) => {
  const drawings = Object.entries(DRAWINGS).map(([name, both]) => [name, inline(both, name)]);
  for (const [width, fits] of [[1440, "wide"], [390, "phone"]]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/docs/architecture/");
    await page.evaluate(async (all) => {
      for (const [weight, file] of all) document.fonts.add(await new FontFace("DejaVu Sans", Uint8Array.from(atob(file), (c) => c.charCodeAt(0)), { weight }).load());
    }, WIDE);
    // GitHub shows the files in whatever typeface the reader's machine has.
    for (const face of ["Inter", "Arial", "DejaVu Sans"]) for (const [name, svg] of drawings) {
      const wrong = await page.evaluate(({ svg, fits, face }) => {
        document.querySelector(".prose").innerHTML = svg;
        const all = document.querySelector(`.drawing .${fits}`), [, , w, h] = all.getAttribute("viewBox").split(" ").map(Number), out = [];
        const boxes = (of) => [...all.querySelectorAll(of)].map((el) => { const { x, y, width, height } = el.getBBox(); return { el, x, y, right: x + width, low: y + height }; });
        for (const el of all.querySelectorAll("text:not(.d-code)")) el.style.fontFamily = face;
        const texts = boxes("text"), cards = boxes(".d-card, .d-main, .d-before, .d-now, .d-dot");
        for (const t of texts) {
          const says = t.el.textContent, from = cards.findLast((c) => t.x > c.x && t.x < c.right && t.y + 8 > c.y && t.low - 8 < c.low);
          if (t.x < -1 || t.y < -4 || t.right > w + 1 || t.low > h + 4) out.push(`${says} leaves the drawing`);
          if (from && t.right > from.right - 3) out.push(`${says} leaves its card`);
          for (const o of texts) if (o.el !== t.el && t.x < o.right && o.x < t.right && t.y + 3 < o.low - 3 && o.y + 3 < t.low - 3) out.push(`${says} lies on ${o.el.textContent}`);
        }
        for (const line of all.querySelectorAll(".d-line")) for (let at = 0, long = line.getTotalLength(); at <= long; at += 2) {
          const p = line.getPointAtLength(at), on = (b, by) => p.x > b.x + by && p.x < b.right - by && p.y > b.y + by && p.y < b.low - by;
          const hit = texts.find((t) => on(t, 0)) ?? boxes(".d-card, .d-dot").find((c) => on(c, 1));
          if (hit) { out.push(`a line runs through ${hit.el.textContent || "a card"} at ${Math.round(p.x)}, ${Math.round(p.y)}`); break; }
        }
        return out;
      }, { svg, fits, face });
      expect.soft(wrong, `${name}, ${fits}, ${face}`).toEqual([]);
    }
  }
});

test("the menu stands at the left edge under the logo, and the text has the middle", async ({ page }) => {
  const box = (of) => page.locator(of).first().evaluate((el) => { const r = document.createRange(); r.selectNodeContents(el); const { left, right } = r.getBoundingClientRect(); return { left: Math.round(left), right: Math.round(right), wide: Math.round(el.getBoundingClientRect().width) }; });
  for (const width of [1024, 1280, 1440, 1728, 2000, 2560]) {
    await page.setViewportSize({ width, height: 900 });
    for (const path of ["/docs/memberships/freeze/", "/docs/architecture/", "/docs/api/bookings/", "/docs/api/people/create-a-person/"]) {
      const where = `${path} at ${width}`, api = path.startsWith("/docs/api/");
      await page.goto(path);
      const side = await page.locator(".side").boundingBox(), logo = await box(".bar .home");
      expect(side.x, where).toBe(0);
      expect(side.width, where).toBeGreaterThanOrEqual(240);
      expect(side.width, where).toBeLessThanOrEqual(320);
      expect((await box(".side > p")).left, where).toBe(logo.left);
      const { width: wide } = await page.locator(".prose").boundingBox(), left = (await box("h1")).left - side.width, right = width - await page.evaluate(() => Math.max(...[...document.querySelectorAll(".prose, .toc")].map((el) => el.getBoundingClientRect().right)));
      expect(left, where).toBeGreaterThanOrEqual(32);
      // As much room at the right of the page as at its left.
      expect(Math.abs(left - right), where).toBeLessThanOrEqual(2);
      if (!api) { expect(wide, where).toBeGreaterThanOrEqual(680); expect(wide, where).toBeLessThanOrEqual(800); }
      await expect(page.locator(".side [aria-current=page]")).toBeInViewport();
      if (api && width >= 1440) {
        const words = await page.locator(".route-head").boundingBox(), sample = await page.locator(".sample").boundingBox();
        expect(sample.x, where).toBeGreaterThan(words.x + words.width);
        expect(sample.width, where).toBeGreaterThanOrEqual(width >= 1728 ? 560 : 500);
        await page.evaluate(() => scrollTo(0, 600));
        await expect(page.locator(".sample")).toBeInViewport({ ratio: 0.9 });
      }
    }
  }
});

test("a link to the reference as it was finds the route, and so does an address that is gone", async ({ page }) => {
  for (const [old, now] of [["/docs/api/people/#addPerson", "/docs/api/people/create-a-person/"], ["/docs/api/coaches/", "/docs/api/instructors/"], ["/docs/developers/keys-and-rules/#permissions", "/docs/api/authentication/#permissions"], ["/docs/developers/keys-and-rules/#change-only-what-you-have-read", "/docs/api/repeating-a-request/#avoid-overwriting-changes"], ["/docs/developers/keys-and-rules/", "/docs/api/authentication/"], ["/docs/developers/errors/#409", "/docs/api/errors/#409"]]) {
    await page.goto("about:blank");
    await page.goto(old);
    await expect(page, old).toHaveURL(now);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  }
});

test("the site can be read and used without JavaScript", async ({ browser, baseURL }) => {
  const context = await browser.newContext({ baseURL, javaScriptEnabled: false, viewport: { width: 390, height: 844 } }), page = await context.newPage();
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page.locator("button")).toHaveCount(await page.locator("button[hidden]").count());
  await page.goto("/docs/moving-in/");
  await page.locator(".menu > summary").click();
  await page.locator(".menu summary", { hasText: "Run Harbor" }).click();
  await page.getByRole("navigation", { name: "All pages" }).getByRole("link", { name: "Commands" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Commands" })).toBeVisible();
  await context.close();
});

test("search finds a page from the keyboard", async ({ page }) => {
  await page.goto("/docs/");
  await page.keyboard.press("/");
  await page.getByRole("combobox").fill("snapshot");
  await expect(page.getByRole("option").first()).toContainText(/snapshot/i);
  await page.getByRole("combobox").fill("if-match");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page).not.toHaveURL(/\/docs\/$/);
  await expect(page.locator("dialog.search")).toBeHidden();
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("combobox").fill("zeppelin");
  await expect(page.getByRole("status")).toContainText("Nothing about");
});

test("search knows the words people use for the same thing", async ({ page }) => {
  await page.goto("/docs/");
  for (const [word, name] of [["pause", "Freeze a membership"], ["substitute", "Find cover for a coach"], ["duplicate", "Merge two records"], ["cancel membership", "End a membership"], ["2fa", "Reset two step sign-in"]]) {
    await page.keyboard.press("ControlOrMeta+k");
    await page.getByRole("combobox").fill(word);
    await expect(page.getByRole("option").first(), word).toContainText(name);
    await page.keyboard.press("Escape");
  }
});

test("a phone has the whole menu and the search on every page", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/docs/memberships/freeze/");
  await page.locator(".menu > summary").click();
  await page.locator(".menu summary", { hasText: "Run Harbor" }).click();
  await page.getByRole("navigation", { name: "All pages" }).getByRole("link", { name: "Back up and restore" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(/Back up/);
  await page.evaluate(() => scrollTo(0, 2000));
  await page.getByRole("button", { name: /^Search/ }).click();
  await expect(page.getByRole("combobox")).toBeFocused();
});

test("no page has a button for its look: the docs follow the system, and every other page is light", async ({ page }) => {
  for (const colorScheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme });
    for (const path of ["/", "/privacy/", "/docs/", "/docs/moving-in/", "/docs/api/bookings/"]) {
      await page.goto(path);
      const back = await page.evaluate(() => getComputedStyle(document.body).backgroundColor.match(/\d+/g).slice(0, 3).map(Number));
      expect(Math.max(...back) < 60, `${path}, ${colorScheme}`).toBe(colorScheme === "dark" && path.startsWith("/docs/"));
      await expect(page.locator(".theme")).toHaveCount(0);
      await expect(page.getByRole("button", { name: /^(light|dark|theme|system)$/i })).toHaveCount(0);
    }
  }
});

test("a language is chosen once and kept", async ({ page }) => {
  await page.goto("/docs/api/people/create-a-person/");
  await page.getByRole("tab", { name: "curl" }).first().focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "JavaScript" }).first()).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("tabpanel", { name: "JavaScript" }).first()).toBeVisible();
  await expect(page.getByRole("tabpanel", { name: "curl" }).first()).toBeHidden();
  await page.reload();
  await expect(page.getByRole("tabpanel", { name: "JavaScript" }).first()).toBeVisible();
});

test("a picture opens larger and closes", async ({ page }) => {
  await page.goto("/docs/moving-in/");
  await page.locator("a.shot:visible").first().click();
  await expect(page.getByRole("dialog", { name: "Picture" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Picture" })).toBeHidden();
});

test("on paper only the page is left", async ({ page }) => {
  await page.goto("/docs/how-a-move-goes/");
  await page.emulateMedia({ media: "print" });
  for (const gone of [".bar", ".side", ".end", ".turn"]) await expect(page.locator(gone)).toBeHidden();
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
});

test("a command can be copied", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.goto("/docs/try-it/");
  await page.getByRole("button", { name: "Copy", exact: true }).first().click();
  await expect(page.getByRole("button", { name: "Copied" })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toContain("git clone https://github.com/CoderHelm/harbor && cd harbor\n./dev");
});

test("the canonical address is the bare name", async ({ page }) => {
  await page.goto("/docs/api/");
  await expect(page.locator('link[rel="canonical"]')).toHaveAttribute("href", `${SITE}/docs/api/`);
});
