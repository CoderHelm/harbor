import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { Link } from "react-router";
import { useClub } from "../../club";
import { find } from "../../lists";
import { Area, Button, Choose, DateField, Field as Input, Labelled, MoneyField, type Option, Options, PickerField, Section, TextButton, Tick } from "../../ui";
import { type Block, currencyOf, type Field, image, type Money, records, shown, useAddress, useItems, useKinds, type Values } from "./data";
import { ImagePicker } from "./images";
import { Fill, RichEditor } from "./rich";

/** From here on a list is searched and not read. */
const LONG = 8;
type Many = { values: Values; set: (name: string, value: unknown) => void; wrong: (path: string) => string | undefined; currency?: string; epoch: number; at?: string; aside?: (field: string) => ReactNode };
type One = { field: Field; value: unknown; set: (value: unknown) => void; error?: string; currency?: string; path: string; wrong: Many["wrong"]; epoch: number };

/** The form of a kind, in its sections. The same code draws every kind there is. `children` come after the first section. */
export function Form({ fields, children, ...rest }: Many & { fields: Field[]; children?: ReactNode }) {
  const seen = fields.filter((f) => shown(f, rest.values));
  const parts: { title?: string; of: Field[] }[] = [];
  for (const f of seen) {
    const last = parts.at(-1);
    if (last && (last.title ?? "") === (f.section ?? "")) last.of.push(f);
    else parts.push({ title: f.section ?? undefined, of: [f] });
  }
  return parts.map((p, n) => {
    const inner = <div className="write"><Fields fields={p.of} {...rest} /></div>;
    return <div key={p.title ?? ""}>{p.title ? <Section title={p.title}>{inner}</Section> : <div className="section">{inner}</div>}{n === 0 && children}</div>;
  });
}

export const Fields = ({ fields, values, set, at = "", aside, ...rest }: Many & { fields: Field[] }) =>
  fields.filter((f) => shown(f, values)).map((f, n) => {
    const path = `${at}${f.name}`;
    return <div key={f.name} data-field={path} className={at && n === 0 && f.type === "text" ? "whole-row" : undefined}><OneField field={f} value={values[f.name]} set={(v) => set(f.name, v)} path={path} error={rest.wrong(path)} {...rest} />{aside?.(path)}</div>;
  });

/** Several controls under one label. */
function Group({ label, hint, error, optional, children }: { label: string; hint?: string | null; error?: string; optional?: boolean; children: (its: { labelledBy: string; describedBy?: string }) => ReactNode }) {
  const id = useId();
  const describedBy = error ? `${id}-error` : hint ? `${id}-hint` : undefined;
  return (
    <div className="field" role="group" aria-labelledby={id} aria-describedby={describedBy}>
      <span className="label" id={id}>{label}{optional && <small> optional</small>}</span>
      {children({ labelledBy: id, describedBy })}
      {error ? <p id={`${id}-error`} className="wrong">{error}</p> : hint && <p id={`${id}-hint`} className="hint">{hint}</p>}
    </div>
  );
}

/** An amount, in the currency of the clubs it is for. It cannot be written before that is known. */
export function Sum({ currency, value, set, placeholder, ...around }: { label: string; hint?: string; error?: string; optional?: boolean; quiet?: boolean; placeholder?: string; currency?: string; value?: Money; set: (value?: Money) => void }) {
  const own = value?.currency ?? currency;
  const first = "Choose clubs with one currency first.";
  if (!own) return around.quiet ? <span className="with-unit"><input aria-label={around.label} disabled /><span>{first}</span></span> : <Input {...around} hint={first} disabled />;
  return <MoneyField {...around} placeholder={placeholder} currency={own} value={value?.amount_minor ?? null} onChange={(minor) => set(minor === null ? undefined : { amount_minor: minor, currency: currency ?? own })} />;
}

function OneField(one: One) {
  const { field: f, value, set, error, currency, epoch } = one;
  const text = typeof value === "string" ? value : "";
  const optional = !f.required && !/leave it empty/i.test(f.help ?? "");
  const around = { label: f.label, hint: f.help ?? undefined, error, optional };
  const typed = useRef<HTMLSpanElement>(null);
  switch (f.type) {
    case "yes_no":
      return <div className="field"><Tick label={f.label} checked={value === true} onChange={(e) => set(e.target.checked)} />{error ? <p className="wrong">{error}</p> : f.help && <p className="hint">{f.help}</p>}</div>;
    case "long_text":
      return <Area {...around} rows={text.length > 130 || text.includes("\n") ? 4 : 2} value={text} onChange={(e) => set(e.target.value)} />;
    case "rich":
      return <Writing key={epoch} {...one} />;
    case "number":
    case "percent":
      return (
        <Labelled {...around}>
          {(its) => (
            <span className="with-unit">
              <input {...its} inputMode="numeric" value={value == null ? "" : String(value)} onChange={(e) => { const digits = e.target.value.replace(/\D/g, "").slice(0, 7); set(digits ? Number(digits) : undefined); }} />
              <span aria-hidden="true">{f.type === "percent" ? "percent" : value === 1 ? singular(f.unit) : f.unit}</span>
            </span>
          )}
        </Labelled>
      );
    case "money":
      return <Sum {...around} currency={currency} value={value as Money | undefined} set={set} />;
    case "date":
      return <DateField {...around} value={text || null} onChange={(d) => set(d ?? undefined)} />;
    case "time":
      return <Input {...around} className="few" type="time" value={text} onChange={(e) => set(e.target.value)} />;
    case "choice":
      return f.options!.length <= 4
        ? <Group {...around} optional={false}>{({ labelledBy }) => <div className="tick-list">{f.options!.map((o) => <label key={o.value} className="tick"><input type="radio" name={labelledBy} checked={(value ?? f.start) === o.value} onChange={() => set(o.value)} />{o.label}</label>)}</div>}</Group>
        : <Choose {...around} value={text} onChange={(e) => set(e.target.value)}><option value="">Choose one</option>{f.options!.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}</Choose>;
    case "choices": {
      const chosen = (value as string[] | undefined) ?? [];
      const all = f.options!.map((o) => o.value);
      const flip = (v: string) => { const next = chosen.includes(v) ? chosen.filter((c) => c !== v) : [...chosen, v]; set(next.length ? all.filter((o) => next.includes(o)) : undefined); };
      const week = all.length === 7;
      return <Group {...around}>{() => <div className={week ? "tick-list across" : "tick-list"}>{f.options!.map((o) => <Tick key={o.value} label={week ? o.label.slice(0, 3) : o.label} aria-label={o.label} checked={chosen.includes(o.value)} onChange={() => flip(o.value)} />)}</div>}</Group>;
    }
    case "words":
      return <Words {...one} />;
    case "clubs":
      return <Clubs {...one} />;
    case "link":
      return <OneLink {...one} />;
    case "links":
      return <Links {...one} />;
    case "image":
      return <Picture {...one} />;
    case "lines":
      return <Lines {...one} />;
    default:
      return (
        <span ref={typed}>
          <Input {...around} value={text} maxLength={200} onChange={(e) => set(e.target.value)} />
          {f.fill && f.fill.length > 0 && <Fill words={f.fill} put={(w) => {
            const input = typed.current?.querySelector("input");
            const from = input?.selectionStart ?? text.length, to = input?.selectionEnd ?? from;
            set(`${text.slice(0, from)}{${w}}${text.slice(to)}`);
          }} />}
        </span>
      );
  }
}

const singular = (unit?: string | null) => (unit === "people" ? "person" : unit?.replace(/s$/, ""));

function Writing({ field: f, value, set, error }: One) {
  const [picking, setPicking] = useState<((id: string) => void) | null>(null);
  return (
    <Group label={f.label} hint={f.help} error={error} optional={!f.required}>
      {({ describedBy }) => (
        <>
          <RichEditor label={f.label} blocks={value as Block[] | undefined} onChange={set} onImage={f.fill?.length ? undefined : (put) => setPicking(() => put)} fill={f.fill} describedBy={describedBy} invalid={Boolean(error)} />
          {picking && <ImagePicker onClose={() => setPicking(null)} onPick={(i) => { picking(i); setPicking(null); }} />}
        </>
      )}
    </Group>
  );
}

function Picture({ field: f, value, set, error }: One) {
  const [picking, setPicking] = useState(false);
  return (
    <Group label={f.label} hint={f.help} error={error} optional={!f.required}>
      {() => (
        <>
          {value ? <div className="picture"><img src={image(String(value), 800)} alt="" /><p><TextButton onClick={() => setPicking(true)}>Change</TextButton><TextButton onClick={() => set(undefined)}>Take out</TextButton></p></div> : <span><Button onClick={() => setPicking(true)}>Choose an image</Button></span>}
          {picking && <ImagePicker onClose={() => setPicking(false)} onPick={(i) => { set(i); setPicking(false); }} />}
        </>
      )}
    </Group>
  );
}

/** What was chosen, one to a line, each with a way to take it out. */
const Chosen = ({ items }: { items: { key: string; name: ReactNode; said: string; out: () => void }[] }) =>
  items.length > 0 && <ul className="picked">{items.map((i) => <li key={i.key}>{i.name}<button type="button" className="link" aria-label={`Take out ${i.said}`} onClick={i.out}>Take out</button></li>)}</ul>;

function Words({ field: f, value, set, error }: One) {
  const words = (value as string[] | undefined) ?? [];
  const [text, setText] = useState("");
  const add = () => { const more = text.split(",").map((t) => t.trim()).filter((t) => t && !words.includes(t)); if (more.length) set([...words, ...more]); setText(""); };
  const out = (w: string) => set(words.length > 1 ? words.filter((x) => x !== w) : undefined);
  return (
    <Group label={f.label} hint={f.help} error={error} optional={!f.required && !f.help}>
      {() => (
        <>
          <Chosen items={words.map((w) => ({ key: w, name: w, said: w, out: () => out(w) }))} />
          <span className="adding"><input aria-label={`Add to ${f.label}`} placeholder={words.length ? "Another one" : "Add one"} value={text} onChange={(e) => setText(e.target.value)} onBlur={add} onKeyDown={(e) => { if (e.key === "Enter" || e.key === ",") { e.preventDefault(); add(); } }} /></span>
        </>
      )}
    </Group>
  );
}

function Clubs({ value, set, field, error }: One) {
  const { clubs } = useClub();
  const chosen = (value as string[] | undefined) ?? [];
  const [some, setSome] = useState(chosen.length > 0);
  useEffect(() => { if (chosen.length) setSome(true); }, [chosen.length]);
  const around = { label: field.label, hint: field.help ?? undefined, error };
  if (clubs.length > LONG) return <PickerField {...around} many empty={field.required ? "Choose" : "All clubs"} find={find("clubs")} value={chosen} onChange={(ids) => set(ids.length ? ids : undefined)} />;
  const flip = (club: string) => { const next = chosen.includes(club) ? chosen.filter((c) => c !== club) : [...chosen, club]; set(next.length ? next : undefined); };
  return (
    <Group {...around}>
      {({ labelledBy }) => (
        <div className="tick-list">
          {!field.required && (
            <>
              <label className="tick"><input type="radio" name={labelledBy} checked={!some} onChange={() => { setSome(false); set(undefined); }} />All clubs</label>
              <label className="tick"><input type="radio" name={labelledBy} checked={some} onChange={() => { setSome(true); if (clubs.length === 1) set([clubs[0]!.id]); }} />Only some</label>
            </>
          )}
          {(some || field.required) && <div className={field.required ? "tick-list" : "tick-list deeper"}>{clubs.map((c) => <Tick key={c.id} label={c.name} checked={chosen.includes(c.id)} onChange={() => flip(c.id)} />)}</div>}
        </div>
      )}
    </Group>
  );
}

/** Every record a field may point at, by its kind. */
function useTargets(field: Field) {
  const kinds = useKinds().data;
  const all = useItems(undefined), items = all.data?.items;
  const groups = (field.to ?? []).map((k) => ({ name: kinds?.find((x) => x.code === k)?.plural ?? k, of: (items ?? []).filter((i) => i.kind === k) })).filter((g) => g.of.length);
  return { items, wait: all.isPending, groups, name: (id: string) => items?.find((i) => i.id === id)?.title ?? (items ? "Something that is gone" : "\u00a0") };
}

function OneLink({ field: f, value, set, error }: One) {
  const { items, wait, groups, name } = useTargets(f);
  const now = typeof value === "string" ? value : "";
  const known = groups.some((g) => g.of.some((i) => i.id === now));
  if (wait) return <PickerField label={f.label} hint={f.help ?? undefined} error={error} optional={!f.required} empty="Loading" find={records(...f.to!)} value={[]} onChange={() => {}} disabled />;
  if (groups.reduce((n, g) => n + g.of.length, 0) > LONG) return <PickerField label={f.label} hint={f.help ?? undefined} error={error} optional={!f.required} find={records(...f.to!)} value={now ? [now] : []} onChange={([id]) => set(id)} />;
  return (
    <Choose label={f.label} hint={f.help} error={error} optional={!f.required} value={now} onChange={(e) => set(e.target.value)}>
      <option value="">{items && !groups.length ? "Nothing to choose from yet" : "Choose one"}</option>
      {now && !known && <option value={now}>{name(now)}</option>}
      {groups.map((g) => groups.length > 1 ? <optgroup key={g.name} label={g.name}>{g.of.map((i) => <option key={i.id} value={i.id}>{i.title}</option>)}</optgroup> : g.of.map((i) => <option key={i.id} value={i.id}>{i.title}</option>))}
    </Choose>
  );
}

function Links({ field: f, value, set, error }: One) {
  const { items, groups, name } = useTargets(f);
  const address = useAddress();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLSpanElement>(null);
  const chosen = (value as string[] | undefined) ?? [];
  const options: Option[] = groups.flatMap((g) => g.of.filter((i) => !chosen.includes(i.id)).map((i) => ({ value: i.id, name: i.title, note: groups.length > 1 ? g.name : undefined })));
  return (
    <Group label={f.label} hint={items && !groups.length ? "There is nothing to choose from yet." : f.help} error={error} optional={!f.required && !f.help}>
      {() => (
        <>
          <Chosen items={chosen.map((c) => { const kind = items?.find((i) => i.id === c)?.kind; return { key: c, name: kind ? <Link to={address(kind, c)}>{name(c)}</Link> : name(c), said: name(c), out: () => set(chosen.length > 1 ? chosen.filter((x) => x !== c) : undefined) }; })} />
          {options.length > 0 && <span ref={button}><Button small aria-haspopup="listbox" aria-expanded={open} aria-label={`${chosen.length ? "Add another" : "Add"}, ${f.label}`} onClick={() => setOpen(!open)}>{chosen.length ? "Add another" : "Add"}</Button></span>}
          {open && <Options at={button} label={f.label} options={options} onChoose={(id) => set([...chosen, id])} onClose={() => { setOpen(false); button.current?.querySelector("button")?.focus(); }} />}
        </>
      )}
    </Group>
  );
}

function Lines({ field, value, set, currency, path, wrong, epoch, error }: One) {
  const rows = (value as Values[] | undefined) ?? [];
  const inner = field.fields as Field[];
  const { clubs } = useClub(), where = inner.find((f) => f.type === "clubs")?.name;
  const [last, setLast] = useState(-1);
  // Rows have no name of their own. Raised when they change places, so that each is drawn again.
  const [turn, setTurn] = useState(0);
  const box = useRef<HTMLOListElement>(null);
  useEffect(() => { if (last >= 0) box.current?.children[last]?.querySelector<HTMLElement>("input,select,textarea")?.focus(); }, [last]);
  const put = (next: Values[]) => set(next.length ? next : undefined);
  const up = (n: number) => { const next = [...rows]; const [row] = next.splice(n, 1); next.splice(n - 1, 0, row!); put(next); setTurn(turn + 1); };
  return (
    <Group label={field.label} hint={field.help} error={error} optional={!field.required}>
      {() => (
        <>
          {rows.length > 0 && (
            <ol className="rows" ref={box}>
              {rows.map((row, n) => (
                <li key={`${turn}-${n}`}>
                  <div className="row-fields">
                    <Fields fields={inner} values={row} currency={where ? currencyOf(clubs, row[where]) : currency} epoch={epoch} at={`${path}.${n}.`} wrong={wrong} set={(name, v) => {
                      const next = { ...row };
                      if (v === undefined || v === null || v === "") delete next[name]; else next[name] = v;
                      put(rows.map((r, m) => (m === n ? next : r)));
                    }} />
                  </div>
                  <p>{n > 0 && <button type="button" className="link" aria-label={`Move up line ${n + 1}`} onClick={() => up(n)}>Move up</button>}<button type="button" className="link" aria-label={`Take out line ${n + 1}`} onClick={() => { put(rows.filter((_, m) => m !== n)); setTurn(turn + 1); setLast(-1); }}>Take out</button></p>
                </li>
              ))}
            </ol>
          )}
          <span><Button small aria-label={`${rows.length ? "Add another" : "Add"}, ${field.label}`} onClick={() => { setLast(rows.length); put([...rows, {}]); }}>{rows.length ? "Add another" : "Add"}</Button></span>
        </>
      )}
    </Group>
  );
}
