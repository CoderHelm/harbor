import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useDeferredValue, useId, useRef, useState } from "react";
import api, { ask, type Schemas } from "../api";
import { age, phone } from "../format";
import { IconButton } from "./button";
import { Labelled } from "./field";
import { Pop, useOptions } from "./pop";
import { stateWord } from "./state";

export type Someone = { id: string; name: string; note?: string };
const known = (p: Schemas["PersonRow"]) => [p.birth_date && age(p.birth_date) < 18 && `${age(p.birth_date)} years old`, p.plan, p.home_club, p.email ?? (p.phone && phone(p.phone))].filter(Boolean).join(", ");

/** Finds a person by name, phone, email, card or old id. `first` stands there before anything is typed, such as the household. */
export function PersonField({ label, hint, error, optional, quiet, value, onChange, first = [], onAdd }: {
  label: ReactNode; hint?: ReactNode; error?: string; optional?: boolean; /** In a row of filters the label is only said, and this stands in the empty field. */ quiet?: string; value: Someone | null; onChange: (person: Someone | null) => void; first?: Someone[]; /** Offered when nobody is found. */ onAdd?: (typed: string) => void;
}) {
  const [text, setText] = useState("");
  const [open, setOpen] = useState(false);
  const search = useDeferredValue(text.trim());
  const wrap = useRef<HTMLSpanElement>(null);
  const list = useId();
  const people = useQuery({ queryKey: ["people", "find", search], queryFn: () => ask(api.GET("/v1/people", { params: { query: { search, limit: 8 } } })), enabled: search.length > 1, placeholderData: keepPreviousData });
  const near = first.filter((p) => p.name.toLowerCase().includes(text.trim().toLowerCase()));
  const found = search.length > 1 ? (people.data?.people ?? []).filter((p) => !near.some((n) => n.id === p.id)) : [];
  const shown = [...near.map((p) => ({ ...p, state: undefined as string | null | undefined })), ...found.map((p) => ({ id: p.id, name: `${p.first_name} ${p.last_name}`, note: known(p), state: p.membership_state }))];
  const adds = onAdd && text.trim() && !people.isFetching ? 1 : 0;
  const choose = (n: number) => {
    const p = shown[n];
    setOpen(false);
    if (p) { onChange({ id: p.id, name: p.name, note: p.note }); setText(""); } else onAdd?.(text.trim());
  };
  const o = useOptions(shown.length + adds, choose);
  const showing = open && (shown.length + adds > 0 || search.length > 1);
  return (
    <Labelled label={label} hint={value?.note ?? hint} error={error} optional={optional} quiet={quiet !== undefined}>
      {(its) => (
        <span className="person-field" ref={wrap}>
          <input
            {...its} role="combobox" aria-expanded={showing} aria-controls={list} aria-autocomplete="list" aria-activedescendant={showing && shown.length + adds ? `${list}-${o.hand}` : undefined}
            placeholder={quiet ?? "Name, phone, email or card"} autoComplete="off" spellCheck={false} value={value ? value.name : text}
            onChange={(e) => { if (value) onChange(null); setText(e.target.value); setOpen(true); o.setAt(0); }}
            onFocus={(e) => { if (value) e.target.select(); else setOpen(true); }} onBlur={() => setOpen(false)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && showing) { e.preventDefault(); e.stopPropagation(); setOpen(false); }
              else if (!showing) { if (e.key === "ArrowDown") { e.preventDefault(); setOpen(true); } } else o.press(e);
            }}
          />
          {value && <IconButton icon="close" label={`Take out ${value.name}`} size={16} onClick={() => { onChange(null); wrap.current?.querySelector("input")?.focus(); }} />}
          {showing && (
            // Pressing in the list must not take focus from the field.
            <Pop at={wrap} onClose={() => setOpen(false)} className="options people-found" onMouseDown={(e) => e.preventDefault()}>
              <ul id={list} role="listbox" aria-label="People">
                {shown.map((p, n) => <li key={p.id} id={`${list}-${n}`} role="option" aria-selected={n === o.hand} onMouseMove={() => o.setAt(n)} onClick={() => choose(n)}><span className="name">{p.name}{p.note && <small>{p.note}</small>}</span>{p.state && <span className="note">{stateWord(p.state)}</span>}</li>)}
                {adds > 0 && <li id={`${list}-${shown.length}`} role="option" aria-selected={o.hand === shown.length} onMouseMove={() => o.setAt(shown.length)} onClick={() => choose(shown.length)}><span className="name">Add {text.trim()}</span></li>}
              </ul>
              {!shown.length && !adds && <p className="none" role="status">{people.isFetching ? "Looking..." : "Nobody matches."}</p>}
            </Pop>
          )}
        </span>
      )}
    </Labelled>
  );
}
