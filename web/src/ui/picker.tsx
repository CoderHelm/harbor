import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type KeyboardEvent, type ReactNode, type RefObject, useEffect, useId, useRef, useState } from "react";
import type { Find, Found } from "../lists";
import { Labelled } from "./field";
import { Icon } from "./icon";
import { Pop } from "./pop";

const RECENT = "harbor-recent:";
/** The last ones chosen in a field of this kind, on this device. */
export const recent = (what: string) => (JSON.parse(localStorage.getItem(RECENT + what) ?? "[]") as Found[]).slice(0, 5);
const remember = (what: string, f: Found) => localStorage.setItem(RECENT + what, JSON.stringify([{ id: f.id, name: f.name, number: f.number, detail: f.detail }, ...recent(what).filter((r) => r.id !== f.id)].slice(0, 5)));

const groups: Record<string, string> = { chosen: "Chosen", recent: "Recent", likely: "Qualified and free", busy: "Not free then", not_qualified: "Not qualified", regions: "Regions", clubs: "Clubs" };

type Props = {
  find: Find;
  /** The ids that are chosen, one or many. */ value: string[]; onChange: (ids: string[], found: Found[]) => void;
  many?: boolean;
};
type Known = RefObject<Map<string, Found>>;

/** The names of what is chosen. Those just picked are known, the others are asked for once. */
function useNames(find: Find, value: string[], known: Known) {
  const missing = value.filter((id) => !known.current.has(id)).slice(0, 50);
  const names = useQuery({ queryKey: [...find.key, "names", missing], queryFn: () => find.get({ search: "", ids: missing }), enabled: missing.length > 0, staleTime: 300_000 });
  for (const f of names.data?.rows ?? []) known.current.set(f.id, f);
  return { of: (id: string) => known.current.get(id), waits: names.isPending && missing.length > 0 };
}

/** The list that opens: a field to type in, and never more than 50 rows. Focus stays in the field. */
function Finder({ at, label, find, value, onChange, many, known, typed, onClose, foot }: Props & { at: RefObject<HTMLElement | null>; label: string; known: Known; typed: string; onClose: (back: boolean) => void; foot?: ReactNode }) {
  const [text, setText] = useState(typed);
  const [search, setSearch] = useState(typed);
  const [held] = useState(value);
  const [hand, setHand] = useState(0);
  const [still, setStill] = useState<Found[]>();
  const [due, setDue] = useState(false);
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const what = String(find.key[1]), own = find.key[0] === "among";
  // Asked when the hand rests, not at every letter.
  useEffect(() => { const t = setTimeout(() => setSearch(text.trim()), text ? 120 : 0); return () => clearTimeout(t); }, [text]);
  const q = useQuery({ queryKey: [...find.key, search], queryFn: () => find.get({ search }), placeholderData: keepPreviousData, staleTime: 30_000 });
  useEffect(() => input.current?.focus(), []);
  const got = q.data?.rows ?? [];
  const on = many && !search ? held.flatMap((h) => { const f = known.current.get(h); return f ? [{ ...f, group: "chosen" }] : []; }).slice(0, 50) : [];
  const last = search || own || got.some((r) => r.group) ? [] : recent(what).filter((r) => !held.includes(r.id)).map((r) => ({ ...(got.find((g) => g.id === r.id) ?? r), group: "recent" }));
  const rows: Found[] = still ?? [...on, ...last, ...got.filter((g) => ![...on, ...last].some((l) => l.id === g.id))].slice(0, 50);
  const names = [...new Set(rows.map((r) => r.group ?? ""))];
  const ordered = names.flatMap((g) => rows.filter((r) => (r.group ?? "") === g));
  const now = Math.max(0, Math.min(hand, ordered.length - 1));
  useEffect(() => { document.getElementById(`${id}-${now}`)?.scrollIntoView({ block: "nearest" }); }, [id, now]);
  // The rows stand still from the press to the click, whatever answer comes between.
  useEffect(() => {
    if (!still) return;
    let t: ReturnType<typeof setTimeout> | undefined;
    const go = () => { t = setTimeout(() => setStill(undefined), 60); };
    window.addEventListener("pointerup", go, true);
    window.addEventListener("pointercancel", go, true);
    return () => { clearTimeout(t); window.removeEventListener("pointerup", go, true); window.removeEventListener("pointercancel", go, true); };
  }, [still]);
  const take = (n: number) => {
    const f = ordered[n];
    if (!f || (f.can === false && !value.includes(f.id))) return;
    known.current.set(f.id, f);
    if (!own) remember(what, f);
    const next = many ? (value.includes(f.id) ? value.filter((v) => v !== f.id) : [...value, f.id]) : [f.id];
    onChange(next, next.flatMap((v) => known.current.get(v) ?? []));
    if (!many) onClose(true);
    else if (text) { setText(""); setHand(0); }
  };
  // What stands there while a new word is on its way is not what Enter asks for. It waits for the answer.
  const waits = text.trim() !== search || q.isPlaceholderData || q.isPending;
  useEffect(() => { if (due && !waits) { setDue(false); take(now); } }, [due, waits]);
  const press = (e: KeyboardEvent) => {
    const to = { ArrowDown: now + 1, ArrowUp: now - 1, PageDown: now + 8, PageUp: now - 8 }[e.key];
    if (to !== undefined) { e.preventDefault(); setDue(false); setHand(Math.max(0, Math.min(ordered.length - 1, to))); }
    else if (e.key === "Enter" && e.target === input.current) { e.preventDefault(); if (e.metaKey || e.ctrlKey) onClose(true); else if (waits) setDue(text.trim() !== ""); else take(now); }
    else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(true); }
    else if (e.key === "Tab" && !many) onClose(false);
    else if (e.key === "Backspace" && !text && many && value.length) onChange(value.slice(0, -1), value.slice(0, -1).flatMap((v) => known.current.get(v) ?? []));
  };
  let n = -1;
  const row = (f: Found) => {
    const place = ++n, chosen = value.includes(f.id);
    return (
      <li key={f.id} id={`${id}-${place}`} role="option" aria-selected={chosen} aria-disabled={f.can === false || undefined} className={place === now ? "hand" : undefined} onMouseMove={() => setHand(place)} onClick={() => take(place)}>
        <span className={many ? "box" : "mark"} aria-hidden="true">{chosen && <Icon name="check" size={many ? 12 : 14} />}</span>
        <span className="who"><span className="name">{f.name}{f.number && <span className="number">{f.number}</span>}</span>{(f.problem ?? f.detail) && <span className="detail">{f.problem ?? f.detail}</span>}</span>
        {f.state && <span className="state">{f.state}</span>}
      </li>
    );
  };
  return (
    <Pop at={at} onClose={() => onClose(false)} className="finder" onKeyDown={press}>
      <div className="finder-top">
        <Icon name="search" size={16} />
        <input ref={input} role="combobox" aria-expanded="true" aria-controls={id} aria-autocomplete="list" aria-activedescendant={ordered.length ? `${id}-${now}` : undefined} aria-label={`Find: ${label}`} placeholder="Name or number" value={text} autoComplete="off" spellCheck={false} onChange={(e) => { setText(e.target.value); setHand(0); setDue(false); setStill(undefined); }} />
      </div>
      <ul id={id} role="listbox" aria-label={label} aria-multiselectable={many || undefined} aria-busy={q.isFetching} className={q.isPlaceholderData ? "old" : undefined}
        onPointerDown={(e) => { if ((e.target as Element).closest('[role="option"]')) setStill(ordered); }}>
        {!q.data && !q.error
          ? Array.from({ length: 6 }, (_, i) => <li key={i} className="wait" role="presentation"><span className="who"><i style={{ width: `${34 + ((i * 17) % 30)}%` }} /><i style={{ width: `${50 + ((i * 23) % 30)}%` }} /></span></li>)
          : names.map((g) => { const its = ordered.filter((r) => (r.group ?? "") === g); return g ? <li key={g} role="presentation"><ul role="group" aria-label={groups[g] ?? g}><li className="group-name" role="presentation" aria-hidden="true">{groups[g] ?? g}</li>{its.map(row)}</ul></li> : its.map(row); })}
      </ul>
      {q.error ? <p className="none problem" role="alert">{q.error.message}</p> : q.data && !ordered.length && <p className="none" role="status">Nothing matches "{search}".</p>}
      {many
        ? <div className="finder-end"><span role="status">{value.length} chosen</span>{value.length > 0 && <button type="button" className="link" onClick={() => { onChange([], []); input.current?.focus(); }}>Clear</button>}<button type="button" className="button main small" onClick={() => onClose(true)}>Done</button></div>
        : (foot || q.data?.more) && <div className="finder-end">{foot ?? <span>{text.trim() ? "Type more to see others" : "Type to see others"}</span>}</div>}
    </Pop>
  );
}

type Its = { id?: string; "aria-describedby"?: string; "aria-invalid"?: true };
function Opener({ label, empty, look, find, value, onChange, many, its = {}, words, foot, disabled }: Props & { label: string; empty?: string; look: string; its?: Its; words?: ReactNode; foot?: ReactNode; disabled?: boolean }) {
  const [open, setOpen] = useState<string>();
  const button = useRef<HTMLButtonElement>(null);
  const known = useRef(new Map<string, Found>());
  const names = useNames(find, value, known);
  const chosen = value.flatMap((id) => names.of(id) ?? []);
  const text = !value.length ? <span className={many && empty !== "Choose" ? "answer" : "nothing"}>{empty}</span>
    : !chosen.length ? <span className="nothing">{names.waits ? "\u2026" : "No longer available"}</span>
    : value.length === 1 ? <><span className="name">{chosen[0]!.name}</span>{chosen[0]!.detail && <span className="detail">{chosen[0]!.detail}</span>}</>
    : <><span className="name">{chosen.slice(0, 2).map((f) => f.name).join(", ")}</span>{value.length > 2 && <span className="detail">and {value.length - 2} more</span>}</>;
  return (
    <>
      <button
        type="button" ref={button} {...its} disabled={disabled} className={look} aria-haspopup="listbox" aria-expanded={open !== undefined} aria-label={its.id ? undefined : label}
        onClick={() => setOpen(open === undefined ? "" : undefined)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") { e.preventDefault(); setOpen(""); }
          else if ((e.key === "Backspace" || e.key === "Delete") && value.length && !words) { e.preventDefault(); onChange([], []); }
          else if (e.key.length === 1 && e.key !== " " && !e.metaKey && !e.ctrlKey && !e.altKey) { e.preventDefault(); setOpen(e.key); }
        }}
      >
        <span className="its">{words ?? text}</span><Icon name="down" size={16} />
      </button>
      {open !== undefined && <Finder at={button} {...{ label, find, value, onChange, many, known, foot }} typed={open} onClose={(back) => { setOpen(undefined); if (back) button.current?.focus(); }} />}
    </>
  );
}

/** Chooses one or many of what may be hundreds or a million. `empty` says what nothing chosen means, such as Everyone. */
export const PickerField = ({ label, hint, error, optional, quiet, empty = "Choose", disabled, foot, ...rest }: Props & { label: string; hint?: ReactNode; error?: string; optional?: boolean; quiet?: boolean; empty?: string; disabled?: boolean; foot?: ReactNode }) =>
  <Labelled label={label} hint={hint} error={error} optional={optional} quiet={quiet}>{(its) => <Opener {...rest} label={label} empty={empty} look="picker" its={its} disabled={disabled} foot={foot} />}</Labelled>;

/** The same from a button of a tool row. `words` stand on the button. */
export const PickerButton = ({ label, words, look = "button", ...rest }: Props & { label: string; words: ReactNode; look?: string }) => <Opener {...rest} label={label} words={words} look={`${look} opens-list`} />;
