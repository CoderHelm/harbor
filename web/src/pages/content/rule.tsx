import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useRef, useState } from "react";
import api, { ask } from "../../api";
import { useClub } from "../../club";
import { local } from "../../format";
import { among } from "../../lists";
import { Bone, Choose, Failed, Field, Form, Group, IconButton, Line, Menu, MoneyField, PickerField, Segments } from "../../ui";
import { useSettled } from "../memberships/data";
import { type Item, type Money, useItems, type Values } from "./data";
import { sent, type useDraft } from "./saving";

/** The rules that are written as a sentence with its limits, and saved by a button. */
export const ruled = (kind: string) => kind === "freeze_policy";

type Draft = ReturnType<typeof useDraft>;
type Wrong = (path: string) => string | undefined;

const Unit = ({ children, words }: { children: ReactNode; words: ReactNode }) => <span className="with-unit">{children}<span>{words}</span></span>;

function Whole({ label, value, set, any }: { label: string; value: unknown; set: (n?: number) => void; any?: string }) {
  return <input aria-label={label} inputMode="numeric" placeholder={any} value={value == null ? "" : String(value)} onChange={(e) => { const digits = e.target.value.replace(/\D/g, "").slice(0, 4); set(digits ? Number(digits) : undefined); }} />;
}

type Its = { v: Values; put: (field: string, value?: unknown) => void };
type Limit = { field: string; /** What the list to add from calls it. */ add: string; label: string; /** What it is once it is added, where there is nothing more to say. */ is?: unknown; off?: unknown; row: (its: Its) => ReactNode; fits?: (v: Values) => boolean };

const counts = (v: Values) => v.counts === true;
const year = (v: Values) => (v.year === "own" ? "in each year since they joined" : "in any twelve months");
const limits: Limit[] = [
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

/** One rule for freezes: what everybody sets, then only the limits it has. */
export function RuleForm({ item, d, wrong }: { item: Item; d: Draft; wrong: Wrong }) {
  const { clubs } = useClub();
  const v = d.values, put = (field: string, value?: unknown) => d.set(field, value);
  const kinds = useItems("freeze_kind").data?.items ?? [], plans = useItems("plan").data?.items ?? [];
  const [added, setAdded] = useState<string[]>([]);
  const box = useRef<HTMLDivElement>(null);
  const last = added.at(-1);
  useEffect(() => { if (last) box.current?.querySelector<HTMLElement>(`[data-field="${last}"] input`)?.focus(); }, [last]);
  const shown = limits.filter((l) => (!l.fits || l.fits(v)) && (isSet(l, v) || added.includes(l.field)));
  const rest = limits.filter((l) => (!l.fits || l.fits(v)) && !shown.includes(l));
  const add = (l: Limit) => { if ("is" in l) put(l.field, l.is); else setAdded((a) => [...a.filter((f) => f !== l.field), l.field]); };
  const remove = (l: Limit) => { put(l.field, l.off); setAdded((a) => a.filter((f) => f !== l.field)); };
  const chosen = (v.clubs as string[] | undefined) ?? [], fee = v.monthly_fee as Money | undefined;
  const currency = fee?.currency ?? clubs.find((c) => chosen.includes(c.id))?.currency ?? clubs[0]?.currency ?? "USD";
  const at = (field: string, inner: ReactNode) => <div data-field={field} key={field}>{inner}</div>;
  const bad = (of: string[]) => of.map((f) => wrong(f) && <p key={f} className="wrong">{wrong(f)}</p>);
  return (
    <div className="rule">
      <Says item={item} d={d} />
      {d.clashes.length > 0 && <p className="problem" role="alert">Somebody else changed this too. Undo to see theirs, or save to keep yours.</p>}
      <Form
        changed={Object.keys(d.typed).length > 0} busy={d.saving === "saving"} error={d.saving === "failed" ? d.failure : undefined} disabled={!item.may.write}
        onSave={() => { for (const c of d.clashes) d.settle(c, true); void d.save(); }} onUndo={() => { d.undo(); setAdded([]); }} save="Save draft" foot="Members see nothing until it is published."
      >
        <Group>
          {at("name", <Field label="Name" value={String(v.name ?? "")} maxLength={200} error={wrong("name")} onChange={(e) => put("name", e.target.value)} />)}
          {at("freeze_kind", <Choose label="Kind of freeze" value={String(v.freeze_kind ?? "")} error={wrong("freeze_kind")} onChange={(e) => put("freeze_kind", e.target.value)}><option value="">Choose one</option>{kinds.map((k) => <option key={k.id} value={k.id}>{k.title}</option>)}</Choose>)}
          {at("products", <PickerField label="Plans" many empty="All plans" find={among("plans", plans.map((p) => ({ id: p.id, name: p.title })))} value={(v.products as string[] | undefined) ?? []} error={wrong("products")} onChange={(ids) => put("products", ids.length ? ids : undefined)} />)}
          {at("clubs", <PickerField label="Clubs" many empty="All clubs" find={among("clubs", clubs.map((c) => ({ id: c.id, name: c.name })))} value={chosen} error={wrong("clubs")} onChange={(ids) => put("clubs", ids.length ? ids : undefined)} />)}
        </Group>
        <Group>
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
                <MoneyField label="Fee" quiet placeholder="None" currency={currency} value={fee?.amount_minor ?? null} onChange={(minor) => put("monthly_fee", minor === null ? undefined : { amount_minor: minor, currency })} />
                <Segments label="The fee is charged" quiet value={v.fee_once === true ? "once" : "month"} options={[{ value: "month", name: "A month" }, { value: "once", name: "Once" }]} onChange={(how) => put("fee_once", how === "once")} />
              </div>
              {bad(["monthly_fee"])}
            </Line>
          ))}
          {at("extends_commitment", <Segments label="Shortest stay" value={v.extends_commitment === true ? "longer" : "same"} options={[{ value: "longer", name: "Gets longer" }, { value: "same", name: "Stays as it is" }]} onChange={(how) => put("extends_commitment", how === "longer")} />)}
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
      </Form>
    </div>
  );
}
