import { type KeyboardEvent, type MouseEvent, type PointerEvent as Pointer, type ReactNode, type RefObject, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Link } from "react-router";
import { count, money, rough } from "../format";
import type { List } from "../lists";
import { Icon } from "./icon";
import { useKeys } from "./keys";
import { type Action, Menu, Pop } from "./pop";

export type Col<T> = {
  key: string; name: string; width: number; cell: (row: T) => ReactNode;
  /** Never narrower than its width, which has room for the longest word it can say. */ whole?: boolean;
  /** Numbers and money stand at the right. */ right?: boolean;
  /** What the server sorts it by. */ sort?: string;
  /** What stands in its head while it is sorted by, when the rows do not all follow one after the other. */ first?: { up: string; down: string };
  /** Not shown until somebody asks for it. */ off?: boolean;
  /** Whether a row has something here. The column goes while none of those that were read has. */ held?: (row: T) => unknown;
  /** What goes first where the window is too narrow for all of them: 1 before 2. */ spare?: number;
  /** Where a phone shows it: at the right of the name, or in the line below. */ phone?: "right" | "below";
  /** What a phone shows, when a number alone would say too little. */ small?: (row: T) => ReactNode;
};
/** Which rows are chosen: some by name, or all that match except a few. */
export type Selected = { ids: Set<string> } | { all: true; except: Set<string> };
export const nobody: Selected = { ids: new Set() };
export const chosen = (s: Selected, id: string) => ("all" in s ? !s.except.has(id) : s.ids.has(id));
export const howMany = (s: Selected, total: number) => ("all" in s ? Math.max(0, total - s.except.size) : s.ids.size);

export type Density = "compact" | "usual" | "comfortable";
export const heights: Record<Density, number> = { compact: 28, usual: 36, comfortable: 44 };
export type Layout = { order: string[]; hidden: string[]; widths: Record<string, number>; density: Density; /** Left out for want of room, as long as nobody chose the columns. */ away: string[]; /** Somebody chose them. */ mine: boolean };

const small = window.matchMedia("(max-width: 820px)");
export const usePhone = () => useSyncExternalStore((f) => { small.addEventListener("change", f); return () => small.removeEventListener("change", f); }, () => small.matches);

/** How somebody has set a table: its columns, their widths and the height of a row. Kept for each list. */
export function useLayout<T>(name: string, columns: Col<T>[]) {
  const key = `harbor-table:${name}`;
  const start = useMemo((): Layout => ({ order: columns.map((c) => c.key), hidden: columns.filter((c) => c.off).map((c) => c.key), widths: {}, density: "usual", away: [], mine: false }), [columns]);
  const [kept, setKept] = useState<Partial<Layout>>(() => JSON.parse(localStorage.getItem(key) ?? "{}") as Partial<Layout>);
  const [away, setAway] = useState<string[]>([]);
  const set = ({ away: gone, ...next }: Partial<Layout>) => {
    if (gone) setAway(gone);
    if (Object.keys(next).length) setKept((was) => { const now = { ...was, ...next }; localStorage.setItem(key, JSON.stringify(now)); return now; });
  };
  const layout = { ...start, ...kept, away: kept.hidden ? [] : away, mine: Boolean(kept.hidden) };
  // A column that came with a newer Harbor stands at the end.
  layout.order = [...layout.order.filter((k) => start.order.includes(k)), ...start.order.filter((k) => !layout.order.includes(k))];
  const shown = layout.order.filter((k) => !layout.hidden.includes(k)).map((k) => columns.find((c) => c.key === k)!);
  return { layout, shown, set, reset: () => { localStorage.removeItem(key); setKept({}); }, changed: Object.keys(kept).length > 0 };
}

/**
 * As wide as what stands in it, so that nothing is cut off. The room that is left goes to all columns by their width, so every table ends at its right edge.
 * It is measured when an answer comes and remembered, so the next one finds its columns in their places. A row further down may hold more: then its end is cut.
 */
function useNatural(name: string, box: RefObject<HTMLDivElement | null>, about: string, seen: number, most: Record<string, number>) {
  const key = `harbor-widths:${name}`, held = useRef({ about: "", rows: 0 }), rows = held.current.about === about ? Math.max(held.current.rows, seen) : seen;
  const [wide, setWide] = useState(() => JSON.parse(localStorage.getItem(key) ?? "{}") as Record<string, number>), [letters, setLetters] = useState(0);
  // Letters that come later have another width.
  useEffect(() => { const again = () => setLetters((n) => n + 1); document.fonts.addEventListener("loadingdone", again); return () => document.fonts.removeEventListener("loadingdone", again); }, []);
  useLayoutEffect(() => {
    if (!rows || !box.current) return;
    const next: Record<string, number> = {}, range = document.createRange(), el = box.current;
    el.classList.add("measured");
    for (const cell of el.querySelectorAll<HTMLElement>("[data-col]")) {
      const k = cell.dataset.col!;
      let own = 0;
      // The words of a part count, also where its end is cut now. A button counts with its edges.
      for (const part of cell.childNodes) if ((part as Element).className !== "edge") { range.selectNodeContents(part); own += Math.max(range.getBoundingClientRect().width, (part as Element).matches?.(".button") ? (part as HTMLElement).offsetWidth : 0); }
      next[k] = Math.max(next[k] ?? 0, Math.ceil(own));
    }
    el.classList.remove("measured");
    for (const k in next) next[k] = Math.max(56, Math.min(next[k]! + (k === "*first" ? 40 : 28), Math.round((most[k] ?? 200) * 1.5)));
    // More rows of the same answer only make a column wider.
    if (held.current.about === about) for (const k in next) next[k] = Math.max(next[k]!, wide[k] ?? 0);
    held.current = { about, rows };
    const all = { ...wide, ...next };
    if (JSON.stringify(all) === JSON.stringify(wide)) return;
    localStorage.setItem(key, JSON.stringify(all));
    setWide(all);
  }, [about, rows, letters]);
  return wide;
}

/** A browser cannot scroll further than some millions of pixels. A longer list scrolls in proportion. */
const MOST = 8_000_000;

type Its<T> = {
  label: string; list: List<T & { id: string }>;
  /** What a row is known by. It stays in sight when the table scrolls sideways. */
  first: { name: string; width: number; cell: (row: T) => string; sort?: string; /** Tells two with one name apart. */ also?: (row: T) => string | null | undefined };
  columns: Col<T>[]; layout: Layout; onLayout: (next: Partial<Layout>) => void;
  sort?: string; onSort: (sort: string) => void;
  selected?: Selected; onSelected?: (next: Selected) => void;
  /** What the sums below are the sums of, with how many rows there are. */ foot?: (n: string) => string;
  /** What is done most often to one row. */ acts?: { name: string; key: string; run: (row: T) => void }[];
  /** All that can be done to one row. */ menu?: (row: T) => Action[];
  /** The row in the panel. */ current?: string; onOpen?: (row: T) => void; to: (row: T) => string;
};

/**
 * The table of every list. It draws only the rows in sight, so a million are as quick as ten, and the scroll bar says where one is.
 * Up and down walk through the rows and the panel follows. Enter opens the page, x chooses, Shift with a press chooses all between.
 */
export function Table<T extends { id: string }>({ label, list: newest, first, columns: every, layout, onLayout, sort, onSort, selected, onSelected, acts, menu, current, onOpen, to, foot = (n) => `Sum of ${n}` }: Its<T>) {
  const phone = usePhone(), id = useId();
  // The rows stand still from the press to the click, whatever answer comes between.
  const [still, setStill] = useState<typeof newest>(), list = still ?? newest;
  useEffect(() => {
    if (!still) return;
    let t: ReturnType<typeof setTimeout> | undefined;
    const go = () => { t = setTimeout(() => setStill(undefined), 60); };
    window.addEventListener("pointerup", go, true);
    window.addEventListener("pointercancel", go, true);
    return () => { clearTimeout(t); window.removeEventListener("pointerup", go, true); window.removeEventListener("pointercancel", go, true); };
  }, [still]);
  // The page shows an order a moment after the press. A second press goes by what the first one asked for, not by what is still shown.
  const pressed = useRef<string[]>([]);
  useLayoutEffect(() => { const n = pressed.current.lastIndexOf(sort ?? ""); pressed.current = n < 0 ? [] : pressed.current.slice(n + 1); }, [sort]);
  const sortBy = (by: string, second: boolean) => {
    const all = (pressed.current.at(-1) ?? sort ?? "").split(",").filter(Boolean), at = all.findIndex((s) => s.replace("-", "") === by);
    const next = at >= 0 && !all[at]!.startsWith("-") ? `-${by}` : by, asked = second && all.length ? [...all.filter((_, n) => n !== at).slice(0, 1), next].join(",") : next;
    pressed.current = asked === sort ? [] : [...pressed.current, asked];
    onSort(asked);
  };
  const box = useRef<HTMLDivElement>(null), [room, setRoom] = useState(0);
  const columns = phone ? every : every.filter((c) => !layout.away.includes(c.key));
  const row = phone ? 60 : heights[layout.density], head = phone ? 0 : 32;
  const total = list.total?.count ?? 0;
  const [view, setView] = useState({ first: 0, last: 40, shift: 0 });
  const [at, setAt] = useState(-1);
  const anchor = useRef(-1), last = useRef({ top: 0, virtual: 0 });
  const full = total * row, tall = Math.min(full, MOST);

  const look = useCallback(() => {
    const el = box.current;
    if (!el) return;
    const room = el.clientHeight - head, was = last.current, top = el.scrollTop, by = top - was.top;
    let virtual = top;
    if (full > MOST) {
      // Small steps move by themselves. A pull at the scroll bar goes to that part of the list.
      virtual = Math.abs(by) < room * 3 ? was.virtual + by : (top / Math.max(1, tall - room)) * (full - room);
      if (top <= 0) virtual = 0;
      if (top >= tall - room - 1) virtual = full - room;
      virtual = Math.max(0, Math.min(virtual, full - room));
    }
    last.current = { top, virtual };
    const from = Math.max(0, Math.floor(virtual / row) - 8), to = Math.min(Math.max(total - 1, 0), Math.ceil((virtual + room) / row) + 8), shift = top - virtual;
    setView((v) => (v.first === from && v.last === to && v.shift === shift ? v : { first: from, last: to, shift }));
  }, [full, head, row, tall, total]);
  useLayoutEffect(() => {
    const its = () => { look(); setRoom(box.current?.clientWidth ?? 0); };
    its();
    const sized = new ResizeObserver(its);
    if (box.current) sized.observe(box.current);
    return () => sized.disconnect();
  }, [look]);
  // Asked for once the hand rests, so a pull through the whole list does not ask for all of it.
  const { need } = list;
  useEffect(() => { const t = setTimeout(() => need(view.first, view.last), 40); return () => clearTimeout(t); });

  const show = useCallback((n: number, top = false) => {
    const el = box.current;
    if (!el) return;
    const room = el.clientHeight - head, y = n * row, now = last.current.virtual;
    const want = top || y < now ? y : y + row > now + room ? y + row - room : now;
    if (want === now) return;
    if (full <= MOST) { el.scrollTop = want; return; }
    const virtual = Math.max(0, Math.min(want, full - room)), scroll = Math.round((virtual / (full - room)) * (tall - room));
    last.current = { top: scroll, virtual };
    el.scrollTop = scroll;
    look();
  }, [full, head, look, row, tall]);

  // The answer to another question starts at the top.
  useLayoutEffect(() => { if (box.current) box.current.scrollTop = 0; last.current = { top: 0, virtual: 0 }; anchor.current = -1; setAt(-1); look(); }, [list.answers]);
  // A place somebody asked for, such as a letter.
  useEffect(() => { const go = (e: Event) => { const n = (e as CustomEvent<number>).detail; show(n, true); setAt(n); box.current?.focus({ preventScroll: true }); }; const el = box.current; el?.addEventListener("go", go); return () => el?.removeEventListener("go", go); }, [show]);

  const pick = (n: number, range: boolean) => {
    const r = list.row(n);
    // The answer to another question begins with nothing chosen.
    if (!selected || !onSelected || !r || list.answers !== newest.answers) return;
    const on = range || !chosen(selected, r.id), all = "all" in selected;
    const ids = range && anchor.current >= 0 ? Array.from({ length: Math.abs(n - anchor.current) + 1 }, (_, i) => list.row(Math.min(n, anchor.current) + i)?.id).filter((x) => x !== undefined) : [r.id];
    const set = new Set(all ? selected.except : selected.ids);
    for (const x of ids) if (on !== all) set.add(x); else set.delete(x);
    onSelected(all ? { all: true, except: set } : { ids: set });
    if (!range) anchor.current = n;
  };
  const go = (n: number) => {
    const next = Math.max(0, Math.min(n, total - 1)), r = list.row(next);
    setAt(next);
    show(next);
    if (current !== undefined && r && onOpen) onOpen(r);
  };
  const visit = (r?: T) => { if (r) box.current?.querySelector<HTMLAnchorElement>(`[data-row="${CSS.escape(r.id)}"] .lead a`)?.click(); };
  const press = (e: KeyboardEvent) => {
    if (e.target !== box.current || e.metaKey || e.ctrlKey || e.altKey) return;
    const seen = Math.floor(last.current.virtual / row), page = Math.max(1, Math.floor(((box.current?.clientHeight ?? 0) - head) / row) - 1), from = at < 0 ? seen - 1 : at;
    const next = { ArrowDown: from + 1, ArrowUp: from - 1, PageDown: from + page, PageUp: from - page, Home: 0, End: total - 1 }[e.key];
    const r = list.row(at);
    if (next !== undefined) { e.preventDefault(); if (e.shiftKey && anchor.current < 0) anchor.current = Math.max(0, at); go(next); if (e.shiftKey) pick(Math.max(0, Math.min(next, total - 1)), true); }
    else if (e.key === "Enter" && r) { e.preventDefault(); full_.current = true; visit(r); full_.current = false; }
    else if (e.key === " " && r && onOpen) { e.preventDefault(); onOpen(r); }
    else if (e.key === "x" && r) { e.preventDefault(); e.stopPropagation(); pick(at, false); }
    else if (r && acts?.some((a) => a.key === e.key)) { e.preventDefault(); e.stopPropagation(); acts.find((a) => a.key === e.key)!.run(r); }
    else if (e.key === "Escape" && selected && current === undefined && howMany(selected, total) > 0) { e.preventDefault(); onSelected?.(nobody); }
  };
  /** Enter means the page itself, and a press means the panel. */
  const full_ = useRef(false);
  useKeys([{ key: "j", says: "Next row", run: () => { box.current?.focus({ preventScroll: true }); go(at + 1); } }, { key: "k", says: "Previous row", run: () => { box.current?.focus({ preventScroll: true }); go(at - 1); } }]);

  const natural = useNatural(label, box, `${list.answers} ${columns.map((c) => c.key).join()}`, phone || !list.ready ? 0 : Math.min(30, Array.from({ length: Math.max(0, Math.min(view.last, total - 1) - view.first + 1) }, (_, i) => list.row(view.first + i)).filter(Boolean).length), { "*first": first.width, ...Object.fromEntries(columns.map((c) => [c.key, c.width])) });
  const wide = (c: Col<T>) => layout.widths[c.key] ?? Math.max(natural[c.key] ?? c.width, c.whole ? c.width : 0);
  const lead = layout.widths["*first"] ?? natural["*first"] ?? first.width, choose = Boolean(selected && onSelected && !phone);
  // A width somebody pulled stays as it is, and so does the place of the buttons.
  const fixed = (c: Col<T>) => c.key === "do" || layout.widths[c.key] !== undefined;
  const rest = menu ? 48 : 16;
  const track = `${choose ? "44px " : ""}${lead}px ${columns.map((c) => (fixed(c) ? `${wide(c)}px` : `minmax(${wide(c)}px, ${wide(c)}fr)`)).join(" ")} ${columns.every(fixed) ? `minmax(${rest}px, 1fr)` : `${rest}px`}`;
  const widthOf = (some: Col<T>[]) => (choose ? 44 : 0) + lead + some.reduce((n, c) => n + wide(c), 0) + rest, width = widthOf(columns);
  const by = sort?.split(",")[0]?.replace("-", ""), spare = every.filter((c) => c.spare && c.sort !== by).sort((a, b) => a.spare! - b.spare!);
  let left = every;
  if (room && !phone && !layout.mine) for (const c of spare) if (widthOf(left) > room) left = left.filter((x) => x !== c);
  const away = every.filter((c) => !left.includes(c)).map((c) => c.key).join();
  useLayoutEffect(() => { if (away !== layout.away.join()) onLayout({ away: away ? away.split(",") : [] }); });
  const n = selected ? howMany(selected, total) : 0;
  const rows = Array.from({ length: Math.max(0, Math.min(view.last, total - 1) - view.first + 1) }, (_, i) => view.first + i);
  const sums = Object.values(list.sums ?? {}).flat();
  const right = columns.find((c) => c.phone === "right"), below = columns.filter((c) => c.phone === "below");
  const waits = { row, track, columns, choose, phone };

  const press_ = (e: MouseEvent, i: number, r: T) => {
    if (e.metaKey || e.ctrlKey || full_.current) return;
    if (e.shiftKey && choose) { e.preventDefault(); pick(i, true); return; }
    const link = (e.target as Element).closest("a, button");
    if (link && !link.closest(".lead")) return;
    if (!onOpen) { if (!link) visit(r); return; }
    if (window.getSelection()?.toString()) return;
    e.preventDefault();
    setAt(i);
    anchor.current = i;
    onOpen(r);
  };
  return (
    <div
      ref={box} className={phone ? "table phone-rows" : "table"} role="grid" aria-label={label} tabIndex={0} aria-rowcount={list.total?.exact === false ? -1 : total + 1} aria-multiselectable={choose || undefined} aria-busy={list.busy || !list.ready}
      aria-activedescendant={at >= view.first && at <= view.last && list.row(at) ? `${id}-${at}` : undefined} onScroll={look} onKeyDown={press}
      onPointerDown={(e) => { if (e.button === 0 && !e.ctrlKey && (e.target as Element).closest(".row")) setStill(list); }}
      // A press on a row leaves the keys with the table.
      onMouseDown={(e) => { if (!(e.target as Element).closest("input, .table-head")) { if (e.shiftKey) e.preventDefault(); box.current?.focus({ preventScroll: true }); } }}
    >
      <div className="table-in" style={{ width: phone ? undefined : `max(100%, ${width}px)` }}>
        <div role="row" className={phone ? "table-head hidden" : "table-head"} aria-rowindex={1} style={{ gridTemplateColumns: track }}>
          {choose && <span role="columnheader" className="pick"><input type="checkbox" aria-label="Choose all that match" checked={n > 0 && n === total} ref={(e) => { if (e) e.indeterminate = n > 0 && n < total; }} disabled={!total} onChange={() => onSelected?.(n > 0 ? nobody : { all: true, except: new Set() })} /></span>}
          <Head name={first.name} by={first.sort} sort={sort} onPress={sortBy} lead onWidth={(w) => onLayout({ widths: { ...layout.widths, "*first": w } })} />
          {columns.map((c) => <Head key={c.key} name={c.name} by={c.sort} right={c.right} says={c.first} sort={sort} onPress={sortBy} onWidth={(w) => onLayout({ widths: { ...layout.widths, [c.key]: w } })} col={c.key} onPlace={(k) => { const down = layout.order.indexOf(k) < layout.order.indexOf(c.key), order = layout.order.filter((x) => x !== k); order.splice(order.indexOf(c.key) + (down ? 1 : 0), 0, k); onLayout({ order }); }} />)}
          {list.busy && <span className="moving" role="presentation" />}
        </div>
        <div role="rowgroup" className={list.busy ? "table-body old" : "table-body"} style={{ height: list.ready ? tall : 40 * row }}>
          {!list.ready && Array.from({ length: 40 }, (_, i) => <Wait key={i} i={i} top={i * row} {...waits} />)}
          {rows.map((i) => {
            const r = list.row(i), top = i * row + view.shift;
            if (!r) return <Wait key={i} i={i} top={top} {...waits} />;
            const on = selected ? chosen(selected, r.id) : false, also = first.also?.(r), name = first.cell(r);
            const looks = ["row", i === at && "hand", on && "on", current === r.id && "open"].filter(Boolean).join(" ");
            return (
              <div key={i} id={`${id}-${i}`} data-row={r.id} role="row" aria-rowindex={i + 2} aria-selected={choose ? on : undefined} aria-current={current === r.id || undefined} className={looks} style={{ top, height: row, gridTemplateColumns: phone ? undefined : track }} onClick={(e) => press_(e, i, r)}>
                {choose && <span role="gridcell" className="pick" onClick={(e) => { e.stopPropagation(); pick(i, e.shiftKey); }}><input type="checkbox" tabIndex={-1} aria-label={`Choose ${name}`} checked={on} readOnly /></span>}
                <span role="gridcell" className="lead" data-col="*first"><Link to={to(r)} tabIndex={-1} title={name} onClick={(e) => { if ((onOpen || (e.shiftKey && choose)) && !e.metaKey && !e.ctrlKey && !full_.current) e.preventDefault(); }}>{name}</Link>{also && !phone && <small>{also}</small>}</span>
                {phone ? <>{right && <span role="gridcell" className="right">{(right.small ?? right.cell)(r)}</span>}<span role="gridcell" className="below">{also && <span>{also}</span>}{below.map((c) => <span key={c.key}>{(c.small ?? c.cell)(r)}</span>)}</span></>
                  : columns.map((c) => <span key={c.key} role="gridcell" data-col={c.key} className={c.right ? "right" : undefined}>{c.cell(r)}</span>)}
                {!phone && menu && <span role="gridcell" className="its-menu">{menu(r).length > 0 && <Menu tab={-1} label={`More for ${name}`} look="icon-button" words={<Icon name="more" size={16} />} items={menu(r)} />}</span>}
                {!phone && acts?.length ? <span role="gridcell" className="acts">{acts.map((a) => <button key={a.key} type="button" tabIndex={-1} onClick={() => a.run(r)}>{a.name}<kbd>{a.key.toUpperCase()}</kbd></button>)}</span> : null}
              </div>
            );
          })}
        </div>
        {!phone && (sums.length > 0 || list.adding) && (
          <div role="row" className="table-foot">
            <span role="gridcell" className="lead">{foot(list.total?.exact === false ? `About ${count(rough(total))}` : count(total))}</span>
            <span role="gridcell"><span className="sums" aria-live="polite">{sums.map((m) => <span key={m.currency}>{money(m.amount_minor, m.currency)}</span>)}{!sums.length && (list.adding === "wait" ? <span aria-hidden>Adding up</span> : list.adding === "many" ? <span>Too many to add up. Filter the list for a sum.</span>
              : <span>Not added up.{list.add && <> <button type="button" className="link" onClick={list.add}>Try again</button></>}</span>)}</span></span>
          </div>
        )}
      </div>
    </div>
  );
}

/** A row that is on its way has the shape of the columns, so nothing moves when it comes. */
function Wait<T>({ i, top, row, track, columns, choose, phone }: { i: number; top: number; row: number; track: string; columns: Col<T>[]; choose: boolean; phone: boolean }) {
  const part = (n: number) => `${38 + ((i * 31 + n * 47) % 42)}%`;
  return (
    <div className="row wait" role="presentation" style={{ top, height: row, gridTemplateColumns: phone ? undefined : track }}>
      {choose && <span />}
      <span className="lead"><i style={{ width: part(1) }} /></span>
      {phone ? <><span className="right"><i style={{ width: 56 }} /></span><span className="below"><i style={{ width: part(2) }} /></span></> : columns.map((c, n) => <span key={c.key} className={c.right ? "right" : undefined}><i style={{ width: part(n + 2) }} /></span>)}
    </div>
  );
}

/** The head of a column. Pressing it sorts, with Shift as the second one. Its edge can be pulled, and the head taken to another place. */
function Head({ name, by, right, lead, says, sort = "", onPress, onWidth, col, onPlace }: { name: string; by?: string; right?: boolean; lead?: boolean; says?: Col<unknown>["first"]; sort?: string; onPress: (by: string, second: boolean) => void; onWidth: (w: number) => void; col?: string; onPlace?: (key: string) => void }) {
  const all = sort.split(",").filter(Boolean), at = by ? all.findIndex((s) => s.replace("-", "") === by) : -1, its = all[at], down = its?.startsWith("-");
  const [over, setOver] = useState(false);
  const pull = (e: Pointer) => {
    e.preventDefault();
    e.stopPropagation();
    const x = e.clientX, edge = e.currentTarget, width = edge.parentElement!.offsetWidth;
    edge.setPointerCapture(e.pointerId);
    const move = (m: Event) => onWidth(Math.max(64, Math.min(640, Math.round(width + (m as PointerEvent).clientX - x))));
    edge.addEventListener("pointermove", move);
    edge.addEventListener("pointerup", () => edge.removeEventListener("pointermove", move), { once: true });
  };
  return (
    <span
      role="columnheader" data-col={lead ? "*first" : col} aria-sort={its ? (down ? "descending" : "ascending") : undefined} className={[right && "right", lead && "lead", over && "over"].filter(Boolean).join(" ") || undefined} draggable={col ? true : undefined}
      onDragStart={(e) => { if (col) e.dataTransfer.setData("text/x-column", col); }} onDragOver={(e) => { if (onPlace && e.dataTransfer.types.includes("text/x-column")) { e.preventDefault(); setOver(true); } }} onDragLeave={() => setOver(false)} onDrop={(e) => { setOver(false); const k = e.dataTransfer.getData("text/x-column"); if (k && k !== col) onPlace?.(k); }}
    >
      {by ? <button type="button" onClick={(e) => onPress(by, e.shiftKey)}><span>{name}</span><Icon name={down ? "down" : "up"} size={12} />{all.length > 1 && its && <small>{at + 1}</small>}{says && its && <small>{down ? says.down : says.up}</small>}</button> : <span>{name}</span>}
      <i className="edge" aria-hidden="true" onPointerDown={pull} />
    </span>
  );
}

/** Which columns, in which order, and how tall a row is. */
export function ColumnsButton<T>({ columns, layout, onLayout, onReset, changed }: { columns: Col<T>[]; layout: Layout; onLayout: (next: Partial<Layout>) => void; onReset: () => void; changed: boolean }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const move = (k: string, by: number) => { const order = [...layout.order], n = order.indexOf(k); order.splice(n, 1); order.splice(n + by, 0, k); onLayout({ order }); };
  return (
    <>
      <button type="button" ref={button} className="button plain" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}><Icon name="columns" size={16} />Columns</button>
      {open && (
        <Pop at={button} end className="columns-of" role="dialog" aria-label="Columns" onClose={() => setOpen(false)} onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setOpen(false); button.current?.focus(); } }}>
          <ul>
            {layout.order.map((k, n) => {
              const c = columns.find((x) => x.key === k)!, gone = [...layout.hidden, ...layout.away], on = !gone.includes(k);
              return (
                <li key={k}>
                  <label><input type="checkbox" checked={on} autoFocus={n === 0} onChange={() => onLayout({ hidden: on ? [...gone, k] : gone.filter((x) => x !== k) })} />{c.name}</label>
                  <button type="button" className="icon-button" aria-label={`Move ${c.name} forward`} disabled={n === 0} onClick={() => move(k, -1)}><Icon name="up" size={14} /></button>
                  <button type="button" className="icon-button" aria-label={`Move ${c.name} back`} disabled={n === layout.order.length - 1} onClick={() => move(k, 1)}><Icon name="down" size={14} /></button>
                </li>
              );
            })}
          </ul>
          <fieldset><legend>Row height</legend>{(["compact", "usual", "comfortable"] as const).map((d) => <label key={d}><input type="radio" name="density" checked={layout.density === d} onChange={() => onLayout({ density: d })} />{{ compact: "Compact", usual: "Usual", comfortable: "Roomy" }[d]}</label>)}</fieldset>
          {changed && <footer><button type="button" className="link" onClick={onReset}>Reset to default</button></footer>}
        </Pop>
      )}
    </>
  );
}
