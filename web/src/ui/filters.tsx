import { type KeyboardEvent, type ReactNode, type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import { date } from "../format";
import type { Find, Found } from "../lists";
import { DateField } from "./date-field";
import { Field, MoneyField } from "./field";
import { Icon } from "./icon";
import { PickerField } from "./picker";
import { Pop } from "./pop";

export type FilterField = { key: string; name: string } & (
  | { kind: "choice"; options: { value: string; name: string }[] }
  /** Chosen on the server, such as a club or a plan. */
  | { kind: "pick"; find: Find; /** One of them at a time. */ one?: boolean }
  | { kind: "number"; unit?: string }
  | { kind: "money"; currency: string; say: (minor: number) => string }
  | { kind: "day" }
  | { kind: "yes" }
);
type Part = { key: string; op: string; value: string };
const parse = (where: string): Part => { const [key = "", op = "", ...rest] = where.split(":"); return { key, op, value: rest.join(":") }; };
const make = (key: string, op: string, value: string) => `${key}:${op}:${value}`;
const values = (v: string) => v.split(",").filter(Boolean).map((x) => decodeURIComponent(x));
const packed = (v: string[]) => v.map((x) => x.replaceAll("%", "%25").replaceAll(",", "%2C")).join(",");
/** The names of what conditions hold, asked for once. */
const known = new Map<string, string>();

function says(f: FilterField, its: Part[]): string {
  const one = its[0]!;
  if (one.op === "empty") return one.value === "yes" ? "none" : "any";
  if (f.kind === "yes") return one.value;
  if (f.kind === "choice" || f.kind === "pick") {
    const names = values(one.value).map((v) => (f.kind === "choice" ? f.options.find((o) => o.value === v)?.name : known.get(`${f.key}:${v}`)) ?? "\u2026");
    return `${one.op === "none" ? "not " : ""}${names.length > 2 ? `${names[0]} and ${names.length - 1} more` : names.join(" or ")}`;
  }
  const said = (v: string) => (f.kind === "money" ? f.say(Number(v)) : f.kind === "day" ? date(v) : `${v}${f.unit ? ` ${f.unit}` : ""}`);
  const low = its.find((p) => p.op === "over" || p.op === "from"), high = its.find((p) => p.op === "under" || p.op === "to");
  return [low && `${f.kind === "day" ? "from" : "over"} ${said(low.value)}`, high && `${f.kind === "day" ? "to" : "under"} ${said(high.value)}`].filter(Boolean).join(", ");
}

/**
 * The conditions of a list, each a word that can be changed or taken away, and a button to add one. Values of one field are "or", fields together are "and".
 * They have one line. Where they do not fit in it, the button says how many there are and opens them as a list.
 */
export function Conditions({ fields, value, onChange, children }: { fields: FilterField[]; value: string[]; onChange: (where: string[]) => void; /** After them, once there is one. */ children?: ReactNode }) {
  const [open, setOpen] = useState<string>(), [listed, setListed] = useState(false);
  const add = useRef<HTMLButtonElement>(null), group = useRef<HTMLDivElement>(null);
  const parts = value.map(parse), used = [...new Set(parts.map((p) => p.key))].flatMap((k) => fields.find((f) => f.key === k) ?? []);
  const folded = useFolded(group, value.join()) && used.length > 0;
  const back = () => { setOpen(undefined); setListed(false); add.current?.focus(); };
  const set = (key: string, next: string[]) => {
    // A condition that is changed keeps its place.
    const at = value.findIndex((v) => parse(v).key === key), rest = value.filter((v) => parse(v).key !== key);
    onChange(at < 0 ? [...rest, ...next] : [...rest.slice(0, at), ...next, ...rest.slice(at)]);
  };
  const clear = () => { onChange(value.filter((v) => !fields.some((f) => f.key === parse(v).key))); back(); };
  const words = used.map((f) => <Word key={f.key} field={f} its={parts.filter((p) => p.key === f.key)} open={open === f.key} onOpen={(o) => setOpen(o ? f.key : undefined)} onSet={(next) => { set(f.key, next); if (folded || !next.length) back(); }} />);
  const escape = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); back(); } };
  return (
    <div className="conditions" role="group" aria-label="Filters" ref={group}>
      {!folded && words}
      <button type="button" ref={add} className="button plain" aria-haspopup="dialog" aria-expanded={listed || (open?.startsWith("+") ?? false)} onClick={() => { if (listed || open?.startsWith("+")) { setListed(false); setOpen(undefined); } else if (folded) setListed(true); else setOpen("+"); }}><Icon name="filter" size={16} />Filter{folded && ` ${used.length}`}</button>
      {folded && listed && (
        <Pop at={add} className="filter-of all-filters" role="dialog" aria-label="Filters of this list" onClose={() => { setListed(false); setOpen(undefined); }} onKeyDown={escape}>
          {words}
          <footer><button type="button" className="link" onClick={() => { setListed(false); setOpen("+"); }}>Add a filter</button><button type="button" className="link" onClick={clear}>Clear filters</button></footer>
        </Pop>
      )}
      {open?.startsWith("+") && (
        <Pop at={add} className="filter-of" role="dialog" aria-label="Add a filter" onClose={() => setOpen(undefined)} onKeyDown={escape}>
          {open === "+" ? <Names fields={fields.filter((f) => !used.includes(f))} onChoose={(k) => setOpen(`+${k}`)} />
            : <Editor key={open} field={fields.find((f) => `+${f.key}` === open)!} its={[]} onDone={(next) => { set(open.slice(1), next); back(); }} />}
        </Pop>
      )}
      {!folded && used.length > 0 && <><button type="button" className="link" onClick={clear}>Clear filters</button>{children}</>}
    </div>
  );
}

/** Whether what is in the line is wider than the row it stands in. It goes by the row and not by the window, since a panel can lie beside the list. */
function useFolded(group: RefObject<HTMLDivElement | null>, what: string) {
  const [needs, setNeeds] = useState(0), folded = needs > 0;
  useLayoutEffect(() => setNeeds(0), [what]);
  useLayoutEffect(() => {
    const line = group.current!, row = line.parentElement!;
    const look = () => {
      if (!folded) { if (line.scrollWidth > line.clientWidth + 1) setNeeds(line.scrollWidth); return; }
      const style = getComputedStyle(row);
      if (row.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) >= needs) setNeeds(0);
    };
    look();
    const watch = new ResizeObserver(look);
    for (const e of [row, ...line.children]) if (!e.classList.contains("pop")) watch.observe(e);
    return () => watch.disconnect();
  });
  return folded;
}

function Names({ fields, onChoose }: { fields: FilterField[]; onChoose: (key: string) => void }) {
  // Once the box is open: before that nothing in it can be focused.
  const list = useRef<HTMLUListElement>(null);
  useEffect(() => list.current?.querySelector("button")?.focus(), []);
  return (
    <ul className="fields" ref={list} onKeyDown={(e) => { const by = { ArrowDown: 1, ArrowUp: -1 }[e.key]; if (!by) return; e.preventDefault(); const all = [...e.currentTarget.querySelectorAll("button")]; all[(all.indexOf(document.activeElement as HTMLButtonElement) + by + all.length) % all.length]?.focus(); }}>
      {fields.map((f) => <li key={f.key}><button type="button" onClick={() => onChoose(f.key)}>{f.name}</button></li>)}
    </ul>
  );
}

function Word({ field, its, open, onOpen, onSet }: { field: FilterField; its: Part[]; open: boolean; onOpen: (open: boolean) => void; onSet: (next: string[]) => void }) {
  const at = useRef<HTMLSpanElement>(null), button = useRef<HTMLButtonElement>(null);
  const [, draw] = useState(0);
  const missing = field.kind === "pick" ? values(its[0]!.value).filter((v) => !known.has(`${field.key}:${v}`)) : [];
  useEffect(() => {
    if (field.kind !== "pick" || !missing.length) return;
    let gone = false;
    field.find.get({ search: "", ids: missing.slice(0, 50) }).then((f) => { for (const m of missing) known.set(`${field.key}:${m}`, f.rows.find((r) => r.id === m)?.name ?? "No longer available"); if (!gone) draw((n) => n + 1); }, () => undefined);
    return () => { gone = true; };
  }, [missing.join()]);
  return (
    <span className="word" ref={at}>
      <button type="button" ref={button} aria-haspopup="dialog" aria-expanded={open} onClick={() => onOpen(!open)}><span>{field.name}</span> <b>{says(field, its)}</b></button>
      <button type="button" className="off" aria-label={`Remove ${field.name}`} onClick={() => onSet([])}><Icon name="close" size={14} /></button>
      {open && <Pop at={at} className="filter-of" role="dialog" aria-label={field.name} onClose={() => onOpen(false)} onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onOpen(false); button.current?.focus(); } }}><Editor field={field} its={its} onDone={(next) => { onSet(next); onOpen(false); button.current?.focus(); }} /></Pop>}
    </span>
  );
}

function Editor({ field: f, its, onDone }: { field: FilterField; its: Part[]; onDone: (next: string[]) => void }) {
  const one = its[0];
  const [ids, setIds] = useState(one && ["any", "none"].includes(one.op) ? values(one.value) : []);
  const [not, setNot] = useState(one?.op === "none");
  const [low, setLow] = useState(its.find((p) => p.op === "over" || p.op === "from")?.value ?? "");
  const [high, setHigh] = useState(its.find((p) => p.op === "under" || p.op === "to")?.value ?? "");
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => form.current?.querySelector<HTMLElement>("input, .picker")?.focus(), []);
  const day = f.kind === "day", several = f.kind === "choice" || f.kind === "pick", single = f.kind === "pick" && f.one;
  const keep = (rows: Found[]) => { for (const r of rows) known.set(`${f.key}:${r.id}`, r.name); };
  const done = () => onDone(several ? (ids.length ? [make(f.key, not ? "none" : "any", packed(ids))] : []) : [...(low ? [make(f.key, day ? "from" : "over", low)] : []), ...(high ? [make(f.key, day ? "to" : "under", high)] : [])]);
  if (f.kind === "yes") return <ul className="fields">{["yes", "no"].map((v) => <li key={v}><button type="button" onClick={() => onDone([make(f.key, "is", v)])}>{v === "yes" ? "Yes" : "No"}</button></li>)}</ul>;
  const digits = (v: string) => v.replace(/\D/g, "");
  let inside: ReactNode;
  if (f.kind === "choice") inside = <ul className="ticks">{f.options.map((o) => <li key={o.value}><label><input type="checkbox" checked={ids.includes(o.value)} onChange={() => setIds(ids.includes(o.value) ? ids.filter((x) => x !== o.value) : [...ids, o.value])} />{o.name}</label></li>)}</ul>;
  else if (f.kind === "pick") inside = <PickerField label={f.name} quiet many={!f.one} find={f.find} value={ids} onChange={(next, rows) => { keep(rows); setIds(next); if (f.one) onDone(next.length ? [make(f.key, "any", packed(next))] : []); }} />;
  else if (f.kind === "money") inside = <div className="two"><MoneyField label="Over" currency={f.currency} value={low ? Number(low) : null} onChange={(v) => setLow(v === null ? "" : String(v))} /><MoneyField label="Under" currency={f.currency} value={high ? Number(high) : null} onChange={(v) => setHigh(v === null ? "" : String(v))} /></div>;
  else if (day) inside = <div className="two"><DateField label="From" value={low || null} onChange={(v) => setLow(v ?? "")} /><DateField label="To" value={high || null} onChange={(v) => setHigh(v ?? "")} /></div>;
  else inside = <div className="two"><Field label="Over" inputMode="numeric" value={low} onChange={(e) => setLow(digits(e.target.value))} /><Field label="Under" inputMode="numeric" value={high} onChange={(e) => setHigh(digits(e.target.value))} /></div>;
  return (
    <form ref={form} onSubmit={(e) => { e.preventDefault(); e.stopPropagation(); done(); }}>
      <b>{f.name}</b>
      {inside}
      <footer>
        {several && !single && <label className="all-but"><input type="checkbox" checked={not} onChange={(e) => setNot(e.target.checked)} />All but these</label>}
        {!single && <button type="submit" className="button main small">Show</button>}
      </footer>
    </form>
  );
}
