import { keepPreviousData, useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { type ReactNode, useDeferredValue, useState } from "react";
import { useParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { dayAt, todayAt, useClub, useToday } from "../../club";
import { count, date, every, many, money } from "../../format";
import { everywhere, useMay, useSession } from "../../session";
import { useGoAfter } from "../../kept";
import { Button, Choose, DateField, Empty, Facts, Failed, Field, Finish, List, Loading, MoneyField, Page, PickerField, Search, Section, TextButton, Tick } from "../../ui";
import { addMonths } from "../../ui/dates";
import { among } from "../../lists";
import { currencyOf } from "../content/data";
import { price, seen, usePlans, usePlansWait } from "./data";
import { Ask, useSave, wrongIn } from "./saving";

type Row = Schemas["IncreaseRow"];
export const standings: Record<string, string> = { draft: "Not decided", scheduling: "Being planned", stands_still: "Stands still", planned: "Planned", in_effect: "In effect" };
export const how = (r: Row) => (r.how === "percent" ? `${r.amount / 100}% more` : r.currency ? (r.how === "to" ? `To ${money(r.amount, r.currency)}` : `${money(r.amount, r.currency)} more`) : "");
/** The day it was made at its club. One for every club was made on the earliest day at any of them, as in the file of the list. */
export function MadeOn({ of: r }: { of: Row }) {
  const { clubs } = useClub();
  return <>{date(dayAt(r.created_at, clubs, clubs.find((c) => c.id === r.club_id)))}</>;
}
/** The day it is for has come, so it is no longer only planned. */
function useStanding() {
  const { clubs } = useClub();
  return (r: Row) => (r.state === "done" && r.effective_on <= todayAt(clubs, clubs.find((c) => c.id === r.club_id)) ? "In effect" : r.state === "done" ? "Planned" : r.state === "dropped" ? "Dropped" : r.stands_still ? standings.stands_still : standings[r.state] ?? r.state);
}

/** Two short lists stand beside each other. The names in a long one need the whole line. */
const Side = ({ by, children }: { by: boolean; children: ReactNode }) => (by ? <div className="two">{children}</div> : children);

export function New({ onClose }: { onClose: () => void }) {
  const go = useGoAfter();
  const { clubs, id } = useClub();
  const plans = usePlans(), wait = usePlansWait();
  const [planId, setPlan] = useState("");
  const all = everywhere(useSession().data, "memberships.write");
  const [club, setClub] = useState(id || (all ? "" : clubs[0]?.id ?? ""));
  const [kind, setKind] = useState("to");
  const [minor, setMinor] = useState<number | null>(null);
  const [percent, setPercent] = useState("");
  const [from, setFrom] = useState<string | null>(null);
  const [own, setOwn] = useState(false);
  const [reason, setReason] = useState("");
  const plan = plans.find((p) => p.id === planId);
  // Unknown until there is a club or a plan with a price, where the clubs have several.
  const currency = clubs.find((c) => c.id === club)?.currency ?? plan?.currency ?? currencyOf(clubs, undefined);
  const costs = (p: (typeof plans)[number]) => (p.usual_minor != null && p.currency ? price(p.usual_minor, p.currency, p.billing_cadence) : "");
  const share = Math.round(Number(percent.replace(",", ".")) * 100);
  const amount = kind === "percent" ? (share > 0 ? share : null) : minor;
  const today = useToday(club);
  const turn = (n: number) => { const day = `${addMonths(today, n).slice(0, 8)}01`; return { name: date(day), day }; };
  const save = useSave((key) => ask(api.POST("/v1/price-increases", { headers: key, body: { plan_id: planId, club_id: club || null, effective_on: from!, how: kind, amount: amount!, own_prices: own, reason } })), (made) => go(`/price-increases/${made.id}`, "The price increase is saved as a draft."));
  const wrong = wrongIn(save);
  return (
    <Ask title="Add a price increase" button="See who it is for" ready={planId !== "" && from !== null && amount !== null} save={save} onClose={onClose} fields={["club_id", "plan_id", "amount", "effective_on", "reason"]}>
      <Side by={plans.length <= 8 && clubs.length <= 8}>
        {wait ? <PickerField label="Plan" empty="Loading" find={among("plans", [])} value={[]} onChange={() => {}} disabled />
          : plans.length > 8 ? <PickerField label="Plan" find={among("plans", plans.map((p) => ({ id: p.id, name: p.name, state: costs(p) })))} value={planId ? [planId] : []} onChange={([to]) => setPlan(to ?? "")} error={wrong("plan_id")} />
          : <Choose label="Plan" value={planId} onChange={(e) => setPlan(e.target.value)} error={wrong("plan_id")}><option value="">Choose</option>{plans.map((p) => <option key={p.id} value={p.id}>{[p.name, costs(p)].filter(Boolean).join(", ")}</option>)}</Choose>}
        {clubs.length > 8 ? <PickerField label="Club" empty={all ? "All clubs" : "Choose"} find={among("clubs", clubs.map((c) => ({ id: c.id, name: c.name })))} value={club ? [club] : []} onChange={([to]) => setClub(to ?? (all ? "" : club))} error={wrong("club_id")} /> : clubs.length > 1 && <Choose label="Club" value={club} onChange={(e) => setClub(e.target.value)} error={wrong("club_id")}>{all && <option value="">All clubs</option>}{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
      </Side>
      <div className="two">
        <Choose label="How" value={kind} onChange={(e) => setKind(e.target.value)}><option value="to">A new price</option><option value="by">A sum more</option><option value="percent">A percentage more</option></Choose>
        {kind === "percent" ? <Field label="Percent" inputMode="decimal" value={percent} onChange={(e) => setPercent(e.target.value)} error={wrong("amount")} autoComplete="off" /> : !currency ? <Field label={kind === "to" ? "New price" : "More"} hint="Choose a plan or a club first." disabled /> : <MoneyField label={kind === "to" ? "New price" : "More"} currency={currency} value={minor} onChange={setMinor} error={wrong("amount")} />}
      </div>
      <DateField label="From" value={from} onChange={setFrom} from={today} quick={[1, 2, 3].map(turn)} hint="Each member pays it from their next payment on or after this day." error={wrong("effective_on")} />
      <Tick label="Also members with a price of their own" checked={own} onChange={(e) => setOwn(e.target.checked)} />
      <Field label="Reason" value={reason} onChange={(e) => setReason(e.target.value)} error={wrong("reason")} autoComplete="off" />
    </Ask>
  );
}

const states: Record<string, string> = { waiting: "Pays more", done: "Planned", left_out: "Left out", refused: "Could not be planned" };

export function Increase() {
  const { id = "" } = useParams();
  const writes = useMay("memberships.write");
  const [text, setText] = useState("");
  const search = useDeferredValue(text.trim());
  const [state, setState] = useState(""), standing = useStanding();
  const q = useQuery({ queryKey: ["increases", id], queryFn: () => ask(api.GET("/v1/price-increases/{id}", { params: { path: { id } } })), refetchInterval: (x) => (x.state.data?.state === "scheduling" && !x.state.data.stands_still ? 1500 : false) });
  const people = useInfiniteQuery({
    queryKey: ["increases", id, "people", search, state, q.data?.state, q.data?.version], initialPageParam: undefined as string | undefined, placeholderData: keepPreviousData, enabled: q.data !== undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/price-increases/{id}/members", { params: { path: { id }, query: { search: search || undefined, state: state || undefined, after: pageParam, limit: 50 } } })),
    getNextPageParam: (last) => (last.length === 50 ? last.at(-1)!.membership_id : undefined),
  });
  const commit = useSave((key) => ask(api.POST("/v1/price-increases/{id}/commit", { params: seen(id, q.data!.version), headers: key })), undefined, () => "The increase is being planned.");
  const drop = useSave((key) => ask(api.POST("/v1/price-increases/{id}/drop", { params: seen(id, q.data!.version), headers: key })), undefined, () => "Dropped. Nobody pays more.");
  const move = useSave((key, v: { membership_id: string; left_out: boolean }) => ask(api.POST("/v1/price-increases/{id}/members", { params: seen(id, q.data!.version), headers: key, body: v })));
  if (q.error) return <Page title="Price increase"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Price increase"><Loading rows={8} /></Page>;
  const r = q.data, currency = r.currency ?? "USD", draft = writes && r.state === "draft";
  const rows = people.data?.pages.flat() ?? [];
  const error = commit.error ?? drop.error ?? move.error;
  return (
    <Page title={`${r.plan}, ${how(r).toLowerCase()}`} about={`${standing(r)}, from ${date(r.effective_on)}.`}>
      <Section title="Who pays what">
        {r.steps.length ? (
          <table className="headed few">
            <thead><tr><th scope="col">Now</th><th scope="col">Then</th><th scope="col" className="right">Members</th></tr></thead>
            <tbody>{r.steps.map((s) => <tr key={`${s.from_minor}-${s.to_minor}`}><th scope="row">{money(s.from_minor, currency)}</th><td>{money(s.to_minor, currency)}</td><td className="right">{count(s.count)}</td></tr>)}</tbody>
          </table>
        ) : <p className="quiet">Nobody.</p>}
        <Facts rows={[
          ["Together", `${money(r.more_minor, currency)} more ${every[r.cadence] ?? ""}`],
          ["Left out", r.left_out > 0 && r.left_out_because.map((l) => <div key={l.why}>{count(l.count)}: {l.why}</div>)],
          ["Could not be planned", r.refused > 0 && count(r.refused)],
          ["Club", r.club ?? "All clubs"], ["Reason", r.reason], ["By", <>{r.by}, <MadeOn of={r} /></>],
        ]} />
      </Section>
      <Section title="Members">
        <Search label="Search these members" hint="Name" value={text} onChange={setText}><select aria-label="Status" value={state} onChange={(e) => setState(e.target.value)}><option value="">Everyone</option>{Object.entries(states).map(([v, w]) => <option key={v} value={v}>{w}</option>)}</select></Search>
        {people.error ? <Failed error={people.error} again={() => people.refetch()} /> : !people.data ? <Loading rows={5} /> : !rows.length ? <Empty title="Nobody matches" /> : (
          <List label="Members in this increase" rows={rows} old={people.isPlaceholderData} id={(m) => m.membership_id} name={(m) => m.person ?? "Nobody"} sub={(m) => m.club} to={(m) => `/members/${m.person_id}`}
            columns={[
              { name: "Price", phone: true, right: true, cell: (m) => (["left_out", "refused"].includes(m.state) ? money(m.from_minor, m.currency) : <>{money(m.to_minor, m.currency)}<small>now {money(m.from_minor, m.currency)}</small></>) },
              { name: "From", cell: (m) => !["left_out", "refused"].includes(m.state) && date(m.effective_on) },
              { name: "Status", cell: (m) => <>{states[m.state] ?? m.state}{m.why && <small>{m.why}</small>}</> },
              ...(draft ? [{ name: "Leave out", quiet: true, right: true, cell: (m: (typeof rows)[number]) => (m.state === "waiting" || m.by_hand) && <TextButton disabled={move.isPending} aria-label={`${m.by_hand ? "Put back" : "Leave out"} ${m.person}`} onClick={() => move.mutate({ membership_id: m.membership_id, left_out: !m.by_hand })}>{m.by_hand ? "Put back" : "Leave out"}</TextButton> }] : []),
            ]}
            more={people.hasNextPage ? { busy: people.isFetchingNextPage, load: () => people.fetchNextPage() } : undefined} />
        )}
      </Section>
      {error && <Failed error={error} />}
      {r.stands_still && <Finish actions={writes && <Button kind="blue" busy={commit.isPending} onClick={() => commit.mutate()}>Go on</Button>}>{r.stands_still}</Finish>}
      {draft && (
        <Finish actions={<><Button busy={drop.isPending} onClick={() => drop.mutate()}>Drop it</Button><Button kind="blue" busy={commit.isPending} disabled={r.waiting === 0} onClick={() => commit.mutate()}>Plan the increase</Button></>}>
          {many(r.waiting, "member")} will pay more from their next payment on or after {date(r.effective_on)}. Any one of them can be undone until then.
        </Finish>
      )}
    </Page>
  );
}
