import { expect } from "@playwright/test";
import type { components } from "../src/schema";
import { sound } from "./pictures";
import { test } from "./sign-in";

type Schemas = components["schemas"];

const link = (state: string): Schemas["LinkPage"] => ({ club: "Tidewater Harbour", what: "pay", kind: "card", state, amount_minor: 6_244, currency: "USD" });

/** The states that only a provider or the time brings about. A whole purchase is in paying-online.spec.ts. Expired is a link that Harbor answers for no more. */
const ends: Record<string, { answer: Schemas["LinkPage"] | null; title: string; says: RegExp; also?: RegExp; choose?: number; button?: string }> = {
  "on its way": { answer: link("on_its_way"), title: "Your payment is on its way", says: /Please do not pay again/ },
  closing: { answer: link("closing"), title: "The payment page is closed", says: /If you did not, you owe nothing/, also: /We are checking that nothing was paid\. After that you can choose again on/ },
  closed: { answer: link("closing"), title: "The payment page is closed", says: /If you did not, you owe nothing/, also: /We are checking that nothing was paid\. You can choose again on the club's site at \d+:\d\d [AP]M\./, choose: 36 },
  "no page": { answer: link("failed"), title: "Pay $62.44", says: /could not be opened. Try again/, button: "Pay $62.44" },
  expired: { answer: null, title: "This link no longer works", says: /The time to pay for One Club is over/ },
};

for (const colorScheme of ["light", "dark"] as const) {
  for (const [name, { answer, title, says, also, choose, button }] of Object.entries(ends)) {
    test(`the page to pay for a membership, ${name}, ${colorScheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
      const from: Schemas["WayBack"] = { club: "Tidewater Harbour", url: "https://www.example.com/account", buys: "One Club", begun: false, choose_at: choose ? new Date(Date.now() + choose * 60_000).toISOString() : null };
      await page.route("**/v1/method-links/way-back", (route) => route.fulfill({ json: from }));
      await page.route("**/v1/method-links/read", (route) =>
        answer ? route.fulfill({ json: answer }) : route.fulfill({ status: 404, json: { type: "not_found", status: 404, detail: "There is no link with that id." } }));
      await page.goto("/pay#a-secret");
      await expect(page.getByRole("heading", { level: 1, name: title })).toBeVisible();
      await expect(page.getByText(says)).toBeVisible();
      if (also) await expect(page.getByText(also)).toBeVisible();
      await expect(page.getByRole("banner")).toHaveText("Tidewater Harbour");
      await expect(page).toHaveTitle(`${title} · Tidewater Harbour`);
      await expect(page.getByRole("link", { name: "Back to www.example.com" })).toHaveAttribute("href", "https://www.example.com/account");
      if (button) await expect(page.getByRole("button", { name: button, exact: true })).toBeVisible();
      else await expect(page.getByRole("button")).toHaveCount(0);
      expect(page.url()).not.toContain("secret");
      await sound(page, `page to pay ${name} ${colorScheme}`);
    });
  }
}
