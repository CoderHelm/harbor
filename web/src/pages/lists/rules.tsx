import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Navigate, useParams, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { ago, local, money } from "../../format";
import { useGoAfter } from "../../kept";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { Bone, Button, type Col, Empty, Failed, type FilterField, LinkButton, ListPage, Loading, Page, Panel, type View } from "../../ui";
import { draftWord, newOne, pageOf, records, useAddress, useKinds } from "../content/data";
import { New } from "../content/dialogs";
import { Differences } from "../content/differences";
import { Changed, club, options, useColumns, useCurrency } from "./shared";
import "../content.css";

/** One rule, or a name that rules use. */
type Rule = Schemas["RuleRow"];
type Code = "freeze_policy" | "cancel_policy" | "plan_change" | "exception_rule" | "freeze_kind" | "reason";

const states: Record<string, string> = { live: "Live", later: "Starts later", draft: "Not published", not_applied: "Not applied yet", gone: "Not offered any more" };
/** With the change that is on its way to it. */
const status = (r: Rule) => (r.draft && r.state !== "draft" ? `${states[r.state]}, ${r.draft === "writing" ? "has a draft" : `change ${draftWord(r.draft).toLowerCase()}`}` : r.draft && r.draft !== "writing" ? draftWord(r.draft) : states[r.state]!);
const said = (field: string, none?: string) => (r: Rule) => local(r.says[field] ?? none ?? "");
const plans: Col<Rule> = { key: "plans", name: "Plans", width: 140, sort: "plans", cell: (r) => r.plans };
const clubs: Col<Rule> = { key: "club", name: "Clubs", width: 140, sort: "club", cell: (r) => r.where, phone: "below" };
const last: Col<Rule>[] = [
  { key: "state", name: "Status", width: 90, sort: "state", cell: (r) => <span className={r.state === "gone" || r.state === "live" ? "quiet" : "stands"}>{states[r.state]}</span>, phone: "below", small: (r) => (r.state === "live" && !r.draft ? null : <b>{status(r)}</b>) },
  { key: "asked_at", name: "In review", width: 110, sort: "asked_at", cell: (r) => r.asked_at && ago(r.asked_at) },
  { key: "changed_at", name: "Last change", width: 115, sort: "changed_at", cell: (r) => <Changed at={r.changed_at} /> },
  { key: "changed_by", name: "By", width: 120, spare: 2, sort: "changed_by", cell: (r) => r.changed_by },
];
const own: Record<Code, Col<Rule>[]> = {
  freeze_policy: [
    { key: "kind", name: "Kind", width: 110, sort: "freeze_kind", cell: said("freeze_kind") }, plans, clubs,
    { key: "limit", name: "Limit in a year", width: 120, right: true, sort: "days_a_year", cell: said("days_a_year", "No limit") },
    { key: "longest", name: "Freeze length", width: 115, right: true, spare: 1, sort: "max_days", cell: said("max_days", "Any") },
    { key: "amount", name: "Fee", width: 130, right: true, sort: "amount", cell: (r) => (r.says.monthly_fee ? `${local(r.says.monthly_fee)} ${r.says.fee_once === "Yes" ? "once" : "a month"}` : "None") },
  ],
  cancel_policy: [
    plans, clubs, { key: "early", name: "Leaving early", width: 170, cell: said("early") }, { key: "back", name: "Full refund", width: 110, right: true, sort: "cooling_days", cell: said("cooling_days") },
    { key: "ends", name: "Last day", width: 190, off: true, cell: said("ends") }, { key: "free_for", name: "Free for", width: 170, spare: 1, cell: said("free_for") },
  ],
  plan_change: [
    { ...plans, name: "From" }, { key: "into", name: "To", width: 150, cell: said("into", "All plans") }, clubs, { key: "begins", name: "Begins on", width: 170, cell: said("begins") },
    { key: "times", name: "Changes in a year", width: 135, right: true, sort: "times_a_year", cell: said("times_a_year", "No limit") },
  ],
  exception_rule: [
    clubs, { key: "amount", name: "Gives up more than", width: 150, right: true, sort: "amount", cell: said("second_amount") }, { key: "days", name: "Over a limit by", width: 130, right: true, sort: "second_days", cell: said("second_days") },
  ],
  freeze_kind: [],
  reason: [{ key: "leaving", name: "For leaving", width: 110, cell: said("for_leaving") }, { key: "freezing", name: "For a freeze", width: 110, cell: said("for_freezing") }],
};
const tabs: [Code, string][] = [["freeze_policy", "Freezes"], ["plan_change", "Changing plan"], ["cancel_policy", "Leaving"], ["exception_rule", "Exceptions"]];
/** What rules name. Each opens from the menu of the rules that use it. */
const names: Partial<Record<Code, [string, [string, string]]>> = { freeze_kind: ["Kinds of freeze", ["kind", "kinds"]], reason: ["Reasons", ["reason", "reasons"]] };
const uses: Partial<Record<Code, Code[]>> = { freeze_policy: ["freeze_kind", "reason"], cancel_policy: ["reason"] };
const at = (code: Code) => (code === "freeze_policy" ? "/rules" : `/rules?view=${code}`);

/** The rules of the club, one view for each thing they are about. An address from before leads to its view. */
export function Rules() {
  const { kind: code } = useParams(), [params] = useSearchParams(), kinds = useKinds();
  if (kinds.error) return <Page title="Policies"><Failed error={kinds.error} again={() => kinds.refetch()} /></Page>;
  if (!kinds.data) return <Page title="Policies"><Loading rows={12} /></Page>;
  if (code) {
    const kind = kinds.data.find((k) => k.code === code);
    if (!kind) return <Page title="Not found"><Empty title="There is nothing at this address" /></Page>;
    return <Navigate to={code in own ? at(code as Code) : pageOf(kind)} replace />;
  }
  const seen = params.get("view");
  // A view that somebody saved is one of the freezes.
  const now = (seen && seen in own ? seen : "freeze_policy") as Code;
  return <><Differences /><View key={now} code={now} /></>;
}

function View({ code }: { code: Code }) {
  const kind = useKinds().data!.find((k) => k.code === code)!, writes = useMay("content.write"), go = useGoAfter(), address = useAddress(), scope = useScope(), currency = useCurrency(), [adding, setAdding] = useState(false), [params] = useSearchParams();
  const columns = useColumns([...own[code], ...last]), named = names[code], amount = code === "freeze_policy" || code === "exception_rule";
  const views: View[] = [...tabs.map(([id, name]) => ({ id, name })), ...(named ? [{ id: code, name: named[0], later: true }] : [])];
  const always = [`kind:any:${code}`, ...(params.getAll("where").some((w) => w.startsWith("state:")) ? [] : ["state:none:gone"])];
  const fields: FilterField[] = named ? [] : [
    ...(code === "exception_rule" ? [] : [{ key: "plan_id", name: "Plan", kind: "pick" as const, find: records("plan") }]), ...(scope.clubs.length === 1 ? [] : [club]),
    { key: "state", name: "Status", kind: "choice", options: options(states) }, { key: "draft", name: "Draft", kind: "choice", options: ["writing", "asked", "sent_back", "approved"].map((value) => ({ value, name: value === "asked" ? "Waiting for review" : draftWord(value) })) },
    ...(amount ? [{ key: "amount", name: `${code === "freeze_policy" ? "Fee" : "Gives up"}, in ${currency}`, kind: "money" as const, currency, say: (m: number) => money(m, currency) }] : []),
    ...(code === "freeze_policy" ? [{ key: "days_a_year", name: "Limit in a year", kind: "number" as const, unit: "days" }] : []),
  ];
  const add = writes && <Button kind="main" onClick={() => setAdding(true)}>{newOne(kind)}</Button>;
  const facts = (r: Rule): [string, ReactNode][] => own[code].filter((c) => c.key !== "club").map((c): [string, ReactNode] => [c.name, c.key === "plans" ? (r.says.products ?? r.plans) : c.cell(r)]).concat([["Clubs", named ? null : r.where], ["Status", states[r.state]], ["Draft", r.draft && draftWord(r.draft)], ["Last change", `${ago(r.changed_at)}${r.changed_by ? `, ${r.changed_by}` : ""}`]]);
  return (
    <>
      <ListPage<Rule>
        list="rules" title="Policies" noun={named?.[1] ?? ["rule", "rules"]} hint="Name" sort="name" always={always} views={views} fields={fields} actions={add} first={{ name: "Name", width: 230, sort: "name", cell: (r) => r.name || `Unnamed ${kind.name.toLowerCase()}` }}
        columns={named ? columns.filter((c) => c.key !== "asked_at") : columns} more={uses[code]?.map((c) => ({ name: names[c]![0], do: () => go(at(c)) }))} to={(r) => address(r.kind, r.id)} empty={{ title: named ? "None yet" : "No rules yet", children: kind.about, action: add }}
        panel={(r, close) => (
          <Panel key={r.id} title={r.name} about={kind.name} to={address(r.kind, r.id)} follows onClose={close} foot={<LinkButton to={address(r.kind, r.id)}>{writes ? "Edit" : "Open"}</LinkButton>}>
            {!named && <Sentence of={r} />}
            <dl className="sheet-facts">{facts(r).filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>
          </Panel>
        )}
      />
      {adding && <New kind={kind} onClose={() => setAdding(false)} />}
    </>
  );
}

/** The whole rule in words, as the form has it above. */
function Sentence({ of: r }: { of: Rule }) {
  const { clubs, id } = useClub(), here = id || clubs[0]?.id;
  const q = useQuery({ queryKey: ["content", "preview", r.id, r.changed_at, here, "says"], enabled: Boolean(here), staleTime: 60_000, retry: false, queryFn: () => ask(api.POST("/v1/content/{id}/preview", { params: { path: { id: r.id } }, body: { club_id: here!, values: {} } })) });
  return q.error ? null : <p className="panel-says">{q.data ? local(q.data.says ?? "") : <><Bone width="100%" /><Bone width="60%" /></>}</p>;
}
