import { useState } from "react";
import { Navigate, useSearchParams } from "react-router";
import { date, money, phone } from "../../format";
import { find } from "../../lists";
import { useClubAsked, useScope } from "../../scope";
import { useMay } from "../../session";
import { type Bulk, Button, type Chosen, type Col, type FilterField, LinkButton, ListPage, Panel, type View } from "../../ui";
import { Balances } from "../billing/balance";
import { useCan } from "../billing/shared";
import { AddPerson } from "../members";
import { aboutMoney } from "../people";
import { club, Contact, first, options, type Person, plan, useColumns, useCurrency, Write } from "./shared";

const statuses: Record<string, string> = { active: "Active", frozen: "Frozen", leaving: "Leaving", starts: "Starts soon", ended: "Ended", none: "No membership" };
const needs: Record<string, string> = { guardian: "Guardian", way_to_pay: "Payment method", nobody_covered: "People", no_end: "End of freeze", up_to_date: "Membership update" };

/** Nearly everybody is active, so that is said quietly, and the others are seen among them. What somebody owes comes first, since it keeps them at the door. */
function Standing({ row: r }: { row: Person }) {
  if ((r.owes_minor ?? 0) > 0) return <span className="late">{r.status === "active" ? "Owes" : `${statuses[r.status]}, owes`}</span>;
  return <span className={r.status === "active" || r.status === "none" ? "quiet" : "stands"}>{statuses[r.status]}</span>;
}

// The amount is shown where one asks for it: in the view of those who owe, and with a filter or the order by it.
const all: Col<Person>[] = [
  { key: "status", name: "Status", width: 125, cell: (r) => <Standing row={r} />, phone: "right", small: (r) => owes(r) ?? <Standing row={r} /> },
  { key: "owes", name: "Owes", width: 100, right: true, sort: "owes", off: true, cell: (r) => owes(r) },
  { key: "plan", name: "Membership", width: 180, cell: (r) => r.plan, phone: "below" },
  { key: "club", name: "Club", width: 190, cell: (r) => r.club, phone: "below" },
  { key: "needs", name: "Missing", width: 130, off: true, cell: (r) => r.needs && needs[r.needs] },
  { key: "phone", name: "Phone", width: 150, cell: (r) => r.phone && phone(r.phone) },
  { key: "email", name: "Email", width: 230, cell: (r) => r.email },
  { key: "joined", name: "Joined", width: 120, sort: "joined", off: true, cell: (r) => r.joined && date(r.joined) },
  { key: "age", name: "Age", width: 70, right: true, sort: "age", off: true, cell: (r) => r.age },
  { key: "company", name: "Company", width: 170, off: true, cell: (r) => r.company },
];
const owes = (r: Person) => (r.owes_minor && r.owes_minor > 0 && r.currency ? <span className="late">{money(r.owes_minor, r.currency)}</span> : null);
const views: View[] = [
  { id: "all", name: "All" }, { id: "owing", name: "Owing", empty: "No members owe anything", where: ["owes:empty:no"], sort: "-owes" }, { id: "frozen", name: "Frozen", empty: "No members are frozen", where: ["status:any:frozen"] },
  { id: "leaving", name: "Leaving soon", empty: "No members are leaving soon", where: ["status:any:leaving"] }, { id: "missing", name: "Something missing", where: ["needs:empty:no"], later: true },
];
/** Who owes is for whoever sees the billing of the club. The others see it on the page of the one in front of them. */
const withoutMoney = all.filter((c) => c.key !== "owes").map((c): Col<Person> => (c.key === "status" ? { ...c, cell: (r) => <Standing row={{ ...r, owes_minor: 0 }} />, small: undefined } : c));
/** What is missing, without what is about money. */
const missing: View = { id: "missing", name: "Something missing", where: ["needs:any:guardian,nobody_covered,no_end,up_to_date"], later: true };
/** What the lines of the Overview, and links from before, ask for. */
const standings: Record<string, string> = {
  owes: "view=owing", frozen: "view=frozen", ending_soon: "view=leaving", not_billed_yet: "own=1&where=billing:any:waits", no_guardian: "own=1&where=needs:any:guardian", no_payment_method: "own=1&where=needs:any:way_to_pay", nobody_covered: "own=1&where=needs:any:nobody_covered",
  endless_freeze: "own=1&where=needs:any:no_end", not_up_to_date: "own=1&where=needs:any:up_to_date", active: "own=1&where=status:any:active,leaving", pending: "own=1&where=status:any:starts", ended: "own=1&where=status:any:ended", none: "own=1&where=status:any:none",
};

/** Whether they may see what is owed at the club that is shown, or at one of theirs when all are. */
function useBills() {
  const scope = useScope(), here = useCan(scope.kind === "club" ? scope.id : null)("billing.read"), somewhere = useMay("billing.read");
  return scope.kind === "club" ? here : somewhere;
}

/** Every member. People come to find one of them, or all of a kind. */
export function Members() {
  const [params] = useSearchParams(), at = useClubAsked(), bills = useBills();
  const asked = params.get("standing"), standing = asked && (bills || !aboutMoney(asked)) ? asked : undefined, search = !params.has("own") && params.get("search");
  // What is filtered stays, once the club is chosen.
  if (at && params.has("own")) { const rest = new URLSearchParams(params); rest.delete("club"); return <Navigate to={`/members?${rest}`} replace />; }
  if (at || asked || search) return <Navigate to={`/members?${standing ? standings[standing] ?? "" : search ? new URLSearchParams({ own: "1", search }) : ""}`.replace(/\?$/, "")} replace />;
  return <Everyone />;
}

function Everyone() {
  const adds = useMay("people.write"), sells = useMay("memberships.sell"), sends = useMay("messages.send"), keeps = useMay("memberships.write"), currency = useCurrency(), bills = useBills();
  const columns = useColumns(bills ? all : withoutMoney), [doing, setDoing] = useState<Chosen<Person>>(), [adding, setAdding] = useState(false), scope = useScope();
  const bulk: Bulk<Person>[] = sends ? [{ name: "Send a message", action: "people.message", key: "m", run: setDoing }] : [];
  const fields: FilterField[] = [
    club, plan, { key: "status", name: "Status", kind: "choice", options: options(statuses) }, ...(bills ? [{ key: "owes", name: `Owes, in ${currency}`, kind: "money" as const, currency, say: (m: number) => money(m, currency) }] : []), ...(bills ? [{ key: "billing", name: "Billing", kind: "choice" as const, options: [{ value: "waits", name: "Not billed yet" }] }] : []), { key: "needs", name: "Missing", kind: "choice", options: options(needs).filter((o) => bills || o.value !== "way_to_pay") },
    { key: "joined", name: "Joined", kind: "day" }, { key: "age", name: "Age", kind: "number" }, ...(bills || keeps ? [{ key: "company_id", name: "Company", kind: "pick" as const, find: find("companies") }] : []),
    ...(bills && scope.regions.length ? [{ key: "region_id", name: "Region", kind: "pick" as const, find: find("regions") }] : []),
  ];
  return (
    <>
      <ListPage<Person>
        jump list="people" title="Members" noun={["person", "people"]} hint="Name, number, phone or email" sort="name" first={{ ...first, width: 270 }} columns={columns} views={bills ? views : views.flatMap((v) => (v.id === "owing" ? [] : v.id === "missing" ? [missing] : [v]))} fields={fields} to={(r) => `/members/${r.id}`}
        actions={<>{sells && <LinkButton to="/members/join">Sell a membership</LinkButton>}{adds && <Button kind="main" onClick={() => setAdding(true)}>Add a member</Button>}</>} bulk={bulk}
        empty={{ title: "No members yet", children: "Bring them from your old system, or add one by hand.", action: <LinkButton to="/move">Move your data in</LinkButton> }}
        panel={(r, close) => <Beside key={r.id} row={r} onClose={close} />}
      />
      {adding && <AddPerson clubs={scope.all} club={scope.kind === "club" ? scope.id : ""} onClose={() => setAdding(false)} />}
      {doing && <Write what={doing} list="people" onClose={() => setDoing(undefined)} />}
    </>
  );
}

/** What one asks about a person who calls: are they in order, and if not, why. */
function Beside({ row: r, onClose }: { row: Person; onClose: () => void }) {
  const reads = useMay("accounts.read");
  return (
    <Panel title={r.name} about={[r.number, r.club].filter(Boolean).join(", ")} to={`/members/${r.id}`} follows onClose={onClose}>
      {reads && r.owes_minor !== 0 && <Balances of={r.id} />}
      <Contact row={r} more={[["Status", statuses[r.status]], ["Club", r.club], ["Age", r.age], ["Company", r.company], ["Joined", r.joined && date(r.joined)], ["Missing", r.needs && needs[r.needs]]]} />
    </Panel>
  );
}
