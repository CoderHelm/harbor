// Draws one component in one state, as `?show=` asks. The tests open it and take the pictures.
import { createRoot } from "react-dom/client";
import "../src/font.css";
import "../src/styles.css";
// Either package: they have the same names, so the same page shows both.
import {
  Account, BookButton, Bookings, ClassDetails, Documents, HarborProvider, Household, MemberCard, Memberships, PayBill, PaymentMethods, Plans, Profile, Receipts, Schedule, SignIn, useSchedule,
} from "@components";
import { booked, fake, klass } from "../../hooks/test/harbor.ts";
import { french } from "../../hooks/src/words/fr.ts";
import { spanish } from "../../hooks/src/words/es.ts";
import { arabic } from "./arabic.ts";

type World = ReturnType<typeof fake>;
const LONG = "Donaudampfschifffahrtsgesellschaft Beckenbodengymnastik";
const never = () => new Promise<never>(() => {});

function One({ n = 0 }: { n?: number }) {
  const week = useSchedule("club-1").data;
  const item = week?.classes[n];
  return item ? <BookButton item={item} timeZone={week.time_zone} /> : null;
}

function Details() {
  const week = useSchedule("club-1").data;
  const item = week?.classes[0];
  return item ? <ClassDetails item={{ ...item, description: "Forty five minutes on the bike, with hills. Bring water and a towel." }} timeZone={week.time_zone} level={1} /> : null;
}

/** A member with something of everything. */
const full = (w: World) => {
  w.state.bookings = [booked(), booked({ id: "b2", person_id: "ben", name: "Swim", coach: "Elena R.", room: "Pool", starts_at: "2030-01-08T13:00:00Z" }), booked({ id: "b3", name: "Yoga flow", coach: "Marcus L.", room: "Studio 2", starts_at: "2030-01-09T12:15:00Z", state: "waiting", in_line: 2 })];
  w.state.receipts = [...w.state.receipts, { ...w.state.receipts[0], id: "r2", number: "S2744", date: "2029-12-01", what: "Family, December" }];
  w.state.me = { ...w.state.me, phone: "+1 212 555 0142", address: { line1: "12 Quay Road", city: "Tidewater", postal_code: "10001" } };
};
const old = (w: World) => (full(w), void (w.state.asOf = new Date(Date.now() - 25 * 60_000).toISOString()));
const slow = (w: World) => (full(w), void (w.state.slow = true));
const member = { signedIn: true, children: true };

const scenes: Record<string, { options?: Parameters<typeof fake>[0]; set?: (w: World) => void; show: () => React.ReactNode }> = {
  schedule: { show: () => <Schedule level={1} /> },
  "schedule-britain": { set: (w) => void (w.state.clubs = w.state.clubs.map((c) => ({ ...c, country: "GB" }))), show: () => <Schedule level={1} /> },
  "schedule-member": { options: { signedIn: true, children: true }, show: () => <Schedule level={1} /> },
  "schedule-loading": { set: (w) => Object.assign(w.harbor, { api: { GET: never } }), show: () => <Schedule level={1} /> },
  "schedule-empty": { set: (w) => void (w.state.classes = []), show: () => <Schedule level={1} /> },
  "schedule-problem": { set: (w) => void (w.state.refuse["GET /v1/public/schedule"] = { type: "server", status: 500, detail: "The timetable could not be read." }), show: () => <Schedule level={1} /> },
  "schedule-old": { set: (w) => void (w.state.asOf = new Date(Date.now() - 25 * 60_000).toISOString()), show: () => <Schedule level={1} /> },
  "schedule-checking": { options: { signedIn: true }, set: (w) => void (w.state.slow = true), show: () => <Schedule level={1} /> },
  "schedule-refused": { options: { signedIn: true }, set: (w) => void (w.state.refuse["POST /v1/me/bookings"] = { type: "plan_needed", detail: "Your plan does not include this class." }), show: () => <Schedule level={1} /> },
  "schedule-long": { set: (w) => void (w.state.classes = [{ ...klass("c1", LONG, "06:00", "open", 4), group: "Gesundheitsförderungsprogramm", coach: "Maximiliane-Alexandra W.", room: "Mehrzweckveranstaltungsraum" }, klass("c2", LONG, "07:15", "waitlist", 0)]), show: () => <Schedule level={1} /> },
  button: { options: { signedIn: true }, show: () => <One /> },
  "button-waitlist": { options: { signedIn: true }, show: () => <One n={1} /> },
  "button-closed": { options: { signedIn: true }, show: () => <One n={2} /> },
  "button-checking": { options: { signedIn: true }, set: (w) => void (w.state.slow = true), show: () => <One /> },
  details: { options: { signedIn: true }, show: () => <Details /> },
  account: { options: member, set: full, show: () => <Account level={1} /> },
  "account-old": { options: member, set: old, show: () => <Account level={1} /> },
  "account-signed-out": { show: () => <Account level={1} /> },
  "account-long": { options: member, set: (w) => { full(w); w.state.me = { ...w.state.me, first_name: "Maximiliane-Alexandra", last_name: "Wolfeschlegelsteinhausenbergerdorff", email: "maximiliane-alexandra.wolfeschlegelsteinhausenbergerdorff@example.com" }; w.state.bookings = w.state.bookings.map((b) => ({ ...b, name: LONG })); }, show: () => <Account level={1} /> },
  "sign-in": { options: member, show: () => <SignIn /> },
  "sign-in-signed-out": { show: () => <SignIn /> },
  bookings: { options: member, set: full, show: () => <Bookings /> },
  "bookings-checking": { options: member, set: slow, show: () => <Bookings /> },
  "bookings-empty": { options: member, show: () => <Bookings /> },
  "bookings-signed-out": { show: () => <Bookings /> },
  "bookings-again": { options: { signedIn: true, scopes: ["profile"] }, show: () => <Bookings /> },
  "bookings-problem": { options: member, set: (w) => void (w.state.refuse["GET /v1/me/bookings"] = { type: "server", status: 500, detail: "The bookings could not be read." }), show: () => <Bookings /> },
  memberships: { options: member, set: full, show: () => <Memberships /> },
  "memberships-checking": { options: member, set: slow, show: () => <Memberships /> },
  "pay-bill": { options: member, show: () => <PayBill /> },
  "pay-bill-empty": { options: member, set: (w) => void (w.state.owes = 0), show: () => <PayBill /> },
  "payment-methods": { options: member, show: () => <PaymentMethods /> },
  documents: { options: member, set: (w) => void w.state.documents.push({ id: "d1", title: "Liability waiver", person_id: "ben" }), show: () => <Documents /> },
  household: { options: member, show: () => <Household /> },
  profile: { options: member, set: full, show: () => <Profile /> },
  receipts: { options: member, set: full, show: () => <Receipts /> },
  plans: { options: member, show: () => <Plans level={2} /> },
  "plans-checking": { options: member, set: (w) => void (w.state.slow = true), show: () => <Plans level={2} /> },
  card: { options: { signedIn: true }, show: () => <MemberCard level={1} /> },
  "card-family": { options: { signedIn: true, children: true }, show: () => <MemberCard level={1} /> },
  "card-barcode": { options: { signedIn: true }, set: (w) => void (w.state.code = () => ({ kind: "given", text: "0004217", drawn: "code128", good_until: null })), show: () => <MemberCard level={1} /> },
  "card-signed-out": { show: () => <MemberCard level={1} /> },
  "card-elsewhere": { options: { signedIn: true }, set: (w) => void (w.state.refuse["PUT /v1/me/pass"] = { type: "pass_elsewhere", detail: "Your card is on another phone." }), show: () => <MemberCard level={1} /> },
  "card-none": { options: { signedIn: true }, set: (w) => void (w.state.code = () => ({ kind: "none", reason: "no_membership", detail: "There is no active membership." })), show: () => <MemberCard level={1} /> },
  "card-again": { options: { signedIn: true, scopes: ["profile"] }, show: () => <MemberCard level={1} /> },
  "card-problem": { options: { signedIn: true }, set: (w) => void (w.state.refuse["PUT /v1/me/pass"] = { type: "server", status: 500, detail: "Harbor is having a moment. Try again." }), show: () => <MemberCard level={1} /> },
  "card-long": { options: { signedIn: true, children: true }, set: (w) => void (w.state.names = ["Maximiliane-Alexandra Wolfeschlegelsteinhausenbergerdorff", "عبد الرحمن محمد الشريف"]), show: () => <MemberCard level={1} /> },
};

const asked = new URLSearchParams(window.location.search);
const scene = scenes[asked.get("show") ?? ""];
if (!scene) {
  document.getElementById("at")!.textContent = Object.keys(scenes).join(" ");
} else {
  const w = fake(scene.options);
  scene.set?.(w);
  const rtl = asked.has("rtl");
  if (rtl) {
    document.documentElement.lang = "ar";
    if (!asked.get("show")?.includes("long")) w.state.names = ["نور الهدى محمود", "سليم محمود"];
  }
  const spoken = { es: spanish, fr: french }[asked.get("in") ?? ""];
  if (spoken) document.documentElement.lang = asked.get("in")!;
  createRoot(document.getElementById("at")!).render(<HarborProvider harbor={w.harbor} theme="auto" {...(rtl ? { locale: "ar-EG", words: arabic } : spoken ? { locale: asked.get("in")!, words: spoken } : asked.has("hours") ? { hour12: asked.get("hours") === "12" } : {})}>{scene.show()}</HarborProvider>);
}
