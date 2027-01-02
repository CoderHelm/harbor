import { expect, test } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";
import { NOW } from "./world";

const id = "0190a000-0000-7000-8000-000000000001";
type Invitation = { state: string; sent_at: string | null; works_until: string | null; again_after?: string };
const iris = { id, name: "Iris Vale", email: "iris.vale@tidewater.example.com", state: "invited", number: null, version: 1, added_at: "2026-12-10T15:00:00Z", open_sessions: 0, last_seen_at: null, last_sign_in_at: null, group_roles: [], roles: [{ role_id: "role-desk", clubs: null }], ways: [], has_directory: false, two_step: null };
const was: Invitation = { state: "ended", sent_at: "2026-12-10T15:00:00Z", works_until: "2026-12-17T15:00:00Z" };
const full = "The invitation was not sent. Amazon Cognito sends at most 50 emails a day for an AWS account, and today's are used up.";

test("an invitation that ran out is sent again, and the page says what became of it", async ({ page }) => {
  let [invitation, problem, sent]: [Invitation, string | null, number] = [was, null, 0];
  await world(page, { role: "administrator" });
  await page.route("**/v1/session/options", (route) => route.fulfill({ json: { links: false, ways: [{ id: "password", kind: "password", name: "Email and password" }] } }));
  await page.route(`**/v1/staff/${id}`, (route) => route.fulfill({ json: { ...iris, invitation, problem } }));
  await page.route(`**/v1/staff/${id}/invitation`, (route) => {
    sent++;
    [invitation, problem] = [{ ...was, state: "sending" }, null];
    return route.fulfill({ status: 202, json: { ...iris, invitation, problem } });
  });
  await page.route(`**/v1/staff/${id}/passkeys`, (route) => route.fulfill({ json: [] }));
  await page.goto(`/settings/staff/${id}`);
  const row = page.locator("section").filter({ has: page.getByRole("heading", { name: "Invitation", exact: true }) });
  await expect(row).toContainText("The invitation ran out on Dec 17, ");
  const looks = async (what: string) => {
    for (const width of [390, 1440, 1728]) {
      await page.setViewportSize({ width, height: 900 });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${what} at ${width}`).toBeLessThanOrEqual(0);
      expect((await problems(page)).map((v) => `${what} ${width}: ${v}`)).toEqual([]);
      if (process.env.INVITATION_PICTURES) await page.screenshot({ path: `${process.env.INVITATION_PICTURES}/${what}-${width}.png` });
    }
  };
  await looks("ended");

  // AWS sends no more today. The page finds that out by itself, and the button comes back.
  await row.getByRole("button", { name: "Send again" }).click();
  await expect(row).toContainText("On its way");
  await expect(row.getByRole("button")).toHaveCount(0);
  [invitation, problem] = [{ ...was, state: "not_sent", again_after: `${NOW}T23:30:00Z` }, full];
  // The time of today is a time, in the words of the page. Tomorrow has its day too, and once it has passed there is no wait.
  await expect(row).toContainText(new RegExp(`${full} Send it again after \\d{1,2}:30\\s[AP]M\\.`));
  await looks("not-sent-today");
  invitation = { ...invitation, again_after: "2026-12-25T09:00:00Z" };
  await page.reload();
  await expect(row).toContainText(new RegExp(`${full} Send it again after Dec 2\\d, \\d{1,2}:00\\s[AP]M\\.`));
  await looks("not-sent");

  await row.getByRole("button", { name: "Send again" }).click();
  await expect(row).toContainText("On its way");
  [invitation, problem] = [{ state: "sent", sent_at: `${NOW}T22:50:00Z`, works_until: "2026-12-30T22:50:00Z" }, null];
  await expect(row).toContainText("It works until Dec 30, ");
  await looks("sent");
  expect(sent).toBe(2);

  // From before Harbor wrote the day down. No day is made up for it.
  invitation = { state: "sent", sent_at: null, works_until: null };
  await page.reload();
  await expect(row).toContainText("Sent. Harbor did not keep the day.");
  await expect(row.getByRole("button", { name: "Send again" })).toBeVisible();
});
