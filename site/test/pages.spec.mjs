import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { SITE } from "../config.mjs";
import { PAGES } from "../lib/pages.mjs";

const all = ["/", "/docs/", "/privacy/", "/nowhere/", ...PAGES.map((p) => p.path)];

/** In parts, so that a slow machine does not run out of time and a fault is found sooner. */
const PART = 16, parts = Array.from({ length: Math.ceil(all.length / PART) }, (_, n) => all.slice(n * PART, (n + 1) * PART));
for (const colorScheme of ["light", "dark"]) for (const [n, some] of parts.entries()) test(`every page is accessible and fits, ${colorScheme}, part ${n + 1}`, async ({ browser, baseURL }) => {
  test.setTimeout(400_000);
  const context = await browser.newContext({ baseURL, colorScheme, reducedMotion: "reduce" }), page = await context.newPage();
  const wrong = [], asked = new Set();
  page.on("request", (r) => asked.add(new URL(r.url()).origin));
  page.on("pageerror", (e) => wrong.push(e.message));
  page.on("console", (m) => m.type() === "error" && !m.location().url.includes("/nowhere/") && wrong.push(m.text()));
  for (const path of some) for (const width of [1440, 1024, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(path);
    if (await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)) wrong.push(`${path} scrolls sideways at ${width}`);
    const { violations } = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"]).analyze();
    for (const v of violations) wrong.push(`${path} at ${width}: ${v.id}, ${v.nodes.slice(0, 3).map((n) => `${n.target} ${n.any[0]?.message ?? ""}`).join(" | ")}`);
  }
  expect(wrong).toEqual([]);
  expect([...asked]).toEqual([baseURL]);
  await context.close();
});

test("the site can be read and used without JavaScript", async ({ browser, baseURL }) => {
  const context = await browser.newContext({ baseURL, javaScriptEnabled: false, viewport: { width: 390, height: 844 } }), page = await context.newPage();
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page.locator("button")).toHaveCount(await page.locator("button[hidden]").count());
  await page.goto("/docs/moving-in/");
  await page.locator(".menu > summary").click();
  await page.locator(".menu summary", { hasText: "Look up" }).click();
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
  for (const [word, name] of [["pause", "Freeze a membership"], ["substitute", "Find cover for a coach"], ["duplicate", "Make two records one"], ["cancel membership", "End a membership"], ["2fa", "Lost phone"]]) {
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
  await page.locator(".menu summary", { hasText: "On your own AWS account" }).click();
  await page.getByRole("navigation", { name: "All pages" }).getByRole("link", { name: "Back up and restore" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(/Backups/);
  await page.evaluate(() => scrollTo(0, 2000));
  await page.getByRole("button", { name: /^Search/ }).click();
  await expect(page.getByRole("combobox")).toBeFocused();
});

test("the theme is remembered", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/docs/moving-in/");
  await page.getByRole("button", { name: "Dark" }).click();
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(page.getByRole("button", { name: "Light" })).toBeVisible();
});

test("a language is chosen once and kept", async ({ page }) => {
  await page.goto("/docs/api/bookings/");
  await page.getByRole("tab", { name: "curl" }).first().focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "Node.js" }).first()).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("tabpanel", { name: "Node.js" }).first()).toBeVisible();
  await expect(page.getByRole("tabpanel", { name: "curl" }).first()).toBeHidden();
  await page.reload();
  await expect(page.getByRole("tabpanel", { name: "Node.js" }).first()).toBeVisible();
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
