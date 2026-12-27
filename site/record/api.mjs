/**
 * Asks a running Harbor what the API reference shows, and writes down the requests and the answers.
 *
 *   ./dev                                                       # in the root of the repository, in another terminal
 *   HARBOR=http://127.0.0.1:4600 HARBOR_KEY=... HARBOR_SESSION=... node record/api.mjs
 *
 * It needs a key that may do everything a key can, and for what only a person can do the session of somebody who just
 * signed in: the cookie `harbor` of a browser. It books, sells and changes as it goes, so give it an invented club
 * and `./dev reset` afterwards. A route that is not asked here gets an example made from its description.
 * `{person}` in an address or a body stands for an id, and the reference shows it as $PERSON.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { forPeople } from "../lib/api.mjs";

const { HARBOR, HARBOR_KEY, HARBOR_SESSION } = process.env, FILE = join(import.meta.dirname, "examples.json");
if (!HARBOR || !HARBOR_KEY || !HARBOR_SESSION) throw new Error("Set HARBOR, HARBOR_KEY and HARBOR_SESSION.");
const PERSON = { Cookie: `harbor=${HARBOR_SESSION}`, "X-Harbor-Request": "1" };
const spec = JSON.parse(readFileSync(join(import.meta.dirname, "../../web/openapi.json"), "utf8"));
const routes = Object.fromEntries(Object.entries(spec.paths).flatMap(([path, ms]) => Object.entries(ms).map(([method, op]) => [op.operationId, { path, method: method.toUpperCase() }])));
const out = {}, id = {}, failed = [];
const fill = (x) => (typeof x === "string" ? x.replace(/\{(\w+)\}/g, (_, n) => { if (id[n] === undefined) throw new Error(`nothing is known as ${n}`); return id[n]; }) : Array.isArray(x) ? x.map(fill) : x && typeof x === "object" ? Object.fromEntries(Object.entries(x).map(([k, v]) => [k, fill(v)])) : x);
/** Long lists are cut to two, so that the shape can be seen. */
const short = (x, deep = 0) => (Array.isArray(x) ? x.slice(0, deep > 1 ? 1 : 2).map((y) => short(y, deep + 1)) : x && typeof x === "object" ? Object.fromEntries(Object.entries(x).map(([k, v]) => [k, short(v, deep + 1)])) : x);

async function send(method, path, { body, version, key, person } = {}) {
  const answer = await fetch(HARBOR + fill(path), { method, headers: { ...(person ? PERSON : { "X-Api-Key": HARBOR_KEY }), ...(version && { "If-Match": `"${version}"` }), ...(key && { "Idempotency-Key": crypto.randomUUID() }), ...(body !== undefined && { "Content-Type": "application/json" }) }, body: body === undefined ? undefined : JSON.stringify(fill(body)) });
  const text = await answer.text();
  let said; try { said = text ? JSON.parse(text) : undefined; } catch { said = text; }
  return { status: answer.status, said };
}
const get = async (path) => { const { status, said } = await send("GET", path); if (status !== 200) throw new Error(`${path} answers ${status}: ${JSON.stringify(said)}`); return said; };
/** Asks, writes it down under the name of the route, and answers with what came back. */
async function rec(name, { path, body, version, person } = {}) {
  const { method, path: usual } = routes[name] ?? {};
  try {
    if (!method) throw new Error("there is no such route");
    const at = path ?? usual, key = method !== "GET", { status, said } = await send(method, at, { body, version, key, person: person || forPeople(name) });
    if (status >= 400) throw new Error(`${status} ${JSON.stringify(said)}`);
    const answer = typeof said === "string" ? said.split("\n").slice(0, 4).join("\n") : short(said);
    out[name] = { method, path: at, ...(body !== undefined && { body }), ...(version && { version }), ...(key && { key }), status, ...(answer !== undefined && { answer }) };
    return said;
  } catch (e) { failed.push(`${name}: ${e.message.slice(0, 260)}`); return {}; }
}
const day = (n) => new Date(Date.now() + n * 864e5).toISOString().slice(0, 10);
const monday = () => { const d = new Date(Date.now() + 14 * 864e5); return new Date(+d - ((d.getUTCDay() + 6) % 7) * 864e5).toISOString().slice(0, 10); };

// Who and where.
const clubs = await rec("listClubs"), club = clubs.find((c) => c.name === "Tidewater Harbour");
id.club = club.id; id.other_club = clubs.find((c) => c.id !== id.club).id;
await rec("health"); await rec("readSession"); await rec("readOverview", { path: "/v1/overview?club_id={club}" }); await rec("readAuditLog", { path: "/v1/audit-log?limit=2" });
const plans = await rec("listPlans"), plan = (n) => plans.find((p) => p.name === n)?.id;
id.plan = plan("One Club"); id.family_plan = plan("Family"); id.new_plan = plan("All Clubs");

// People.
await rec("findPeople", { path: "/v1/people?search=okafor&limit=2" });
const active = (await get("/v1/people?standing=active&club_id={club}&limit=100")).people, singles = active.filter((p) => p.plan === "One Club");
const made = await rec("addPerson", { body: { first_name: "June", last_name: "Harrow", birth_date: "1991-04-12", email: "june.harrow@example.com", home_club_id: "{club}" } });
id.person = made.id;
const child = (await send("POST", "/v1/people", { key: true, body: { first_name: "Pia", last_name: "Harrow", birth_date: "2016-09-03", home_club_id: "{club}" } })).said; id.child = child.id;
await rec("changePerson", { path: "/v1/people/{person}", version: made.version ?? 1, body: { preferred_name: "Jun" } });
await rec("readPerson", { path: "/v1/people/{person}" });
await rec("addNote", { path: "/v1/people/{person}/notes", body: { body: "Prefers to be called in the afternoon." } });
const home = await rec("startHousehold", { body: { name: "Harrow", person_id: "{person}" } });
let family = await get("/v1/people/{person}/family"), house = family.homes[0]; id.household = house?.id ?? home.id;
await rec("addToHousehold", { path: "/v1/households/{household}/people", version: house?.version ?? 1, body: { person_id: "{child}", role: "child" } });
await rec("addRelationship", { body: { from_person_id: "{person}", to_person_id: "{child}", kind: "guardian", rights: ["book_for", "sign_for"] } });
family = await rec("readFamily", { path: "/v1/people/{person}/family" }); house = family.homes?.[0];
await rec("renameHousehold", { path: "/v1/households/{household}", version: house?.version, body: { name: "Harrow family" } });
const tie = family.ties?.[0]; id.relationship = tie?.id;
await rec("changeRelationship", { path: "/v1/relationships/{relationship}", version: tie?.version, body: { rights: ["book_for", "sign_for", "pick_up"] } });
const block = await rec("blockPerson", { path: "/v1/people/{person}/blocks", body: { scope: ["enter", "book"], reason: "Used another member's card", club_id: "{club}" } });
id.block = block.id ?? (await get("/v1/people/{person}/family")).blocks?.[0]?.id;
await rec("liftBlock", { path: "/v1/blocks/{block}/lift", version: block.version ?? 1 });

// A membership from its first day to its last.
const wanted = { plan_id: "{plan}", club_id: "{club}", holder_id: "{person}", payer_id: "{person}", reason: "Came for a visit" };
await rec("previewMembership", { body: wanted });
await rec("joinMembership", { body: wanted });
const held = await rec("readPersonMemberships", { path: "/v1/people/{person}/memberships" }); id.membership = held[0]?.id;
const at = async () => (await get("/v1/memberships/{membership}")).version;
await rec("readMembership", { path: "/v1/memberships/{membership}" });
const freeze = { kind: "freeze", freeze_kind: "ordinary", on: day(10), until: day(40), reason: "Away for work" };
await rec("previewMembershipChange", { path: "/v1/memberships/{membership}/changes/preview", body: freeze });
await rec("changeMembership", { path: "/v1/memberships/{membership}/changes", version: await at(), body: freeze });
await rec("listUpcomingChanges", { path: "/v1/membership-changes?club_id={club}&limit=2" });
id.change = (await get("/v1/people/{person}/timeline")).ahead?.[0]?.id ?? (await get("/v1/membership-changes?club_id={club}&limit=200")).changes.find((c) => c.person_id === id.person)?.id;
await rec("undoMembershipChange", { path: "/v1/membership-changes/{change}/undo", version: await at() });
await rec("readTimeline", { path: "/v1/people/{person}/timeline" });
await rec("readMembershipChoices"); await rec("listEndlessFreezes", { path: "/v1/endless-freezes?limit=2" });
const rise = await rec("draftPriceIncrease", { body: { plan_id: "{plan}", club_id: "{club}", how: "to", amount: 13900, effective_on: `${new Date().getUTCFullYear() + 1}-03-01`, reason: "Yearly change" } }); id.increase = rise.id;
await rec("listPriceIncreases"); const seen = await rec("readPriceIncrease", { path: "/v1/price-increases/{increase}" });
await rec("listPriceIncreaseMembers", { path: "/v1/price-increases/{increase}/members?limit=2" });
await rec("dropPriceIncrease", { path: "/v1/price-increases/{increase}/drop", version: seen.version });

// Companies.
const company = await rec("addCompany", { body: { name: "Saltmarsh Boats", contact_name: "Ida Winslow", contact_email: "ida@example.com" } }); id.company = company.id;
await rec("addAgreement", { path: "/v1/companies/{company}/agreements", body: { name: "Half of One Club", plan_id: "{plan}", basis_points: 5000, starts_on: day(0), who_qualifies: "Everybody on the payroll" } });
await rec("addEmployees", { path: "/v1/companies/{company}/people", body: { people: [{ name: "June Harrow", email: "june.harrow@example.com" }] } });
await rec("listCompanies"); const firm = await rec("readCompany", { path: "/v1/companies/{company}" });
await rec("changeCompany", { path: "/v1/companies/{company}", version: firm.version, body: { name: "Saltmarsh Boats", contact_name: "Ida Winslow", contact_email: "people@example.com" } });

// The schedule.
const setup = await rec("readScheduleSetup"), from = day(1), week = await get(`/v1/schedule?club_id={club}&from=${from}&to=${day(6)}`);
const session = week.sessions.find((s) => s.state === "published" && s.taken < s.capacity - 3 && s.name === "Mat Pilates") ?? week.sessions.find((s) => s.state === "published" && s.taken < s.capacity - 3);
await rec("readSchedule", { path: `/v1/schedule?club_id={club}&from=${from}&to=${from}` });
id.session = session.id; id.activity = session.activity_id;
await rec("readScheduledSession", { path: "/v1/schedule/sessions/{session}" });
await rec("checkBooking", { path: "/v1/bookings/check?session_id={session}&person_id={person}" });
const booking = await rec("addBooking", { body: { session_id: "{session}", person_id: "{person}" } }); id.booking = booking.id;
await rec("listPersonBookings", { path: "/v1/people/{person}/bookings" });
await rec("cancelBooking", { path: "/v1/bookings/{booking}/cancel", body: {} });
for (const s of (await get(`/v1/schedule?club_id={club}&from=${day(0)}&to=${day(1)}`)).sessions.filter((x) => x.state === "published" && x.taken > 2)) {
  id.todays = s.id; id.place = (await get("/v1/schedule/sessions/{todays}")).roster.find((p) => p.state === "booked")?.id;
  if (id.place) break;
}
await rec("markAttendance", { path: "/v1/schedule/sessions/{todays}/attendance", body: { marks: [{ booking_id: "{place}", state: "attended" }] } });
const activity = (setup.activities ?? []).find((a) => a.name === "Mat Pilates"); id.activity = activity?.id ?? id.activity;
id.room = session.space_id; const quiet = monday();
const added = await rec("addSession", { body: { club_id: "{club}", activity_id: "{activity}", starts_local: `${quiet}T21:30`, space_id: "{room}", note: "One evening only" } }); id.class = added.id;
await rec("changeSession", { path: "/v1/schedule/sessions/{class}", version: added.version ?? 1, body: { starts_local: `${quiet}T21:45` } });
await rec("publishSchedule", { body: { club_id: "{club}", from: quiet, to: quiet, dry_run: true } });
await rec("cancelSession", { path: "/v1/schedule/sessions/{class}/cancel", body: { reason: "The coach is ill" } });
await rec("listPatterns", { path: "/v1/schedule/patterns?club_id={club}" });
await rec("addPattern", { body: { club_id: "{club}", activity_id: "{activity}", weekdays: [2, 4], at_time: "21:30", space_id: "{room}", starts_on: quiet, dry_run: true } });
const hold = await rec("addHold", { body: { space_id: "{room}", kind: "upkeep", title: "Floor is cleaned", starts_local: `${quiet}T22:30`, minutes: 45 } }); id.hold = hold.id;
await rec("removeHold", { path: "/v1/schedule/holds/{hold}/remove" });
await rec("listRentals", { path: "/v1/rentals?club_id={club}" });

// Coaches, cover and programs.
const coaches = await rec("listInstructors"); id.coach = (coaches.instructors ?? coaches)[0]?.id;
await rec("readInstructor", { path: "/v1/instructors/{coach}" }); await rec("listInstructorExceptions");
const led = week.sessions.find((s) => s.state === "published" && s.staff.length && !s.staff[0].cover_id); id.led = led?.id; id.led_by = led?.staff[0].instructor_id;
const cover = await rec("askCover", { path: "/v1/schedule/sessions/{led}/cover", body: { instructor_id: "{led_by}", note: "At the dentist" } }); id.cover = cover.id;
await rec("listCover", { path: "/v1/cover?club_id={club}" });
await rec("withdrawCover", { path: "/v1/cover/{cover}/withdraw" });
await rec("readPayroll", { path: `/v1/payroll?club_id={club}&from=${day(-14)}&to=${day(-1)}` }); await rec("readPayrollFile", { path: `/v1/payroll.csv?club_id={club}&from=${day(-14)}&to=${day(-1)}` });
const seasons = await rec("listSeasons", { path: "/v1/seasons?club_id={club}" }), offer = (Array.isArray(seasons) ? seasons : seasons.seasons ?? []).flatMap((s) => s.programs ?? s.offerings ?? []).find((o) => /Splash/.test(o.name)); id.program = offer?.id;
await rec("readProgram", { path: "/v1/programs/{program}" });
const place2 = await rec("enroll", { path: "/v1/programs/{program}/enrolments", body: { person_id: "{child}", reason: "Swam here before" } }); id.enrolment = place2.id;
await rec("cancelEnrollment", { path: "/v1/enrolments/{enrolment}/cancel", body: { reason: "Moved to another day" } });

// Bills and payments, with the pretend provider. No route here is asked against a real one.
const account = await rec("openAccount", { body: { club_id: "{club}", person_id: "{person}" } }); id.account = account.id ?? account.account_id;
const setup1 = await rec("storePaymentMethod", { path: "/v1/billing/accounts/{account}/methods", body: { kind: "card" } }); id.setup = setup1.id ?? setup1.setup_id;
await rec("readSetup", { path: "/v1/billing/setups/{setup}" });
await rec("pretendToStore", { path: "/v1/billing/setups/{setup}/pretend", body: { behaves: "good" } });
await new Promise((r) => setTimeout(r, 2500));
const payer = await rec("readAccount", { path: "/v1/billing/accounts/{account}" }); id.method = payer.methods?.[0]?.id;
await rec("changePaymentMethod", { path: "/v1/billing/methods/{method}", body: { action: "use" } });
await rec("changeAccount", { path: "/v1/billing/accounts/{account}", version: (await get("/v1/billing/accounts/{account}")).version, body: { collect: "charge" } });
const bill = await rec("createInvoice", { person: true, body: { account_id: "{account}", lines: [{ description: "Locker for a year", amount_minor: 12000 }] } }); id.invoice = bill.id;
const invoice = await rec("readInvoice", { path: "/v1/invoices/{invoice}" }), owed = invoice.open_minor ?? invoice.owed_minor ?? invoice.total_minor ?? 12000;
await rec("takePayment", { body: { account_id: "{account}", invoice_id: "{invoice}", amount_minor: 2000, how: "cash" } });
const paid = (await send("POST", "/v1/payments", { key: true, person: true, body: { account_id: "{account}", invoice_id: "{invoice}", amount_minor: owed - 2000, how: "stored" } })).said; id.payment = paid.id;
await new Promise((r) => setTimeout(r, 2500));
await rec("readPayment", { path: "/v1/payments/{payment}" }); await rec("askAboutPayment", { path: "/v1/payments/{payment}/ask" });
await rec("refundPayment", { path: "/v1/payments/{payment}/refunds", body: { amount_minor: 2000, owes_less: true, reason: "Locker was broken for a week" } });
await rec("giveCredit", { path: "/v1/billing/accounts/{account}/credit", body: { amount_minor: 1500, reason: "Class was called off late", something_else: true } });
const second = (await send("POST", "/v1/invoices", { key: true, body: { account_id: "{account}", lines: [{ description: "Swim camp", amount_minor: 30000 }] } })).said; id.second = second?.id;
await rec("creditInvoice", { path: "/v1/invoices/{second}/credit", body: { amount_minor: 5000, reason: "One day less" } });
const left = await get("/v1/invoices/{second}"), rest = left.open_minor ?? left.owed_minor;
await rec("payInInstallments", { path: "/v1/invoices/{second}/installments", body: { parts: [{ due_on: day(14), amount_minor: Math.floor(rest / 2) }, { due_on: day(44), amount_minor: Math.ceil(rest / 2) }] } });
await rec("readBilling", { path: "/v1/billing?club_id={club}" });
await rec("findAccounts", { path: "/v1/billing/accounts?club_id={club}&limit=2" }); await rec("findInvoices", { path: "/v1/invoices?club_id={club}&limit=2" });
await rec("findPayments", { path: "/v1/payments?club_id={club}&limit=2" }); await rec("findDebts", { path: "/v1/billing/debts?club_id={club}&limit=2" });
await rec("listPayingCompanies", { path: "/v1/billing/companies?club_id={club}" }); await rec("readLedger", { path: "/v1/billing/ledger?club_id={club}&limit=2" });
await rec("readMatching", { path: "/v1/billing/matching?club_id={club}" });
await rec("readJournal", { path: `/v1/billing/journal?club_id={club}&from=${day(-30)}&to=${day(-1)}` }); await rec("downloadJournal", { path: `/v1/billing/journal.csv?club_id={club}&from=${day(-30)}&to=${day(-1)}` });
await rec("sellGiftCard", { body: { account_id: "{account}", amount_minor: 5000, how: "cash", note: "A birthday" } });
const runs = await rec("listBillingRuns", { path: "/v1/billing/runs?club_id={club}" }), old = (Array.isArray(runs) ? runs : runs.runs ?? [])[0]; id.run = old?.id;
await rec("readBillingRun", { path: "/v1/billing/runs/{run}" }); await rec("listBillingRunItems", { path: "/v1/billing/runs/{run}/items?limit=2" }); await rec("readBillingRunFirst", { path: "/v1/billing/runs/{run}/first?payers=5" }); await rec("checkBillingRun", { path: "/v1/billing/runs/{run}/check" });
await rec("previewBillingRun", { body: { club_id: "{club}", month: day(35).slice(0, 8) + "01", compare: true } });

// Moving data, staff and the install.
await rec("importTemplate"); if (typeof out.importTemplate?.answer === "string") delete out.importTemplate.answer;
await rec("listImports"); const copy = await rec("startExport"); id.export = copy.id;
await rec("readExport", { path: "/v1/exports/{export}" });
await rec("listStaff"); await rec("listRoles"); await rec("signInOptions"); await rec("readUpdates");

const known = existsSync(FILE) ? JSON.parse(readFileSync(FILE, "utf8")) : {};
const all = { ...known, ...out };
writeFileSync(FILE, `${JSON.stringify(Object.fromEntries(Object.keys(all).filter((k) => routes[k]).sort().map((k) => [k, all[k]])), null, 1)}\n`);
console.log(`${Object.keys(out).length} routes written down.`);
for (const f of failed) console.error(f);
