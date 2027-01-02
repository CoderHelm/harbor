/**
 * Takes the pictures of the docs from one copy of a demo of Tidewater, in light and dark, for a wide screen and for a phone.
 *
 *   node shots/docs.mjs [name ...]
 *
 * It uses the public demo, or the one HARBOR_DEMO names, such as http://127.0.0.1:4617. HARBOR_STATE keeps the copy in a file,
 * so that the next time the same people are in the pictures. Without names it takes them all, and they go to docs/images.
 * A page is taken as wide as the docs can show it, with its bars, and only as far down as the words beside it speak about.
 * What a picture shows is opened and never saved. Only for the activity a few things are done first, in the copy.
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { copy, encoder, whole, withoutDemoLine } from "./copy.mjs";

const OUT = join(import.meta.dirname, "../../docs/images"), only = process.argv.slice(2);
mkdirSync(OUT, { recursive: true });

const browser = await chromium.launch(), looks = { locale: "en-US", timezoneId: "America/New_York" };
const { base, get, as } = await copy(browser, looks);

const club = (await get("/v1/clubs")).find((c) => c.name === "Tidewater Harbour").id;
/** So many days after the Monday ahead. */
const day = (n) => { const d = new Date(); d.setUTCDate(d.getUTCDate() + ((8 - d.getUTCDay()) % 7 || 7) + n); return d.toISOString().slice(0, 10); };
const people = async (standing) => (await get(`/v1/people?standing=${standing}&club_id=${club}&limit=100`)).people;
const active = await people("active"), held = async (p) => (await get(`/v1/people/${p.id}/memberships`)).length;
let family;
for (const p of active.filter((x) => x.plan === "Family" && !x.owes_minor)) if (!family && (await held(p)) === 1) { const home = (await get(`/v1/people/${p.id}/family`)).homes[0]; if (home?.primary_person_id === p.id) family = p; }
const single = active.find((p) => p.plan === "One Club" && !p.owes_minor);
/** Somebody who has left and is on nobody else's membership either. */
const gone = await (async () => { for (const p of await people("ended")) if (!(await get(`/v1/people/${p.id}/memberships`)).some((m) => ["active", "frozen", "pending"].includes(m.state ?? m.standing))) return p; })();
/** Somebody whose last payment did not work and is tried again. */
const today = new Date().toLocaleDateString("en-CA", { timeZone: looks.timezoneId }), debts = (await get("/v1/billing/debts")).debts.filter((d) => d.club_id === club && d.person_id && !d.in_flight);
const owing = debts.find((d) => d.cause === "no_money" && d.next_action === "retry" && d.next_on > today) ?? debts.find((d) => d.cause === "expired");
if (!family || !single || !gone || !owing) throw new Error("The demo has nobody for one of the pictures.");
/** A public class in the days ahead with people in it and places left. */
const open = (await get(`/v1/schedule?club_id=${club}&from=${day(0)}&to=${day(4)}`)).sessions.find((s) => s.state === "published" && s.taken > 3 && s.taken < s.capacity - 2 && s.staff.every((x) => !x.cover_id));

const opened = `/schedule?day=${open.starts_local.slice(0, 10)}&class=${open.id}`;
/** Two people who can still book it: one for the picture of booking, one who really is booked. */
const free = [];
for (const p of active.filter((x) => x.plan === "One Club")) {
  if (free.length === 2) break;
  const c = await get(`/v1/bookings/check?session_id=${open.id}&person_id=${p.id}`);
  if (!c.refusals.length && !c.already) free.push(`${p.first_name} ${p.last_name}`);
}
const company = (await get("/v1/companies")), firm = (Array.isArray(company) ? company : company.companies).find((c) => /Gannet/.test(c.name));
const membership = (await get(`/v1/people/${single.id}/memberships`))[0].id;

const button = (p, name, n = 0) => p.getByRole("button", { name }).nth(n);
/** The day from the afternoon on, when most rooms have something. */
const evening = (p) => p.evaluate(() => { const its = [...document.querySelectorAll(".cal-block")].filter((e) => /[4-9]:\d\dp/.test(e.textContent)).toSorted((a, b) => a.offsetTop - b.offsetTop); let box = its[0]?.parentElement; while (box && box.scrollHeight <= box.clientHeight + 2) box = box.parentElement; if (box) box.scrollTop = its[0].offsetTop - 40; });
const more = async (p, name, which = 0) => { await button(p, /^More/, which).click(); await p.getByRole("menuitem", { name }).or(p.getByRole("button", { name })).first().click(); };
const box = (p) => p.locator("dialog[open]").last();
const pick = async (p, label, text) => { const f = box(p).getByLabel(label); await f.fill(text); await p.locator(".people-found [role=option]").first().click(); };
/** Everything is loaded, and what a change does is worked out. */
const settled = async (p) => { await p.waitForTimeout(150); await p.waitForLoadState("networkidle"); await p.getByText(/^Working it out/).first().waitFor({ state: "hidden" }); await p.waitForTimeout(350); };

/** What an invented club's own system might export. */
const EXPORT = `Member No,Surname,First Name,DOB,E-mail,Mobile,Status,Winter Locker
1001,Harrow,June,12/04/1991,june@example.com,212 555 0134,Active,Yes
1002,Winslow,Tom,30/09/1984,tom@example.com,212 555 0177,Active,No
1003,Castellan,Mira,17/02/2001,mira@example.com,212 555 0119,Left,No
`;
const loaded = async () => { const all = await get("/v1/imports"); return (Array.isArray(all) ? all : all.imports).find((i) => i.state === "done" || i.state === "loaded" || i.finished_at); };

/** What a change does is asked for a moment after the last word is typed. */
const worked = (p) => box(p).getByText("What changes", { exact: true }).waitFor();

/** A few minutes of work at the desk, once, so that the activity has something to show. */
let done = false, helped;
const work = async (p) => {
  if (done) return;
  done = true;
  const [first, second, third] = active.filter((x) => x.plan === "One Club" && !x.owes_minor && x.id !== single.id).slice(-3);
  const gone = () => p.locator("dialog[open]").waitFor({ state: "detached" });
  await p.goto(`/members/${first.id}`);
  await button(p, "Edit details").click();
  await box(p).getByLabel(/^Goes by/).fill("Sam");
  await button(box(p), "Save changes").click();
  await gone();
  helped = `/members/${second.id}/history`;
  await p.goto(`/members/${second.id}`);
  await button(p, "Freeze").click();
  await box(p).getByLabel("Reason").selectOption("Not using it");
  await worked(p);
  await button(box(p), /^Freeze until/).click();
  await gone();
  await p.goto(`/members/${third.id}`);
  await button(p, "Add a note").click();
  await p.getByRole("textbox").last().fill("Asked about swimming lessons for the children.");
  await button(p, "Save note").click();
  await p.getByText("Asked about swimming lessons for the children.").waitFor();
  await p.goto(opened);
  await button(p.locator(".panel"), "Book someone").click();
  await pick(p, "Person", free[1]);
  await button(box(p), /^Book$/).click();
  await gone();
  await p.goto("/activity");
  await settled(p);
};

/** A member holds the code of their phone to the screen at the entrance, and the answer stays for the picture. */
const heldUp = async (p) => {
  // The browser that takes the picture has no screen to keep from going dark, and would say so.
  await p.evaluate(() => {
    Object.defineProperty(navigator, "wakeLock", { value: { request: async () => ({ release: async () => undefined }) } });
    window.begun = [];
    for (const kind of ["setTimeout", "setInterval"]) { const real = window[kind].bind(window); window[kind] = (...its) => { const n = real(...its); window.begun.push(n); return n; }; }
  });
  await p.getByRole("button", { name: "Start", exact: true }).click();
  await p.getByText("Scan your card or phone").waitFor();
  await p.keyboard.type((await get(`/v1/people/${single.id}/entry-code`)).code);
  await p.keyboard.press("Enter");
  await p.getByText(/^Welcome/).waitFor();
  await p.evaluate(() => window.begun.forEach((n) => clearTimeout(n)));
};

/**
 * The page to open, what to do there, and what to show: a part, or the page to a height. `phone` is the height on a phone.
 * `every` shows all clubs and not one, `role` is who looks, and `menu` keeps the names in the menu.
 */
const SHOTS = {
  today: { at: "/", every: true, high: 620, phone: 620 },
  attendance: { at: "/reports/attendance", high: 720, phone: 720 },
  search: { at: "/", go: async (p) => { await p.keyboard.press("ControlOrMeta+k"); await box(p).getByRole("combobox").or(box(p).getByRole("searchbox")).first().fill(family.last_name); }, show: box },
  members: { at: "/members", high: 620, phone: 620 },
  member: { at: `/members/${family.id}`, high: 760, phone: 700 },
  payments: { at: `/members/${owing.person_id}/payments`, high: 760, phone: 700 },
  history: { at: "/activity", go: async (p) => { await work(p); await p.goto(helped); }, high: 520, phone: 740 },
  household: { at: `/members/${family.id}/household`, high: 640, phone: 700 },
  desk: { at: "/desk", go: async (p) => { await p.getByRole("combobox").first().fill(`${single.first_name} ${single.last_name}`); await p.locator(".desk [role=option]").first().waitFor(); await p.keyboard.press("Enter"); await p.locator(".desk-person").waitFor(); }, show: (p) => p.locator(".desk"), wide: 1180, tall: 832, small: 842 },
  "scan-mode": { at: "/desk/scan", go: heldUp, show: (p) => p.locator(".scan-mode"), wide: 1180, tall: 664, small: 760 },
  "check-in-screens": { at: "/settings/check-in-screens", every: true, go: (p) => p.getByRole("region", { name: "Preview" }).getByRole("button", { name: "Checked in" }).click(), wide: 1280, high: 760, phone: 760 },
  edit: { at: `/members/${single.id}`, go: (p) => button(p, "Edit details").click(), show: box },
  sell: { at: `/members/join?person=${gone.id}`, go: async (p) => { await p.getByRole("radio", { name: /^One Club/ }).check(); await p.getByLabel(/^Why they join/).fill("Came for a visit"); }, high: 740, phone: 740 },
  freeze: { at: `/members/${single.id}`, go: async (p) => { await button(p, "Freeze").click(); await box(p).getByLabel("Reason").selectOption("Not using it"); await worked(p); }, show: box, tall: 1300 },
  "change-plan": { at: `/members/${single.id}`, go: async (p) => { await button(p, "Change plan").click(); await box(p).getByRole("combobox").first().selectOption(await box(p).getByRole("option", { name: /^All Clubs/ }).getAttribute("value")); await box(p).getByLabel("Reason").fill("Wants to swim at the Lakeside club"); await worked(p); }, show: box, tall: 1000 },
  end: { at: `/members/${single.id}`, go: async (p) => { await button(p, /^End$/).click(); await box(p).getByLabel("Reason").selectOption("Moved away"); await worked(p); }, show: box, tall: 1000 },
  share: { at: `/billing/share/${membership}`, go: async (p) => { await button(p, "Add a payer").click(); await pick(p, "Person", gone.last_name); await box(p).getByLabel("How much").selectOption({ label: "A percent of the price" }); await box(p).getByLabel("Percent").fill("25"); await box(p).getByText("Together", { exact: true }).first().waitFor(); }, show: box, tall: 1100 },
  block: { at: `/members/${single.id}`, go: async (p) => { await more(p, "Block"); await box(p).getByLabel("Reason").fill("Used another member's card"); }, show: box },
  company: { at: `/companies/${firm.id}`, high: 640, phone: 640 },
  coming: { at: "/coming", high: 560, phone: 560 },
  increase: { at: "/price-increases", go: async (p) => { await button(p, "Add a price increase").click(); await box(p).getByLabel("Plan").and(p.locator("select")).selectOption({ index: 1 }); await box(p).getByLabel("New price").fill("139"); await box(p).getByRole("button", { name: /^Feb|^Mar/ }).first().click(); await box(p).getByLabel("Reason").fill("Yearly change"); }, show: box },
  prices: { at: "/prices", every: true, high: 560, phone: 560 },
  unpaid: { at: "/owed", high: 620, phone: 620 },
  schedule: { at: `/schedule?view=day&day=${day(0)}`, go: evening, high: 700, phone: 760 },
  week: { at: `/schedule?view=week&day=${day(0)}`, wide: 1180, high: 700, phone: 700 },
  class: { at: opened, show: (p) => p.locator(".panel"), small: 860 },
  book: { at: opened, go: async (p) => { await button(p, "Book someone").click(); await pick(p, "Person", free[0]); }, show: box },
  cover: { at: "/coaches/cover", go: (p) => p.locator(".row .lead a").first().click(), wide: 1180, high: 620, phone: 640 },
  publish: { at: `/schedule?day=${day(0)}`, go: async (p) => { if (p.viewportSize().width < 800) await button(p, "Filters").click(); await button(p, /^Publish/).click(); }, show: box },
  weekly: { at: "/weekly", high: 560, phone: 600 },
  closures: { at: "/closures", high: 420, phone: 480 },
  programs: { at: "/programs", high: 520, phone: 520 },
  "booking-rules": { at: "/schedule-setup/rules", wide: 1000, high: 420, phone: 480 },
  staff: { at: "/settings/staff", every: true, wide: 1000, high: 620, phone: 620 },
  invite: { at: "/settings/staff/invite", every: true, go: async (p) => { await p.getByLabel("Name", { exact: true }).fill("Iris Vale"); await p.getByLabel("Work email").fill("iris.vale@tidewater.example.com"); }, high: 560, phone: 720 },
  role: { at: "/settings/roles", every: true, go: (p) => p.getByRole("link", { name: "Front desk" }).click(), high: 640, phone: 650 },
  "sign-in": { at: "/settings/sign-in", every: true, high: 580, phone: 640 },
  key: { at: "/settings/keys/new", every: true, go: (p) => p.getByLabel("Name", { exact: true }).fill("Website"), high: 610, phone: 600 },
  activity: { at: "/activity", go: work, high: 560, phone: 560 },
  match: { at: "/move", go: async (p) => { await p.locator("input[type=file]").first().setInputFiles({ name: "members.csv", mimeType: "text/csv", buffer: Buffer.from(EXPORT) }); await p.getByRole("button", { name: "Check every row" }).waitFor({ timeout: 30_000 }); }, high: 820, phone: 740 },
  proof: { at: `/move/${(await loaded()).id}`, high: 760, phone: 760 },
  "front-desk": { at: "/members", role: "Front desk", menu: true, wide: 1000, high: 520, phone: 520 },
  "my-day": { at: "/my-day", role: "Coach", menu: true, high: 420, phone: 420 },
};

/** Where the page itself begins, under the bars that every page has. On a phone the panel of a row is the page. */
const below = (p) => p.evaluate(() => Math.round(((innerWidth < 821 && document.querySelector(".panel")) || document.querySelector("main")).getBoundingClientRect().top + scrollY));

/** How far a list that scrolls by itself goes into its next row. */
const half = (p) => p.evaluate(() => {
  const root = document.querySelector("dialog[open]") ?? document.querySelector(".drawer, .panel") ?? document.querySelector("main");
  for (const box of root.querySelectorAll("*")) {
    if (!/auto|scroll/.test(getComputedStyle(box).overflowY) || box.scrollHeight < box.clientHeight + 3) continue;
    const foot = box.querySelector(".table-foot"), end = foot ? foot.getBoundingClientRect().top : box.getBoundingClientRect().bottom;
    for (const row of box.querySelectorAll("tr, li, [data-row]")) {
      const r = row.getBoundingClientRect();
      if (r.top >= end - 1 || r.bottom <= end + 1) continue;
      // A box is as high as its list, a page as high as the window.
      if (root.matches("dialog")) box.style.height = `${box.clientHeight - Math.ceil(end - r.top)}px`;
      return root.matches("dialog") ? 0 : Math.ceil(end - r.top);
    }
  }
  return 0;
});
const rows = async (p, width, high) => {
  for (let n = 0; n < 4; n++) {
    const cut = await half(p);
    if (!cut) break;
    high -= cut;
    await p.setViewportSize({ width, height: high });
    await settled(p);
  }
  return high;
};

const webp = await encoder(browser, .76);
let failed = 0;
for (const [name, { at, go, show, high, phone, wide = 880, tall = 860, small = 1300, role, every, menu }] of Object.entries(SHOTS).filter(([n]) => !only.length || only.includes(n))) for (const [size, width, height] of [["wide", wide, show ? tall : high], ["phone", 390, show ? small : phone]]) for (const colorScheme of ["light", "dark"]) {
  const context = await browser.newContext({ ...looks, storageState: await as(role ?? "Administrator"), baseURL: base, viewport: { width, height: show ? height : 1000 }, deviceScaleFactor: 2, colorScheme, reducedMotion: "reduce" });
  await context.addInitScript(([id, folded]) => { localStorage.setItem("harbor-club", id); localStorage.setItem("harbor-menu-folded", folded); }, [every ? "" : club, menu ? "no" : "yes"]);
  // Every column that is shown fits.
  await context.addInitScript(() => {
    for (const [list, hidden] of [["people", ["email", "owes", "needs", "joined", "age", "company"]], ["staff", ["email", "signs_in", "number", "two_step"]], ["prices", ["kind", "prices", "next_on"]], ["unpaid", ["club", "late_days", "card", "phone", "plan", "invoices"]], ["setup-rules", ["default"]]]) localStorage.setItem(`harbor-table:${list}`, JSON.stringify({ hidden }));
  });
  const page = await context.newPage();
  page.setDefaultTimeout(9000);
  try {
    await page.goto(at);
    await settled(page);
    await go?.(page);
    await withoutDemoLine(page);
    await settled(page);
    await page.evaluate(() => { document.activeElement?.blur?.(); scrollTo(0, 0); });
    let clip;
    if (show) {
      await rows(page, width, height);
      const part = await show(page).boundingBox(), edge = 1.5, end = size === "wide" ? part.height : await page.evaluate(() => { const d = document.querySelector("dialog[open]"); return d && d.getBoundingClientRect().height >= innerHeight ? Math.max(...[...d.querySelectorAll("*")].filter((e) => !e.children.length).map((e) => e.getBoundingClientRect().bottom)) + 24 : Infinity; });
      clip = { x: part.x + edge, y: part.y + edge, width: part.width - 2 * edge, height: Math.min(part.height, end) - 2 * edge };
    } else {
      const top = size === "wide" ? 0 : await below(page);
      let end = await whole(page, top + height);
      await page.setViewportSize({ width, height: end });
      await settled(page);
      end = await rows(page, width, end);
      clip = { x: 0, y: top, width, height: end - top };
    }
    writeFileSync(join(OUT, `${name}-${size}-${colorScheme}.webp`), await webp(await page.screenshot({ clip })));
    console.log(`${name}-${size}-${colorScheme}`, Math.round(clip.width), Math.round(clip.height));
  } catch (e) { failed++; console.error(`${name}-${size}-${colorScheme}: ${e.message.split("\n")[0]}`); }
  await context.close();
}
await browser.close();
if (failed) process.exitCode = 1;
