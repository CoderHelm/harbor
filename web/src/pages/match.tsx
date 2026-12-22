import { keepPreviousData, useMutation, useQuery } from "@tanstack/react-query";
import { type ReactNode, useId, useState } from "react";
import api, { ask, type Schemas } from "../api";
import { count, local, many } from "../format";
import { countries, currencies, zones } from "../places";
import { Button, Failed, Icon, Loading, Panel } from "../ui";

type Mapping = Schemas["Mapping"];
type Recipe = Schemas["Recipe"];
type Table = Schemas["TableRecipe"];
type Need = Schemas["Need"];
type Defaults = Schemas["Defaults"];
const NOTHING: Defaults = { club: "", time_zone: "", currency: "", country: "", cadence: "", balance_means: null };

const SKIP = "skip";
const sourceName = (text: string) => text.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-/, "").slice(0, 60);

export function Match({ id, onSaved }: { id: string; onSaved: (saved: Schemas["Import"]) => void }) {
  const q = useQuery({ queryKey: ["mapping", id], queryFn: () => ask(api.GET("/v1/imports/{id}/mapping", { params: { path: { id } } })), staleTime: Infinity, gcTime: 0 });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  return q.data ? <Matching id={id} mapping={q.data} onSaved={onSaved} /> : <Loading rows={10} />;
}

function Matching({ id, mapping, onSaved }: { id: string; mapping: Mapping; onSaved: (saved: Schemas["Import"]) => void }) {
  const [recipe, setRecipe] = useState<Recipe>(() => {
    const d = mapping.recipe.defaults ?? NOTHING;
    // Shown as answered questions, so a wrong one is seen.
    return { ...mapping.recipe, source: mapping.remembered ? mapping.recipe.source : "", defaults: { ...d, time_zone: d.time_zone || Intl.DateTimeFormat().resolvedOptions().timeZone, country: d.country || new Intl.Locale(navigator.language).region || "" } };
  });
  // Files that are left alone go last. The order is settled once, so nothing moves while somebody works.
  const [ordered] = useState(() => recipe.tables.toSorted((a, b) => Number(a.subject === "ignore") - Number(b.subject === "ignore")).map((t) => t.name));
  const params = { path: { id } };
  const text = JSON.stringify(recipe);
  const tried = useQuery({
    queryKey: ["mapping", id, "try", text], placeholderData: keepPreviousData, staleTime: Infinity,
    queryFn: async ({ signal }) => {
      // Waits for a pause in typing.
      await new Promise((go) => setTimeout(go, 200));
      return ask(api.POST("/v1/imports/{id}/mapping/try", { params, body: recipe, signal }));
    },
  });
  const save = useMutation({ mutationFn: () => ask(api.PUT("/v1/imports/{id}/mapping", { params, body: recipe })), onSuccess: onSaved });
  const review = tried.data ?? mapping.review;
  const settled = !tried.isPlaceholderData && !tried.isFetching;
  const left = review.needs.filter((n) => n.must);
  const used = recipe.tables.filter((t) => t.subject !== "ignore");
  const matched = used.reduce((n, t) => n + Object.keys(t.columns ?? {}).length, 0);
  const columns = mapping.tables.filter((s) => used.some((t) => t.name === s.name)).reduce((n, s) => n + s.columns.length, 0);
  const change = (table: Table) => setRecipe({ ...recipe, tables: recipe.tables.map((t) => (t.name === table.name ? table : t)) });
  return (
    <>
      <p className="headline matched">{mapping.remembered ? <>These look like files you have sent before, so <strong>your earlier answers are filled in</strong>.</> : <>Harbor worked out <strong>{count(matched)} of {many(columns, "column")}</strong>. Look them over and put right what is wrong.</>}</p>
      <div className="grid match">
        <div className="stack">
          {ordered.map((name) => recipe.tables.find((t) => t.name === name)!).map((t) => <File key={t.name} table={t} mapping={mapping} needs={review.needs.filter((n) => n.table === t.name)} onChange={change} />)}
        </div>
        <div className="stack beside">
          <Questions recipe={recipe} review={review} mapping={mapping} onChange={setRecipe} />
          <Examples of={review.examples} />
        </div>
      </div>
      {save.error && <Failed error={save.error} />}
      <div className="finish" role="status">
        <p>{left.length ? <><strong>{many(left.length, "thing")} left to answer.</strong> {left[0]!.message}</> : <><strong>Ready to check.</strong> Every row is read next. Nothing is saved yet.</>}</p>
        <Button kind="main" busy={save.isPending} disabled={left.length > 0 || !settled} onClick={() => save.mutate()}>Check every row</Button>
      </div>
    </>
  );
}

function Pick({ label, value, onChange, children, hide, hint }: { label: ReactNode; value: string; onChange: (value: string) => void; children: ReactNode; hide?: boolean; hint?: string }) {
  const id = useId();
  return (
    <div className="field">
      <label htmlFor={id} className={hide ? "hidden" : undefined}>{label}</label>
      <select id={id} value={value} onChange={(e) => onChange(e.target.value)}>{children}</select>
      {hint && <p className="hint">{hint}</p>}
    </div>
  );
}

function File({ table, mapping, needs, onChange }: { table: Table; mapping: Mapping; needs: Need[]; onChange: (table: Table) => void }) {
  const sketch = mapping.tables.find((s) => s.name === table.name)!;
  const kind = mapping.kinds.find((k) => k.subject === table.subject)!;
  const columns = table.columns ?? {};
  // The order stays as it was when the page opened, so a row never jumps away from the pointer.
  const [first] = useState(() => new Set(Object.keys(columns)));
  const set = (heading: string, field: string) => {
    // A field has one column. Giving it to another takes it from the first.
    const next = Object.fromEntries(Object.entries(columns).filter(([h, f]) => h !== heading && f !== field));
    onChange({ ...table, columns: field ? { ...next, [heading]: field } : next });
  };
  const subject = (value: string) => {
    const known = new Set(mapping.kinds.find((k) => k.subject === value)!.fields.map((f) => f.name));
    onChange({ ...table, subject: value as Table["subject"], columns: Object.fromEntries(Object.entries(columns).filter(([, f]) => known.has(f))) });
  };
  const row = (c: Schemas["SketchColumn"]) => {
    const n = sketch.columns.indexOf(c);
    const seen = [...new Set(sketch.head.map((r) => r[n]!).filter(Boolean))].slice(0, 3);
    return (
      <li key={c.heading} className={columns[c.heading] ? "on" : ""}>
        <div><strong>{c.heading}</strong><span className="sub samples">{seen.length ? seen.join(" · ") : "Empty in every row"}</span></div>
        <Icon name="chevron" size={16} />
        <Pick hide label={`${c.heading} is`} value={columns[c.heading] ?? ""} onChange={(v) => set(c.heading, v)}>
          <option value="">Not brought over</option>
          {kind.fields.map((f) => <option key={f.name} value={f.name}>{f.label}</option>)}
        </Pick>
      </li>
    );
  };
  const missing = needs.filter((n) => n.must && n.field !== "dates");
  const advice = needs.filter((n) => !n.must && n.field !== "dates");
  const rest = sketch.columns.filter((c) => !first.has(c.heading));
  const dated = sketch.columns.filter((c) => kind.fields.some((f) => f.kind === "date" && f.name === columns[c.heading]));
  // Asked only when no date in the file settles it, such as 02/13.
  const unsure = dated.length > 0 && !dated.some((c) => c.dates);
  return (
    <Panel className="file">
      <header>
        <div><h2><Icon name="file" />{table.name}</h2><p className="sub">{many(sketch.rows, "row")}. {kind.about}</p></div>
        <Pick hide label={`${table.name} holds`} value={table.subject} onChange={subject}>{mapping.kinds.map((k) => <option key={k.subject} value={k.subject}>{k.label}</option>)}</Pick>
      </header>
      {table.subject !== "ignore" && (
        <>
          {missing.length > 0 && (
            <div className="asks">
              {missing.map((n) => (
                <Pick key={n.field} label={n.message} value="" onChange={(heading) => set(heading, n.field)}>
                  <option value="" disabled>Choose a column</option>
                  {sketch.columns.map((c) => <option key={c.heading}>{c.heading}</option>)}
                </Pick>
              ))}
            </div>
          )}
          {advice.map((n) => <p key={n.field} className="notice warn"><Icon name="info" /><span>{n.message}</span></p>)}
          <ul className="columns" aria-label={`Columns of ${table.name}`}>{sketch.columns.filter((c) => first.has(c.heading)).map(row)}</ul>
          {rest.length > 0 && <details open={first.size === 0}><summary>{many(rest.length, "column")} Harbor did not match</summary><ul className="columns">{rest.map(row)}</ul></details>}
          {unsure && (
            <div className="dates">
              <Pick label="Dates like 03/04/2030 mean" value={table.dates ?? "month_first"} onChange={(v) => onChange({ ...table, dates: v as Table["dates"] })} hint={needs.find((n) => n.field === "dates")?.message}>
                <option value="month_first">March 4 (month first)</option>
                <option value="day_first">3 April (day first)</option>
              </Pick>
            </div>
          )}
        </>
      )}
    </Panel>
  );
}

function Questions({ recipe, review, mapping, onChange }: { recipe: Recipe; review: Schemas["Review"]; mapping: Mapping; onChange: (recipe: Recipe) => void }) {
  const d: Defaults = recipe.defaults ?? NOTHING;
  const needed = (field: string) => review.needs.some((n) => n.table === "" && n.field === field);
  // Once asked, a question stays on the page with its answer.
  const [asked, setAsked] = useState<string[]>([]);
  const now = ["club", "time_zone", "currency", "country", "cadence", "balance_means"].filter((f) => needed(f) || Boolean(d[f as keyof Defaults]));
  if (now.some((f) => !asked.includes(f))) setAsked([...new Set([...asked, ...now])]);
  const [words, setWords] = useState<Schemas["Unknown"][]>([]);
  const fresh = review.unknown.filter((u) => !words.some((w) => w.field === u.field && w.value.toLowerCase() === u.value.toLowerCase()));
  if (fresh.length) setWords([...words, ...fresh]);
  const set = (change: Partial<Defaults>) => onChange({ ...recipe, defaults: { ...d, ...change } });
  const [source, setSource] = useState(recipe.source);
  const id = useId();
  const used = new Set(recipe.tables.flatMap((t) => Object.values(t.columns ?? {})));
  const label = (field: string) => mapping.kinds.flatMap((k) => k.fields).find((f) => f.name === field)?.label ?? field;
  const word = (field: string, value: string, ours: string) => {
    const { [value.toLowerCase()]: _, ...others } = recipe.values?.[field] ?? {};
    onChange({ ...recipe, values: { ...recipe.values, [field]: ours ? { ...others, [value.toLowerCase()]: ours } : others } });
  };
  return (
    <Panel title="What the files do not say">
      <div className="asked">
        <div className="field">
          <label htmlFor={id}>What do you call the old system?</label>
          <input id={id} value={source} autoComplete="off" onChange={(e) => { setSource(e.target.value); onChange({ ...recipe, source: sourceName(e.target.value).replace(/-$/, "") }); }} />
          <p className="hint">Any short name. Use the same one each time, so Harbor knows what it has seen.</p>
        </div>
        {asked.includes("club") && <Club value={d.club ?? ""} onChange={(club) => set({ club })} />}
        {asked.includes("time_zone") && <Pick label="Your time zone" value={d.time_zone ?? ""} onChange={(time_zone) => set({ time_zone })}><option value="" disabled>Choose</option>{zones().map((z) => <option key={z} value={z}>{z.replaceAll("_", " ")}</option>)}</Pick>}
        <div className="two">
          {asked.includes("currency") && <Pick label="Currency" value={d.currency ?? ""} onChange={(currency) => set({ currency })}><option value="" disabled>Choose</option>{currencies().map(([c, name]) => <option key={c} value={c}>{name}</option>)}</Pick>}
          {asked.includes("country") && <Pick label="Country" value={d.country ?? ""} onChange={(country) => set({ country })}><option value="" disabled>Choose</option>{countries().map(([c, name]) => <option key={c} value={c}>{name}</option>)}</Pick>}
        </div>
        {asked.includes("cadence") && <Pick label="Memberships are billed" value={d.cadence ?? ""} onChange={(cadence) => set({ cadence })}><option value="" disabled>Choose</option>{mapping.words.cadence!.map((w) => <option key={w.value} value={w.value}>{w.label}</option>)}</Pick>}
        {asked.includes("balance_means") && used.has("balance") && <Pick label="A balance of 50.00 means" value={d.balance_means ?? ""} onChange={(v) => set({ balance_means: v as Defaults["balance_means"] })}><option value="" disabled>Choose</option><option value="owed">The member owes 50.00</option><option value="credit">The member has 50.00 in credit</option></Pick>}
        {words.filter((w) => used.has(w.field)).map((w) => (
          <Pick key={w.field + w.value} label={<>{label(w.field)} “{w.value}”, {many(w.rows, "row")}</>} value={recipe.values?.[w.field]?.[w.value.toLowerCase()] ?? ""} onChange={(v) => word(w.field, w.value, v)}>
            <option value="">Not settled, so refused</option>
            {mapping.words[w.field]?.map((c) => <option key={c.value} value={c.value}>Means {c.label.toLowerCase()}</option>)}
            <option value={SKIP}>Leave these rows out</option>
          </Pick>
        ))}
      </div>
    </Panel>
  );
}

function Club({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const id = useId();
  return <div className="field"><label htmlFor={id}>Your club's name</label><input id={id} value={value} maxLength={200} onChange={(e) => onChange(e.target.value)} /></div>;
}

function Examples({ of }: { of: Schemas["Example"][] }) {
  const [at, setAt] = useState(0);
  const shown = of[Math.min(at, of.length - 1)];
  const step = (by: number) => setAt((Math.min(at, of.length - 1) + by + of.length) % of.length);
  return (
    <Panel title="How they will look in Harbor" className="example" aside={of.length > 1 && <span className="line"><button type="button" className="icon-button" aria-label="The one before" onClick={() => step(-1)}><Icon name="back" /></button><button type="button" className="icon-button" aria-label="The next one" onClick={() => step(1)}><Icon name="chevron" /></button></span>}>
      {shown ? <div aria-live="polite"><h3>{shown.name || "No name"}</h3><dl className="pairs">{shown.details.map(({ label, value }, n) => <div key={n}><dt>{label}</dt><dd>{local(value)}</dd></div>)}</dl></div> : <p className="nothing">Say which file holds your people, and a few of them appear here.</p>}
    </Panel>
  );
}
