import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { Fragment, type ReactNode, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask } from "../../api";
import { useClub } from "../../club";
import { local } from "../../format";
import { find } from "../../lists";
import { Bone, Failed, Field, Form, Group, IconButton, Line, Menu, MoneyField, PickerField, Segments, Tick } from "../../ui";
import { useSettled } from "../memberships/data";
import { type Item, type Money, records, type Values } from "./data";
import { sent, type useDraft } from "./saving";

/** The rules that are written as a sentence with its limits, and saved by a button. What they name is saved the same way. */
export const ruled = (kind: string) => kind in forms;

type Draft = ReturnType<typeof useDraft>;
type Wrong = (path: string) => string | undefined;

const Unit = ({ children, words }: { children: ReactNode; words: ReactNode }) => <span className="with-unit">{children}<span>{words}</span></span>;

function Whole({ label, value, set, any }: { label: string; value: unknown; set: (n?: number) => void; any?: string }) {
  return <input aria-label={label} inputMode="numeric" placeholder={any} value={value == null ? "" : String(value)} onChange={(e) => { const digits = e.target.value.replace(/\D/g, "").slice(0, 4); set(digits ? Number(digits) : undefined); }} />;
}

type Its = { v: Values; put: (field: string, value?: unknown) => void };
type Limit = { field: string; /** What the list to add from calls it. */ add: string; label: string; /** What it is once it is added, where there is nothing more to say. */ is?: unknown; off?: unknown; row: (its: Its) => ReactNode; fits?: (v: Values) => boolean };

const ids = (value: unknown) => (value as string[] | undefined) ?? [];
const counts = (v: Values) => v.counts === true;
const year = (v: Values) => (v.year === "own" ? "in each year since they joined" : "in any twelve months");
const freezing: Limit[] = [
  { field: "times_a_year", add: "How often", label: "Freezes in a year", fits: counts, row: ({ v, put }) => <Unit words={v.times_a_year === 1 ? `time ${year(v)}` : `times ${year(v)}`}><Whole label="Freezes in a year" value={v.times_a_year} set={(n) => put("times_a_year", n)} /></Unit> },
  { field: "min_days", add: "Shortest freeze", label: "Shortest freeze", row: ({ v, put }) => <Unit words="days"><Whole label="Shortest freeze" value={v.min_days} set={(n) => put("min_days", n)} /></Unit> },
  { field: "year", add: "Count years from the day they joined", label: "A year", is: "own", off: "any", fits: counts, row: () => "Counts from the day they joined" },
  { field: "counts", add: "Leave it out of the limit in a year", label: "Limit in a year", is: false, off: true, row: () => "This freeze does not count toward it" },
  { field: "notice_days", add: "Notice", label: "Notice", row: ({ v, put }) => <Unit words="days ahead"><Whole label="Notice" value={v.notice_days} set={(n) => put("notice_days", n)} /></Unit> },
  { field: "back_days", add: "Start in the past", label: "Start in the past", row: ({ v, put }) => <Unit words="days back at most"><Whole label="Start in the past" value={v.back_days} set={(n) => put("back_days", n)} /></Unit> },
  { field: "begins", add: "Start on the first of a month", label: "Start day", is: "month", off: "any", row: () => "The first day of a month" },
  { field: "not_first_days", add: "Not in the first days", label: "Not allowed", row: ({ v, put }) => <><span>In the first</span><Unit words="days of a membership"><Whole label="Not allowed in the first days" value={v.not_first_days} set={(n) => put("not_first_days", n)} /></Unit></> },
  { field: "not_while_owing", add: "Not while a payment is late", label: "Not allowed", is: true, off: false, row: () => "While a payment is late" },
  { field: "not_after_notice", add: "Not after a cancellation", label: "Not allowed", is: true, off: false, row: () => "After a cancellation" },
  { field: "paper", add: "Document needed", label: "Document needed", row: ({ v, put }) => <input aria-label="Document needed" value={String(v.paper ?? "")} maxLength={200} placeholder="Such as a letter from a doctor" onChange={(e) => put("paper", e.target.value)} /> },
];
const leaving: Limit[] = [
  { field: "free_for", add: "Free for some reasons", label: "Costs nothing for", row: ({ v, put }) => <PickerField label="Costs nothing for" quiet many empty="Choose reasons" find={records("reason")} value={ids(v.free_for)} onChange={(all) => put("free_for", all.length ? all : undefined)} /> },
  { field: "offer", add: "Offer something else first", label: "Offer first", row: ({ v, put }) => <>{([["freeze", "A freeze"], ["plan", "Another plan"]] as const).map(([code, name]) => { const all = ids(v.offer); return <Tick key={code} label={name} checked={all.includes(code)} onChange={(e) => { const next = e.target.checked ? [...all, code] : all.filter((o) => o !== code); put("offer", next.length ? next : undefined); }} />; })}</> },
];
const changing: Limit[] = [
  { field: "times_a_year", add: "How often", label: "Limit in a year", row: ({ v, put }) => <Unit words={v.times_a_year === 1 ? "change in any twelve months" : "changes in any twelve months"}><Whole label="Limit in a year" value={v.times_a_year} set={(n) => put("times_a_year", n)} /></Unit> },
  { field: "no_cheaper", add: "Not to a cheaper plan too early", label: "Not allowed", is: true, off: false, row: () => "To a cheaper plan before the shortest stay is over" },
];
const isSet = (l: Limit, v: Values) => ("is" in l ? v[l.field] === l.is : v[l.field] != null);

/** The rule in words, by the server, from what stands in the form now. */
function Says({ item, d }: { item: Item; d: Draft }) {
  const { clubs, id } = useClub();
  const at = id || clubs[0]?.id;
  const typed = useSettled(JSON.stringify(d.typed));
  const q = useQuery({
    queryKey: ["content", "preview", item.id, item.draft?.version, item.live?.version_id, "says", typed], enabled: Boolean(at), placeholderData: keepPreviousData, staleTime: 5_000, retry: false,
    queryFn: () => ask(api.POST("/v1/content/{id}/preview", { params: { path: { id: item.id } }, body: { club_id: at!, values: sent(JSON.parse(typed ?? "{}") as Values) } })),
  });
  if (q.error && !q.data) return <Failed error={q.error} again={() => q.refetch()} />;
  return <p className="rule-says" aria-live="polite">{q.data?.says ? local(q.data.says) : <><Bone width="100%" /><Bone width="60%" /></>}</p>;
}

type Parts = Its & { currency: string; at: (field: string, inner: ReactNode) => ReactNode; bad: (of: string[]) => ReactNode };
type Shape = { /** What the pickers of plans are called. Without one the rule is not for a plan. */ plans?: [field: string, label: string][]; clubs?: boolean; limits?: Limit[]; kind?: boolean; basics?: (parts: Parts) => ReactNode };

/** What is asked for in every rule of a kind, and what can be added to it. */
const forms: Record<string, Shape> = {
  freeze_policy: { kind: true, plans: [["products", "Plans"]], clubs: true, limits: freezing, basics: ({ v, put, currency, at, bad }) => {
    const fee = v.monthly_fee as Money | undefined;
    return (
      <>
        {at("max_days", (
          <Line label="Freeze length">
            <div className="in-a-line">
              <Unit words={counts(v) ? "days at a time," : "days at a time"}><Whole label="Freeze length" any="Any" value={v.max_days} set={(n) => put("max_days", n)} /></Unit>
              {counts(v) && <span data-field="days_a_year"><Unit words="days a year"><Whole label="Limit in a year" any="Any" value={v.days_a_year} set={(n) => put("days_a_year", n)} /></Unit></span>}
            </div>
            {bad(["max_days", "days_a_year"])}
          </Line>
        ))}
        {at("monthly_fee", (
          <Line label="Fee">
            <div className="in-a-line">
              <MoneyField label="Fee" quiet placeholder="None" currency={fee?.currency ?? currency} value={fee?.amount_minor ?? null} onChange={(minor) => put("monthly_fee", minor === null ? undefined : { amount_minor: minor, currency: fee?.currency ?? currency })} />
              <Segments label="The fee is charged" quiet value={v.fee_once === true ? "once" : "month"} options={[{ value: "month", name: "A month" }, { value: "once", name: "Once" }]} onChange={(how) => put("fee_once", how === "once")} />
            </div>
            {bad(["monthly_fee"])}
          </Line>
        ))}
        {at("extends_commitment", <Segments label="Shortest stay during a freeze" value={v.extends_commitment === true ? "longer" : "same"} options={[{ value: "longer", name: "Gets longer" }, { value: "same", name: "Stays as it is" }]} onChange={(how) => put("extends_commitment", how === "longer")} />)}
      </>
    );
  } },
  cancel_policy: { plans: [["products", "Plans"]], clubs: true, limits: leaving, basics: ({ v, put, currency, at, bad }) => {
    const how = String(v.early_is ?? "part"), amount = v.early_amount as Money | undefined;
    return (
      <>
        {at("ends", <Segments label="Last day" value={v.ends === "month" ? "month" : "notice"} options={[{ value: "notice", name: "When the notice is over" }, { value: "month", name: "The end of that month" }]} onChange={(when) => put("ends", when)} />)}
        {at("cooling_days", <Line label="Full refund"><div className="in-a-line"><Unit words="days after joining"><Whole label="Full refund" value={v.cooling_days} set={(n) => put("cooling_days", n)} /></Unit></div>{bad(["cooling_days"])}</Line>)}
        {at("early_is", (
          <Line label="Leaving early costs">
            <div className="in-a-line">
              <Segments label="Leaving early costs" quiet value={how} options={[{ value: "part", name: "A part" }, { value: "months", name: "Months" }, { value: "amount", name: "An amount" }]} onChange={(is) => put("early_is", is)} />
              {how === "part" && <Unit words="% of what is left"><Whole label="Part of what is left" value={v.early_percent} set={(n) => put("early_percent", n)} /></Unit>}
              {how === "months" && <Unit words={v.early_months === 1 ? "month" : "months"}><Whole label="Months to pay" value={v.early_months} set={(n) => put("early_months", n)} /></Unit>}
              {how === "amount" && <MoneyField label="Amount" quiet currency={amount?.currency ?? currency} value={amount?.amount_minor ?? null} onChange={(minor) => put("early_amount", minor === null ? undefined : { amount_minor: minor, currency: amount?.currency ?? currency })} />}
            </div>
            {bad(["early_percent", "early_months", "early_amount"])}
          </Line>
        ))}
        <Line label="Notice"><div className="in-a-line"><span>Set on each plan, with the shortest stay. <Link className="link" to="/plans">Open the plans</Link></span></div></Line>
      </>
    );
  } },
  plan_change: { plans: [["products", "From"], ["into", "To"]], clubs: true, limits: changing, basics: ({ v, put, at }) => at("begins", <Segments label="Begins on" value={v.begins === "month" ? "month" : "any"} options={[{ value: "any", name: "Any day" }, { value: "month", name: "The first day of a month" }]} onChange={(when) => put("begins", when)} />) },
  exception_rule: { clubs: true, basics: ({ v, put, currency, at, bad }) => {
    const most = v.second_amount as Money | undefined;
    return (
      <>
        {at("second_amount", <Line label="Gives up more than"><div className="in-a-line"><MoneyField label="Gives up more than" quiet placeholder="Any" currency={most?.currency ?? currency} value={most?.amount_minor ?? null} onChange={(minor) => put("second_amount", minor === null ? undefined : { amount_minor: minor, currency: most?.currency ?? currency })} /></div>{bad(["second_amount"])}</Line>)}
        {at("second_days", <Line label="Over a limit by more than"><div className="in-a-line"><Unit words="days"><Whole label="Over a limit by more than" any="Any" value={v.second_days} set={(n) => put("second_days", n)} /></Unit></div>{bad(["second_days"])}</Line>)}
      </>
    );
  } },
  freeze_kind: {},
  reason: { basics: ({ v, put, at }) => (
    <Line label="Used for">
      {([["for_leaving", "Leaving"], ["for_freezing", "A freeze"], ["about_health", "It is about somebody's health"]] as const).map(([field, name]) => <Fragment key={field}>{at(field, <Tick label={name} checked={v[field] === true} onChange={(e) => put(field, e.target.checked)} />)}</Fragment>)}
    </Line>
  ) },
};

/** One rule: what everybody sets, then only the limits it has. */
export function RuleForm({ item, d, wrong }: { item: Item; d: Draft; wrong: Wrong }) {
  const { clubs } = useClub();
  const shape = forms[item.kind]!, limits = shape.limits ?? [], v = d.values, put = (field: string, value?: unknown) => d.set(field, value);
  const [added, setAdded] = useState<string[]>([]);
  const box = useRef<HTMLDivElement>(null);
  const last = added.at(-1);
  useEffect(() => { if (last) box.current?.querySelector<HTMLElement>(`[data-field="${last}"] :is(input, .picker)`)?.focus(); }, [last]);
  const shown = limits.filter((l) => (!l.fits || l.fits(v)) && (isSet(l, v) || added.includes(l.field)));
  const rest = limits.filter((l) => (!l.fits || l.fits(v)) && !shown.includes(l));
  const add = (l: Limit) => { if ("is" in l) put(l.field, l.is); else setAdded((a) => [...a.filter((f) => f !== l.field), l.field]); };
  const remove = (l: Limit) => { put(l.field, l.off); setAdded((a) => a.filter((f) => f !== l.field)); };
  const chosen = ids(v.clubs), currency = clubs.find((c) => chosen.includes(c.id))?.currency ?? clubs[0]?.currency ?? "USD";
  const at = (field: string, inner: ReactNode) => <div data-field={field} key={field}>{inner}</div>;
  const bad = (of: string[]) => of.map((f) => wrong(f) && <p key={f} className="wrong">{wrong(f)}</p>);
  return (
    <div className="rule">
      {shape.clubs && <Says item={item} d={d} />}
      {d.clashes.length > 0 && <p className="problem" role="alert">Somebody else changed this too. Undo to see theirs, or save to keep yours.</p>}
      <Form
        changed={Object.keys(d.typed).length > 0} busy={d.saving === "saving"} error={d.saving === "failed" ? d.failure : undefined} disabled={!item.may.write}
        onSave={() => { for (const c of d.clashes) d.settle(c, true); void d.save(); }} onUndo={() => { d.undo(); setAdded([]); }} save="Save draft" foot="Nothing changes until it is published."
      >
        <Group>
          {at("name", <Field label="Name" value={String(v.name ?? "")} maxLength={200} error={wrong("name")} onChange={(e) => put("name", e.target.value)} />)}
          {shape.kind && at("freeze_kind", <PickerField label="Kind of freeze" empty="Choose one" find={records("freeze_kind")} value={v.freeze_kind ? [String(v.freeze_kind)] : []} error={wrong("freeze_kind")} onChange={([one]) => put("freeze_kind", one)} />)}
          {shape.plans?.map(([field, label]) => at(field, <PickerField label={label} many empty="All plans" find={records("plan")} value={ids(v[field])} error={wrong(field)} onChange={(all) => put(field, all.length ? all : undefined)} />))}
          {shape.clubs && at("clubs", <PickerField label="Clubs" many empty="All clubs" find={find("clubs")} value={chosen} error={wrong("clubs")} onChange={(all) => put("clubs", all.length ? all : undefined)} />)}
        </Group>
        {shape.basics && (
          <Group>
            {shape.basics({ v, put, currency, at, bad })}
            <div ref={box} className="limits">
              {shown.map((l) => at(l.field, (
                <Line label={l.label}>
                  <div className="limit"><div className="in-a-line">{l.row({ v, put })}</div>{item.may.write && <IconButton icon="close" size={16} label={`Remove: ${l.add}`} onClick={() => remove(l)} />}</div>
                  {bad([l.field])}
                </Line>
              )))}
            </div>
            {item.may.write && rest.length > 0 && <div className="add-limit"><Menu words="Add a limit" end={false} items={rest.map((l) => ({ name: l.add, do: () => add(l) }))} /></div>}
          </Group>
        )}
      </Form>
    </div>
  );
}
