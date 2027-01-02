import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { ADDRESS } from "../../infra/lib/releases.mjs";

/** The page with a list of releases that answers this way. */
async function open(page, answer) {
  const asked = [], wrong = [];
  page.on("request", (r) => asked.push(r.url()));
  page.on("pageerror", (e) => wrong.push(e.message));
  await page.route(`${ADDRESS}/**`, (route) => route.fulfill({ headers: { "access-control-allow-origin": "*" }, ...answer }));
  await page.goto("/install/");
  return { asked, wrong };
}
const released = { json: { version: "v1.2.3" } };

test("answers become a link that opens AWS with everything filled in, and nothing typed leaves the page", async ({ page }) => {
  const { asked, wrong } = await open(page, released);
  const launch = page.getByRole("link", { name: "Launch stack" });
  await expect(launch).toHaveAttribute("href", /param_Stage=prod/);
  await page.getByText("A domain in Route 53").click();
  await expect(launch).toBeHidden();
  await page.getByLabel("Hosted zone ID").fill("Z0EXAMPLE");
  await page.getByLabel("Your address").fill("Harbor.Example.com");
  await page.getByText("Keep a standby").click();
  await expect(page.getByLabel("Hour", { exact: true })).toBeHidden();
  await page.getByText("By itself", { exact: true }).click();
  await page.getByLabel("Day", { exact: true }).selectOption("mon");
  await page.getByLabel("AWS region").selectOption("eu-west-1");
  await expect(page.locator("#chosen dd")).toHaveText(["Europe, Ireland", "harbor.example.com", "One club, or a few", "Yes", "Monday at 03:00", "prod"]);
  await page.getByLabel("AWS region").selectOption("us-east-1");
  const link = await launch.getAttribute("href");
  for (const part of ["v1.2.3%2Fharbor.json", "stackName=harbor-prod", "param_Hostname=harbor.example.com", "param_HostedZone=Z0EXAMPLE", "param_Standby=on", "param_AutoUpdate=on", "param_UpdateDay=mon"]) expect(link).toContain(part);
  expect(asked.filter((url) => /example|Z0/i.test(url))).toEqual([]);
  // The link holds what was typed, and Google Analytics would read it.
  expect(asked.filter((url) => /analytics|googletagmanager/.test(url))).toEqual([]);
  expect(await page.evaluate(() => Object.keys(localStorage).length + document.cookie.length)).toBe(0);
  expect(wrong).toEqual([]);
});

test("a wrong answer says what to do, and pressing the button leads to it", async ({ page }) => {
  await open(page, released);
  await page.getByText("A domain somewhere else").click();
  await page.getByRole("button", { name: "Launch stack" }).click();
  await expect(page.getByLabel("Certificate ARN")).toBeFocused();
  await expect(page.getByText("Paste the whole ARN.")).toBeVisible();
  await page.getByLabel("AWS region").selectOption("eu-west-1");
  await page.getByText("A domain in Route 53").click();
  await expect(page.getByText("Harbor can make the certificate only in us-east-1.")).toBeVisible();
  await expect(page.getByText("you need to create the certificate for your domain yourself")).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
});

for (const [name, answer] of [["not there", { status: 403, body: "" }], ["not what it should be", { json: { version: "newest", url: "https://elsewhere.example" } }], ["not JSON", { body: "<html>" }]]) {
  test(`the button stays off when the list of releases is ${name}, and the terminal way is there`, async ({ page }) => {
    await open(page, answer);
    await expect(page.locator("#state")).toContainText("could not be found");
    await expect(page.getByRole("link", { name: "Launch stack" })).toHaveCount(0);
    await expect(page.locator("#terminal")).toHaveText("npx -y github:CoderHelm/harbor --region us-east-1 --name prod");
    // No version is named and nothing leads to a release that nobody has seen.
    await expect(page.getByRole("heading", { name: "Check the template first" })).toBeHidden();
    expect(await page.locator("body").innerText()).not.toMatch(/\bv\d+\.\d+/);
    expect(await page.evaluate(() => [...document.querySelectorAll("a")].map((a) => a.href).filter((to) => /harbor\.json|\/releases\/|v\d+\.\d+\.\d+/.test(to)))).toEqual([]);
  });
}

for (const width of [390, 1440, 1728]) test(`the commands wrap below their Copy button at ${width}`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await open(page, released);
  await expect(page.locator("#check code")).toContainText("v1.2.3/harbor.json");
  for (const box of await page.locator(".other .code").all()) {
    await expect(box.getByRole("button", { name: "Copy" })).toBeVisible();
    expect(await box.evaluate((e) => {
      const pre = e.querySelector("pre"), button = e.querySelector(".copy").getBoundingClientRect(), text = document.createRange();
      text.selectNodeContents(e.querySelector("code"));
      return { wide: pre.scrollWidth - pre.clientWidth, under: text.getBoundingClientRect().top >= button.bottom };
    })).toEqual({ wide: 0, under: true });
  }
});
