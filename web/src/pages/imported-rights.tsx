import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../api";
import { count, date, many } from "../format";
import { useKept } from "../kept";
import { useScope } from "../scope";
import { Button, type Col, Dialog, Failed, Field, type FilterField, ListPage, Loading, Page, TextButton, toast, type View } from "../ui";
import { club, options, useColumns } from "./lists/shared";
import { can } from "./memberships/household";
import { Ask, wrongIn } from "./memberships/saving";

type Import = Schemas["ImportWithRights"];
type Row = Schemas["OpenRight"];
type Numbers = Schemas["ImportedRights"];

/** Why a right is not confirmed together with the others of its import. */
export const inTheWay = (why: string | null | undefined) => ({ email: "Nobody has confirmed the email", child: "Under 18", club: "Another club has a say" })[why ?? ""];
export const kinds = { view: "See the details", book_for: "Book", pay_for: "Pay", sign_for: "Sign", pick_up: "Pick up" };
/** What somebody may do, always in the same order, as the start of a line. */
export const Does = ({ rights }: { rights: string[] }) => { const said = can(Object.keys(kinds).filter((k) => rights.includes(k))); return <>{said.charAt(0).toUpperCase() + said.slice(1)}</>; };
const numbers = (ready: number, rest: number) => [ready > 0 && `${count(ready)} to confirm`, rest > 0 && `${count(rest)} to look at one by one`].filter(Boolean).join(", ");
const restOf = (n: Numbers) => n.email_undecided + n.too_young + n.other_clubs;

/** Imports that brought rights over others, each with a page of its own. */
export const useImports = () => useQuery({ queryKey: ["emails-to-confirm", "imports"], queryFn: () => ask(api.GET("/v1/rights-to-confirm")), refetchOnMount: "always", refetchInterval: (x) => (x.state.data?.some((i) => i.running) ? 3_000 : false) });
/** One line for each, beside the title. Of many only the newest, and the others behind a button. */
export function FromImports({ all }: { all: Import[] }) {
  const [open, setOpen] = useState(false), first = all.length > 2 ? 1 : 2;
  const line = (i: Import) => <li key={i.id}><div><span>Import</span> <Link className="link" to={`/emails-to-confirm/${i.id}`}>{i.name}</Link></div><span>{i.running ? `Being confirmed, ${count(i.ready)} left` : numbers(i.ready, i.left_out)}</span></li>;
  return (
    <div className="from-imports">
      <ul aria-label="Rights from an import">{all.slice(0, first).map(line)}{all.length > first && <li><TextButton onClick={() => setOpen(true)}>{count(all.length - first)} more imports</TextButton></li>}</ul>
      {open && (
        <Dialog title="Rights from an import" wide onClose={() => setOpen(false)}>
          <ul className="plain-rows">
            {all.map((i) => (
              <li key={i.id}>
                <div className="stacked"><Link className="link" to={`/emails-to-confirm/${i.id}`}>{i.name}</Link><small>{[i.finished_at && `Loaded on ${date(i.finished_at.slice(0, 10))}`, i.by && `by ${i.by}`].filter(Boolean).join(" ")}</small></div>
                <span>{i.running ? `Being confirmed, ${count(i.ready)} left` : numbers(i.ready, i.left_out)}</span>
              </li>
            ))}
          </ul>
        </Dialog>
      )}
    </div>
  );
}

const columns: Col<Row>[] = [
  { key: "may", name: "May", width: 220, cell: (r) => <Does rights={r.rights} />, phone: "below" },
  { key: "person", name: "For", width: 200, sort: "person", cell: (r) => r.person, phone: "right" },
  { key: "club", name: "Club", width: 180, sort: "club", spare: 2, cell: (r) => r.club },
  { key: "why", name: "Left out", width: 230, held: (r) => inTheWay(r.why), cell: (r) => inTheWay(r.why), phone: "below" },
  { key: "ends_on", name: "Until", width: 120, spare: 1, held: (r) => r.ends_on, cell: (r) => r.ends_on && date(r.ends_on) },
];
const fields: FilterField[] = [
  club, { key: "right", name: "May", kind: "choice", options: options(kinds) },
  { key: "why", name: "Left out", kind: "choice", options: options({ email: "Nobody has confirmed the email", child: "Under 18", club: "Another club has a say" }) },
];

const progress = (n: Numbers) => {
  const r = n.run, now = numbers(n.ready, restOf(n));
  if (n.running) return r?.state === "running" ? `${count(r.confirmed)} of ${count(r.asked)} confirmed so far${r.by ? `, begun by ${r.by}` : ""}. You can close this page.` : `Rights of this import are being confirmed right now. ${now}`;
  if (r?.state === "stopped") return `Stopped after ${count(r.confirmed)}, because ${r.by ?? "whoever began"} may not confirm rights any more.${now && ` ${now}`}`;
  return [n.confirmed > 0 && `${count(n.confirmed)} confirmed`, now].filter(Boolean).join(", ");
};

/** Everybody who would act for others, to look through before all of them are confirmed at once. */
export function RightsOfImport() {
  const { id = "" } = useParams(), shown = useColumns(columns), client = useQueryClient();
  const [asking, setAsking] = useState(false);
  // What was counted when the page was opened is what is sent. While they are being confirmed it says how far that is.
  const q = useQuery({
    queryKey: ["imported-rights", id], queryFn: () => ask(api.GET("/v1/rights-to-confirm/{id}", { params: { path: { id } } })),
    gcTime: 0, staleTime: Infinity, refetchOnWindowFocus: false, refetchOnReconnect: false, refetchInterval: (x) => (x.state.data?.running ? 2_000 : false),
  });
  const runs = q.data?.running ?? false, ran = useRef(runs);
  useEffect(() => {
    if (ran.current && !runs) for (const key of ["emails-to-confirm", "list", "person", "people", "family", "audit"]) void client.invalidateQueries({ queryKey: [key] });
    ran.current = runs;
  }, [runs, client]);
  if (q.error && !q.data) return <Page title="Rights from an import"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Rights from an import"><Loading rows={8} /></Page>;
  const n = q.data, rest = restOf(n);
  const views: View[] = [
    { id: "ready", name: "To confirm", where: ["why:any:ready"] },
    { id: "rest", name: "One by one", where: ["why:any:email,child,club"] },
  ];
  return (
    <>
      <ListPage<Row>
        list="rights-to-confirm" title={n.name} about={<span role="status">{progress(n)}</span>} noun={["right", "rights"]} hint="Name of either" sort="holder"
        first={{ name: "Person", width: 220, sort: "holder", cell: (r) => r.holder }} columns={shown} fields={fields} views={n.ready ? views : views.toReversed()} always={[`import_id:any:${id}`]}
        ahead={[{ name: "Emails and rights", to: "/emails-to-confirm" }]} to={(r) => `/members/${r.holder_id}`} actions={n.ready > 0 && !runs && <Button kind="main" onClick={() => setAsking(true)}>Confirm {count(n.ready)}</Button>}
        empty={{ title: n.ready + rest ? "Nothing to confirm here" : "Everything is confirmed" }}
      />
      {asking && <Together id={id} of={n} onClose={() => setAsking(false)} />}
    </>
  );
}

function Together({ id, of: n, onClose }: { id: string; of: Numbers; onClose: () => void }) {
  const client = useQueryClient(), scope = useScope();
  const [how, setHow] = useState("");
  const again = () => { for (const key of ["emails-to-confirm", "imported-rights", "list"]) void client.invalidateQueries({ queryKey: [key] }); };
  const confirm = useKept(
    (_: void, key) => sure(() => api.POST("/v1/rights-to-confirm/{id}", { params: { path: { id } }, headers: key, body: { ready: n.ready, as_of: n.as_of, how } })),
    (run) => { client.setQueryData<Numbers>(["imported-rights", id], { ...n, running: true, run }); void client.invalidateQueries({ queryKey: ["emails-to-confirm"] }); onClose(); },
    (e) => { if (e instanceof Failure && e.status === 409) { again(); onClose(); toast(e.message); } },
  );
  return (
    <Ask title={`Confirm ${many(n.ready, "right")}?`} button={`Confirm ${count(n.ready)}`} save={confirm} onClose={onClose} fields={["how"]}>
      <p>From then on these people act for the others.{scope.kind !== "all" && " This is the whole import, not only the club that is shown."}</p>
      <Field label="How do you know?" value={how} onChange={(e) => setHow(e.target.value)} hint="Such as: compared with the signed forms. It stays in the history of each person, with your name." maxLength={200} error={wrongIn(confirm)("how")} autoComplete="off" />
    </Ask>
  );
}
