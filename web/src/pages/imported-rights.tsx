import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../api";
import { count, date, many } from "../format";
import { useKept } from "../kept";
import { useScope } from "../scope";
import { Button, type Col, Failed, Field, type FilterField, ListPage, Loading, Page, Section, toast, type View } from "../ui";
import { club, options, useColumns } from "./lists/shared";
import { can } from "./memberships/household";
import { Ask, wrongIn } from "./memberships/saving";

type Import = Schemas["ImportWithRights"];
type Row = Schemas["OpenRight"];
type Numbers = Schemas["ImportedRights"];

/** Why a right is not confirmed together with the others of its import. */
export const inTheWay = (why: string | null | undefined) => ({ email: "Nobody has confirmed the email", child: "Under 18", club: "Another club has a say" })[why ?? ""];
const rights = { view: "See the details", book_for: "Book", pay_for: "Pay", sign_for: "Sign", pick_up: "Pick up" };
const numbers = (ready: number, rest: number) => [ready > 0 && `${count(ready)} to confirm`, rest > 0 && `${count(rest)} to look at one by one`].filter(Boolean).join(", ");
const restOf = (n: Numbers) => n.email_undecided + n.too_young + n.other_clubs;

/** Imports that brought rights over others, each with a page of its own. */
export const useImports = () => useQuery({ queryKey: ["emails-to-confirm", "imports"], queryFn: () => ask(api.GET("/v1/rights-to-confirm")), refetchOnMount: "always" });
export function FromImports({ all }: { all: Import[] }) {
  return (
    <Section title="Rights from an import">
      <ul className="plain-rows">
        {all.map((i) => (
          <li key={i.id}>
            <div className="stacked"><Link className="link" to={`/emails-to-confirm/${i.id}`}>{i.name}</Link><small>{[i.finished_at && `Loaded on ${date(i.finished_at.slice(0, 10))}`, i.by && `by ${i.by}`].filter(Boolean).join(" ")}</small></div>
            <span>{numbers(i.ready, i.left_out)}</span>
          </li>
        ))}
      </ul>
    </Section>
  );
}

const columns: Col<Row>[] = [
  { key: "may", name: "May", width: 220, cell: (r) => <span className="first-big">{can(r.rights)}</span>, phone: "below" },
  { key: "person", name: "For", width: 200, sort: "person", cell: (r) => r.person, phone: "right" },
  { key: "club", name: "Club", width: 180, sort: "club", spare: 2, cell: (r) => r.club },
  { key: "why", name: "Left out", width: 230, held: (r) => inTheWay(r.why), cell: (r) => inTheWay(r.why), phone: "below" },
  { key: "ends_on", name: "Until", width: 120, spare: 1, held: (r) => r.ends_on, cell: (r) => r.ends_on && date(r.ends_on) },
];
const fields: FilterField[] = [
  club, { key: "right", name: "May", kind: "choice", options: options(rights) },
  { key: "why", name: "Left out", kind: "choice", options: options({ email: "Nobody has confirmed the email", child: "Under 18", club: "Another club has a say" }) },
];

/** Everybody who would act for others, to look through before all of them are confirmed at once. */
export function RightsOfImport() {
  const { id = "" } = useParams(), shown = useColumns(columns);
  const [asking, setAsking] = useState(false);
  // What was counted when the page was opened is what is sent.
  const q = useQuery({ queryKey: ["imported-rights", id], queryFn: () => ask(api.GET("/v1/rights-to-confirm/{id}", { params: { path: { id } } })), gcTime: 0, staleTime: Infinity, refetchOnWindowFocus: false, refetchOnReconnect: false });
  if (q.error) return <Page title="Rights from an import"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Rights from an import"><Loading rows={8} /></Page>;
  const n = q.data, rest = restOf(n);
  const views: View[] = [
    { id: "ready", name: "To confirm", where: ["why:any:ready"] },
    { id: "rest", name: "One by one", where: ["why:any:email,child,club"] },
  ];
  return (
    <>
      <ListPage<Row>
        list="rights-to-confirm" title={n.name} about={[n.confirmed > 0 && `${count(n.confirmed)} confirmed`, numbers(n.ready, rest)].filter(Boolean).join(", ")} noun={["right", "rights"]} hint="Name of either" sort="holder"
        first={{ name: "Person", width: 220, sort: "holder", cell: (r) => r.holder }} columns={shown} fields={fields} views={n.ready ? views : views.toReversed()} always={[`import_id:any:${id}`]}
        ahead={[{ name: "Emails and rights", to: "/emails-to-confirm" }]} to={(r) => `/members/${r.holder_id}`} actions={n.ready > 0 && <Button kind="main" onClick={() => setAsking(true)}>Confirm {count(n.ready)}</Button>}
        empty={{ title: n.ready + rest ? "Nothing to confirm here" : "Everything is confirmed" }}
      />
      {asking && <Together id={id} of={n} onClose={() => setAsking(false)} />}
    </>
  );
}

function Together({ id, of: n, onClose }: { id: string; of: Numbers; onClose: () => void }) {
  const client = useQueryClient(), go = useNavigate(), scope = useScope();
  const [how, setHow] = useState(""), [at, setAt] = useState({ confirmed: 0, left: n.ready });
  const [now] = useState(() => ({ ...at }));
  const again = () => { for (const key of ["emails-to-confirm", "imported-rights", "list", "person", "people", "family", "audit"]) void client.invalidateQueries({ queryKey: [key] }); };
  const confirm = useKept(
    async (_: void, key) => {
      // Goes on where it stopped, when a part was lost on the way.
      while (now.left > 0) {
        const done = await sure(() => api.POST("/v1/rights-to-confirm/{id}", { params: { path: { id } }, headers: { "idempotency-key": `${key["idempotency-key"]}-${now.left}` }, body: { ready: now.left, as_of: n.as_of, how } }));
        Object.assign(now, { confirmed: now.confirmed + done.confirmed, left: done.left });
        setAt({ ...now });
      }
      return now.confirmed;
    },
    (confirmed) => { again(); toast(`${many(confirmed, "right")} confirmed.`); void go("/emails-to-confirm"); },
    (e) => { if (e instanceof Failure && e.status === 409) { again(); onClose(); toast(`${now.confirmed ? `${many(now.confirmed, "right")} confirmed. ` : ""}${e.message}`); } },
  );
  const begun = at.confirmed > 0;
  const close = () => { if (begun) again(); onClose(); };
  return (
    <Ask title={`Confirm ${many(at.left, "right")}?`} button={`Confirm ${count(at.left)}`} save={confirm} onClose={close} fields={["how"]}>
      {begun ? <p role="status">{count(at.confirmed)} confirmed, {count(at.left)} left.{confirm.error && " Press Confirm to go on."}</p>
        : <p>From then on these people act for the others.{scope.kind !== "all" && " This is the whole import, not only the club that is shown."}</p>}
      <Field label="How do you know?" value={how} disabled={begun} onChange={(e) => setHow(e.target.value)} hint="Such as: compared with the signed forms. It stays in the history of each person, with your name." maxLength={200} error={wrongIn(confirm)("how")} autoComplete="off" />
    </Ask>
  );
}
