import { expect, type Page } from "@playwright/test";
import { choosePlan, goTo, test } from "./sign-in";

test.describe.configure({ mode: "parallel" });

/** Holds one kind of save until the test lets it go, as a slow line does. */
async function hold(page: Page, route: string) {
  let go = () => {};
  const held = new Promise<void>((done) => { go = done; });
  await page.route(`**${route}`, async (r) => { if (r.request().method() === "POST") await held; await r.continue(); });
  return go;
}

test("a company that is saved after its form was closed opens no page", async ({ page }) => {
  const name = `Tern Boat Yard ${Date.now()}`, go = await hold(page, "/v1/companies");
  await page.goto("/companies");
  await page.getByRole("button", { name: "Add a company" }).click();
  const form = page.getByRole("dialog");
  await form.getByLabel("Name").fill(name);
  await form.getByRole("button", { name: "Add company" }).click();
  await form.getByRole("button", { name: "Close" }).click();
  await form.getByRole("button", { name: "Leave" }).click();
  await expect(form).toHaveCount(0);
  go();
  await expect(page.getByText(`${name} added.`)).toBeVisible();
  await expect(page).toHaveURL(/\/companies$/);
  await expect(page.getByRole("heading", { level: 1, name: "Companies" })).toBeVisible();
});

test("a room that is saved after its page was left brings nobody back", async ({ page }) => {
  const name = `Tern Room ${Date.now()}`, go = await hold(page, "/v1/spaces");
  await page.goto("/schedule-setup");
  await page.getByRole("link", { name: "Rooms", exact: true }).click();
  await page.getByRole("button", { name: "Add a room" }).click();
  const form = page.getByRole("dialog");
  await form.getByLabel("Name").fill(name);
  await form.getByRole("button", { name: "Add room" }).click();
  await page.goBack();
  await expect(form).toHaveCount(0);
  await page.getByRole("link", { name: "Clubs", exact: true }).first().click();
  await expect(page).toHaveURL(/\/settings\/clubs$/);
  go();
  await expect(page.getByText(`${name} is added.`)).toBeVisible();
  await expect(page).toHaveURL(/\/settings\/clubs$/);
});

/** Adds something, or fails with what Harbor answered. */
async function add<T>(page: Page, path: string, data: object) {
  const reply = await page.request.post(path, { headers: { "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() }, data });
  expect(reply.status(), `POST ${path}: ${await reply.text()}`).toBe(201);
  return (await reply.json()) as T;
}
async function harbour(page: Page) {
  const clubs = (await (await page.request.get("/v1/clubs")).json()) as { id: string; name: string }[];
  return clubs.find((c) => c.name === "Tidewater Harbour")!.id;
}
const someone = async (page: Page, last: string) => add<{ id: string; last_name: string }>(page, "/v1/people", { first_name: "Tern", last_name: `${last} ${Date.now()}`, home_club_id: await harbour(page) });

test("a new rule that is saved late leaves the next one alone", async ({ page }) => {
  const name = `Tern leaving ${Date.now()}`, go = await hold(page, "/v1/content");
  await page.goto("/rules?view=cancel_policy");
  const adding = page.getByRole("main").getByRole("button", { name: /^(Add|New)/ }).first(), form = page.getByRole("dialog"), field = form.getByLabel("Name");
  await adding.click();
  await field.fill(name);
  await form.getByRole("button", { name: "Start a draft" }).click();
  await form.getByRole("button", { name: "Close" }).click();
  await form.getByRole("button", { name: "Leave" }).click();
  await expect(form).toHaveCount(0);
  await adding.click();
  await field.fill("The next one");
  go();
  await expect(page.getByText(`${name} is added as a draft.`)).toBeVisible();
  await expect(field).toHaveValue("The next one");
  await expect(page).toHaveURL(/\/rules\?view=cancel_policy$/);
});

test("what was typed in a rule stays when the save fails, and is saved when its page is left", async ({ page }) => {
  const name = `Tern refund ${Date.now()}`, { id } = await add<{ id: string }>(page, "/v1/content", { kind: "cancel_policy", values: { name } });
  await page.goto(`/rules/cancel_policy/${id}`);
  const days = page.getByRole("textbox", { name: "Full refund" }), save = page.getByRole("button", { name: "Save draft" });
  await days.fill("21");
  await page.route(`**/v1/content/${id}/draft`, (r) => r.abort(), { times: 1 });
  await save.click();
  await expect(page.locator(".rule form footer .problem")).toBeVisible();
  await expect(days).toHaveValue("21");
  await expect(save).toBeEnabled();
  await goTo(page, "Members", "Members");
  await expect(page.getByText(`${name} is saved as a draft.`)).toBeVisible();
  await expect(page).toHaveURL(/\/members$/);
  await page.goBack();
  await expect(days).toHaveValue("21");
  await expect(save).toBeDisabled();
});

test("a freeze at the desk that is saved late leaves the next form alone", async ({ page }) => {
  const person = await someone(page, "Firth"), club = await harbour(page);
  await page.goto(`/members/join?person=${person.id}`);
  await choosePlan(page, "One Club");
  await page.getByLabel("Why they join").fill("Walked in");
  await page.getByRole("button", { name: "Start the membership" }).click();
  await expect(page.getByRole("heading", { level: 1, name: person.last_name })).toBeVisible();
  await page.evaluate((id) => localStorage.setItem("harbor-club", id), club);
  const go = await hold(page, "/v1/memberships/*/changes");
  await page.goto("/desk");
  await page.getByRole("combobox", { name: "Scan a card or type a name" }).fill(person.last_name);
  await page.getByRole("option", { name: person.last_name }).click();
  const card = page.getByRole("article", { name: `Tern ${person.last_name}` }), box = page.getByRole("dialog");
  await card.getByRole("button", { name: /^Freeze/ }).click();
  await box.getByRole("group", { name: "Reason" }).getByRole("radio").first().check();
  await box.getByRole("button", { name: /^Freeze to / }).click();
  await box.getByRole("button", { name: "Close" }).click();
  await box.getByRole("button", { name: "Leave" }).click();
  await expect(box).toHaveCount(0);
  await card.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "End the membership", exact: true }).click();
  await box.getByLabel("Note").fill("Moves in spring");
  go();
  await expect(page.getByText(/membership is frozen to/)).toBeVisible();
  await expect(card.locator(".answer-said")).toContainText("is frozen until");
  await expect(box.getByLabel("Note")).toHaveValue("Moves in spring");
});

test("why somebody pays no joining fee stays when the answer is lost, and the second press is the same sale", async ({ page }) => {
  const person = await someone(page, "Fee");
  // No plan of the test club has a fee, so it is put into what the server says, and taken out of what it is sent.
  await page.route("**/v1/memberships/preview", async (r) => {
    const { leave_out_joining_fee: out, ...body } = r.request().postDataJSON(), answer = await r.fetch({ postData: body }), seen = await answer.json();
    await r.fulfill({ response: answer, json: answer.ok() ? { ...seen, joining_fee: { amount_minor: 5_000, currency: seen.currency, paid_by: "", left_out: Boolean(out) } } : seen });
  });
  const sent: { key: string; why: string; reason: string }[] = [];
  await page.route("**/v1/memberships", async (r) => {
    const { leave_out_joining_fee: why, shown_joining_fee: _, ...body } = r.request().postDataJSON();
    sent.push({ key: r.request().headers()["idempotency-key"]!, why, reason: body.reason });
    if (sent.length === 1) await r.abort(); else await r.continue({ postData: body });
  });
  await page.goto(`/members/join?person=${person.id}`);
  await choosePlan(page, "One Club");
  await page.getByLabel("Why they join").fill("Walked in");
  await page.getByLabel("Without the joining fee").check();
  const why = page.getByLabel("Why without the fee"), start = page.getByRole("button", { name: "Start the membership" });
  await why.fill("A friend of the club");
  await start.click();
  await expect.poll(() => sent.length).toBe(1);
  await expect(start).toBeEnabled();
  await expect(why).toHaveValue("A friend of the club");
  await expect(page.getByLabel("Why they join")).toHaveValue("Walked in");
  await start.click();
  await expect(page.getByRole("heading", { level: 1, name: person.last_name })).toBeVisible();
  const same = { key: sent[0]!.key, why: "A friend of the club", reason: "Walked in" };
  expect(sent).toEqual([same, same]);
  // The price can still be on its way, and its answer is gone once the page is closed.
  await page.unrouteAll({ behavior: "wait" });
});
