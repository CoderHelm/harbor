import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { link } from "./sign-in";

test("staff let a website in, change it and switch it off", async ({ page }) => {
  const name = `Tidewater shop ${Date.now()}`;
  await page.goto(link());
  await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
  await page.goto("/developers");
  await page.getByRole("link", { name: "Add a website or app" }).click();
  await page.getByRole("textbox", { name: "Name" }).fill(name);
  await page.getByLabel("Addresses of the site").fill("https://shop.example.com/cart");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  // What is wrong is said beside the field, and nothing typed is lost.
  await expect(page.getByText("leave out everything after the host. Write https://shop.example.com.")).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Name" })).toHaveValue(name);
  await page.getByLabel("Addresses of the site").fill("https://shop.example.com");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
  await expect(page.getByText(/^hbp_/)).toBeVisible();

  await page.getByLabel("Bookings, and booking a class").check();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Saved.")).toBeVisible();
  await page.reload();
  await expect(page.getByLabel("Bookings, and booking a class")).toBeChecked();

  await page.getByRole("button", { name: "Switch it off" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Switch it off" }).click();
  await expect(page).toHaveURL(/\/developers$/);
  await expect(page.getByRole("table").getByText(name)).toHaveCount(0);
});

for (const colorScheme of ["light", "dark"] as const) {
  test(`staff say who is an adult and sign a member out everywhere, ${colorScheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    await page.goto(link());
    await expect(page.getByRole("heading", { name: "Needs attention" })).toBeVisible();
    const made = await page.request.post("/v1/people", { headers: { "x-harbor-request": "1" }, data: { first_name: "Una", last_name: `Vale ${Date.now()}` } });
    const { id } = (await made.json()) as { id: string };
    let signedIn = [
      { id, app: "Tidewater website", device: "Safari on iPhone", signed_in_at: "2030-01-30T15:00:00Z", last_used_at: "2030-01-31T15:00:00Z" },
      { id: `${id.slice(0, -1)}x`, app: "Tidewater website", device: "Chrome on Mac", signed_in_at: "2030-01-12T15:00:00Z", last_used_at: null },
    ];
    await page.route(`**/v1/people/${id}/sign-ins`, async (route) => {
      if (route.request().method() === "GET") return route.fulfill({ json: signedIn });
      signedIn = [];
      return route.fulfill({ status: 204 });
    });
    const look = async (name: string) => {
      for (const width of [1440, 390]) {
        await page.setViewportSize({ width, height: 900 });
        await page.screenshot({ path: `shots/${name}-${width}-${colorScheme}.png`, fullPage: true });
        expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `sideways scroll at ${width}`).toBeLessThanOrEqual(0);
        const { violations } = await new AxeBuilder({ page }).analyze();
        expect.soft(violations.map((v) => `${width}: ${v.id} ${v.nodes[0]?.html.slice(0, 160)}`)).toEqual([]);
      }
    };
    await page.goto(`/members/${id}`);
    await expect(page.getByText("Counts as an adult")).toBeVisible();
    await expect(page.getByText("Safari on iPhone")).toBeVisible();
    await look("a-member-signed-in");

    await page.getByRole("button", { name: "Adult or child?" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("Answer").selectOption("no");
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(dialog.getByText("Write how you know.")).toBeVisible();
    await look("saying-who-is-an-adult");
    await dialog.getByLabel("How do you know?").fill("A parent called");
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(page.getByText("Counts as a child, as staff said")).toBeVisible();

    await page.getByRole("button", { name: "Sign out everywhere" }).click();
    await look("signing-a-member-out");
    await dialog.getByRole("button", { name: "Sign out everywhere" }).click();
    await expect(page.getByRole("heading", { name: "Signed in on" })).toHaveCount(0);
    await page.getByRole("link", { name: "History" }).click();
    await expect(page.getByRole("row", { name: /Said they are a child.*A parent called/ })).toBeVisible();
  });
}

test("whoever came to pay from the club's own site finds the way back there", async ({ page }) => {
  let state = "new";
  await page.route("**/v1/method-links/*", (route) => {
    const back = route.request().url().endsWith("/way-back");
    return route.fulfill({ json: back ? { url: "https://www.example.com/account" } : { club: "Tidewater Harbour", what: "pay", kind: "card", state, url: null, words: null, amount_minor: 28900, currency: "USD" } });
  });
  const link = page.getByRole("link", { name: "Back to www.example.com" });
  await page.goto("/pay#a-secret");
  await expect(page.getByRole("heading", { name: "Pay $289.00" })).toBeVisible();
  await expect(link).toHaveAttribute("href", "https://www.example.com/account");
  // The provider sends them here without the secret.
  state = "done";
  await page.goto("about:blank");
  await page.goto("/pay");
  await expect(page.getByRole("heading", { name: "Thank you, this is paid" })).toBeVisible();
  await expect(link).toBeVisible();
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({ path: `shots/paid-and-back-${width}.png` });
    expect((await new AxeBuilder({ page }).analyze()).violations.map((v) => v.id)).toEqual([]);
  }
});
