import { expect, test, type Page } from "@playwright/test";
import { problems } from "../readable";
import { world } from "./open";

const id = "0190a000-0000-7000-8000-0000000000d1", name = (n: number) => `${["kq3x7vd1m2", "w8p0c5rtza", "e2y6n4hbfu"][n]}._domainkey.tidewater.example.com`;
const records = [0, 1, 2].map((n) => ({ name: name(n), value: `${name(n).split(".")[0]}.dkim.amazonses.com`, seen: null as string | null }));
const account = { everyone: false, sending: true, a_day: 200, review: null as string | null, region: "us-east-1" };
const fresh = { id, domain: "tidewater.example.com", state: "asking", busy: true, records: [] as typeof records, zone: null as string | null, account: null as typeof account | null, problem: null as string | null, checked_at: null as string | null };

async function looks(page: Page, what: string) {
  for (const width of [390, 1440, 1728]) {
    await page.setViewportSize({ width, height: 1000 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth), `${what} at ${width}`).toBeLessThanOrEqual(0);
    expect((await problems(page)).map((v) => `${what} ${width}: ${v}`)).toEqual([]);
    if (process.env.DOMAIN_PICTURES) await page.screenshot({ path: `${process.env.DOMAIN_PICTURES}/${what}-${width}.png` });
  }
}

test("the domain of the club is set up from its name to the first test", async ({ page }) => {
  let domains: (typeof fresh)[] = [], adapters: object[] = [], tested = 0;
  const did: string[] = [], now = (change: Partial<typeof fresh>) => { domains = [{ ...fresh, ...domains[0], ...change }]; };
  await world(page, { role: "administrator" });
  await page.route("**/v1/message-rules*", (r) => r.fulfill({ status: 404, json: { title: "x", status: 404, detail: "x" } }));
  await page.route("**/v1/message-setup", (r) => r.fulfill({ json: { address: "https://harbor.tidewater.example.com", links: {}, language: "en", version: 1 } }));
  await page.route("**/v1/message-stops", (r) => r.fulfill({ json: [] }));
  await page.route("**/v1/message-adapters", (r) => {
    if (r.request().method() === "GET") return r.fulfill({ json: adapters });
    const adapter = { id: "0190a000-0000-7000-8000-0000000000a1", channel: "email", url: null, switched_on: true, links_by: null, version: 1, ...r.request().postDataJSON() };
    adapters = [adapter];
    return r.fulfill({ status: 201, json: { adapter, secret: null } });
  });
  await page.route("**/v1/message-adapters/*/check", (r) => r.fulfill({ json: { asked_at: "2026-12-23T22:50:00Z", read_at: "2026-12-23T22:50:05Z", domain: "tidewater.example.com", found: [{ name: "DKIM", state: "good", says: "Amazon SES signs every email from this domain." }] } }));
  await page.route("**/v1/sending-domains", (r) => {
    if (r.request().method() === "GET") return r.fulfill({ json: { can: true, domains } });
    did.push(`add ${r.request().postDataJSON().domain}`);
    now({});
    return r.fulfill({ status: 202, json: domains[0] });
  });
  await page.route(`**/v1/sending-domains/${id}/*`, (r) => {
    did.push(r.request().url().split("/").pop()!);
    now({ busy: true });
    return r.fulfill({ status: 202, json: domains[0] });
  });
  await page.route("**/v1/message-kinds/welcome/test", (r) => { tested++; expect(r.request().postDataJSON()).toEqual({ language: "en", dark: false }); return r.fulfill({ status: 201, json: { id: "1", address: "grace@tidewater.example.com" } }); });
  await page.goto("/messages/setup");
  const part = page.locator("section").filter({ has: page.getByRole("heading", { name: "Your domain", exact: true }) });
  await part.scrollIntoViewIfNeeded();
  await looks(page, "begin");

  await part.getByRole("button", { name: "Add your domain" }).click();
  await page.getByRole("textbox", { name: "Domain" }).fill("tidewater.example.com");
  await page.getByRole("dialog").getByRole("button", { name: "Add", exact: true }).click();
  await expect(part).toContainText("Setting it up");
  // The page finds out by itself. The domain is in the zone of this Harbor, so Harbor can add the records.
  now({ state: "waiting", busy: false, records, account, zone: "example.com", checked_at: "2026-12-23T22:50:00Z" });
  await expect(part.getByLabel("Name 1", { exact: true })).toHaveValue(name(0));
  await expect(part).toContainText("Harbor can add these records to the Route 53 zone example.com.");
  await part.getByRole("heading", { name: "tidewater.example.com" }).scrollIntoViewIfNeeded();
  await looks(page, "records");

  await part.getByRole("button", { name: "Add the records" }).click();
  const sure = page.getByRole("dialog");
  for (const r of records) await expect(sure).toContainText(r.name);
  await expect(sure).toContainText("They go into the Route 53 zone example.com as CNAME records.");
  await looks(page, "sure");
  await sure.getByRole("button", { name: "Add the records" }).click();
  await expect(sure).toHaveCount(0);

  // Added by hand, one of them got the domain twice.
  now({ busy: false, zone: null, records: records.map((r, n) => ({ ...r, seen: ["there", "twice", "missing"][n]! })) });
  await expect(part).toContainText("Record 1: Found");
  await expect(part).toContainText("Enter only w8p0c5rtza._domainkey as the name.");
  await expect(part).toContainText("Record 3: Not found yet");
  await expect(part.getByRole("button", { name: "Add the records" })).toHaveCount(0);
  await looks(page, "missing");

  // Verified, and AWS lets it write to nobody else yet.
  await part.getByRole("button", { name: "Check again" }).click();
  now({ busy: false, state: "verified" });
  await expect(part).toContainText("Email reaches only addresses that are verified in Amazon SES.");
  await expect(part.getByRole("link", { name: "Amazon SES console" })).toHaveAttribute("href", "https://us-east-1.console.aws.amazon.com/ses/home?region=us-east-1#/account");
  await looks(page, "sandbox");
  await part.getByRole("button", { name: "Check again" }).click();
  now({ busy: false, account: { ...account, everyone: true, a_day: 50_000, review: "GRANTED" } });
  await expect(part).toContainText("Harbor can write to anyone, up to 50,000 emails a day.");

  await part.getByRole("button", { name: "Add a sender" }).click();
  await expect(page.getByRole("textbox", { name: "From" })).toHaveValue("hello@tidewater.example.com");
  await page.getByRole("textbox", { name: "From" }).fill("Tidewater <hello@tidewater.example.com>");
  await page.getByRole("dialog").getByRole("button", { name: "Add", exact: true }).click();
  await part.getByRole("button", { name: "Send me a test" }).click();
  await expect(page.getByText("Test sent to grace@tidewater.example.com.")).toBeVisible();
  await looks(page, "ready");
  expect(tested).toBe(1);
  expect(did).toEqual(["add tidewater.example.com", "records", "check", "check"]);

  // The check of the sender asks for no name of a key.
  await page.locator("section").filter({ has: page.getByRole("heading", { name: "Ways to send" }) }).getByRole("button", { name: "Check", exact: true }).click();
  await expect(page.getByRole("dialog")).toContainText("trusted?");
  await expect(page.getByLabel("Name of the key")).toHaveCount(0);
});
