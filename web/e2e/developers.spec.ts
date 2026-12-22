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
