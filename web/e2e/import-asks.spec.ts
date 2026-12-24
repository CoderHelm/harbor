import { expect, type Page } from "@playwright/test";
import type { components } from "../src/schema";
import { test } from "./sign-in";

type Schemas = components["schemas"];

// A person says yes to money by what this page shows. So the names, the amounts and the sum on it are held against
// the files that were sent and against what the server says, also for the rows behind Show more.
const stamp = `${Date.now()}`, last = `Asker${stamp}`, club = `Tidewater Page ${stamp}`, source = `page-${stamp}`;
const many = 120, title = "New memberships Harbor would charge for";
const today = () => new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeZone: "America/New_York" }).format(new Date());
/** The last day of the month before the current one, up to which the old system billed. */
const billed = () => { const [y, m] = today().split("-").map(Number); return new Date(Date.UTC(y!, m! - 1, 0)).toISOString().slice(0, 10); };
const headers = () => ({ "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() });

/** One without a last billed day, one for somebody who has the plan already, and all others are plain. */
const unsaid = 7, twice = 113;
const price = (n: number) => 10_000 + 7 * n;
const amount = (minor: number) => `${Math.floor(minor / 100)}.${String(minor % 100).padStart(2, "0")}`;
const files = (memberships: boolean) => {
  const all = [...Array(many).keys()];
  const sent: Record<string, string> = {
    "harbor.json": JSON.stringify({ format: "harbor-import", version: 1, source }),
    "clubs.csv": `id,name,time_zone,currency,country\nC1,${club},America/New_York,USD,US\n`,
    "plans.csv": `id,name,billing_cadence\nL1,Page Club ${stamp},monthly\n`,
    "people.csv": `id,first_name,last_name,birth_date\n${all.map((n) => `P${n},Ada${n},${last},1980-02-03\n`).join("")}`,
  };
  if (memberships) {
    sent["memberships.csv"] = `id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n${all.map((n) => `M${n},L1,C1,P${n},active,${n === unsaid ? today() : "2024-02-01"},${n === unsaid ? "" : billed()},${amount(price(n))},USD\n`).join("")}`;
    sent["membership_people.csv"] = `id,membership_id,person_id\n${all.map((n) => `MP${n},M${n},P${n}\n`).join("")}`;
  }
  return sent;
};

async function read<T>(page: Page, path: string) {
  const reply = await page.request.get(path);
  expect(reply.status(), `GET ${path}: ${await reply.text()}`).toBe(200);
  return (await reply.json()) as T;
}
async function write<T>(page: Page, path: string, data: object) {
  const reply = await page.request.post(path, { headers: headers(), data });
  expect(reply.ok(), `POST ${path}: ${reply.status()} ${await reply.text()}`).toBe(true);
  return (await reply.json()) as T;
}
async function becomes(page: Page, id: string, state: string) {
  await expect.poll(async () => (await read<Schemas["Import"]>(page, `/v1/imports/${id}`)).state, { timeout: 60_000 }).toBe(state);
  return read<Schemas["Import"]>(page, `/v1/imports/${id}`);
}
/** Sends files and has every row checked. */
async function send(page: Page, sent: Record<string, string>) {
  const named = Object.entries(sent).map(([name, text]) => ({ name, size: Buffer.byteLength(text) }));
  const made = await write<{ id: string; files: { name: string; url: string }[] }>(page, "/v1/imports", { files: named });
  for (const f of made.files) {
    const reply = await page.request.put(f.url, { headers: { "x-harbor-request": "1" }, data: Buffer.from(sent[f.name]!) });
    expect(reply.ok(), `${f.name}: ${reply.status()} ${await reply.text()}`).toBe(true);
  }
  await write(page, `/v1/imports/${made.id}/check`, {});
  return becomes(page, made.id, "ready");
}

const waiting = (counts: Schemas["Counts"][] | null | undefined) => (counts ?? []).flatMap((c) => c.waiting ?? []);
const dollars = (minor: number) => new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(minor / 100);
const day = (text: string) => new Intl.DateTimeFormat("en-US", { dateStyle: "medium", timeZone: "UTC" }).format(new Date(`${text}T00:00:00Z`));

type Shown = { number: string; person: string; plan: string; billed: string; other: string; price: string; answer: string };
const byNumber = (a: Shown, b: Shown) => a.number.localeCompare(b.number);

/** The list as somebody reads it who presses Show more until there is no more. */
async function shown(page: Page) {
  const section = page.locator("section", { has: page.getByRole("heading", { name: title }) });
  const rows = section.locator("table tbody tr");
  await expect(rows.first()).toBeVisible();
  while (await section.getByRole("button", { name: "Show more" }).count()) await section.getByRole("button", { name: "Show more" }).click();
  const list = await rows.evaluateAll((all) => all.map((row) => {
    const first = (e: Element | null | undefined) => e?.firstChild?.textContent?.trim() ?? "";
    const cells = [...row.querySelectorAll("td")];
    return { number: first(cells[0]), person: first(row.querySelector("th")), plan: first(row.querySelector("th small")), billed: first(cells[1]), other: first(cells[2]), price: first(cells[3]), answer: row.querySelector("select")?.value ?? "no choice" };
  }));
  return { section, list: list.sort(byNumber) };
}

/** What the page has to say, from the rows of the server. */
const right = (rows: Schemas["Arrival"][]): Shown[] =>
  rows.map((r) => ({ number: r.number, person: r.person, plan: r.plan, billed: r.billed_through ? day(r.billed_through) : "Not in the files", other: r.other ?? "", price: dollars(r.amount_minor), answer: "" })).sort(byNumber);

test.setTimeout(180_000);
test.use({ locale: "en-US" });

test("the page asks about exactly the memberships and the money that wait", async ({ page }) => {
  // The club comes first, and one membership is sold in it, so that Harbor is the one who charges there.
  const club1 = await send(page, files(false));
  await write(page, `/v1/imports/${club1.id}/load`, { overwrite: false });
  await becomes(page, club1.id, "done");
  const at = (await read<{ id: string; name: string }[]>(page, "/v1/clubs")).find((c) => c.name === club)!;
  const plan = (await read<{ id: string; name: string }[]>(page, "/v1/plans")).find((p) => p.name === `Page Club ${stamp}`)!;
  const found = await read<Schemas["PersonPage"]>(page, `/v1/people?search=${encodeURIComponent(`Ada${twice} ${last}`)}`);
  expect(found.people, "the one who has a membership already").toHaveLength(1);
  const holder = found.people[0]!.id;
  await write(page, "/v1/memberships", { plan_id: plan.id, club_id: at.id, holder_id: holder, payer_id: holder, reason: "Walked in", price_minor: price(twice), price_reason: "staff_override" });

  const sent = await send(page, files(true));
  const waits = waiting(sent.preview);
  // What the server says is what the files say. Otherwise the page would only repeat a mistake.
  expect(waits.map((w) => [w.number, w.person, w.amount_minor]).sort(), "THE SERVER LEAVES SOMEBODY OUT").toEqual([...Array(many).keys()].map((n) => [`M${n}`, `Ada${n} ${last}`, price(n)]).sort());
  expect(waits.filter((w) => w.other).map((w) => w.number)).toEqual([`M${twice}`]);
  expect(waits.filter((w) => !w.billed_through).map((w) => w.number)).toEqual([`M${unsaid}`]);
  const plain = waits.filter((w) => w.number !== `M${twice}` && w.number !== `M${unsaid}`);
  const sum = dollars([...Array(many).keys()].filter((n) => n !== twice && n !== unsaid).reduce((all, n) => all + price(n), 0));

  await page.goto(`/move/${sent.id}`);
  let { section, list } = await shown(page);
  expect(list, "THE PAGE SHOWS OTHER MEMBERSHIPS THAN WAIT").toEqual(right(waits));
  await expect(section, "THE SUM IS WRONG").toContainText(`${plain.length} of them have a last billed day and nobody on the same plan already. They come to ${sum} a month.`);
  await expect(section.getByRole("button", { name: "Save answers" })).toBeDisabled();

  // One press answers for those of the sum and for nobody else.
  await section.getByRole("button", { name: `Charge for these ${plain.length}` }).click();
  const chosen = (await shown(page)).list.filter((r) => r.answer).map((r) => r.number);
  expect(chosen, "SOMEBODY IS CHARGED WHO IS NOT IN THE SUM").toEqual(plain.map((w) => w.number).sort((a, b) => a.localeCompare(b)));

  // Nobody saves the answers, and the rest is loaded. All still wait, and the page still says so.
  await page.reload();
  await write(page, `/v1/imports/${sent.id}/load`, { overwrite: false });
  const done = await becomes(page, sent.id, "done");
  expect(waiting(done.counts).map((w) => w.number).sort(), "A MEMBERSHIP CAME IN WITHOUT A YES").toEqual(waits.map((w) => w.number).sort());
  await page.goto(`/move/${sent.id}`);
  ({ section, list } = await shown(page));
  expect(list, "AFTER LOADING THE PAGE SHOWS OTHER MEMBERSHIPS THAN WAIT").toEqual(right(waiting(done.counts)));
  await expect(section, "AFTER LOADING THE SUM IS WRONG").toContainText(`They come to ${sum} a month.`);
  await expect(section).toContainText("Your answers count when you send the files again.");
});
