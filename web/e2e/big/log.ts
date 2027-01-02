/** The log of an organization of this size. What was understood of a question is fixed, as the server reads it and not the page. */
type Line = { action: string; title: string; by: string; details?: string[]; reason?: string; club?: string | null; subject?: [type: string, id: string, name?: string]; person?: [id: string, name: string]; what: string; count?: number; part_of?: string; times?: number; zone?: string; /** How many days before the newest. */ days?: number };
const grace = "Grace Lin", nora = "Nora Whitfield", ada = "Ada Rowe", key = "Payroll export (API key, made by Grace Lin)";

export function log(path: string, q: URLSearchParams, now: string, staff: { id: string; name: string }[], clubs: { id: string; name: string }[], someone: { id: string; name: string }) {
  const them: [string, string] = [someone.id, someone.name];
  const all: Line[] = [
    { action: "membership.changed", title: `Froze the All Clubs membership of ${someone.name}`, details: ["From 2027-01-04. Nothing is charged until 2027-02-04"], reason: "Knee operation, back in February", by: "Jo Ek", person: them, subject: ["membership", "m-1"], what: "membership freeze" },
    { action: "documents.recorded", title: "Recorded 214 documents signed earlier", details: ["Signed in: the former system"], by: grace, club: null, what: "document", count: 214, part_of: "part-1", subject: ["papers_before", "part-1"] },
    { action: "staff.changed", title: "Changed the roles of Iris Vale", details: ["Front desk at Tidewater Harbour, now Club manager at Tidewater Harbour and Tidewater Foundry"], by: grace, club: null, subject: ["staff_user", "staff-12", "Iris Vale"], what: "access give" },
    { action: "access.refused", title: "Tried something their role does not allow: Give money back", by: "Jo Ek", times: 4, club: null, subject: ["staff_user", "staff-3"], what: "refused" },
    { action: "refund.asked", title: `Refunded ${someone.name} 64.50 USD`, reason: "Charged for a class that was called off", by: ada, person: them, subject: ["payment", "pay-1"], what: "refund" },
    { action: "session.cancelled", title: "Cancelled Ride 45", details: ["2026-12-24 06:30", "18 booked, 3 on the waitlist"], reason: "The coach is unwell", by: nora, subject: ["session", "s-1"], what: "class cancel", days: 1 },
    { action: "role.changed", title: "Changed the role Front desk", details: ["Can now: See documents", "Can no longer: Change prices"], by: grace, club: null, subject: ["role", "role-desk", "Front desk"], what: "access role", days: 1 },
    { action: "membership.changed", title: `Changed the price of the All Clubs membership of ${someone.name}`, details: ["From 2027-01-01. 129.00 USD a month", "Was 139.00 USD"], reason: "Price match", by: nora, person: them, subject: ["membership", "m-1"], what: "membership price", club: "Tidewater Portland Harbour", zone: "America/Los_Angeles", days: 1 },
    { action: "payroll.fetched", title: "Downloaded the payroll of Tidewater Harbour", details: ["2025-12-01 to 2025-12-15: 640 rows"], by: key, subject: ["club", "club-0-3"], what: "download", days: 370 },
    { action: "settings.changed", title: "Changed the time the database is copied", details: ["Was 02:00, now 03:30"], by: "Harbor", club: null, subject: ["settings", "x"], what: "setting", days: 371 },
  ];
  const entry = (l: Line, n: number) => {
    const named = [["person", l.person?.[0], l.person?.[1]], [l.subject?.[0], l.subject?.[1], l.subject?.[2]]].filter(([, , text]) => text && l.title.includes(text));
    return {
      id: `line-${l.part_of && !l.count ? "in-" : ""}${n}`, occurred_at: new Date(Date.parse(`${now}T22:31:00Z`) - n * 47 * 60_000 - (l.days ?? 0) * 86_400_000).toISOString(), title: l.title, details: l.details ?? [], reason: l.reason ?? null, by: l.by,
      club_id: l.club === null ? null : "club-0-3", club: l.club === undefined ? "Tidewater Harbour" : l.club, time_zone: l.zone ?? (l.club === null ? null : "America/New_York"), count: l.count ?? null, part_of: l.part_of ?? null, times: l.times ?? null,
      links: named.map(([kind, id, text]) => ({ kind, id, text })), actor: { kind: "staff", name: l.by }, action: l.action, subject_type: l.subject?.[0] ?? "x", subject_id: l.subject?.[1] ?? "x", subject_name: l.subject?.[2] ?? null,
      person_id: l.person?.[0] ?? null, person_name: l.person?.[1] ?? null, before: null, after: {},
    };
  };
  if (path === "audit-log/gaps") return [];
  if (path === "audit-log/filters") {
    return {
      what: [["membership", "Memberships"], ["membership freeze", "Memberships frozen"], ["access give", "Access given"], ["refund", "Refunds"], ["class cancel", "Classes cancelled"], ["refused", "Not allowed"]].map(([value, label]) => ({ value, label })),
      by: staff.map((s) => ({ value: s.id, label: s.name })), clubs: clubs.map((c) => ({ value: c.id, label: c.name })),
    };
  }
  if (path === "audit-log/ask") {
    const asked = q.get("q") ?? "", none = { answer: null, find: {}, shown: [], unsure: [], missed: [], page: { entries: [], next: null } };
    const at = (field: string, value: string, label: string, about: string, also: string | null = null) => ({ field, value, label, about, also });
    if (/priya/i.test(asked)) return { ...none, unsure: [{ word: "Priya", choices: [
      at("subject_id", "staff-12", "Priya Shah", "Front desk at Tidewater Harbour", "priya.shah@tidewater.example.com"), at("subject_id", "staff-31", "Priya Shah", "Front desk at Tidewater Harbour", "pshah@tidewater.example.com"),
      at("subject_id", "staff-40", "Priya Nasser", "Club manager at Tidewater Foundry"), at("person_id", someone.id, "Priya Lund", "Member at Tidewater Harbour", "Number P-00504"), at("person_id", "p2", "Priya Lund", "Member at Tidewater Harbour", "Number P-31877"),
    ] }] };
    if (!/froze/i.test(asked)) return { ...none, missed: asked.split(" ") };
    return { ...none, answer: `Jo Ek, on ${new Intl.DateTimeFormat("sv-SE", { dateStyle: "short", timeStyle: "short", timeZone: q.get("time_zone") ?? "America/New_York" }).format(new Date(`${now}T22:31:00Z`))}`, find: { person_id: someone.id, what: "membership freeze" }, shown: [{ field: "about", label: someone.name }, { field: "what", label: "Memberships frozen" }], page: { entries: [entry(all[0]!, 0)], next: null } };
  }
  if (q.get("part_of")) return { entries: Array.from({ length: 50 }, (_, n) => entry({ action: "document.recorded", title: "Recorded a document signed earlier", details: [`Waiver, signed 2024-0${1 + (n % 9)}-12`], by: grace, what: "document", part_of: "part-1", subject: ["document", `d-${n}`] }, n)), next: q.get("after") ? null : "line-in-49" };
  const what = q.get("what")?.split(" ") ?? [], person = q.get("person_id"), subject = q.get("subject_id"), by = staff.find((s) => s.id === q.get("by"))?.name;
  const fits = all.map(entry).filter((e, n) => what.every((w) => all[n]!.what.includes(w)) && (!person || e.person_id === person) && (!subject || e.subject_id === subject) && (!q.get("by") || e.by === by));
  const more = !what.length && !person && !subject && !q.get("by");
  return { entries: fits.slice(0, Number(q.get("limit") ?? 50)), next: more ? "line-9" : null };
}
