import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

const SITE = "https://harborforclubs.com", TAG = "https://www.googletagmanager.com";

/** The built site at its real address, with stand-ins for Google. Returns every address outside it that was asked. */
async function open(context, baseURL) {
  const outside = [];
  await context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin === SITE) return route.fulfill({ response: await context.request.get(baseURL + url.pathname) });
    outside.push(url.href);
    if (url.origin === TAG) return route.fulfill({ contentType: "text/javascript", body: 'document.cookie = "_ga=1; Path=/; Secure"; fetch("https://region1.google-analytics.com/g/collect", { method: "POST", mode: "no-cors" });' });
    return route.fulfill({ status: 204 });
  });
  const page = await context.newPage(), wrong = [];
  page.on("console", (m) => m.type() === "error" && wrong.push(m.text()));
  page.on("pageerror", (e) => wrong.push(e.message));
  return { page, outside, wrong };
}
const cookies = async (context) => (await context.cookies()).map((c) => c.name);

test("nothing of Google is loaded before a visitor accepts, and no more after they reject", async ({ context, baseURL }) => {
  const { page, outside, wrong } = await open(context, baseURL), box = page.getByRole("region", { name: "Cookies" });
  await page.goto(`${SITE}/`);
  await expect(box).toBeVisible();
  await page.goto(`${SITE}/docs/`);
  await expect(box).toBeVisible();
  expect(outside).toEqual([]);
  expect(await cookies(context)).toEqual([]);

  await box.getByRole("button", { name: "Accept" }).click();
  await expect(box).toBeHidden();
  await expect.poll(() => outside.length).toBe(2);
  expect(outside[0]).toBe(`${TAG}/gtm.js?id=GTM-M9R6PDGR`);
  const told = await page.evaluate(() => window.dataLayer.map((d) => (d.event ? d.event : [...d].slice(0, 2).join(" "))));
  expect(told).toEqual(["consent default", "set [object Object]", expect.stringMatching(/^js /), "gtm.js"]);
  expect(await page.evaluate(() => window.dataLayer[0][2])).toEqual({ analytics_storage: "granted", ad_storage: "denied", ad_user_data: "denied", ad_personalization: "denied" });
  await page.goto(`${SITE}/privacy/`);
  await expect.poll(() => outside.length).toBe(4);
  await expect(box).toBeHidden();

  await page.getByRole("button", { name: "Cookie settings" }).click();
  await box.getByRole("button", { name: "Reject" }).click();
  await expect.poll(() => cookies(context)).toEqual([]);
  await page.goto(`${SITE}/docs/`);
  await expect(page.getByRole("button", { name: "Cookie settings" })).toBeVisible();
  await expect(box).toBeHidden();
  expect(outside).toHaveLength(4);
  expect(wrong).toEqual([]);
});

test("the question about cookies fits and is accessible, and no other address asks it", async ({ context, baseURL }) => {
  const { page } = await open(context, baseURL);
  for (const [path, width] of [["/", 390], ["/", 1728], ["/docs/", 390], ["/docs/", 1728]]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(SITE + path);
    await expect(page.locator(".ask")).toBeInViewport({ ratio: 1 });
    const sizes = await page.locator(".ask button").evaluateAll((all) => all.map((b) => `${b.offsetWidth} ${b.offsetHeight} ${getComputedStyle(b).backgroundColor}`));
    expect(new Set(sizes).size, "both answers look the same").toBe(1);
    expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  }
  const copy = await context.browser().newContext({ baseURL }), other = await copy.newPage(), asked = new Set();
  other.on("request", (r) => asked.add(new URL(r.url()).origin));
  await other.goto("/");
  await expect(other.locator(".ask")).toHaveCount(0);
  await expect(other.getByText("Cookie settings")).toBeHidden();
  expect([...asked]).toEqual([baseURL]);
  await copy.close();
});
