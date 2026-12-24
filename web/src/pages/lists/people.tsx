import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { read } from "../../api";
import { count, date, many, money, phone } from "../../format";
import { type Answer, find } from "../../lists";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { Owed } from "../billing/owed";
import { AddPerson } from "../members";
import { Bone, type Bulk, Button, type Chosen, type Col, type FilterField, Group, LinkButton, ListPage, Many, Panel, PickerField, type View } from "../../ui";

/** One person in the list of members. */
type Row = {
  id: string; name: string; number: string | null; status: string; plan: string | null; club: string; phone: string | null; email: string | null; owes_minor: number; currency: string;
  joined: string | null; age: number | null; needs: string | null; company: string | null;
};
/** One person who owes, with why. */
type Debt = Row & { late_days: number; why: string; tries: number; told_on: string | null; card: string | null; invoices: number };

const statuses: Record<string, string> = { active: "Active", frozen: "Frozen", leaving: "Leaving", starts: "Starts soon", ended: "Ended", none: "No membership" };
const whys: Record<string, string> = { declined: "Card declined", expired: "Card expired", funds: "Insufficient funds", closed: "Account closed", no_method: "No payment method" };
const needs: Record<string, string> = { signature: "Signature", guardian: "Guardian", way_to_pay: "Payment method" };
export const options = (words: Record<string, string>) => Object.entries(words).map(([value, name]) => ({ value, name }));
export const club: FilterField = { key: "club_id", name: "Club", kind: "pick", find: find("clubs") }, plan: FilterField = { key: "plan_id", name: "Product", kind: "pick", find: find("plans") };
/** Whoever has one club does not need its name in every row. */
const useColumns = <T,>(all: Col<T>[]) => { const one = useScope().clubs.length === 1; return useMemo(() => (one ? all.filter((c) => c.key !== "club") : all), [all, one]); };
/** An amount is asked for in one currency: that of the clubs that are shown. */
export const useCurrency = () => useScope().clubs[0]?.currency ?? "USD";
const owing = (currency: string): FilterField => ({ key: "owes", name: `Owes, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) });
const who = (r: Row, right: ReactNode) => <><b>{r.name}</b><span>{r.club}</span><span>{right}</span></>;

const first = { name: "Name", width: 270, sort: "name", cell: (r: Row) => r.name, also: (r: Row) => r.number };
// Active is the usual, so only what is not usual is said.
const memberColumns: Col<Row>[] = [
  { key: "club", name: "Club", width: 180, cell: (r) => r.club, phone: "below" },
  { key: "owes", name: "Owes", width: 100, right: true, sort: "owes", cell: (r) => (r.owes_minor ? <span className="late">{money(r.owes_minor, r.currency)}</span> : null), phone: "right", small: (r) => (r.owes_minor ? <span className="late">{money(r.owes_minor, r.currency)}</span> : r.status === "active" ? null : statuses[r.status]) },
  { key: "status", name: "Not active", width: 110, cell: (r) => (r.status === "active" ? null : statuses[r.status]) },
  { key: "plan", name: "Membership", width: 170, cell: (r) => r.plan, phone: "below" },
  { key: "needs", name: "Missing", width: 110, cell: (r) => r.needs && needs[r.needs] },
  { key: "phone", name: "Phone", width: 150, cell: (r) => r.phone && phone(r.phone) },
  { key: "email", name: "Email", width: 240, cell: (r) => r.email },
  { key: "joined", name: "Joined", width: 120, sort: "joined", cell: (r) => r.joined && date(r.joined) },
  { key: "age", name: "Age", width: 70, right: true, sort: "age", off: true, cell: (r) => r.age },
  { key: "company", name: "Company", width: 170, off: true, cell: (r) => r.company },
];
const memberViews: View[] = [
  { id: "all", name: "All" }, { id: "owing", name: "Owing", where: ["owes:empty:no"], sort: "-owes" }, { id: "frozen", name: "Frozen", where: ["status:any:frozen"] },
  { id: "leaving", name: "Leaving soon", where: ["status:any:leaving"] }, { id: "missing", name: "Something missing", where: ["needs:empty:no"] },
];

/** Every member. People come to find one of them, or all of a kind. */
export function MemberList() {
  const adds = useMay("people.write"), sells = useMay("memberships.write"), sends = useMay("messages.send"), currency = useCurrency();
  const columns = useColumns(memberColumns), [doing, setDoing] = useState<Chosen<Row>>(), [adding, setAdding] = useState(false), scope = useScope();
  const bulk: Bulk<Row>[] = sends ? [{ name: "Send a message", action: "people.message", key: "m", run: setDoing }] : [];
  const fields: FilterField[] = [
    club, plan, { key: "status", name: "Status", kind: "choice", options: options(statuses) }, owing(currency), { key: "needs", name: "Missing", kind: "choice", options: options(needs) },
    { key: "joined", name: "Joined", kind: "day" }, { key: "age", name: "Age", kind: "number" }, { key: "company_id", name: "Company", kind: "pick", find: find("companies") },
  ];
  return (
    <>
      <ListPage<Row>
        list="people" title="Members" noun={["person", "people"]} hint="Name, number, phone or email" sort="name" first={first} columns={columns} views={memberViews} fields={fields} to={(r) => `/members/${r.id}`}
        actions={<>{sells && <LinkButton to="/members/join">Sell a membership</LinkButton>}{adds && <Button kind="main" onClick={() => setAdding(true)}>Add a member</Button>}</>} bulk={bulk}
        empty={{ title: "No members yet", children: "They come with the first one who joins, or all at once under Settings, Move data." }}
        panel={(r, close) => <Panel title={r.name} about={[r.number, r.club].filter(Boolean).join(", ")} to={`/members/${r.id}`} follows onClose={close}><Beside key={r.id} row={r} /></Panel>}
      />
      {adding && <AddPerson clubs={scope.all} club={scope.kind === "club" ? scope.id : ""} onClose={() => setAdding(false)} />}
      {doing && <Write what={doing} list="people" onClose={() => setDoing(undefined)} />}
    </>
  );
}

/** What one asks about a person who calls: are they in order, and if not, why. */
function Beside({ row: r }: { row: Row }) {
  const bills = useMay("billing.read"), takes = useMay("billing.write");
  const debt = useQuery({ queryKey: ["owing", r.id], queryFn: () => read<Answer<Debt>>("/v1/unpaid/page", { where: [`id:any:${r.id}`], limit: 1 }), enabled: bills && r.owes_minor > 0 }).data?.rows[0];
  const facts: [string, ReactNode][] = [
    ["Status", statuses[r.status]], ["Membership", r.plan], ["Club", r.club], ["Phone", r.phone && <a className="link" href={`tel:${r.phone}`}>{phone(r.phone)}</a>], ["Email", r.email && <a className="link" href={`mailto:${r.email}`}>{r.email}</a>],
    ["Age", r.age], ["Company", r.company], ["Joined", r.joined && date(r.joined)], ["Missing", r.needs && needs[r.needs]],
  ];
  return (
    <>
      {r.owes_minor > 0 && (
        <div className="owing">
          <b>Owes {money(r.owes_minor, r.currency)}</b>
          {bills && <p>{debt ? why(debt) : <Bone width="30ch" />}</p>}
          <p>{takes && <Link className="link" to={`/members/${r.id}/billing?pay=1`}>Take a payment</Link>}<Link className="link" to={`/members/${r.id}/billing`}>Show the invoices</Link></p>
        </div>
      )}
      <dl className="sheet-facts">{facts.filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>
    </>
  );
}
const why = (d: Debt) => `${whys[d.why] ?? d.why}${d.card ? `, ${d.card}` : ""}. ${many(d.late_days, "day")} late${d.tries ? `, tried ${many(d.tries, "time")}` : ""}.`;

// The question is whom to go after first, and what is in the way.
const debtColumns: Col<Debt>[] = [
  { key: "owes", name: "Owes", width: 140, right: true, sort: "owes", sum: "owes_minor", cell: (r) => money(r.owes_minor, r.currency), phone: "right" },
  { key: "late", name: "Days late", width: 105, right: true, sort: "late_days", cell: (r) => count(r.late_days), phone: "below", small: (r) => `${many(r.late_days, "day")} late` },
  { key: "why", name: "Why", width: 150, sort: "why", cell: (r) => whys[r.why] ?? r.why, phone: "below" },
  { key: "card", name: "Payment method", width: 160, cell: (r) => r.card },
  { key: "tries", name: "Tries", width: 70, right: true, cell: (r) => r.tries || null },
  { key: "told", name: "Last reminder", width: 130, sort: "told_on", cell: (r) => r.told_on && date(r.told_on) },
  { key: "club", name: "Club", width: 180, sort: "club", cell: (r) => r.club },
  { key: "phone", name: "Phone", width: 150, cell: (r) => r.phone && phone(r.phone) },
  { key: "plan", name: "Membership", width: 150, off: true, cell: (r) => r.plan },
  { key: "invoices", name: "Invoices", width: 90, right: true, off: true, cell: (r) => r.invoices },
];
const debtViews: View[] = [
  { id: "all", name: "All" }, { id: "late", name: "Over 60 days", where: ["late_days:over:60"], sort: "-late_days" }, { id: "refused", name: "Card declined", where: ["why:any:declined,expired,funds"] },
  { id: "no", name: "No payment method", where: ["why:any:no_method,closed"] }, { id: "untold", name: "Not reminded", where: ["told_on:empty:yes"] },
];

/** Everybody who owes, and the write offs that wait for a second person. */
export function Unpaid() {
  const [params] = useSearchParams();
  return params.has("filter") ? <Owed /> : <UnpaidList />;
}

function UnpaidList() {
  const sends = useMay("messages.send"), charges = useMay("billing.write"), currency = useCurrency();
  const columns = useColumns(debtColumns), [doing, setDoing] = useState<{ what: "remind" | "charge"; to: Chosen<Debt> }>();
  const bulk: Bulk<Debt>[] = [
    ...(sends ? [{ name: "Send a reminder", action: "unpaid.remind", key: "r", run: (to: Chosen<Debt>) => setDoing({ what: "remind", to }) }] : []),
    ...(charges ? [{ name: "Try the card again", action: "unpaid.charge", key: "t", run: (to: Chosen<Debt>) => setDoing({ what: "charge", to }) }] : []),
  ];
  const fields: FilterField[] = [
    club, { key: "late_days", name: "Days late", kind: "number", unit: "days" }, owing(currency), { key: "why", name: "Why", kind: "choice", options: options(whys) }, { key: "tries", name: "Tries", kind: "number" },
    { key: "told_on", name: "Last reminder", kind: "day" }, plan,
  ];
  const close = () => setDoing(undefined);
  return (
    <>
      <ListPage<Debt>
        list="unpaid" title="Unpaid" noun={["person", "people"]} hint="Name or number" sort="-owes" first={first} columns={columns} views={debtViews} fields={fields} to={(r) => `/members/${r.id}/billing`} bulk={bulk}
        actions={<LinkButton to="/owed?filter=decide">Write offs</LinkButton>}
        empty={{ title: "Nobody owes anything", children: "Whoever does not pay on time stands here the next morning." }}
        panel={(r, done) => <Panel title={r.name} about={[r.number, r.club].filter(Boolean).join(", ")} to={`/members/${r.id}/billing`} follows onClose={done}><Beside key={r.id} row={r} /></Panel>}
      />
      {doing?.what === "remind" && <Write what={doing.to} list="unpaid" reminder onClose={close} />}
      {doing?.what === "charge" && <Many title="Try the card again" list="unpaid" action="unpaid.charge" what={doing.to} noun={["person", "people"]} row={(r) => who(r, money(r.owes_minor, r.currency))} button={(n) => `Charge ${many(n, "person", "people")}`} onClose={close} />}
    </>
  );
}

/** A message to many. A reminder has its text already, with what each of them owes. */
function Write<T extends Row>({ what, list, reminder, onClose }: { what: Chosen<T>; list: string; reminder?: boolean; onClose: () => void }) {
  const [text, setText] = useState(reminder ? "tmpl-reminder" : "");
  return (
    <Many title={reminder ? "Send a reminder" : "Send a message"} list={list} action={reminder ? "unpaid.remind" : "people.message"} set={{ text_id: text }} what={what} noun={["person", "people"]} ready={text !== ""} row={(r) => who(r, r.owes_minor ? money(r.owes_minor, r.currency) : r.email)} button={(n) => `Send to ${count(n)}`} onClose={onClose}>
      <Group><Texts value={text} onChange={setText} /></Group>
    </Many>
  );
}
const Texts = ({ value, onChange }: { value: string; onChange: (id: string) => void }) => <PickerField label="Text" empty="Choose a text" find={find("messages")} value={value ? [value] : []} onChange={([id = ""]) => onChange(id)} />;
