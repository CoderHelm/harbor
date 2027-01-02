import { readFileSync } from "node:fs";
import { also } from "./also";
import { reports } from "./reports";

/** An invented organization at full size: 250 clubs in 12 regions, a million members, 6,000 staff. Everything is worked out from its number, so it is the same each time and nothing is stored. */
export const PEOPLE = 1_000_000;
export const NOW = "2026-12-23";
const h = (n: number, salt: number) => { let x = Math.imul(n ^ (salt * 0x9e3779b1), 0x85ebca6b); x ^= x >>> 13; x = Math.imul(x, 0xc2b2ae35); return (x ^ (x >>> 16)) >>> 0; };
const of = <T,>(list: readonly T[], n: number) => list[n % list.length]!;
const days = new Map<number, string>();
/** A million people share a few thousand days, so each is written once. */
const day = (back: number) => days.get(back) ?? days.set(back, new Date(Date.parse(`${NOW}T12:00:00Z`) - back * 86_400_000).toISOString().slice(0, 10)).get(back)!;

const bases = "Abara,Adeyemi,Aldana,Almeida,Amari,Anders,Arrow,Asante,Aziz,Baird,Banks,Barros,Bell,Benning,Berg,Bianchi,Blum,Boateng,Brandt,Bristow,Calder,Calloway,Cardoso,Castellano,Chen,Cole,Conti,Cruz,Dahl,Danso,Dekker,Diallo,Dorsey,Duarte,Eastwick,Ek,Ellery,Engel,Esposito,Falk,Farah,Ferreira,Finch,Fontaine,Frost,Garrido,Grady,Greco,Gupta,Haas,Hale,Harrow,Hassan,Hollis,Ibarra,Ito,Jansen,Jensen,Kaur,Keane,Kimura,Klein,Kovac,Laurent,Lind,Lopes,Lund,Marchetti,Marlow,Mbeki,Mensah,Moran,Moreau,Moreno,Moss,Nadeem,Nakano,Nasser,Novak,Nwosu,Okafor,Okonjo,Olsen,Ortega,Osei,Palmer,Park,Patel,Pell,Petrov,Pruitt,Quint,Rahman,Ramos,Reyes,Ricci,Rossi,Rowe,Saito,Santoro,Sarr,Shah,Silva,Singh,Sorrel,Sousa,Stone,Strand,Tanaka,Teller,Toure,Tran,Umar,Vale,Varga,Vega,Voss,Ward,Weiss,Whitfield,Whitlock,Winters,Wolfe,Yamada,Yilmaz,Young,Zamora,Zhang,Ziegler".split(",");
const seconds = ["Bell", "Cole", "Dahl", "Finch", "Lund", "Rowe", "Vale", "Ward"];
const lasts = bases.flatMap((b) => [b, ...seconds.filter((s) => s !== b).map((s) => `${b} ${s}`)]).sort((a, b) => a.localeCompare(b));
const givens = "Ada,Aisha,Alba,Amara,Amira,Ana,Anton,Ari,Astrid,Ben,Bianca,Bruno,Camila,Carl,Carmen,Chloe,Clara,Dana,Daniel,Dario,Dina,Dov,Edith,Elena,Eli,Emil,Emma,Esra,Ezra,Felix,Fiona,Flora,Gabe,Grace,Greta,Gus,Hana,Hugo,Ida,Ines,Iris,Isaac,Ivy,Jada,Jonah,Jonas,Josef,Julia,June,Kai,Karim,Keiko,Kim,Lars,Layla,Lena,Leo,Lina,Lucia,Luis,Maeve,Malik,Marcus,Marta,Mateo,Maya,Mila,Mina,Musa,Nadia,Naomi,Nils,Noel,Nora,Olga,Omar,Oscar,Paul,Petra,Priya,Quinn,Rafael,Ravi,Rosa,Ruth,Sami,Sara,Selma,Simon,Sofia,Tara,Theo,Tomas,Uma,Vera,Viktor,Wanda,Yara,Yusuf,Zara,Zoe".split(",");
const firsts = givens.flatMap((g) => [g, `${g} J.`, `${g} M.`, `${g} R.`]);
const perLast = PEOPLE / lasts.length;

export const regions = [["Northeast", "US", "America/New_York", 32], ["Mid Atlantic", "US", "America/New_York", 24], ["Southeast", "US", "America/New_York", 26], ["Midwest", "US", "America/Chicago", 24], ["Mountain", "US", "America/Denver", 16], ["Pacific", "US", "America/Los_Angeles", 28], ["Ontario", "CA", "America/Toronto", 20], ["Western Canada", "CA", "America/Edmonton", 14], ["London", "GB", "Europe/London", 24], ["North of England", "GB", "Europe/London", 16], ["Scotland", "GB", "Europe/London", 12], ["Ireland", "IE", "Europe/Dublin", 14]] as const;
const places = "Harbour,Foundry,Lakeside,North Shore,Riverside,Old Mill,Market Hall,Westgate,Station Yard,Orchard,Quayside,Hillcrest,Parkway,Canal Street,Bridge Street,Union Square,Brickworks,Garden Row,Eastfield,Southbank,Stonegate,Elm Court,Tannery,Observatory,Meadow Lane,Glassworks,King Street,Beacon Hill,Ferry Point,Cedar Grove,Ropewalk,Kingfisher".split(",");
const cities = ["", "Baltimore", "Tampa", "Chicago", "Denver", "Portland", "Toronto", "Calgary", "London", "Leeds", "Glasgow", "Cork"];
const money: Record<string, string> = { US: "USD", CA: "CAD", GB: "GBP", IE: "EUR" };
export const clubs = regions.flatMap(([, country, zone, n], r) => Array.from({ length: n }, (_, i) => ({ id: `club-${r}-${i}`, name: r === 0 ? `Tidewater ${places[i]}` : `Tidewater ${cities[r]} ${of(places, i + r * 3)}`, currency: money[country]!, state: "open", time_zone: zone as string, region: r })));
export const regionRows = regions.map(([name], r) => ({ id: `region-${r}`, name: name as string, clubs: clubs.filter((c) => c.region === r).map((c) => c.id) }));
const short = (id: string) => clubs.find((c) => c.id === id)!.name.replace("Tidewater ", "");

const families: [string, number, string][] = [["One Club", 8900, "monthly"], ["All Clubs", 13900, "monthly"], ["Off Peak", 5900, "monthly"], ["Student", 4900, "monthly"], ["Family", 21900, "monthly"], ["Junior", 3900, "monthly"], ["Senior", 6400, "monthly"], ["Annual", 99000, "yearly"], ["Corporate", 7400, "monthly"], ["Swim", 6900, "monthly"]];
export const plans = Array.from({ length: 400 }, (_, i) => {
  const [name, base, every] = of(families, i), r = Math.floor(i / families.length) % 12, all = clubs.filter((x) => x.region === r), tier = Math.floor(i / 120);
  const some = i % 3 === 0 ? all.slice(0, 1 + (i % 4)) : all, amount_minor = base + ((i * 7) % 9) * 300, members = 200 + (h(i, 3) % 9000), rises = i % 17 === 4;
  return {
    id: `plan-${i}`, name: tier ? `${name} ${["", "Plus", "Early Bird", "Founders"][tier]}` : name, number: `P${1000 + i}`, amount_minor, currency: all[0]!.currency, every, clubs: some.map((x) => x.id),
    where: some.length === 1 ? short(some[0]!.id) : some.length === all.length ? regions[r]![0] : `${some.length} clubs in ${regions[r]![0]}`, members, fixed: h(i, 25) % Math.ceil(members / 12), billed_minor: every === "yearly" ? Math.round((members * amount_minor) / 12) : members * amount_minor,
    changes_on: rises ? "2027-02-01" : null, next_minor: rises ? amount_minor + 600 : null, joining_minor: i % 4 ? 4900 : 0, state: i % 29 === 7 ? "draft" : "live",
  };
});

const statuses = ["active", "active", "active", "active", "active", "active", "active", "active", "frozen", "ended", "active", "active", "active", "active", "active", "starts"];
/** Mateo Abara of North Shore, whom the pictures and the tests look for. */
const MATEO = Math.floor((firsts.indexOf("Mateo") * perLast) / firsts.length) + 1;
export function person(i: number) {
  const l = Math.floor(i / perLast), k = i - Math.ceil(l * perLast), first = firsts[Math.max(0, Math.min(firsts.length - 1, Math.floor((k * firsts.length) / perLast)))]!, last = lasts[l]!;
  const his = i === MATEO, club = his ? clubs[3]! : of(clubs, h(i, 1)), stands = of(statuses, h(i, 2)), status = his ? "active" : stands === "active" && h(i, 27) % 90 === 0 ? "leaving" : stands, late = his || h(i, 4) % 41 === 0, age = his ? 31 : 8 + (h(i, 6) % 70);
  // A plan of their own region, and one for their age.
  const family = age < 18 ? of([4, 5, 9], h(i, 5)) : age > 64 ? of([0, 2, 6, 9], h(i, 5)) : of(age < 26 ? [0, 1, 2, 3, 4] : [0, 1, 2, 4, 7, 8, 9], h(i, 5)), plan = plans[(h(i, 24) % 3) * 120 + club.region * 10 + family]!;
  // Why it is not paid says what they pay with, and how often it was tried.
  const why = !late ? null : his ? "expired" : of(["declined", "expired", "funds", "closed", "no_method"], h(i, 10)), card = !why || why === "no_method" ? null : why === "closed" ? "Bank account 8841" : of(["Visa 4417", "Mastercard 5520", "Visa 0119"], h(i, 18)), late_days = his ? 18 : late ? 3 + (h(i, 9) % 140) : 0;
  const reach = h(i, 23) % 29;
  return {
    id: `p${i}`, name: `${first} ${last}`, number: String(1_000_000 + ((i * 7919) % 9_000_000)), status, plan: plan.name, plan_id: plan.id, club: club.name.replace("Tidewater ", ""), club_id: club.id, region: club.region,
    phone: reach === 1 ? null : `+1212555${String(100 + (h(i, 7) % 9900)).padStart(4, "0")}`, texts: reach > 9, email: reach < 3 && !his ? null : `${first.replace(/[^A-Za-z]/g, "").toLowerCase()}.${last.replaceAll(" ", "").toLowerCase()}@example.com`,
    owes_minor: late ? Math.round(3900 + ((h(i, 8) % 1000) / 1000) ** 4 * 128_000 + (h(i, 19) % 9) * 500) : 0, currency: club.currency, late_days, why,
    tries: his ? 4 : card ? 1 + (h(i, 15) % Math.min(4, 1 + Math.floor(late_days / 5))) : 0, told_on: late && h(i, 16) % 3 ? day(1 + (h(i, 17) % Math.min(30, late_days))) : null, card: his ? "Mastercard 5520" : card, invoices: late ? 1 + (late_days > 31 ? 1 : 0) : 0,
    joined: his ? "2024-03-11" : day(160 + (h(i, 11) % Math.min(3400, (age - 5) * 365 - 160))), visit: status === "starts" ? null : day(h(i, 12) % (status === "active" ? 28 : 240)), age, needs: why === "no_method" ? "way_to_pay" : h(i, 13) % 200 === 0 ? (age < 18 ? "guardian" : h(i, 26) % 100 < 92 ? "way_to_pay" : h(i, 26) % 100 < 97 ? "no_end" : "nobody_covered") : null, company: h(i, 14) % 9 === 0 ? "Saltmarsh Logistics" : null,
  };
}
export type Person = ReturnType<typeof person>;

const everything = "people.read,people.write,memberships.read,memberships.write,memberships.sell,accounts.read,billing.read,billing.write,billing.refund,schedule.read,schedule.write,bookings.write,desk.use,access.manage,documents.read,documents.write,messages.send,content.read,content.write,staff.manage,export.read,reports.read,audit.read".split(",");
export const roles = {
  "regional-manager": { name: "Nora Whitfield", permissions: everything, at: regionRows.slice(0, 3).flatMap((r) => r.clubs) as string[] | null },
  "front-desk": { name: "Jo Ek", permissions: "people.read,people.write,memberships.read,memberships.sell,accounts.read,schedule.read,bookings.write,desk.use,documents.read,documents.write".split(","), at: ["club-0-3"] as string[] | null },
  finance: { name: "Ada Rowe", permissions: "people.read,memberships.read,accounts.read,billing.read,billing.write,billing.refund,content.read,export.read".split(","), at: null as string[] | null },
  analyst: { name: "Iris Cole", permissions: "people.read,memberships.read,schedule.read,reports.read".split(","), at: null as string[] | null },
  administrator: { name: "Grace Lin", permissions: [...everything, "health.read", "content.publish", "imports.run", "settings.manage", "webhooks.manage"], at: null as string[] | null },
};
export type Role = keyof typeof roles;

const classes = ["Ride 45", "Ride 60", "Slow Yoga", "Power Yoga", "Mat Pilates", "Reformer Pilates", "Boxing Basics", "Bag Work", "Row 45", "Strength Hour", "Stretch", "Learn to Swim", "Aqua Fit", "Lane Coaching", "Tennis Clinic", "Junior Tennis", "Climb Start", "Dance Hour", "Barre", "Circuit 30"];
/** The 180 coaches of one club. Who can teach the class and is free comes first. */
export const coaches = Array.from({ length: 180 }, (_, n) => {
  const group = n < 23 ? "likely" : n < 61 ? "busy" : "not_qualified", often = Math.max(0, 14 - n), home = of(["North Shore", "Foundry", "Lakeside", "Harbour"], n);
  return {
    id: `coach-${n}`, name: n === 2 || n === 27 ? "Maya Lund" : `${of(givens, h(n, 21))} ${of(bases, h(n, 22))}`, number: String(4000 + n * 7), group, state: null, can: group !== "busy" || n % 4 === 2, asks_reason: group === "not_qualified",
    detail: group === "likely" ? `${home}, ${often ? `taught this here ${often} times since October` : "can teach it, has not yet"}` : `${of(["Yoga", "Swimming", "Tennis", "Strength"], n)}, ${home}`,
    problem: group === "busy" ? of(["Teaches Row 45 at Tidewater Foundry until 9:45 AM", "Away until Monday, December 28", "Works from 11:00 AM on Wednesdays", "Teaches elsewhere until 10:15 AM"], n) : group === "not_qualified" ? (n % 5 ? "No cycling certificate" : "Cycling certificate ran out on November 30") : null,
  };
});
const groupOf = (n: number) => (n < 2 ? "g0" : n < 6 || n === 10 || n === 18 ? "g1" : n > 10 && n < 16 ? "g3" : "g2");
/** The Big Pool is divided into its eight lanes, and is not free while one of them is in use. */
const partOf = (club: string, n: number) => {
  const pool = `${club}-room-5`, lane = n - 18;
  if (n === 5) return { rows: 1, across: 8, cells: [], touches: Array.from({ length: 8 }, (_, k) => `${club}-room-${k + 18}`) };
  return lane >= 0 && lane < 8 ? { floor_id: pool, cells: [lane + 1], touches: [pool] } : { cells: [], touches: [] };
};
const setup = {
  busiest_club_id: "club-0-3", activity_kinds: [{ code: "class", name: "Class", books: "places" }], entitlements: [], hold_kinds: [], levels: [], qualifications: [], season_kinds: [], space_kinds: [], rules: [],
  groups: ["Cycling", "Mind and body", "Strength", "Pool and courts"].map((name, n) => ({ id: `g${n}`, name, version: 1 })),
  activities: classes.map((name, n) => ({ id: `act-${n}`, name, group_id: groupOf(n), kind: "class", capacity: 24, minutes: name.endsWith("60") ? 60 : 45, state: "offered", clubs: [], club_id: null, qualification_id: null, qualification_level: 1, rule_id: "r", turnover_minutes: 10, waitlist_size: 10, picks_spot: false, version: 1 })),
  spaces: clubs.filter((c) => c.region === 0).flatMap((c) => Array.from({ length: 40 }, (_, n) => ({ id: `${c.id}-room-${n}`, club_id: c.id, name: n < 6 ? ["Ride Room", "Studio 1", "Studio 2", "Boxing Room", "Rowing Loft", "Big Pool"][n] : n < 18 ? `Court ${n - 5}` : n < 26 ? `Lane ${n - 17}` : `Studio ${n - 23}`, kind: "studio", state: "open", holds: 24, spots: [], version: 1, ...partOf(c.id, n) }))),
};

const documents = ["Pool and gym waiver", "Membership agreement", "House rules", "Photo permission", "Health questions", "Junior code of conduct", "Climbing wall waiver", "Personal training terms", "Direct debit mandate", "Locker agreement", "Guest waiver", "Camp medical form", "Tennis league rules", "Data notice", "Sauna and spa rules"];
const isForm = (name: string) => /form|questions/i.test(name);
export const rules = Array.from({ length: 300 }, (_, n) => {
  const document = of(documents, n), r = Math.floor(n / documents.length), must = n === 0 ? 1240 : 120 + (h(n, 31) % 40_000), left = n === 0 ? 312 : Math.floor((must * (h(n, 32) % 45)) / 100);
  const club_ids = r === 0 ? [] : r <= 12 ? regionRows[r - 1]!.clubs : [of(clubs, h(n, 33)).id];
  return {
    id: `rule-${n}`, document, document_id: `doc-${n % documents.length}`, kind: isForm(document) ? "form" : "document", signer: /Junior|Camp/.test(document) ? "guardian" : of(["member", "member", "payer"], n), when: of(["entry", "joining", "joining", "booking"], n), expires_months: n === 0 ? 12 : of([12, null, 24, null, 6], h(n, 36)),
    plan_ids: n % 3 === 1 ? plans.slice(n % 50, (n % 50) + 1 + (n % 6)).map((p) => p.id) : [], club_ids, where: r === 0 ? null : r <= 12 ? (regions[r - 1]![0] as string) : short(club_ids[0]!),
    state: n % 13 === 5 ? "draft" : n % 11 === 3 ? "changed" : "live", must_sign: must, signed: must - left, changed_at: `${day(n % 90)}T15:12:00Z`, changed_by: `${of(givens, h(n, 34))} ${of(bases, h(n, 35))}`, version: 3 + (n % 5),
  };
});

type Row = Record<string, unknown> & { id: string };
/** What is sold, asked for and said, as the records of the catalog. */
const records = (() => {
  const every_ = "All clubs", at = (n: number) => `${day(h(n, 41) % 300)}T10:00:00Z`, by = ["Petra Moss", "Grace Lin", "Omar Reid"];
  const base = (n: number, kind: string, name: string) => ({ id: `rec-${kind}-${n}`, kind, name, summary: [] as string[], clubs: [] as string[], where: every_, club: "", state: n % 23 === 9 ? "draft" : n % 31 === 5 ? "later" : n % 37 === 11 ? "gone" : "live", draft: n % 23 === 9 ? "writing" : n % 19 === 3 ? "asked" : null, amount_minor: null as number | null, currency: null as string | null, every: null as string | null, starts_on: null as string | null, ends_on: null as string | null, members: null as number | null, billed_minor: null as number | null, changes_on: null as string | null, next_minor: null as number | null, changed_at: at(n), changed_by: of(by, n) });
  const sold = plans.map((p, n) => ({ ...base(n, "plan", p.name), id: p.id, clubs: p.clubs, where: p.where, club: p.where, state: p.state, draft: p.state === "draft" ? "writing" : null, amount_minor: p.amount_minor, currency: p.currency, every: p.every, members: p.members, billed_minor: p.billed_minor, changes_on: p.changes_on, next_minor: p.next_minor }));
  const things: [string, string[], number][] = [["pack", ["10 classes", "20 classes", "5 swim lessons", "Guest passes"], 9500], ["service", ["Personal training", "Swim lesson, one to one", "Tennis court", "Massage, 60 minutes"], 7500], ["fee", ["Joining fee", "Lost card", "Late cancellation"], 2500], ["retail", ["Towel", "Water bottle", "Goggles", "Padlock", "Resistance band"], 1500]];
  const more = things.flatMap(([kind, names, minor], k) => Array.from({ length: 40 }, (_, n) => { const r = n % 12, own = clubs.filter((c) => c.region === r); return { ...base(n + k * 40, kind, of(names, n)), clubs: own.map((c) => c.id), where: regions[r]![0] as string, club: regions[r]![0] as string, amount_minor: minor + (n % 7) * 500, currency: own[0]!.currency, every: "once" }; }));
  const prices = plans.flatMap((p, i) => p.clubs.slice(0, 18).map((c, n) => { const club = clubs.find((x) => x.id === c)!, all = n === 0; return { ...base(i * 18 + n, "price", p.name), clubs: all ? p.clubs : [c], where: all ? p.where : short(c), club: all ? p.where : short(c), amount_minor: p.amount_minor + (all ? 0 : 200 * (n % 5)), currency: club.currency, every: p.every, starts_on: n % 6 === 2 ? "2026-09-01" : null, ends_on: n % 6 === 2 ? "2027-02-28" : null, changes_on: all ? p.changes_on : null, next_minor: all ? p.next_minor : null }; }));
  const words: [string, string[], string[]][] = [["offer", ["Autumn, first month half price", "Students", "Family of four", "Company day"], ["50% off", "20% off", "10% off"]], ["entitlement", ["Classes", "Pool", "Two guests a month"], ["One Club", "All Clubs"]], ["account_map", ["Memberships", "Personal training", "Shop"], ["4000, full rate", "4100, reduced rate"]], ["message", ["Welcome", "Payment failed", "Birthday", "Freeze starts"], ["Somebody joins, email", "A payment fails, email and text message"]], ["freeze_policy", ["Freezes", "Student freezes"], ["90 days, twice a year"]], ["cancel_policy", ["Cancellations"], ["30 days notice"]], ["debt_policy", ["When a payment fails"], [""]], ["booking_policy", ["Classes", "Courts"], ["7 days ahead"]], ["document", ["Pool and gym waiver", "Membership agreement"], ["To sign"]], ["form", ["Before you train", "Emergency contact"], [""]], ["requirement", ["Pool and gym waiver"], ["Before the first visit"]]];
  const others = words.flatMap(([kind, names, says], k) => Array.from({ length: 24 }, (_, n) => { const some = clubs.filter((c) => c.region === n % 12), all = n < names.length; return { ...base(1000 + k * 24 + n, kind, of(names, n)), summary: [of(says, n)].filter(Boolean), clubs: all ? [] : some.map((c) => c.id), where: all ? every_ : (regions[n % 12]![0] as string), club: all ? "" : (regions[n % 12]![0] as string) }; }));
  return [...sold, ...more, ...prices, ...others] as Row[];
})();
/** The rules for freezes, leaving, changing plan and exceptions, as many as a large organization has. */
const policies = (["freeze_policy", "cancel_policy", "plan_change", "exception_rule", "freeze_kind", "reason"] as const).flatMap((kind, k) => Array.from({ length: [300, 60, 40, 30, 5, 12][k]! }, (_, n): Row => {
  const names = [["Ordinary freeze", "Medical freeze", "Student freeze"], ["Leaving"], ["Changing plan"], ["Exceptions"], ["Ordinary", "Medical", "Military", "Travel", "Pregnancy"], ["Moved away", "Price", "Not using it", "Health", "Other"]][k]!;
  const some = n < names.length ? [] : clubs.filter((c) => c.region === n % 12), p = plans[n % plans.length]!, usd = (minor: number) => `${(minor / 100).toFixed(2)} USD`, waits = n % 17 === 4, kinds_ = ["Ordinary", "Medical", "Travel"];
  const says: Record<string, string> = kind === "freeze_policy" ? { freeze_kind: of(kinds_, n), ...(n % 4 ? { products: p.name } : {}), ...(n % 7 ? { days_a_year: `${30 + (n % 5) * 15} days` } : {}), ...(n % 3 ? { max_days: "30 days" } : {}), ...(n % 5 ? { monthly_fee: usd(500 + (n % 4) * 500) } : {}), fee_once: n % 11 === 2 ? "Yes" : "No" }
    : kind === "cancel_policy" ? { early: n % 3 ? "50% of what is left" : "2 months", cooling_days: "14 days", ends: "When the notice is over" } : kind === "plan_change" ? { begins: n % 2 ? "Any day" : "The first day of a month" } : kind === "exception_rule" ? { second_amount: usd(10_000), second_days: "30 days" } : {};
  return { id: `rule-${kind}-${n}`, kind, name: `${of(names, n)}${some.length ? `, ${regions[n % 12]![0] as string}` : ""}`, says, plans: k > 2 ? null : (says.products ?? "All plans"), clubs: some.map((c) => c.id), where: some.length ? (regions[n % 12]![0] as string) : "All clubs", club: some.length ? (regions[n % 12]![0] as string) : "", state: n % 23 === 9 ? "draft" : n % 23 === 4 ? "later" : "live", draft: waits ? "asked" : n % 23 === 9 ? "writing" : null, asked_at: waits ? `${day(n % 6)}T10:00:00Z` : null, changed_at: `${day(n)}T10:00:00Z`, changed_by: of(["Petra Moss", "Grace Lin", "Omar Reid"], n) };
}));
/** The clubs with the hours they keep. A few have none yet. */
export const hours = clubs.map((c, n): Row => {
  const set = n % 61 !== 40, opens = of(["05:00", "05:30", "06:00"], n), closes = of(["21:00", "22:00", "23:00"], h(n, 43)), off = h(n, 44) % 5;
  return { id: c.id, club_id: c.id, name: c.name, set, item_id: set ? `rec-hours-${n}` : null, live: set, today: !set || n % 47 === 6 ? [] : [{ opens, closes }], next_on: set ? (off ? "2026-12-25" : "2026-12-31") : null, week: !set ? [] : [{ days: ["mon", "tue", "wed", "thu", "fri"], opens, closes, area: null }, { days: ["sat", "sun"], opens: "07:00", closes: "20:00", area: null }, ...(n % 3 ? [{ days: ["mon", "wed", "fri"], opens: "06:30", closes: "20:00", area: "Pool" }] : [])], ahead: !set ? [] : [...(off ? [{ on: "2026-12-25", hours: null, why: "Christmas Day" }] : []), { on: "2026-12-31", hours: { opens: "08:00", closes: "16:00" }, why: "New Year's Eve" }, { on: "2027-01-01", hours: { opens: "10:00", closes: "16:00" }, why: "New Year's Day" }], phone: set ? `+1555${String(2_000_000 + n * 7919).slice(0, 7)}` : null, draft: n % 41 === 9, changed_at: set ? `${day(h(n, 45) % 200)}T10:00:00Z` : null, changed_by: set ? "Petra Moss" : null };
});

/** What is sold, with what it costs at each of its clubs. A few of them have no price. */
const atClubs = (r: Row) => (r.clubs as string[]).map((c, n) => {
  const its = clubs.find((x) => x.id === c)!, i = Number(String(r.id).split("-").pop()), none = i % 13 === 6 && n % 9 === 4, dated = n % 6 === 2;
  return { club_id: c, club: its.name, price_id: none ? null : `rec-price-${i * 18 + n}`, amount_minor: none ? null : (r.amount_minor as number) + 200 * (n % 5), currency: its.currency, starts_on: !none && dated ? "2026-09-01" : null, ends_on: !none && dated ? "2027-02-28" : null };
}).sort((a, b) => Number(a.price_id !== null) - Number(b.price_id !== null) || a.club.localeCompare(b.club));
const priced = records.filter((r) => ["plan", "pack", "service", "fee", "retail"].includes(String(r.kind)) && r.state === "live").map((r): Row => {
  const all = atClubs(r), paid = all.flatMap((c) => c.amount_minor ?? []), dated = all.some((c) => c.ends_on);
  return { id: r.id, kind: r.kind, name: r.name, where: r.where, club: r.club, club_ids: r.clubs, every: r.every, lowest_minor: Math.min(...paid), highest_minor: Math.max(...paid), currency: r.currency, currencies: 1, prices: paid.length, clubs: paid.length, missing: all.length - paid.length, next_on: r.changes_on ?? (dated ? "2027-03-01" : null) };
});

/** Everyone who signs in to Harbor: 6,000 people, most of them at one club. */
const jobs = ["Front desk", "Front desk", "Front desk", "Coach", "Coach", "Club manager", "Membership adviser", "Finance", "Maintenance"];
const roleIds = ["role-desk", "role-desk", "role-desk", "role-coach", "role-coach", "role-manager", "role-sales", "role-finance", "role-care"];
const byName = <T extends { name: string }>(rows: T[]) => { const last = (s: string) => s.replace(/^\S+ /, ""); return rows.sort((a, b) => a.name.localeCompare(b.name) || last(a.name).localeCompare(last(b.name))); };
export const staff = byName(Array.from({ length: 6000 }, (_, n): Row & { name: string } => {
  const name = `${of(givens, h(n, 61))} ${of(bases, h(n, 62))}`, own = of(clubs, h(n, 63)), job = h(n, 64) % jobs.length, wide = n % 97 === 5, area = !wide && n % 23 === 7 ? clubs.filter((c) => c.region === own.region) : [own];
  const status = n % 131 === 9 ? "waiting" : n % 71 === 11 ? "invited" : n % 29 === 13 ? "off" : "active", held = status !== "waiting";
  return {
    id: `staff-${n}`, name, email: `${name.replaceAll(" ", ".").toLowerCase()}@tidewater.example.com`, number: n % 9 ? String(20_000 + n) : null, status, problem: n === 47 ? "The password account could not be made" : null, two_step: status === "invited" ? null : n % 7 !== 2, version: 1,
    last_seen_at: status === "invited" ? null : `${day(status === "off" ? 40 + (h(n, 65) % 400) : h(n, 65) % 9)}T14:20:00Z`, last_seen: status === "invited" ? null : day(status === "off" ? 40 + (h(n, 65) % 400) : h(n, 65) % 9),
    every_club: held && wide, clubs: !held || wide ? [] : area.map((c) => c.id), role_id: held ? [roleIds[job]] : [],
    roles: held ? [{ id: roleIds[job], name: jobs[job], by_group: n % 5 === 1, waits: false, club_count: wide ? null : area.length, clubs: wide ? [] : area.slice(0, 3).map((c) => ({ id: c.id, name: c.name })) }] : [],
    ways: status === "invited" ? [] : [{ provider_id: null, name: "Email and password", email: `${name.replaceAll(" ", ".").toLowerCase()}@tidewater.example.com` }],
  };
}));
/** What no key can be given. */
const forPeople = ["memberships.sell", "memberships.write", "memberships.except", "billing.refund", "schedule.own", "schedule.away"];
const every_ = [...everything, "memberships.except", "billing.books", "schedule.own", "health.read", "content.publish", "imports.run", "settings.manage", "webhooks.manage"];
const reads: Record<string, string[]> = {
  "people.write": ["people.read"], "memberships.sell": ["memberships.read"], "memberships.write": ["memberships.read"], "memberships.except": ["memberships.read"], "billing.write": ["accounts.read"], "billing.refund": ["billing.read", "accounts.read"],
  "schedule.write": ["schedule.read"], "bookings.write": ["schedule.read"], "content.write": ["content.read"], "content.publish": ["content.read"], "documents.write": ["documents.read"],
};
const roleOf = (id: string, name: string, about: string, permissions: string[], groups = 0) => ({ id, name, about, permissions, everything: id === "role-admin", offered: [], offered_away: [], people: id === "role-admin" ? 6 : staff.filter((s) => (s.role_id as string[]).includes(id)).length, groups, version: 1 });
export const roleRows = [
  roleOf("role-admin", "Administrator", "Runs Harbor for every club.", every_), roleOf("role-manager", "Club manager", "Runs a club: its members, staff, classes and money.", everything, 12),
  roleOf("role-coach", "Coach", "Teaches, and marks who came.", ["schedule.read"], 30), roleOf("role-desk", "Front desk", "Lets members in, sells and books.", roles["front-desk"].permissions, 48),
  roleOf("role-finance", "Finance", "Bills, takes payments and closes the month.", ["people.read", "memberships.read", "accounts.read", "billing.read", "billing.write", "billing.refund", "export.read"], 4),
  roleOf("role-care", "Maintenance", "Sees which rooms are in use.", ["schedule.read"]), roleOf("role-sales", "Membership adviser", "Shows people round and sells memberships.", ["people.read", "people.write", "memberships.read", "memberships.sell"], 21),
];
/** One member of the staff, as their own page asks for them. */
const employee = (s: Row) => ({ id: s.id, name: s.name, email: s.email, number: s.number, state: s.status, ways: [{ provider_id: null, name: "Email and password", email: s.email }], problem: s.problem, two_step: s.two_step, version: s.version, last_seen_at: s.last_seen_at, last_sign_in_at: s.last_seen_at, added_at: "2025-02-03T09:00:00Z", open_sessions: 1, group_roles: [],
  roles: (s.role_id as string[]).map((role_id) => ({ role_id, clubs: s.every_club ? null : s.clubs })) });
const taught = ["Yoga", "Swimming", "Cycling", "Strength", "Tennis", "Pilates", "First aid", "Lifeguard"];
/** Everyone who teaches: 4,200 people. */
export const teachers = byName(Array.from({ length: 4200 }, (_, n): Row & { name: string } => {
  const own = of(clubs, h(n, 71)), at = [own, ...(n % 3 ? [] : clubs.filter((c) => c.region === own.region && c.id !== own.id).slice(0, 1 + (n % 4)))], status = n % 37 === 5 ? "left" : "active";
  const qualifications = n % 53 === 9 ? [] : Array.from({ length: 1 + (h(n, 72) % 3) }, (_, k) => ({ qualification_id: `q-${n}-${k}`, name: of(taught, h(n, 73) + k * 3), level: 1, expires_on: (n + k) % 4 ? day(12 - (h(n + k, 74) % 700)) : null }));
  return {
    id: `coach-${n}`, name: `${of(givens, h(n, 75))} ${of(bases, h(n, 76))}`, number: String(4000 + n), has_photo: false, status, staff_user_id: n % 4 ? `staff-${n}` : null, signs_in: n % 4 > 0, next_week: status === "left" ? 0 : h(n, 77) % 19, version: 1,
    club_ids: at.map((c) => c.id), clubs: at.slice(0, 3).map((c) => ({ id: c.id, name: c.name })), club_count: at.length, qualifications, runs_out: qualifications.flatMap((q) => q.expires_on ?? []).sort()[0] ?? null,
  };
}));

/** What needs somebody, and what finds them in the list of members, or in the list of who owes. */
const attention = [["owes", ""], ["no_payment_method", "needs:any:way_to_pay"], ["nobody_covered", "needs:any:nobody_covered"], ["no_guardian", "needs:any:guardian"], ["endless_freeze", "needs:any:no_end"], ["ending_soon", "status:any:leaving"]] as const;
/** How each club stands, counted from its members, so that every number is what the list behind it holds. */
let counted: Map<string, Row & { waits: number[] }> | undefined;
function standing() {
  if (counted) return counted;
  counted = new Map(clubs.map(({ region: _, ...c }, n) => [c.id, { ...c, club_id: c.id, country: regions[Number(c.id.split("-")[1])]![1], active: 0, frozen: 0, owing: 0, overdue_minor: 0, no_way_to_pay: 0, monthly_minor: 6400 + (h(n, 86) % 3000), waits: attention.map(() => 0) }]));
  const add = (r: Row, f: string, n = 1) => { r[f] = Number(r[f]) + n; };
  for (let i = 0; i < PEOPLE; i++) {
    const p = person(i), c = counted.get(p.club_id)!, waits = [p.owes_minor > 0, p.needs === "way_to_pay", p.needs === "nobody_covered", p.needs === "guardian", p.needs === "no_end", p.status === "leaving"];
    if (p.status === "active" || p.status === "leaving") add(c, "active"); else if (p.status === "frozen") add(c, "frozen");
    if (waits[0]) { add(c, "owing"); add(c, "overdue_minor", p.owes_minor); }
    if (waits[1]) add(c, "no_way_to_pay");
    waits.forEach((on, n) => { if (on) c.waits[n]!++; });
  }
  for (const { club_id, owes_minor } of indebted) { const c = counted.get(club_id)!; add(c, "owing"); add(c, "overdue_minor", owes_minor); c.waits[0]!++; }
  for (const c of counted.values()) c.monthly_minor = Number(c.active) * Number(c.monthly_minor);
  // One club is still billed by its other system, and at one nobody has said who bills. At a third Harbor bills some members, and
  // the fourth went back with money still open here.
  for (const c of counted.values()) c.billed_by = "harbor";
  for (const [id, billed_by] of [["club-0-1", "other_system"], ["club-1-2", "nobody_said"]] as const) Object.assign(counted.get(id)!, { billed_by, owing: null, overdue_minor: null, monthly_minor: null });
  Object.assign(counted.get("club-0-4")!, { billed_by: "some_members", owing: 3, overdue_minor: 99_200_00, monthly_minor: 12_400_00 });
  Object.assign(counted.get("club-1-3")!, { billed_by: "other_system", owing: 2, overdue_minor: 98_100_00, monthly_minor: null });
  return counted;
}
/** The currency most clubs use stands first, wherever there is more than one. */
const usual = [...new Set(clubs.map((c) => c.currency))].map((c) => [c, clubs.filter((x) => x.currency === c).length] as const).sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([c]) => c);

const trades = ["Boats", "Print", "Logistics", "Foods", "Software", "Studios", "Engineering", "Legal", "Clinic", "Bakery", "Glass", "Energy"];
/** The companies that pay for their people. */
const companies = byName(Array.from({ length: 3000 }, (_, n): Row & { name: string } => {
  const agreement = n % 10 < 7 ? (n % 17 === 3 ? "ends_soon" : "current") : n % 10 === 7 ? "starts" : "none", people = agreement === "none" ? h(n, 121) % 9 : 3 + (h(n, 121) % 900), who = `${of(givens, h(n, 122))} ${of(bases, h(n, 123))}`, name = `${of(bases, n)}${n >= 40 ? ` and ${of(bases, h(n, 124))}` : ""} ${of(trades, h(n, 125))}`;
  return { id: `company-${n}`, name, contact_name: n % 11 ? who : null, contact_email: n % 11 ? `${who.replaceAll(" ", ".").toLowerCase()}@${name.replaceAll(" ", "").toLowerCase()}.example.com` : null, agreement, until: agreement === "ends_soon" ? day(-(h(n, 126) % 60)) : agreement === "current" && n % 4 ? day(-90 - (h(n, 126) % 700)) : null, starts_on: agreement === "starts" ? day(-9) : null, people, memberships: agreement === "none" || agreement === "starts" ? 0 : Math.round((people * (h(n, 127) % 80)) / 100) };
}));

/** What is planned for memberships: one kind, one member and one day each. */
const planned: [string, string, string, string][] = [
  ["cancel", "Leaving", "Asked for on 2026-12-11.", "Moving away"], ["freeze", "Freeze", "Medical freeze until 2027-03-31, no fee.", "Knee operation"], ["change_plan", "Plan change", "To Peak at 129.00 USD a month, list price.", "Asked for more classes"], ["price", "Price change", "118.00 USD until 2027-12-31. Loyalty.", "Wanted to leave"],
  ["unfreeze", "End of freeze", "Active again.", "Back from a trip"], ["transfer_club", "Club move", "From {club} to {other} at 109.00 USD.", "New job in town"], ["add_person", "Person joins", "Iris Moran is covered.", "New in the household"], ["buy_out", "Leaving early", "Leaves early for 240.00 USD.", "Moving abroad"],
  ["free_days", "Free days", "Nothing to pay until 2027-01-31.", "Pool was closed"], ["end_addon", "Extra ends", "Towel service ends.", "Not used"],
];
const desks = ["Jo Ek", "Petra Moss", "Sami Falk", "Noel Hassan"];
const changes = Array.from({ length: 41_260 }, (_, n): Row => {
  const p = person(h(n, 131) % PEOPLE), [kind, title, text, reason] = of(planned, h(n, 132)), never = n % 97 === 5, other = String(clubs.find((c, i) => i >= h(n, 135) % 60 && c.name.replace("Tidewater ", "") !== p.club)!.name).replace("Tidewater ", "");
  return { id: `change-${n}`, membership_id: `m-${n}`, version: 4, kind, title, text: text.replace("{club}", String(p.club)).replace("{other}", other), reason, on: day(-5 - Math.floor(Math.sqrt(n) * 0.9)), by: n % 5 ? of(desks, h(n, 133)) : "Harbor", at: `${day(1 + (h(n, 134) % 60))}T15:00:00Z`, state: never ? "passed_over" : "scheduled", why_not: never ? "The membership ends before that day." : null, undone_by: null, can_undo: kind !== "price", waived: false, plan: p.plan, person_id: p.id, person: p.name, name: p.name, club: p.club, club_id: p.club_id };
});

/** New prices for everyone on a plan, the newest first. */
const increases = Array.from({ length: 320 }, (_, n): Row => {
  const at = n % 6 ? of(clubs, h(n, 141)) : null, status = n < 7 ? "draft" : n === 7 ? "scheduling" : n < 40 ? "planned" : "in_effect", members = 40 + (h(n, 142) % (at ? 900 : 90_000)), how = of(["percent", "to", "by"], h(n, 143)), draft = status === "draft";
  const plan = of(plans, h(n, 144)), more = how === "percent" ? 450 : 500 + (h(n, 145) % 6) * 100;
  return { id: `rise-${n}`, version: 1, state: draft ? "draft" : status === "scheduling" ? status : "done", status, plan: plan.name, plan_id: plan.id, name: plan.name, cadence: "monthly", club: at?.name.replace("Tidewater ", "") ?? null, club_id: at?.id ?? null, effective_on: n < 40 ? day(-9 - (h(n, 146) % 90)) : day(n), how, amount: how === "percent" ? 400 + (h(n, 147) % 5) * 50 : how === "to" ? 11_900 : more, own_prices: false, reason: of(["Yearly review", "New pool", "Longer opening hours", "Same price in every club"], h(n, 148)), by: of(desks, h(n, 149)), created_at: `${day(1 + n * 3)}T15:00:00Z`, created: day(1 + n * 3), currency: at?.currency ?? "USD", waiting: draft ? members : 0, left_out: h(n, 150) % 20, done: draft ? 0 : members, refused: 0, more_minor: members * more };
});

/** What the billing of each club waits for, and its last run. */
const billing = clubs.map((c, n): Row => {
  const needs_person = h(n, 101) % 3 ? 0 : 1 + (h(n, 102) % 60), decide = h(n, 103) % 7 ? 0 : 1 + (h(n, 104) % 9), unmatched = h(n, 105) % 9 ? 0 : 1 + (h(n, 106) % 4), late = h(n, 107) % 11 ? 0 : 1 + (h(n, 108) % 6), held = h(n, 109) % 13 ? 0 : 2 + (h(n, 110) % 30);
  const payers = 700 + (h(n, 111) % 4200), state = n % 41 === 6 ? "running" : n % 53 === 9 ? "failed" : n % 29 === 4 ? "ready" : "done";
  return {
    id: c.id, club_id: c.id, name: c.name, currency: c.currency, waits: needs_person + decide + unmatched + late + held + (n % 61 === 3 ? 3 : 0), needs_person, write_offs: 0, unanswered: 0, look: 0, decide, answer_soon: 0, waits_long: 0, unmatched, late, to_match: unmatched + late, to_deposit: n % 3 ? 0 : 1 + (n % 5),
    to_deposit_minor: n % 3 ? 0 : 4200 + (h(n, 112) % 90_000), last_payout_on: day(h(n, 113) % 6), last_payout: day(h(n, 113) % 6), missing: n % 83 === 11 ? ["provider", "address"] : n % 47 === 8 ? ["address"] : [], not_billed: held + (n % 61 === 3 ? 3 : 0), left_out: held ? [{ run_id: `run-${n}`, month: "2026-12-01", payers: held }] : [], no_last_day: n % 61 === 3 ? 3 : 0,
    run: { id: `run-${n}`, club_id: c.id, club: c.name, kind: "bill", period_start: "2026-12-01", period_end: "2026-12-31", state, failure: null, currency: c.currency, total_minor: payers * (7400 + (h(n, 114) % 2600)), payers, left_over: held, finished_at: null },
  };
});

/** Two bills of a hundred thousand people. Who owes has not paid the newer one. */
const INVOICES = 200_000;
function invoice(i: number): Row {
  const p = person(((i % (INVOICES / 2)) * 60_013) % PEOPLE), newer = i < INVOICES / 2, credit = i % 211 === 17, owes = newer && !credit && Number(p.owes_minor) > 0, total = owes ? Number(p.owes_minor) : 4900 + (h(i, 91) % 140) * 100, due = owes && Number(p.late_days) > 0;
  const issued_on = newer ? (owes && due ? day(Number(p.late_days)) : day(h(i, 92) % 9)) : day(31 + (h(i, 92) % 30));
  return {
    id: `inv-${i}`, number: `TW-${String(84_200 - (i % 60_000)).padStart(5, "0")}`, club_id: p.club_id, club: p.club, account_id: `acc-${i}`, person_id: p.id, company_id: null, payer: p.name, issued_on, due_on: owes && !due ? day(-9) : issued_on,
    total_minor: total, open_minor: owes ? total : 0, currency: p.currency, paid_minor: credit || owes || i % 307 === 5 || i % 97 === 8 ? 0 : i % 97 === 9 ? 2900 : total, late_days: owes && due ? Number(p.late_days) : 0,
    status: credit ? "credit_note" : owes ? (due ? "overdue" : "open") : i % 307 === 5 ? "credited" : [8, 9].includes(i % 97) ? "written_off" : "paid",
  };
}

/** Payments, the newest first. Most went through. Only a reader loses a card, and only a card or a bank takes money back. */
const PAYMENTS = 120_000;
const lostIt = "The card reader does not know this payment. It may never have begun, or the reader was reset or exchanged since.";
function payment(i: number): Row {
  const p = person((i * 60_013) % PEOPLE), now = Date.parse(`${NOW}T22:40:00Z`), minor = 3900 + (h(i, 102) % 160) * 100, n = h(i, 103) % 10;
  const how = n < 7 ? "card" : n < 9 ? "bank" : of(["cash", "check", "wire"], h(i, 105)), card = how === "card", bank = how === "bank", electronic = card || bank;
  const state = !electronic ? "paid" : i < 40 && i % 13 === 5 ? "sent" : bank && i < 4000 && i % 9 === 4 ? "pending" : card && i % 400 === 9 ? "unknown" : h(i, 101) % 1000 < 48 ? "declined" : "paid", paid = state === "paid";
  const back = paid && i % 83 === 7 ? minor : paid && i % 131 === 9 ? 1500 : 0, returned = paid && !back && electronic && i % 640 === 21, asks = paid && !back && !returned && card && i % 900 === 31, twice = paid && !back && !returned && !asks && card && i % 640 === 53;
  const standing = back ? (back === minor ? "refunded" : "partly_refunded") : returned ? "taken_back" : asks ? "disputed" : state, why = card ? of([["Not enough money", "The bank said there is not enough money."], ["Card expired", "The card has expired."], ["The bank said no", "The bank did not accept it."]], h(i, 110)) : ["Not enough money", "There is not enough money in the account."];
  const look = state === "unknown" ? lostIt : returned ? "This payment was taken back." : twice ? "Paid twice: this is still on the account. Give it back, or keep it as credit." : null, at = now - i * 97_000 - (h(i, 109) % 60) * 1000;
  return {
    id: `pay-${i}`, club_id: p.club_id, account_id: `acc-${i}`, person_id: p.id, payer: p.name, how, label: card ? `${of(["Visa", "Mastercard", "Amex"], h(i, 104))} ${1000 + (h(i, 106) % 9000)}` : bank ? `Bank account ${1000 + (h(i, 106) % 9000)}` : null,
    amount_minor: minor, taken_minor: paid ? minor : null, refunded_minor: back, currency: p.currency, state, standing, cause: state === "unknown" || !electronic ? "staff" : "run", decline_text: state === "declined" ? why[1] : null,
    in_short: state === "declined" ? why[0] : state === "unknown" ? "Card reader lost it" : returned ? of(card ? ["Payer did not recognize it", "Reported as fraud", "Payer had cancelled"] : ["Account closed", "Not enough money", "By the bank"], h(i, 111)) : asks ? "The bank asks for it back" : twice ? "Paid twice" : null, look, twice_minor: twice ? minor : null, to_do: null,
    reference: how === "check" ? String(1200 + (h(i, 107) % 8000)) : null, provider: electronic ? "stripe" : null, provider_ref: electronic && state !== "unknown" ? `pi_${(h(i, 108) * 7919 + i).toString(36).toUpperCase()}` : null, created_at: new Date(at).toISOString(), version: 1,
    status: [({ paid: "paid", refunded: "refunded", partly_refunded: "refunded", taken_back: "taken_back", disputed: "taken_back", declined: "declined" } as Record<string, string>)[standing] ?? "open", ...(look ? ["look"] : [])], on: new Date(at).toISOString().slice(0, 10),
  };
}
/** Three days at every door and desk, newest first. */
const ENTRIES = 180_000, SALES = 90_000;
const clock = (i: number, every: number) => new Date(Date.parse(`${NOW}T22:50:00Z`) - i * every * 1000).toISOString();
const refusals = [["owes", "Overdue: 89.00 USD."], ["ended", "One Club ended on 2026-11-30."], ["frozen", "One Club is frozen until 2027-01-31."], ["unsigned", "To sign first: Waiver."], ["other_club", "One Club does not open this club."], ["outside_hours", "Off Peak opens at 10:00."]] as const;
const gates = ["Front desk", "Turnstile 1", "Turnstile 2", "Pool door"], names = ["Jo Ek", "Ola Fenn", "Sam Rowe", "Mina Toure"];
const guest = (i: number) => person((h(i, 131) * 7) % PEOPLE);
function entry(i: number): Row {
  const p = guest(i), club = clubs[h(i, 132) % clubs.length]!, n = h(i, 133) % 40, [reason, words] = refusals[h(i, 134) % refusals.length]!, lost = n === 7, no = n < 3, anyway = n === 3, point = gates[h(i, 135) % gates.length]!, desk = point === "Front desk";
  return {
    id: `entry-${i}`, happened_at: clock(i, 1.4), person_id: lost ? null : p.id, name: lost ? null : p.name, number: lost ? null : p.number, club_id: club.id, club: club.name, time_zone: club.time_zone, point, answer: lost ? "not_read" : no ? "refused" : anyway ? "anyway" : "in", reason: lost ? "not_read" : no || anyway ? reason : "ok",
    words: lost ? "The card didn't scan completely. Please scan it again, slowly." : no || anyway ? words : "One Club", note: anyway ? of(["Pays on Friday", "Trial day", "Agreed with the manager"], i) : null, how: h(i, 136) % 3 ? "card" : "code", by: desk ? of(names, h(i, 137)) : null, offline: false,
  };
}
const goods = [["Water", "Drinks", 250], ["Cold brew", "Drinks", 450], ["Recovery shake", "Drinks", 850], ["Oat bar", "Snacks", 375], ["Towel", "Rental", 300], ["Padlock", "Accessories", 1200], ["Swim goggles", "Accessories", 2400], ["Swim cap", "Accessories", 900], ["Resistance band", "Accessories", 1500], ["Yoga mat", "Accessories", 4800], ["Racket grip", "Racket", 700], ["Tennis balls, 3", "Racket", 850], ["Club shirt", "Clothing", 3200], ["Club cap", "Clothing", 2600], ["Chalk", "Climbing", 1100], ["Climbing shoe rental", "Rental", 600]] as const;
function sale(i: number): Row {
  const p = guest(i + 9), club = clubs[h(i, 141) % clubs.length]!, n = h(i, 142) % 25, kind = n === 0 ? "return" : n < 3 ? "payment" : "sale", lines = kind === "payment" ? 0 : 1 + (h(i, 143) % 4), items = Array.from({ length: Math.min(3, lines) }, (_, k) => goods[h(i * 5 + k, 144) % goods.length]!), way = kind === "payment" ? ["Cash", "cash"] : of([["Card", "card_terminal"], ["Card", "card_terminal"], ["Cash", "cash"], ["On account", "on_account"], ["Check", "check"]], h(i, 145));
  const amount_minor = kind === "payment" ? 8900 : items.reduce((sum, [, , c]) => sum + c, 0) * (kind === "return" ? -1 : 1);
  return { id: `sale-${i}`, number: 412_880 - i, created_at: clock(i, 3), club_id: club.id, club: club.name, time_zone: club.time_zone, kind, person_id: n % 4 === 3 ? null : p.id, person: n % 4 === 3 ? null : p.name, items: items.map(([name]) => name), lines, methods: [way[0]], method: way[1], amount_minor, currency: club.currency, by: of(names, h(i, 146)), reason: kind === "return" ? of(["Wrong size", "Damaged", "Bought twice"], i) : null };
}
function shelf(i: number): Row {
  const club = clubs[i % clubs.length]!, [name, category, price] = goods[Math.floor(i / clubs.length)]!, counted = category !== "Rental", on_hand = counted ? h(i, 151) % 60 : 0, low_at = counted ? 6 : null, low = counted && on_hand <= 6, missing = counted ? 6 - on_hand : -(2 ** 31);
  return { id: `shelf-${i}`, club: club.name, club_id: club.id, time_zone: club.time_zone, name, category, on_hand: counted ? on_hand : 2 ** 31, amount_minor: price, currency: club.currency, low, missing, counted, item: { id: `item-${Math.floor(i / clubs.length)}`, club_id: club.id, name, category, barcodes: [`08500010${String(10_000 + Math.floor(i / clubs.length) * 17)}`], price_minor: price, currency: club.currency, tax_rate: 0, counted, on_hand, low_at, version: 1, rates: [], sold_lately: 0 } };
}

/** The companies that owe, after the people. */
const INDEBTED = 240;
const indebted = Array.from({ length: INDEBTED }, (_, n) => {
  const { id, name, contact_email } = companies[n * 12]!, club = clubs[h(n, 161) % clubs.length]!, late_days = h(n, 162) % 5 ? 2 + (h(n, 163) % 80) : 0;
  return { kind: "company", id, name, number: null, status: "none", plan: null, plan_id: null, club: club.name.replace("Tidewater ", ""), club_id: club.id, region: club.region, phone: null, texts: false, email: contact_email as string | null, owes_minor: Math.round(6000 + ((h(n, 164) % 1000) / 1000) ** 3 * 140_000), currency: club.currency, late_days, why: "invoice", tries: 0, told_on: null, card: null, invoices: 1 + (h(n, 165) % 3), joined: null, visit: null, age: null, needs: null, company: null };
});
const payer = (i: number) => (i < PEOPLE ? { kind: "person", ...person(i) } : indebted[i - PEOPLE]!);
const whose = (p: { kind: string; id: string }) => (p.kind === "company" ? { person_id: null, company_id: p.id } : { person_id: p.id, company_id: null });

/** One list: how many there are, the row of a number, and the words that are looked in. */
const lists: Record<string, { n: number; row: (i: number) => Row; sorted?: string; words: (r: Row) => string; sums?: string[] }> = {
  people: { n: PEOPLE, row: person, sorted: "name", words: (r) => `${r.name} ${r.number} ${r.phone} ${r.email} ${r.club}` },
  unpaid: { n: PEOPLE + INDEBTED, row: payer, sorted: "name", words: (r) => `${r.name} ${r.number} ${r.club}`, sums: ["owes_minor"] },
  invoices: { n: INVOICES, row: invoice, words: (r) => `${r.payer} ${r.number}`, sums: ["open_minor", "total_minor"] },
  payments: { n: PAYMENTS, row: payment, words: (r) => `${r.payer} ${r.label} ${r.reference} ${r.provider_ref} ${(Number(r.amount_minor) / 100).toFixed(2)} ${r.on}` },
  companies: { n: companies.length, row: (i) => companies[i]!, words: (r) => `${r.name} ${r.contact_name} ${r.contact_email}` },
  "membership-changes": { n: changes.length, row: (i) => changes[i]!, words: (r) => `${r.name} ${r.person_id}` },
  "price-increases": { n: increases.length, row: (i) => increases[i]!, words: (r) => `${r.name} ${r.club} ${r.reason}` },
  "billing/clubs": { n: billing.length, row: (i) => billing[i]!, words: (r) => String(r.name) },
  clubs: { n: clubs.length, row: (i) => standing().get(clubs[i]!.id)!, words: (r) => String(r.name) },
  "signature-rules": { n: rules.length, row: (i) => rules[i]!, words: (r) => `${r.document} ${r.where ?? "all clubs"}` },
  plans: { n: plans.length, row: (i) => plans[i]!, words: (r) => `${r.name} ${r.number} ${r.where}`, sums: ["billed_minor"] },
  content: { n: records.length, row: (i) => records[i]!, words: (r) => String(r.name) },
  rules: { n: policies.length, row: (i) => policies[i]!, words: (r) => String(r.name) },
  prices: { n: priced.length, row: (i) => priced[i]!, words: (r) => String(r.name) },
  staff: { n: staff.length, row: (i) => staff[i]!, sorted: "name", words: (r) => `${r.name} ${r.email} ${r.number}` },
  instructors: { n: teachers.length, row: (i) => teachers[i]!, sorted: "name", words: (r) => `${r.name} ${r.number}` },
  "desk/entries": { n: ENTRIES, row: entry, words: (r) => `${r.name} ${r.number}` },
  "desk/sales": { n: SALES, row: sale, words: (r) => `${r.number} ${r.person} ${(r.items as string[]).join(" ")}` },
  stock: { n: goods.length * clubs.length, row: shelf, words: (r) => `${r.name} ${r.category} ${(r.item as { barcodes: string[] }).barcodes.join(" ")}` },
  "club-hours": { n: hours.length, row: (i) => hours[i]!, words: (r) => String(r.name) },
};
const fieldOf: Record<string, string> = { lowest: "lowest_minor", highest: "highest_minor", owes: "owes_minor", price: "amount_minor", last_visit: "visit", billed: "billed_minor", open: "open_minor", total: "total_minor", amount: "amount_minor" };
const kept = new Map<string, Int32Array>();

function test(where: string) {
  const [f = "", op = "", ...rest] = where.split(":"), v = rest.join(":"), any = new Set(v.split(",").map(decodeURIComponent)), field = fieldOf[f] ?? f;
  return (r: Row) => {
    const x = r[field] ?? (f === "region_id" ? `region-${r.region}` : undefined) ?? (f === "plan_id" ? r.plan_ids : f === "club_id" ? (r.club_ids ?? r.clubs) : undefined), all = Array.isArray(x) ? (x as unknown[]) : [x];
    if (op === "any") return all.some((y) => any.has(String(y)));
    if (op === "none") return !all.some((y) => any.has(String(y)));
    if (op === "over") return Number(x) > Number(v);
    if (op === "under") return Number(x) < Number(v);
    if (op === "from") return x != null && String(x).slice(0, v.length) >= v;
    if (op === "to") return x != null && String(x).slice(0, v.length) <= v;
    if (op === "empty") return (x == null || x === 0) === (v === "yes");
    return Boolean(x) === (v === "yes");
  };
}

/** The numbers of the rows that fit, in their order. Kept, so that the next page is quick. */
function fits(name: string, q: URLSearchParams, may: Set<string> | null): Int32Array {
  const list = lists[name]!, where = q.getAll("where"), scope = q.get("scope"), search = (q.get("search") ?? "").toLowerCase().split(/\s+/).filter(Boolean), sort = q.get("sort") ?? "";
  const key = JSON.stringify([name, where, scope, search, sort, may && [...may][0], may?.size]), was = kept.get(key);
  if (was) return was;
  const at = scope?.startsWith("club:") ? new Set([scope.slice(5)]) : scope?.startsWith("region:") ? new Set(regionRows.find((r) => r.id === scope.slice(7))?.clubs) : may;
  const tests = where.map(test), out: number[] = [];
  for (let i = 0; i < list.n; i++) {
    const r = list.row(i), its = (r.club_ids ?? r.clubs) as string[] | undefined;
    if (name === "unpaid" && !r.owes_minor) continue;
    if (at && name !== "companies" && !(its ? !its.length || its.some((c) => at.has(c)) : at.has(r.club_id as string))) continue;
    if (!tests.every((t) => t(r))) continue;
    if (search.length) { const words = list.words(r).toLowerCase(); if (!search.every((s) => words.includes(s))) continue; }
    out.push(i);
  }
  for (const by of sort.split(",").filter(Boolean).reverse()) {
    const down = by.startsWith("-"), f = by.replace("-", ""), field = fieldOf[f] ?? f;
    const amount = { monthly: "monthly_minor", overdue: "overdue_minor", owes: "owes_minor", open: "open_minor", price: "amount_minor", billed: "billed_minor", lowest: "lowest_minor", highest: "highest_minor", amount: "amount_minor" }[f];
    // The rows of one currency stand together.
    if (amount && amount in list.row(0)) { const value = (i: number) => { const r = list.row(i); if (r.billed_by && r[amount] == null) return (down ? -1 : 1) * 1e15; return (r[amount] || f === "overdue" ? (usual.length - usual.indexOf(String(r.currency))) * 1e12 : 0) + Number(r[amount] ?? 0); }; out.sort((a, b) => (value(a) - value(b)) * (down ? -1 : 1)); continue; }
    if (name === "payments") { if (!down) out.reverse(); continue; }
    if (f === list.sorted) { out.sort((a, b) => (down ? b - a : a - b)); continue; }
    const keys = new Map(out.map((i) => [i, list.row(i)[field] as string | number | null]));
    out.sort((a, b) => { const x = keys.get(a) ?? "", y = keys.get(b) ?? ""; return (typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y))) * (down ? -1 : 1); });
  }
  const all = Int32Array.from(out);
  kept.set(key, all);
  return all;
}

const kinds = [...["0004_content", "0056_rules"].map((f) => readFileSync(new URL(`../../../crates/harbor-server/migrations/${f}.sql`, import.meta.url), "utf8")).join("\n").matchAll(/^\('(\w+)', (\d+), (true|false), \$j\$([\s\S]*?)\$j\$\)/gm)].filter((m) => !["page", "news"].includes(m[1]!)).map((m) => ({ code: m[1]!, position: Number(m[2]), needs_review: m[3] === "true", ...(JSON.parse(m[4]!) as object) }));

type Said = { status: number; body: unknown };
const ok = (body: unknown, status = 200): Said => ({ status, body });

function page(name: string, part: string, q: URLSearchParams, may: Set<string> | null): Said {
  const list = lists[name]!, all = fits(name, q, may), limit = Math.min(200, Number(q.get("limit") ?? 50)), found = q.has("where") || Boolean(q.get("search")), exact = all.length <= 10_000 || found || ["unpaid", "invoices"].includes(name);
  const by = (q.get("sort") ?? "").split(",")[0]!.replace("-", ""), field = fieldOf[by] ?? by;
  const starts = q.get("starts"), down = q.get("sort")?.startsWith("-") ? -1 : 1, valueOf = (r: Row) => (list.sorted === field ? String(r.name).replace(/^\S+( \w\.)? /, "") : String(r[field] ?? ""));
  if (part === "marks") {
    // All of the list, or the part between two marks.
    const low = Number(q.get("after")?.slice(1) ?? 0), high = Number(q.get("until")?.slice(1) ?? all.length), n = Math.min(100, Math.max(1, Math.ceil((high - low) / limit)));
    return ok({ exact, marks: Array.from({ length: n }, (_, k) => { const at = low + Math.floor(((high - low) * k) / n), r = list.row(all[at] ?? 0); return { position: at - low, value: valueOf(r), after: at ? `c${at}` : null }; }) });
  }
  const begins = starts ? all.findIndex((i) => valueOf(list.row(i)).localeCompare(starts, undefined, { sensitivity: "base", numeric: true }) * down >= 0) : 0;
  const after = q.get("after"), before = q.get("before"), end = before ? Number(before.slice(1)) : undefined, top = !after && !before;
  const from = end !== undefined ? Math.max(0, end - limit) : after ? Number(after.slice(1)) : Math.max(0, begins), to = Math.min(all.length, end ?? from + limit);
  const sums = top && list.sums && all.length ? Object.fromEntries(list.sums.filter((s) => name !== "invoices" || (s === "total_minor") === q.getAll("where").includes("status:any:paid")).filter(() => name !== "invoices" || !q.getAll("where").includes("status:any:written_off")).map((s) => { const by_ = new Map<string, number>(); for (const i of all) { const r = list.row(i), c = String(r.currency); by_.set(c, (by_.get(c) ?? 0) + Number(r[s])); } return [s, [...by_].sort((a, b) => usual.indexOf(a[0]) - usual.indexOf(b[0])).map(([currency, amount_minor]) => ({ currency, amount_minor }))]; })) : null;
  // Over many clubs the money is added up after the rows are there.
  const later = name === "invoices" && all.length > 100_000 && !!sums?.total_minor;
  if (q.get("only") === "sums") return ok({ rows: [], next: null, prev: null, total: { count: all.length, exact: true }, sums, sums_later: false });
  return ok({ rows: Array.from(all.slice(from, to), list.row), next: to < all.length ? `c${to}` : null, prev: from > 0 ? `c${from}` : null, total: top ? { count: all.length, exact } : null, sums: later ? undefined : sums, sums_later: Boolean(later) || (!!sums && !exact) });
}

/** What somebody who owes is collected for, as the pages of billing ask for it. */
function debt(i: number) {
  const p = payer(i), invoiced = p.why === "invoice", gone = p.why === "no_method" || p.why === "closed", said = { declined: "The bank said no", funds: "Not enough money", expired: "The card has expired", closed: "Closed", no_method: null }[p.why ?? "declined"];
  return {
    id: `debt-${i}`, club_id: p.club_id, club: clubs.find((c) => c.id === p.club_id)!.name, account_id: `acc-${i}`, ...whose(p), payer: p.name, open_minor: p.owes_minor, due_minor: p.owes_minor, currency: p.currency, by_invoice: invoiced, opened_on: day(p.late_days), days: p.late_days,
    promised_on: i % 5 === 2 ? day(-6) : null, promised_minor: null, promise_note: null, promises_broken: i % 7 === 3 ? 1 : 0, blocked_since: p.late_days > 60 ? day(p.late_days - 60) : null, method: p.card, method_expired: p.why === "expired", last_state: p.tries ? "declined" : null, last_text: said, last_at: p.tries ? `${day(3)}T12:00:00Z` : null,
    in_flight: false, tries: p.tries, needs_person: p.late_days > 45, ask_for_card: gone || p.why === "expired", cause: ({ declined: "bank_said_no", funds: "no_money", expired: "expired", closed: "closed" } as Record<string, string>)[p.why ?? ""] ?? null, to_say: gone ? "Please add a card or another account." : null, cannot_charge: gone ? "No way to pay can be charged" : null, next_action: gone || invoiced ? null : "retry", waits: null, next_on: gone || invoiced ? null : day(-4), write_off: null, version: 1,
  };
}
const account = (i: number) => { const p = payer(i); return { id: `acc-${i}`, club_id: p.club_id, club: clubs.find((c) => c.id === p.club_id)!.name, ...whose(p), currency: p.currency, owes_minor: p.owes_minor, credit_minor: 0, blocked_since: null, collect: "charge", provider: "pretend", way_to_pay: p.card ? "card" : "none", methods: p.card ? [{ id: "pm-1", kind: p.card.startsWith("Bank") ? "bank" : "card", label: p.card, provider: "pretend", is_default: true, expired: p.why === "expired", expires_on: null, finished: null, new_details: false }] : [], entries: p.owes_minor ? [{ kind: "invoice", label: `INV-${10_000 + i}`, memo: null, on: day(p.late_days), amount_minor: p.owes_minor, credit_minor: 0, owes_after_minor: p.owes_minor, source_id: `inv-${i}` }] : [], splits: [], ended_splits: [], booking_fees: [], debt: p.owes_minor ? debt(i) : null, terms_days: null, version: 1 }; };
function debts(q: URLSearchParams, may: Set<string> | null): Said {
  const asks = new URLSearchParams({ search: q.get("search") ?? "", sort: "-owes" }), at = q.get("club_id");
  if (at) asks.set("scope", `club:${at}`);
  const filter = q.get("filter"), all = Array.from(fits("unpaid", asks, may), debt).filter((d) => (filter === "person" ? d.needs_person : filter === "promised" ? d.promised_on : filter === "blocked" ? d.blocked_since : filter !== "write_off"));
  const total = new Map<string, number>(), from = Number(q.get("offset") ?? 0);
  for (const d of all) total.set(d.currency, (total.get(d.currency) ?? 0) + d.open_minor);
  return ok({ debts: all.slice(from, from + Number(q.get("limit") ?? 50)), count: all.length, people: all.filter((d) => d.person_id).length, companies: all.filter((d) => d.company_id).length, total: [...total].map(([currency, amount_minor]) => ({ currency, amount_minor })) });
}

/** Everything the page of one person asks for. Whoever has no plan of their own ended it in the autumn. */
const split = (name: string) => { const [first_name = "", ...rest] = name.split(" "); if (/^[JMR]\.$/.test(rest[0] ?? "")) return { first_name: `${first_name} ${rest.shift()}`, last_name: rest.join(" ") }; return { first_name, last_name: rest.join(" ") }; };
const placeOf = (id: string) => clubs.find((c) => c.id === id)!;
function whole(i: number) {
  const p = person(i), at = placeOf(p.club_id), plan = plans.find((x) => x.id === p.plan_id)!, owes = p.owes_minor, over = p.status === "ended", other = person(i + 1), child = p.age > 24 ? person(i + 2) : null;
  const state = over ? "ended" : p.status === "frozen" ? "frozen" : p.status === "starts" ? "pending" : "active", ends = over ? day(24) : p.status === "leaving" ? "2027-01-31" : null, starts = state === "pending" ? "2027-01-04" : p.joined;
  const freezes = state === "frozen" ? [{ starts_on: day(20), ends_on: "2027-02-15", reason: "Medical" }] : [];
  return {
    p, at, plan, state, ends, starts, freezes, other, child, id: p.id, version: 3, ...split(p.name), preferred_name: null, birth_date: `${2026 - p.age}-06-14`, home_club: at.name, home_club_id: at.id, joined_on: p.joined, category: null, status: "active",
    contacts: [p.email && { id: "c1", kind: "email", value: p.email, is_primary: true, label: null }, p.phone && { id: "c2", kind: "phone", value: p.phone, is_primary: true, label: "mobile" }, { id: "c3", kind: "address", line1: `${12 + (i % 80)} Lantern Street`, line2: null, city: at.name.split(" ")[1], region: null, postal_code: "10751", country: "US", is_primary: true, label: "home" }].filter(Boolean),
    flags: owes ? [{ code: "owes", level: "stop", text: "Owes money." }] : [], old_ids: [{ system: "card", value: p.number }], notes: [{ id: "n1", body: "Prefers a call after six.", author: "Jo Ek", written_at: `${day(40)}T18:00:00Z` }],
    household: child ? [p, child].map((x, n) => ({ ...split(x.name), person_id: x.id, household_id: "home-1", household_name: `The ${split(p.name).last_name} household`, birth_date: n ? "2015-04-02" : `${2026 - p.age}-06-14`, role: n ? "child" : "primary" })) : [],
    relationships: child ? [{ id: "tie-1", ...split(child.name), person_id: child.id, holds: true, reads: "Parent of", rights: ["book_for", "pay_for", "sign_for"], ends_on: null }] : [],
    accounts: [{ id: `acc-${i}`, club: at.name, currency: p.currency, owes_minor: owes, pays_with: p.card ?? "Visa 4417", pays_with_expires_on: p.card?.startsWith("Bank") ? null : p.why === "expired" ? "2026-11-30" : "2028-08-31", way_to_pay: "chosen" }],
    memberships: [{ id: `m-${i}`, amount_minor: plan.amount_minor, billing_cadence: plan.every, billed_through: "2026-12-31", club: at.name, commitment_ends_on: null, currency: p.currency, ends_on: ends, payer_id: p.id, payer_name: p.name, plan: plan.name, starts_on: starts, state, freezes, people: [{ person_id: p.id, ...split(p.name), role: "holder" }] }],
  };
}
function held(i: number) {
  const { p, at, plan, state, ends, starts, freezes } = whole(i), pays = state === "frozen" ? 1500 : p.company ? plan.amount_minor / 2 : plan.amount_minor;
  return [{
    id: `m-${i}`, club: at.name, club_id: at.id, plan: plan.name, plan_id: plan.id, price_minor: plan.amount_minor, currency: p.currency, cadence: plan.every, state, starts_on: starts, today: NOW, covers: 2, notice_days: 30, version: 4, void: false, holder_id: p.id, payer: p.name, payer_id: p.id, billed_through: "2026-12-31", earliest_end: "2027-01-31", cool_off_until: null,
    addons: i % 3 || p.company || freezes.length ? [] : [{ id: "x1", name: "Towel service", price_minor: 1200, cadence: "monthly", from: starts, to: null, while_frozen: false }], shares: p.company ? [{ id: "s1", company: p.company, company_id: "co-1", basis_points: 5000, from: starts, to: null }] : [],
    freezes: freezes.map((f) => ({ from: f.starts_on, to: f.ends_on, name: f.reason, note: null, fee_minor: 1500 })), people: [{ person_id: p.id, name: p.name, from: starts, to: null, role: "holder" }], prices: [{ code: "list_price", for_a_while: false, from: starts, to: null, price_minor: plan.amount_minor, reason: "List price", note: null, approved_by: null }],
    ahead: ends && state !== "ended" ? [{ id: "e1", kind: "end", title: "The membership ends", text: "Asked for at the desk.", on: ends, at: `${day(9)}T15:00:00Z`, by: "Jo Ek", can_undo: true, state: "scheduled", version: 1, waived: false }] : [],
    freeze_kinds: [], leaving: { cooling_days: 14, early: "half of what is left", early_percent: 50, ends_with_month: true, free_for: ["Moved away"], offer: ["freeze", "plan"], rule: "Leaving", rule_id: "rule-leave", why: null },
    outlook: { commitment_ends_on: null, ends_on: ends, moments: [], next_payment: state === "ended" ? null : { on: "2027-01-01", amount_minor: pays, parts: [{ text: state === "frozen" ? "Freeze fee" : plan.name, amount_minor: pays, company_minor: state !== "frozen" && p.company ? plan.amount_minor - pays : 0, days: null, of_days: null, from: "2027-01-01", to: plan.every === "yearly" ? "2027-12-31" : "2027-01-31" }] } },
  }];
}
function family(i: number) {
  const w = whole(i), of_ = (x: typeof w.p, role: string, n: number) => ({ id: `lives-${n}`, person_id: x.id, name: x.name, role, birth_date: n ? "2015-04-02" : w.birth_date, joined_on: x.joined, membership_state: "active", plan: x.plan, version: 1 });
  return { blocks: [], companies: [], merged: [], kinds: [], homes: w.child ? [{ id: "home-1", name: `The ${w.last_name} household`, primary_person_id: w.id, version: 1, people: [of_(w.p, "primary", 0), of_(w.child, "child", 1)] }] : [], ties: w.child ? [{ id: "tie-1", person_id: w.child.id, name: w.child.name, holds: true, kind: "parent", reads: "Parent of", rights: ["book_for", "pay_for", "sign_for"], starts_on: null, ends_on: null, version: 1 }] : [] };
}

type Found = { id: string; name: string; number?: string | null; detail?: string | null };
function found(what: string, q: URLSearchParams, seen: typeof clubs, may: Set<string> | null): Said {
  const ids = q.get("ids")?.split(","), text = q.get("search") ?? "", words = text.toLowerCase().split(/\s+/).filter(Boolean), limit = Number(q.get("limit") ?? 20);
  if (what === "people") return ok({ rows: Array.from(fits("people", new URLSearchParams({ search: text }), may).slice(0, limit), (i) => { const p = person(i); return { id: p.id, name: p.name, number: p.number, detail: `${p.club}, ${p.plan}` }; }), more: true });
  const all: Found[] = what === "coaches" ? coaches
    : what === "clubs" ? seen.map((c) => ({ id: c.id, name: c.name, detail: regions[c.region]![0] }))
    : what === "regions" ? regionRows.map(({ id, name }) => ({ id, name }))
    : what === "plans" ? plans.filter((p) => !may || p.clubs.some((c) => may.has(c))).map((p) => ({ id: p.id, name: p.name, number: p.number, detail: p.where }))
    : what === "staff" ? staff.map((s) => ({ id: s.id as string, name: s.name, number: s.number as string | null, detail: s.email as string }))
    : what === "messages" ? ["Unpaid invoice, first reminder", "Unpaid invoice, last reminder", "Welcome", "Your freeze ends soon"].map((name, n) => ({ id: n ? `tmpl-${n}` : "tmpl-reminder", name, detail: "Email and text message" }))
    : what === "texts" ? documents.map((d, n) => ({ id: `doc-${n}`, name: d, detail: isForm(d) ? "Form" : `Version ${2 + (n % 4)}` })) : [];
  const hit = ids ? all.filter((r) => ids.includes(r.id)) : all.filter((r) => words.every((w) => `${r.name} ${r.number ?? ""} ${r.detail ?? ""}`.toLowerCase().includes(w)));
  return ok({ rows: hit.slice(0, ids ? 100 : limit), more: hit.length > limit });
}

type Pick = { ids?: string[]; list?: string; scope?: string; search?: string; sort?: string; where?: string[]; except?: string[] };
/** Doing one thing to many: first what would happen, then a job. The numbers are the sums of the lines, and the lines are only those it is done to. */
function bulk(action: string, said: Record<string, unknown>, may: Set<string> | null): Said {
  const pick = said.select as Pick, name = pick.list ?? (action.startsWith("plans") ? "plans" : action.startsWith("club-hours") ? "club-hours" : "people"), list = lists[name]!, q = new URLSearchParams();
  if (pick.scope) q.set("scope", pick.scope);
  if (pick.search) q.set("search", pick.search);
  if (pick.sort) q.set("sort", pick.sort);
  for (const w of pick.where ?? []) q.append("where", w);
  const rows = pick.ids ? pick.ids.map((id) => name === "club-hours" ? hours.find((r) => r.id === id)! : id.startsWith("company-") ? payer(PEOPLE + indebted.findIndex((r) => r.id === id)) as Row : list.row(Number(id.split(/p(?:lan-)?/)[1]))) : Array.from(fits(name, q, may), list.row).filter((r) => !pick.except?.includes(r.id));
  if (!said.dry_run) return said.mark ? ok({ job_id: "j3" }, 202) : { status: 422, body: { type: "invalid", detail: "Look first, with dry_run, and send the mark of that answer." } };
  if (name === "club-hours") {
    const set = said.set as { on?: string; closed?: boolean; opens?: string; closes?: string }, can = rows.filter((r) => r.set), none = rows.length - can.length, all = said.show === "missing" ? rows.filter((r) => !r.set) : can;
    return ok({ count: rows.length, can: can.length, mark: "mark-1", cannot: none ? [{ key: "missing", why: "No hours yet", count: none }] : [], effect: [{ name: "Clubs", value: String(can.length) }], rows: all.slice(0, Number(said.limit ?? 5)).map((r) => ({ id: r.id, name: r.name, detail: null, was: (r.today as { opens: string; closes: string }[]).map((x) => `${x.opens} to ${x.closes}`).join(", ") || "Closed", value: set.closed ? "Closed" : `${set.opens} to ${set.closes}`, note: r.next_on === set.on ? "Differs that day already, and is replaced" : null })) });
  }
  const show = String(said.show ?? "can"), limit = Number(said.limit ?? 5), coins = (n: number, currency: string) => new Intl.NumberFormat("en-US", { style: "currency", currency }).format(n / 100);
  const total = (its: Row[], of_: (r: Row) => number) => { const by = new Map<string, number>(); for (const r of its) by.set(String(r.currency), (by.get(String(r.currency)) ?? 0) + of_(r)); return [...by].map(([currency, n]) => coins(n, currency)).join(", "); };
  // Everybody is left out for one reason only, the first that holds.
  const reasons: [string, string, (r: Row) => boolean][] = action === "plans.price" ? [["draft", "Not on sale yet", (r) => r.state === "draft"]] : [
    ["company", "A company, and this goes to people", (r) => r.kind === "company"],
    ...(action === "unpaid.remind" ? [["told", "Reminded in the last 3 days", (r: Row) => r.told_on != null && String(r.told_on) > day(4)] as [string, string, (r: Row) => boolean]] : []),
    ["unreachable", "No email, and no phone that may get text messages", (r) => !r.email && !(r.phone && r.texts)],
  ];
  const out = new Map(reasons.map(([key]) => [key, [] as Row[]])), can: Row[] = [];
  for (const r of rows) (out.get(reasons.find(([, , fits_]) => fits_(r))?.[0] ?? "") ?? can).push(r);
  const cannot = reasons.map(([key, why]) => ({ key, why, count: out.get(key)!.length })).filter((c) => c.count), shown = (out.get(show) ?? can).slice(0, limit);
  if (action === "plans.price") {
    const { percent, from } = said.set as { percent: number; from: string }, then = (r: Row) => Math.round((Number(r.amount_minor) * (1 + percent / 100)) / 100) * 100;
    // What they would pay on that day without this change.
    const else_ = (r: Row) => (r.changes_on && String(r.changes_on) <= from ? Number(r.next_minor) : Number(r.amount_minor)), pay = (r: Row) => Number(r.members) - Number(r.fixed);
    const more = (r: Row) => Math.round(((then(r) - else_(r)) * pay(r)) / (r.every === "yearly" ? 12 : 1)), fixed = can.reduce((n, r) => n + Number(r.fixed), 0);
    return ok({
      count: rows.length, can: can.length, mark: "mark-1", cannot,
      effect: [{ name: "Members who pay it", value: can.reduce((n, r) => n + pay(r), 0).toLocaleString("en-US") }, ...(fixed ? [{ name: "Keep their price, by agreement", value: fixed.toLocaleString("en-US") }] : []), { name: "More a month", value: total(can, more) }, { name: "Notice", value: "30 days before, by email" }],
      rows: shown.map((r) => ({ id: r.id, name: r.name, detail: r.where, was: coins(Number(r.amount_minor), String(r.currency)), value: coins(then(r), String(r.currency)), note: r.changes_on ? `Replaces ${coins(Number(r.next_minor), String(r.currency))}, planned for Feb 1, 2027` : null })),
    });
  }
  const texts = can.filter((r) => !r.email).length, goes = { name: "Goes out", value: texts ? `${(can.length - texts).toLocaleString("en-US")} now by email, ${texts.toLocaleString("en-US")} by text message from 8 AM to 8 PM at their club` : "Now, by email" };
  return ok({
    count: rows.length, can: can.length, mark: "mark-1", cannot, effect: action === "unpaid.remind" ? [{ name: "They owe", value: total(can, (r) => Number(r.owes_minor)) }, goes] : [goes],
    rows: shown.map((r) => ({ id: r.id, name: r.name, detail: r.club, was: null, value: r.owes_minor ? coins(Number(r.owes_minor), String(r.currency)) : null, note: null })),
  });
}

/** The lists the server keeps views of. */
const KEPT = ["people", "unpaid", "invoices", "content", "prices", "club-hours", "staff", "instructors", "desk/entries", "stock", "payments", "companies", "membership-changes", "price-increases", "billing/clubs"];

/** What the server would answer. `role` is who is signed in. */
export function answer(method: string, address: string, body: string | null, role: Role = "regional-manager"): Said {
  const url = new URL(address, "http://x"), q = url.searchParams, path = url.pathname.replace("/v1/", ""), who = roles[role], may = who.at && new Set(who.at);
  const seen = clubs.filter((c) => !may || may.has(c.id)), sent = () => JSON.parse(body ?? "{}") as Record<string, unknown>, desk = role === "front-desk";
  if (path === "session") return ok({ id: `staff-${role}`, kind: "staff", name: who.name, email: `${who.name.split(" ")[0]!.toLowerCase()}@example.com`, expires_at: null, idle_minutes: null, proved_until: null, team: null, way: null, has: ["bulk", "views", "members"], lists: KEPT, setup: { left: 0, finished: true }, permissions: Object.fromEntries(who.permissions.map((p) => [p, who.at])) });
  if (path === "clubs") return ok(seen.map(({ region: _, ...c }) => c));
  if (method === "GET" && path.startsWith("clubs/") && seen.some((c) => c.id === path.slice(6))) { const { region: _, ...c } = seen.find((x) => x.id === path.slice(6))!; return ok({ ...c, state: "open", country: regions[Number(c.id.split("-")[1])]![1], address: "1 Quay Street\nHarbour Point", version: 3 }); }
  if (path === "regions") return ok(regionRows.map((r) => ({ ...r, clubs: r.clubs.filter((c) => !may || may.has(c)) })).filter((r) => r.clubs.length));
  if (path === "overview") {
    const known = [...standing().values()], at = regionRows.find((r) => `region:${r.id}` === q.get("scope"))?.clubs, here = (c: { id: string }) => seen.some((s) => s.id === c.id) && (!at || at.includes(c.id)), its = known.filter((c) => here(c) && (!q.get("club_id") || c.id === q.get("club_id"))), sum = (f: string) => its.reduce((n, c) => n + Number(c[f]), 0), all = known.filter(here), bills = who.permissions.includes("billing.read");
    return ok({
      totals: { people: sum("active") + sum("frozen"), households: 1, active: sum("active"), frozen: sum("frozen"), pending: 214, ending_soon: 8120 }, clubs: all, nobody_charges: [],
      months: Array.from({ length: 12 }, (_, n) => ({ month: `2026-${String(n + 1).padStart(2, "0")}-01`, started: 21_000 + (h(n, 87) % 9000), ended: 17_000 + (h(n, 88) % 7000) })),
      attention: attention.map(([code, filter], n) => ({ code, list: filter ? "people" : "unpaid", filters: filter ? [filter, ...(code !== "no_payment_method" ? [] : q.get("club_id") ? [`club_id:any:${q.get("club_id")}`] : at ? [`region_id:any:${q.get("scope")!.slice(7)}`] : [])] : [], filter: filter || "owes:empty:no", count: its.reduce((sum_, c) => sum_ + c.waits[n]!, 0) })).filter((a, n) => a.count > 0 && (bills || n > 1)),
    });
  }
  if (path === "reports" || path.startsWith("reports/")) return ok(reports(path, q, seen, NOW));
  if (path === "audit-log") return ok({ entries: [], next: null });
  if (path === "views") return ok(method === "POST" ? { id: "v-new", mine: true, left_out: [], version: 1, ...sent() } : []);
  if (path.startsWith("views/")) return ok({});
  if (path === "list-exports") {
    const its = sent(), asks = new URLSearchParams([...["scope", "search", "sort"].flatMap((k) => (its[k] ? [[k, String(its[k])]] : [])), ...((its.where ?? []) as string[]).map((w) => ["where", w])]);
    return ok({ job_id: its.dry_run ? null : "j3", rows: { count: fits(String(its.list), asks, may).length, exact: true }, clubs_left_out: 0 }, its.dry_run ? 200 : 202);
  }
  if (path === "jobs") return ok(desk ? [] : [
    { id: "j1", kind: "export", name: "Members", state: "running", done: 412_000, total: 998_000, problem: null, failed: 0, clubs_left_out: 0, created_at: `${NOW}T22:50:00Z`, finished_at: null, file: null, fetched: false },
    { id: "j2", kind: "export", name: "Unpaid", state: "done", done: 118_204, total: 118_204, problem: null, failed: 0, clubs_left_out: 3, created_at: `${NOW}T20:50:00Z`, finished_at: `${NOW}T20:52:00Z`, file: "/v1/jobs/j2/file", fetched: false },
    { id: "j3", kind: "export", name: "Staff", state: "failed", done: 0, total: 6_000, problem: "Your role no longer lets you export this list.", failed: 0, clubs_left_out: 0, created_at: `${NOW}T19:50:00Z`, finished_at: `${NOW}T19:50:04Z`, file: null, fetched: false },
  ]);
  if (path === "content/reviews" && desk) return ok([]);
  const more = method === "GET" ? also(path, q) : undefined;
  if (more) return ok(more);
  if (path === "content/kinds") return ok(kinds);
  const sold = path.match(/^content\/([\w-]+)\/prices$/) && records.find((r) => r.id === path.split("/")[1]);
  if (sold) return ok(atClubs(sold).filter((c) => !may || may.has(c.club_id)));
  const [, name = "", part] = path.match(/^([a-z/-]+)\/(page|marks)$/) ?? [];
  if (part && lists[name]) return page(name, part, q, may);
  const [, paid_] = path.match(/^payments\/pay-(\d+)$/) ?? [];
  if (paid_) { const p = payment(Number(paid_)); return !may || may.has(p.club_id as string) ? ok({ ...p, status: undefined, on: undefined, paid: ["paid", "partly_refunded"].includes(String(p.standing)) ? [{ invoice_id: "inv-1", number: "TW-84199", amount_minor: p.taken_minor }] : [], refunds: [], disputes: [], to_credit_minor: 0, in_bank_on: null }) : { status: 404, body: { error: { code: "not_found", message: "There is no such payment." } } }; }
  if (path === "billing/failures") return ok([]);
  if (path === "billing/debts") return debts(q, may);
  if (path === "billing/accounts") return ok([account(q.has("company_id") ? PEOPLE + indebted.findIndex((c) => c.id === q.get("company_id")) : Number(q.get("person_id")!.slice(1)))]);
  if (path.startsWith("billing/accounts/acc-")) return ok(account(Number(path.slice(21))));
  if (path === "billing/nobody-charges") return ok([]);
  if (path === "run-by") return ok(q.get("person_id") ? [] : seen.filter((c, n) => (n % 9 === 4 || n < 2) && (!q.get("club_id") || q.get("club_id") === c.id)).map((c, n) => ({ club_id: c.id, area: "payments", name: "Payments", runner: n % 5 < 2 ? "there" : "here", activity_id: null, since: `${day(6 + n * 4)}T09:00:00Z`, data_from: null, late: false, waits_to_charge: n % 5 === 2, move_id: null })));
  const [, who_, what_] = path.match(/^people\/p(\d+)(?:\/(\w+))?$/) ?? [];
  if (who_ && method === "GET") {
    const n = Number(who_);
    if (may && !may.has(person(n).club_id)) return { status: 404, body: { error: { code: "not_found", message: "There is no such person." } } };
    if (!what_) return ok(whole(n));
    if (what_ === "memberships") return ok(held(n));
    if (what_ === "family") return ok(family(n));
    if (what_ === "timeline") return ok({ ahead: held(n)[0]!.ahead, past: [{ id: "t1", kind: "start", title: "Membership started", text: "", on: person(n).joined, at: `${person(n).joined}T15:00:00Z`, by: "Jo Ek", can_undo: false, state: "done", waived: false }] });
    if (what_ === "bookings") return ok({ levels: [], packs: [], past: [], upcoming: person(n).status !== "active" ? [] : ["Spin", "Yoga flow", "Swim technique", "Strength"].map((name, k) => ({ id: `b${k}`, session_id: `s${k}`, group_id: `g${k}`, enrolment_id: null, name, club: placeOf(person(n).club_id).name, instructor: "Ola Fenn", space: "Studio 2", spot: k ? null : "14", minutes: 45, state: k === 2 ? "waiting" : "booked", waitlist_position: k === 2 ? 3 : null, late: false, penalty: null, starts_at: `${day(-1 - k * 2)}T23:00:00Z`, starts_local: `${day(-1 - k * 2)}T18:00`, free_until: `${day(-k * 2)}T23:00:00Z` })) , spaces: person(n).status !== "active" ? [] : [{ id: "court-1", space_id: "club-0-3-room-6", space: "Court 1", club_id: person(n).club_id, person_id: `m-${n}`, minutes: 60, state: "booked", reason: null, starts_at: `${day(-9)}T23:00:00Z`, ends_at: `${day(-9)}T23:59:00Z`, starts_local: `${day(-9)}T18:00`, time_zone: "America/New_York", can_cancel: true, cancel_until: `${day(-8)}T23:00:00Z`, cancel_until_local: `${day(-8)}T18:00` }] });
  }
  if (/^membership-changes\/change-\d+\/undo$/.test(path)) return ok(method === "GET" ? { currency: "USD", outlook: { moments: [], commitment_ends_on: null, ends_on: null, next_payment: { on: "2027-01-01", amount_minor: 12_900, parts: [] } } } : {});
  if (path.startsWith("find/")) return found(path.slice(5), q, seen, may);
  if (path === "roles") return ok({ roles: roleRows, permissions: every_, seen_with: Object.entries(reads).map(([permission, all]) => ({ permission, reads: all })) });
  if (path === "keys/permissions") return ok(every_.filter((p) => !forPeople.includes(p)).map((name) => ({ name, sensitive: !name.endsWith(".read"), needs_last_day: !name.endsWith(".read"), seen_with: name === "access.manage" ? ["desk.use"] : (reads[name] ?? []) })));
  const one_ = path.match(/^staff\/(staff-\d+)$/) && staff.find((s) => s.id === path.slice(6));
  if (one_ && method === "GET") return ok(employee(one_));
  if (path === "schedule/setup") return ok(setup);
  if (path === "cover") return ok(Array.from({ length: 34 }, (_, n) => { const c = of(seen, h(n, 91)), asked = teachers[h(n, 92) % 4200]!.name, open = n < 21, on = `2026-12-${String(open ? 25 + (n % 6) : 12 + (n % 11)).padStart(2, "0")}`, at = 6 + (h(n, 93) % 14);
    return { id: `cover-${n}`, session_id: `s${n}`, name: of(classes, h(n, 94)), club: c.name, on_date: on, starts_local: `${on}T${String(at).padStart(2, "0")}:30`, minutes: 45, space: of(["Studio 1", "Studio 2", "Pool"], n), asked_by: asked, note: n % 7 === 2 ? "Has the flu" : null, state: open ? "open" : n % 4 ? "taken" : "withdrawn", taken_by: open ? null : teachers[h(n, 95) % 4200]!.name, candidates: n % 6 === 1 ? [] : Array.from({ length: 1 + (n % 3) }, (_, k) => { const t = teachers[h(n + k, 96) % 4200]!; return { id: t.id, name: t.name }; }) };
  }));
  if (path === "payroll") return ok(Array.from({ length: 640 }, (_, n) => { const t = teachers[(n % 58) * 7]!, rated = n % 58 !== 11 && !(n % 58 === 30 && n > 300); return { session_id: `s${n}`, instructor_id: t.id, instructor: t.name, minutes: of([45, 60, 60, 90], n), came: 4 + (h(n, 97) % 22), amount_minor: rated ? 3200 + (n % 5) * 400 : null, currency: rated ? "USD" : null }; }));
  if (path === "instructors") return ok(coaches.map((c) => ({ id: c.id, name: c.name, club_ids: ["club-0-3", "club-0-0"], state: "active", qualifications: [], hours: [], has_photo: false, next_week: 6, bio: null, staff_user_id: null, version: 1 })));
  if (path === "schedule") return ok({ club_id: q.get("club_id"), sessions: [], holds: [], busy: [], now_local: `${NOW}T17:52`, open_covers: 0, open_rentals: 0, planned: 0, time_zone: "America/New_York" });
  if (path === "signature-rules" && method === "POST") return ok({ ...rules[0]!, ...sent(), id: "rule-1", state: "draft", signed: 0, changed_by: who.name, changed_at: `${NOW}T22:52:00Z`, version: 1 }, 201);
  const rule = rules.find((r) => path === `signature-rules/${r.id}` || path.startsWith(`signature-rules/${r.id}/`));
  if (rule && path.endsWith("/history")) return ok([
    { version: 3, at: rule.changed_at, by: rule.changed_by, approved_by: "Grace Lin", changes: [{ name: "Expires after", before: "24 months", after: "12 months" }] },
    { version: 2, at: `${day(210)}T10:00:00Z`, by: "Petra Moss", approved_by: "Grace Lin", changes: [{ name: "Applies to clubs", before: "Tidewater Harbour", after: "All clubs" }] },
    { version: 1, at: `${day(540)}T10:00:00Z`, by: "Petra Moss", approved_by: null, changes: [] },
  ]);
  if (rule && path.endsWith("/publish")) return ok({ ...rule, state: "live" });
  if (rule && method === "PATCH") return ok({ ...rule, ...sent(), state: rule.state === "draft" ? "draft" : "changed", changed_by: who.name, changed_at: `${NOW}T22:52:00Z`, version: rule.version + 1 });
  if (rule) return ok(rule);
  if (path === "bulk") return ok(desk ? [] : ["export", "people.message", "unpaid.remind", "plans.price", "club-hours.day"]);
  if (path.startsWith("bulk/")) return bulk(path.slice(5), sent(), may);
  const asked = path.match(/^memberships\/m-(\d+)\/changes\/preview$/);
  if (asked) {
    const m = held(Number(asked[1]))[0]!, next = { on: "2027-01-01", amount_minor: m.price_minor, parts: [{ text: m.plan, amount_minor: m.price_minor, company_minor: 0, days: null, of_days: null, from: null, to: null }] }, stands = { ...m.outlook, moments: [{ on: NOW, state: "active", plan: m.plan, pays_minor: m.price_minor, cadence: m.cadence, free: false }] };
    return ok({ on: NOW, currency: m.currency, before: stands, after: { ...stands, next_payment: next }, fee_minor: 0, paid_ahead_minor: 0, paid_elsewhere_minor: 0, lost: [], set_aside: [], terms: [], needs_waiver: false, second_person: null });
  }
  if (method !== "GET") return ok({ id: "done" }, 202);
  return { status: 404, body: { error: { code: "not_found", message: "There is no such address." } } };
}
