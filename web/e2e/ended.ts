import { expect, type Page } from "@playwright/test";
import { goTo } from "./sign-in";

/** What somebody does last on a page whose session has ended, and the address they are on or wanted. */
type Last = { name: string; open: string; ready: (page: Page) => Promise<void>; act: (page: Page) => Promise<unknown>; back: string };

export const lasts: Last[] = [
  { name: "goes to another page", open: "/members", ready: (p) => expect(p.getByRole("heading", { level: 1, name: "Members" })).toBeVisible(), act: (p) => goTo(p, "Members", "Companies"), back: "/companies" },
  {
    name: "presses save",
    open: "/members",
    ready: async (p) => {
      await p.getByRole("button", { name: "Add a member" }).click();
      await p.getByRole("dialog").getByLabel("First name").fill("Wren");
      await p.getByRole("dialog").getByLabel("Last name").fill("Ended");
    },
    act: (p) => p.getByRole("dialog").getByRole("button", { name: "Add member" }).click(),
    back: "/members",
  },
  { name: "loads the page again", open: "/companies", ready: (p) => expect(p.getByRole("heading", { level: 1, name: "Companies" })).toBeVisible(), act: (p) => p.reload(), back: "/companies" },
  {
    name: "looks somebody up at the front desk",
    open: "/desk",
    ready: (p) => expect(p.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused(),
    act: (p) => p.keyboard.type("Almeida"),
    back: "/desk",
  },
  { name: "loads the front desk again", open: "/desk", ready: (p) => expect(p.getByRole("combobox", { name: "Scan a card or type a name" })).toBeFocused(), act: (p) => p.reload(), back: "/desk" },
];

/** The front desk works at one club, so one has to be chosen. */
export const atOneClub = (page: Page) => page.evaluate(async () => {
  const clubs = (await (await fetch("/v1/clubs")).json()) as { id: string; name: string }[];
  localStorage.setItem("harbor-club", clubs.find((c) => c.name === "Tidewater Foundry")!.id);
});

/** Does it, and sees that the way in stands soon and that the server was not asked who this is over and over. */
export async function shown(page: Page, act: () => Promise<unknown>, heading: string) {
  let asked = 0;
  const count = (r: { url: () => string }) => { if (new URL(r.url()).pathname === "/v1/session") asked++; };
  page.on("request", count);
  await act();
  await expect(page.getByRole("heading", { level: 1, name: heading })).toBeVisible({ timeout: 5000 });
  await page.waitForTimeout(1000);
  await expect(page).toHaveURL("/sign-in");
  await expect(page.getByText("Sign in to continue.")).toHaveCount(0);
  page.off("request", count);
  expect(asked, "how often the server was asked who this is").toBeLessThanOrEqual(3);
}
