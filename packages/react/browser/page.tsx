// Draws one component in one state, as `?show=` asks. The tests open it and take the pictures.
import { createRoot } from "react-dom/client";
import "../src/font.css";
import "../src/styles.css";
// Either package: they have the same names, so the same page shows both.
import { BookButton, HarborProvider, MemberCard, Schedule, useSchedule } from "@components";
import { fake, klass } from "../../hooks/test/harbor.ts";
import { arabic } from "./arabic.ts";

type World = ReturnType<typeof fake>;
const LONG = "Donaudampfschifffahrtsgesellschaft Beckenbodengymnastik";
const never = () => new Promise<never>(() => {});

function One({ n = 0 }: { n?: number }) {
  const week = useSchedule("club-1").data;
  const item = week?.classes[n];
  return item ? <BookButton item={item} timeZone={week.time_zone} /> : null;
}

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
  createRoot(document.getElementById("at")!).render(<HarborProvider harbor={w.harbor} theme="auto" {...(rtl ? { locale: "ar-EG", words: arabic } : asked.has("hours") ? { hour12: asked.get("hours") === "12" } : {})}>{scene.show()}</HarborProvider>);
}
