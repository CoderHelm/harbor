import { chromium, expect, type Page } from "@playwright/test";
import { film, type Kind, seen } from "./codes";
import { base, test } from "./sign-in";

type Card = { person_id: string; first_name: string; last_name: string; decision: { allowed: boolean } };
const asks = { "x-harbor-request": "1" };

/** Opens the desk in a browser whose camera sees one code, presses the button, and gives the page to `then`. */
async function sees(page: Page, club: string, kind: Kind, text: string, file: string, then: (desk: Page) => Promise<void>) {
  film(file, seen(kind, text));
  const browser = await chromium.launch({ args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", `--use-file-for-fake-video-capture=${file}`] });
  try {
    const desk = await (await browser.newContext({ baseURL: base, storageState: await page.context().storageState() })).newPage(), trouble: string[] = [];
    desk.on("pageerror", (e) => trouble.push(e.message));
    desk.on("console", (m) => { if (/Content Security Policy|Permissions policy/i.test(m.text())) trouble.push(m.text()); });
    await desk.addInitScript((id) => localStorage.setItem("harbor-club", id), club);
    await desk.goto("/desk");
    const sent = desk.waitForRequest((r) => r.url().endsWith("/v1/desk/scan"));
    await desk.getByRole("button", { name: "Scan with the camera" }).click();
    expect((await sent).postDataJSON()).toMatchObject({ club_id: club, text });
    await expect(desk.getByRole("dialog")).toHaveCount(0);
    await then(desk);
    expect(trouble).toEqual([]);
    await desk.goto("about:blank");
  } finally {
    await browser.close();
  }
}

test("the camera of the desk reads the code on a phone and the number on a card, and lets the member in", async ({ page }, info) => {
  test.setTimeout(120_000);
  const get = async <T>(path: string): Promise<T> => (await page.request.get(path)).json();
  const club = (await get<{ id: string; name: string }[]>("/v1/clubs")).find((c) => c.name === "Tidewater North Shore")!.id;
  let member: Card | undefined;
  for (const { person_id: id } of (await get<{ entries: { person_id: string | null }[] }>(`/v1/desk/entries?club_id=${club}&let_in=true&limit=100`)).entries) {
    const card = id ? await get<Card>(`/v1/desk/people/${id}?club_id=${club}`) : undefined;
    if (card?.decision.allowed) { member = card; break; }
  }
  const name = `${member!.first_name} ${member!.last_name}`;
  const isIn = async (desk: Page) => {
    await expect(desk.getByRole("article", { name, exact: true })).toBeVisible();
    await expect(desk.getByRole("article", { name, exact: true }).getByText(/^(Checked|Already checked) in, /)).toBeVisible();
  };
  const { code } = await get<{ code: string }>(`/v1/people/${member!.person_id}/entry-code`);
  await sees(page, club, "qr", code, info.outputPath("phone.y4m"), isIn);
  const number = "TW40718265";
  const given = await page.request.post(`/v1/people/${member!.person_id}/cards`, { headers: { ...asks, "Idempotency-Key": crypto.randomUUID() }, data: { value: number, kind: "card" } });
  expect(given.ok(), await given.text()).toBe(true);
  await sees(page, club, "code128", number, info.outputPath("card.y4m"), isIn);
  // A number of nobody is asked for twice, as with a scanner.
  await sees(page, club, "ean13", "4006381333931", info.outputPath("nobody.y4m"), async (desk) => {
    await expect(desk.getByText("Scan it again", { exact: true })).toBeVisible();
    await desk.getByRole("button", { name: "Scan with the camera" }).click();
    await expect(desk.getByText("Nothing matches that code.").first()).toBeVisible();
  });
});
