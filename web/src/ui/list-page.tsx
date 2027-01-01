import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { useLocation } from "react-router";
import api, { read, sure } from "../api";
import { count, many, rough } from "../format";
import { lookAgain } from "../jobs";
import { useKept } from "../kept";
import { type List, type Question, useList } from "../lists";
import { useByRegion, useScope } from "../scope";
import { everywhere, useSession } from "../session";
import { Button } from "./button";
import { Dialog } from "./dialog";
import { Field, Tick } from "./field";
import { type FilterField, Conditions } from "./filters";
import { Guard, PART_NOT_SHOWN, PartBroken } from "./guard";
import { Icon } from "./icon";
import { useKeys } from "./keys";
import { Page, ViewLine } from "./page";
import { Panel } from "./panel";
import { type Action, Menu, Pop } from "./pop";
import { Bone, Slow, State } from "./states";
import { useAsked, useTyped } from "./typed";
import { type Col, ColumnsButton, howMany, nobody, type Selected, Table, useLayout } from "./table";
import { toast } from "./toast";

const ofKind = "kind:any:";
export type View = { id: string; name: string; where?: string[]; sort?: string; search?: string; /** How many wait, only where that is work. */ waits?: number; /** The columns in the order this view needs them, while nobody has put them in another. */ order?: string[]; /** Columns that say nothing here. */ without?: string[]; /** Found behind the button for more views. */ later?: boolean; /** What to say when nothing is in it. */ empty?: string; /** The kinds of records it is about, instead of those of the page. */ kinds?: string };
type Saved = { id: string; name: string; shared: boolean; mine: boolean; query: string; /** Fields that were taken out of it for this person. */ left_out: string[]; version: number };
/** What is to be done to the chosen rows. It opens a dialog with the count, the list and what will happen. */
export type Bulk<T> = { name: string; /** What the server calls it. No button without it. */ action: string; /** Also done to one row, by this key and by a button under the mouse. */ key?: string; run: (what: Chosen<T>) => void };
export type Chosen<T> = { selected: Selected; count: number; question: Question; rows: T[] };

/** What stands over a table while rows of it are chosen, instead of its search. */
export function ChosenBar<T extends { id: string }>({ selected, onSelected, total: all, bulk, what }: { selected: Selected; onSelected: (s: Selected) => void; total: List<T>["total"]; bulk?: Bulk<T>[]; /** The question behind the table, and the rows it has already. */ what: () => { question: Question; rows: T[] } }) {
  const total = all?.count ?? 0, n = howMany(selected, total), some = !("all" in selected);
  const run = (a: Bulk<T>) => { const { question, rows } = what(); a.run({ selected, count: n, question, rows: rows.filter((r) => ("all" in selected ? !selected.except.has(r.id) : selected.ids.has(r.id))) }); };
  return (
    <>
      <b role="status">{"all" in selected && all?.exact === false ? `About ${count(rough(n))}` : count(n)} chosen</b>
      {some && n < total && <button type="button" className="link" onClick={() => onSelected({ all: true, except: new Set() })}>Choose all {all?.exact === false ? "that match" : count(total)}</button>}
      <span className="bulk">{bulk?.map((a) => <Button key={a.name} onClick={() => run(a)}>{a.name}</Button>)}</span>
      <button type="button" className="link" onClick={() => onSelected(nobody)}>Choose none</button>
    </>
  );
}

type Its<T> = {
  /** The name of the list on the server. */ list: string;
  title: string; /** One and many, such as member and members. */ noun: [string, string];
  first: { name: string; width: number; cell: (row: T) => string; sort?: string; also?: (row: T) => string | null | undefined };
  columns: Col<T>[]; fields: FilterField[]; views: View[]; /** How many views stand in the line, where it is not four. */ tabs?: number; sort: string; to: (row: T) => string;
  /** What the search field looks in. */ hint: string; actions?: ReactNode;
  bulk?: Bulk<T>[]; more?: { name: string; do: () => void }[];
  /** What the panel shows of the open row. */ panel?: (row: T, close: () => void) => ReactNode;
  /** The same for one that a link opens and that is not among the rows that were read. */ elsewhere?: (id: string, close: () => void) => ReactNode;
  /** What can be done to one row, behind a button at its end. The panel offers it as well, for whoever uses the keys or a phone. */ menu?: (row: T) => Action[];
  empty: { title: string; children?: ReactNode; action?: ReactNode };
  /** Conditions that always hold. */ always?: string[];
  /** The kinds of records on this page, where several pages share a list. */ kinds?: string[];
  /** The fields this page shows, where several pages share a list. A saved view of the others stays with them. */ about?: string[];
  /** Pages of the same kind that are not this list. They stand among the views. */ besides?: { name: string; to: string; waits?: number; later?: boolean }[];
  /** The same, before the views. */ ahead?: { name: string; to: string }[];
  /** What stands before the sums below the table, after how many rows there are. */ adds?: (where: string[], n: number) => string;
  /** Whether one can go to a letter or a day of a list that is too long to look through. */ jump?: boolean;
};

/**
 * A page that is a list: views, one row of tools, the table and the panel beside it.
 * All of what is asked stands in the address, so back works and a link shows somebody else the same.
 */
export function ListPage<T extends { id: string }>({ list: name, title, noun, first, columns, fields, views, tabs, sort: usual, to, hint, actions, bulk: wanted, more = [], panel, elsewhere, menu, empty, always: held = [], kinds, about, besides, ahead, jump, adds }: Its<T>) {
  const [params, setParams] = useAsked(), { pathname } = useLocation();
  const scope = useScope(), layout = useLayout(name, columns);
  useByRegion();
  // Asked only of a server that says it has them, and views only for a list it keeps them of.
  const session = useSession().data, has = session?.has ?? [];
  const can = useQuery({ enabled: has.includes("bulk"), queryKey: ["bulk", "actions"], queryFn: () => read<string[]>("/v1/bulk"), staleTime: Infinity, retry: false }).data;
  const able = wanted?.filter((b) => Array.isArray(can) && can.includes(b.action)), bulk = able?.length ? able : undefined;
  const saved = useQuery({ enabled: session?.lists?.includes(name) ?? false, queryKey: ["views", name], queryFn: () => read<Saved[]>("/v1/views", { list: name }), staleTime: 60_000, retry: false });
  const all: (View & { note?: string })[] = [...views, ...(Array.isArray(saved.data) ? saved.data : []).flatMap((v) => {
    const q = new URLSearchParams(v.query), its = kinds && q.getAll("where").find((w) => w.startsWith(ofKind));
    if (kinds && !its?.slice(ofKind.length).split(",").every((k) => kinds.includes(k))) return [];
    if (about && [...q.getAll("where"), ...q.get("sort")?.split(",") ?? []].some((f) => !about.includes(f.replace(/^-|:.*/g, "")))) return [];
    return [{ id: v.id, name: v.name, kinds: its, where: q.getAll("where").filter((w) => w !== its), sort: q.get("sort") ?? undefined, search: q.get("search") ?? undefined, later: true, note: v.shared && !v.mine ? "Shared" : "Saved" }];
  })];
  // Once something is changed the address says all of it, and the view is only where it began. A link that asks the same as a view is that view.
  const asksFor = (p: URLSearchParams) => {
    const own = p.has("own"), linked = own && !p.has("view") ? p.getAll("where").join() : "";
    const view = all.find((v) => (linked ? v.where?.join() === linked : v.id === p.get("view"))) ?? views[0]!;
    return { own, view, where: own ? p.getAll("where") : view.where ?? [], search: (own ? p.get("search") : view.search) ?? "", sort: p.get("sort") ?? view.sort ?? usual };
  };
  const { own, view, where, search, sort } = asksFor(params);
  const set = (next: { where?: string[]; search?: string; sort?: string }) => setParams((p) => {
    const now = { ...asksFor(p), ...next };
    p.set("own", "1");
    p.delete("where");
    for (const w of now.where) p.append("where", w);
    if (now.search) p.set("search", now.search); else p.delete("search");
    if (now.sort !== usual) p.set("sort", now.sort); else p.delete("sort");
    return p;
  }, { replace: true });
  const [typed, setTyped] = useTyped(search, (text) => set({ search: text }), view.id);

  // Amounts are only compared in one currency, which the filter names.
  const inOne = fields.flatMap((f) => (f.kind === "money" && where.some((w) => w.startsWith(`${f.key}:`) && !w.startsWith(`${f.key}:empty:`)) ? [`currency:any:${f.currency}`] : [])).slice(0, 1);
  // A saved view is about the kinds it was saved for. And whoever filters by something is asked nothing else about it.
  const always = held.map((h) => (view.kinds && h.startsWith(ofKind) ? view.kinds : h)).filter((h) => h.startsWith(ofKind) || !where.some((w) => w.split(":")[0] === h.split(":")[0]));
  const asks = JSON.stringify([scope.param, search, [...always, ...where, ...inOne], sort]);
  const question = useMemo((): Question => { const [s, q, w, o] = JSON.parse(asks) as [string | null, string, string[], string]; return { scope: s ?? undefined, search: q, where: w, sort: o }; }, [asks]);
  const list = useList<T>(name, question);
  // What the list is filtered or sorted by is seen in it, also when its column is off.
  const by = [...where.map((w) => w.split(":")[0]), ...sort.split(",").map((s) => columns.find((c) => c.sort === s.replace("-", ""))?.key)], shown = layout.layout.order.flatMap((k) => columns.find((c) => c.key === k && (!view.without?.includes(k) && (!layout.layout.hidden.includes(k) || by.includes(k)))) ?? []).filter((c) => !c.held || !list.ready || list.loaded().some(c.held));
  if (view.order && layout.layout.order.join() === columns.map((c) => c.key).join()) { const at = (k: string) => { const n = view.order!.indexOf(k); return n < 0 ? columns.length : n; }; shown.sort((a, b) => at(a.key) - at(b.key)); }
  // What makes a view the view it is, is said by its name.
  const meant = views.includes(view) ? view.where ?? [] : [], said = where.filter((w) => !meant.includes(w));
  const [selected, setSelected] = useState<Selected>(nobody);
  useEffect(() => setSelected(nobody), [list.answers]);
  const total = list.total?.count ?? 0, n = howMany(selected, total);

  // The row in the panel is remembered whole, so it stays when the list changes under it.
  const openId = params.get("open");
  const [open, setOpen] = useState<T>();
  const beside = openId ? (open?.id === openId ? open : list.loaded().find((r) => r.id === openId)) : undefined;
  const show = (r?: T) => { setOpen(r); setParams((p) => { if (r) p.set("open", r.id); else p.delete("open"); return p; }, { replace: true }); };

  const field = useRef<HTMLInputElement>(null), box = useRef<HTMLDivElement>(null);
  useKeys([{ key: "/", says: "Search this list", run: () => field.current?.focus() }]);
  const [saving, setSaving] = useState(false);
  const asked = where.length > 0 || search !== "", narrowed = said.length > 0 || search !== "", keeps = kinds ? [...always.filter((h) => h.startsWith(ofKind)), ...where] : where;
  const [taking, setTaking] = useState(false), [changing, setChanging] = useState<"name" | "remove">();
  const shares = everywhere(session, "settings.manage"), exportsAt = session?.permissions["export.read"];
  const exports = Array.isArray(can) && can.includes("export") && (exportsAt === null || scope.clubs.some((c) => exportsAt?.includes(c.id)));
  const its = Array.isArray(saved.data) ? saved.data.find((v) => v.id === view.id) : undefined, changes = its && (its.shared ? shares : its.mine);
  const without = !own && its?.left_out?.length ? its.left_out.map((f) => fields.find((x) => x.key === f)?.name ?? f).join(", ") : "";
  // The button for the first one stands in the middle, and not a second time at the top.
  const none = list.ready && !total && !asked;
  const canSave = own && asked && Array.isArray(saved.data);
  const tools = [
    ...(canSave ? [{ name: "Save as a view", do: () => setSaving(true) }] : []),
    ...(exports && Array.isArray(saved.data) ? [{ name: "Export these rows", do: () => setTaking(true) }] : []), { name: "Print these rows", do: () => window.print() },
    { name: "Copy a link to this list", do: () => void navigator.clipboard.writeText(window.location.href).then(() => toast("Copied.")) },
    ...(changes ? [{ name: `Rename or change ${its.name}`, line: true, do: () => setChanging("name") }, { name: `Remove ${its.name}`, do: () => setChanging("remove") }] : []),
    ...more.map((m, i) => ({ ...m, line: i === 0 })),
  ];
  return (
    <Page title={title} fill actions={none && empty.action === actions ? undefined : actions} views={all.length > 1 && (
        <ViewLine most={tabs} views={[...(ahead ?? []).map((b) => ({ key: b.to, on: false, ...b })), ...all.map((v) => ({ key: v.id, name: v.name, to: v === views[0] ? pathname : `${pathname}?view=${v.id}`, on: v === view, waits: v.waits, later: v.later, note: v.note })), ...(besides ?? []).map((b) => ({ key: b.to, on: false, ...b }))]} />
      )}>
      <div className="tool-row" role={n ? "region" : "search"} aria-label={n ? "Chosen rows" : title}>
        {n > 0 ? (
          <ChosenBar selected={selected} onSelected={setSelected} total={list.total} bulk={bulk} what={() => ({ question, rows: list.loaded() })} />
        ) : (
          <>
            <span className="search-in"><Icon name="search" size={16} /><input ref={field} type="search" aria-label={`Search ${noun[1]}`} placeholder={hint} value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} onKeyDown={(e) => { if (e.key === "ArrowDown") { e.preventDefault(); box.current?.querySelector<HTMLElement>("[role=grid]")?.focus(); } }} /></span>
            {fields.length > 0 && <Conditions fields={fields} value={said} onChange={(w) => { const keys = w.map((x) => x.split(":")[0]); set({ where: [...where.filter((x) => meant.includes(x) && !keys.includes(x.split(":")[0])), ...w] }); }}>{canSave && <button type="button" className="link" onClick={() => setSaving(true)}>Save as a view</button>}</Conditions>}
            <span className="how-many" role="status">{list.total ? `${list.total.exact ? count(total) : `About ${count(rough(total))}`} ${total === 1 ? noun[0] : noun[1]}` : "\u00a0"}</span><Slow waits={!list.ready && !list.error} />
            {Boolean(list.error) && list.ready && <span role="alert"><span className="problem">Not renewed.</span> <button type="button" className="link" onClick={list.again}>Try again</button></span>}
            <span className="right-tools">
              {jump && <Jump list={list} sort={sort} columns={columns} first={first} box={box} />}
              <span className="wide-only"><ColumnsButton columns={columns} layout={layout.layout} onLayout={layout.set} onReset={layout.reset} changed={layout.changed} /></span>
              <Menu label="More" look="button plain icon-only" words={<Icon name="more" size={18} />} items={tools} />
            </span>
          </>
        )}
      </div>
      {without && <p className="view-note" role="status">This view also uses {without}. That part is ignored, because your role or this list no longer includes it.</p>}
      <div className="table-box" ref={box}>
        {list.error && !list.ready ? <State error={list.error} again={list.again} />
          : list.ready && !total ? (narrowed ? <State title={`No ${noun[1]} match`} action={<Button onClick={() => { setTyped(""); set({ where: meant, search: "" }); }}>Clear search and filters</Button>}>{scope.kind === "all" ? undefined : `Only ${scope.name} is searched.`}</State>
              // A view with nothing in it is no search that went wrong.
              : where.length ? <State title={view.empty ?? `No ${noun[1]} here`}>{scope.kind === "all" ? undefined : `This is for ${scope.name} only.`}</State> : <State {...empty} />)
          : <Table label={title} list={list} first={first} columns={shown} layout={layout.layout} onLayout={layout.set} sort={sort === usual ? usual.split(",")[0] : sort} onSort={(s) => setParams((p) => { if (s === usual) p.delete("sort"); else p.set("sort", s); return p; }, { replace: true })} selected={bulk ? selected : undefined} onSelected={bulk ? setSelected : undefined} acts={bulk?.flatMap((a) => (a.key ? [{ name: a.name, key: a.key, run: (r: T) => a.run({ selected: { ids: new Set([r.id]) }, count: 1, question, rows: [r] }) }] : []))} menu={menu} current={beside?.id} foot={(n) => `${n} ${total === 1 ? noun[0] : noun[1]}${adds?.(where, total) ?? ""}`} onOpen={panel ? show : undefined} to={to} />}
      </div>
      {openId && panel && (beside ?? elsewhere) && <Guard turn={openId} broken={(again) => <Panel title={PART_NOT_SHOWN} onClose={() => show()}><PartBroken again={again} /></Panel>}><Beside draw={() => (beside ? panel(beside, () => show()) : elsewhere?.(openId, () => show()))} /></Guard>}
      {taking && <TakeOut title={title} noun={noun} asks={{ list: name, ...question, columns: ["name", ...shown.map((c) => c.key)], format: "csv" }} onClose={() => setTaking(false)} />}
      {changing === "name" && its && <ChangeView list={name} view={its} shares={shares} query={own ? query(search, keeps, sort) : undefined} onClose={() => setChanging(undefined)} onSaved={() => setParams(() => new URLSearchParams({ view: its.id }))} />}
      {changing === "remove" && its && <RemoveView list={name} view={its} onClose={() => setChanging(undefined)} onDone={() => setParams(() => new URLSearchParams())} />}
      {saving && <SaveView list={name} shares={shares} query={query(search, keeps, sort)} onClose={() => setSaving(false)} onSaved={(id) => setParams(() => new URLSearchParams({ view: id }))} />}
    </Page>
  );
}
const query = (search: string, where: string[], sort: string) => { const q = new URLSearchParams(where.map((w) => ["where", w])); if (search) q.set("search", search); q.set("sort", sort); return q.toString(); };

/** A part of its own, so that a row which cannot be drawn takes only the panel with it. */
const Beside = ({ draw }: { draw: () => ReactNode }) => draw();

/** Goes to a letter, a day or a number in the column the list is sorted by. */
function Jump<T extends { id: string }>({ list, sort, columns, first, box }: { list: List<T>; sort: string; columns: Col<T>[]; first: { name: string; sort?: string }; box: RefObject<HTMLDivElement | null> }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const by = sort.split(",")[0]!.replace("-", ""), named = by === first.sort, name = named ? first.name : columns.find((c) => c.sort === by)?.name ?? "";
  // Where amounts of several currencies stand one after the other, an amount is no place.
  if ((list.total?.count ?? 0) < 500 || columns.find((c) => c.sort === by)?.first) return null;
  const go = async (value: string) => { setOpen(false); const n = await list.placeOf(value); box.current?.querySelector("[role=grid]")?.dispatchEvent(new CustomEvent("go", { detail: n })); };
  return (
    <span className="wide-only">
      <button type="button" ref={button} className="button plain" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>Go to</button>
      {open && (
        <Pop at={button} end className="filter-of" role="dialog" aria-label="Go to" onClose={() => setOpen(false)} onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setOpen(false); button.current?.focus(); } }}>
          <form onSubmit={(e) => { e.preventDefault(); const v = String(new FormData(e.currentTarget).get("to") ?? "").trim(); if (v) void go(v); }}>
            <Field label={name} name="to" autoFocus autoComplete="off" placeholder={named ? "Moreno" : "2026-11-01"} />
            {named && <div className="letters">{[..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"].map((l) => <button type="button" key={l} onClick={() => void go(l)}>{l}</button>)}</div>}
            <footer><button type="submit" className="button main small">Go</button></footer>
          </form>
        </Pop>
      )}
    </span>
  );
}

/** What the file will hold, before it is written. */
function TakeOut({ title, noun, asks, onClose }: { title: string; noun: [string, string]; asks: Question & { list: string; columns: string[]; format: string }; onClose: () => void }) {
  type Start = { rows: { count: number; exact: boolean }; clubs_left_out: number; columns_left_out?: string[] };
  const client = useQueryClient();
  const look = useQuery({ queryKey: ["list-exports", JSON.stringify(asks)], queryFn: () => read<Start>("/v1/list-exports", {}, { ...asks, dry_run: true }), staleTime: 0, retry: false }), its = look.data;
  const start = useKept((_: void, key) => sure(() => api.POST("/v1/list-exports", { body: { ...asks, dry_run: false }, headers: key })), async () => { await lookAgain(client); toast("Your file is being prepared. You'll find it under Running work at the top."); onClose(); });
  return (
    <Dialog title={`Export ${title.toLowerCase()}`} onClose={onClose}>
      <form className="form" onSubmit={(e) => { e.preventDefault(); if (its?.rows.count && !start.isPending) start.mutate(); }}>
        {look.error ? <State error={look.error} again={() => look.refetch()} /> : (
          <dl className="effect-of" aria-busy={look.isFetching}>
            <div><dt>In the file</dt><dd>{its ? `${its.rows.exact ? "" : "About "}${many(its.rows.exact ? its.rows.count : rough(its.rows.count), noun[0], noun[1])}` : <Bone width="10ch" />}</dd></div>
            {its && its.clubs_left_out > 0 && <div><dt>Left out, because your role does not let you export them</dt><dd>{many(its.clubs_left_out, "club")}</dd></div>}
            {its?.columns_left_out?.length ? <div><dt>Left out, because your role does not cover it at all of these clubs</dt><dd>{its.columns_left_out.join(", ")}</dd></div> : null}
            <div><dt>Columns</dt><dd>The ones you see, in this order</dd></div>
            <div><dt>Who can open it</dt><dd>Only you, for a day</dd></div>
          </dl>
        )}
        {start.error && <p className="problem" role="alert">{start.error.message}</p>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={start.isPending} disabled={!its?.rows.count}>Export</Button></footer>
      </form>
    </Dialog>
  );
}

const SHARE = "Share it with everyone who can see this list";

function ChangeView({ list, view, shares, query: asks, onClose, onSaved }: { list: string; view: Saved; shares: boolean; /** What the list is asked for now, when that is no longer the view. */ query?: string; onClose: () => void; onSaved: () => void }) {
  const client = useQueryClient();
  const [name, setName] = useState(view.name), [shared, setShared] = useState(view.shared), [filters, setFilters] = useState(false);
  const save = useKept(
    (_: void, key) => read<Saved>(`/v1/views/${view.id}`, {}, { name: name.trim(), shared, query: filters ? asks : undefined }, "PATCH", { ...key, "if-match": `"${view.version}"` }),
    async () => { await client.invalidateQueries({ queryKey: ["views", list] }); if (filters) onSaved(); onClose(); },
  );
  return (
    <Dialog title="Change this view" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (name.trim() && !save.isPending) save.mutate(); }}>
        <Field label="Name" maxLength={60} value={name} error={save.error?.message} onChange={(e) => setName(e.target.value)} />
        {asks !== undefined && <Tick label="Keep the search, filters and order the list has now" checked={filters} onChange={(e) => setFilters(e.target.checked)} />}
        {shares && <Tick label={SHARE} checked={shared} onChange={(e) => setShared(e.target.checked)} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim()}>Save</Button></footer>
      </form>
    </Dialog>
  );
}

function RemoveView({ list, view, onClose, onDone }: { list: string; view: Saved; onClose: () => void; onDone: () => void }) {
  const client = useQueryClient();
  const remove = useKept((_: void, key) => read(`/v1/views/${view.id}`, {}, {}, "DELETE", key), async () => { onDone(); onClose(); await client.invalidateQueries({ queryKey: ["views", list] }); });
  return (
    <Dialog title={`Remove ${view.name}?`} onClose={onClose}>
      <p>{view.shared ? "It will be removed for everyone who can see this list." : "Only you see this view."} Nothing in the list itself changes.</p>
      {remove.error && <p className="problem" role="alert">{remove.error.message}</p>}
      <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" busy={remove.isPending} onClick={() => remove.mutate()}>Remove</Button></footer>
    </Dialog>
  );
}

function SaveView({ list, shares, query: asks, onClose, onSaved }: { list: string; shares: boolean; query: string; onClose: () => void; onSaved: (id: string) => void }) {
  const client = useQueryClient();
  const [name, setName] = useState(""), [shared, setShared] = useState(false);
  const save = useKept(
    (_: void, key) => read<Saved>("/v1/views", {}, { list, name: name.trim(), shared, query: asks }, "POST", key),
    async (v) => { await client.invalidateQueries({ queryKey: ["views", list] }); onSaved(v.id); onClose(); },
  );
  return (
    <Dialog title="Save as a view" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (name.trim() && !save.isPending) save.mutate(); }}>
        <Field label="Name" maxLength={60} placeholder="Unpaid over 60 days" value={name} error={save.error?.message} onChange={(e) => setName(e.target.value)} />
        {shares && <Tick label={SHARE} checked={shared} onChange={(e) => setShared(e.target.checked)} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!name.trim()}>Save view</Button></footer>
      </form>
    </Dialog>
  );
}
