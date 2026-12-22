import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useDeferredValue, useEffect, useId, useRef, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask } from "./api";
import { places } from "./app";
import { Icon, type IconName, State } from "./ui";

type Choice = { key: string; to: string; icon: IconName; name: string; note?: string | null; state?: string | null };

/** Finds a member or a page from anywhere. */
export function Palette({ onClose }: { onClose: () => void }) {
  const box = useRef<HTMLDialogElement>(null);
  const [text, setText] = useState("");
  const [at, setAt] = useState(0);
  const search = useDeferredValue(text.trim());
  const go = useNavigate();
  const list = useId();
  const people = useQuery({
    queryKey: ["people", "find", search],
    queryFn: () => ask(api.GET("/v1/people", { params: { query: { search, limit: 8 } } })),
    enabled: search.length > 1,
    placeholderData: keepPreviousData,
  });
  useEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  const pages: Choice[] = places.filter((p) => p.name.toLowerCase().includes(text.trim().toLowerCase())).map((p) => ({ key: p.to, to: p.to, icon: p.icon, name: p.name }));
  const found: Choice[] = search.length > 1 ? (people.data?.people ?? []).map((p) => ({ key: p.id, to: `/members/${p.id}`, icon: "members", name: `${p.first_name} ${p.last_name}`, note: p.email ?? p.home_club, state: p.membership_state })) : [];
  const all = [...found, ...pages];
  const chosen = Math.min(at, all.length - 1);
  useEffect(() => { document.getElementById(`${list}-${chosen}`)?.scrollIntoView({ block: "nearest" }); }, [chosen, list]);
  const open = (c?: Choice) => { if (c) { onClose(); go(c.to); } };
  const option = (c: Choice, n: number) => (
    <li key={c.key} id={`${list}-${n}`} role="option" aria-selected={n === chosen} onMouseMove={() => setAt(n)} onClick={() => open(c)}>
      <Icon name={c.icon} /><span className="name">{c.name}</span>{c.note && <span className="note">{c.note}</span>}{c.state && <State of={c.state} />}
    </li>
  );
  return (
    <dialog ref={box} className="palette" aria-label="Find anything" onCancel={(e) => { e.preventDefault(); onClose(); }} onMouseDown={(e) => e.target === box.current && onClose()}>
      <div className="typed">
        <Icon name="search" />
        <input
          autoFocus role="combobox" aria-expanded="true" aria-controls={list} aria-activedescendant={all.length ? `${list}-${chosen}` : undefined} aria-label="Find a member or a page"
          placeholder="Name, email, phone, card or old id" value={text} autoComplete="off" spellCheck={false}
          onChange={(e) => { setText(e.target.value); setAt(0); }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") { e.preventDefault(); setAt(Math.min(chosen + 1, all.length - 1)); }
            if (e.key === "ArrowUp") { e.preventDefault(); setAt(Math.max(chosen - 1, 0)); }
            if (e.key === "Enter") { e.preventDefault(); open(all[chosen]); }
          }}
        />
        <kbd>Esc</kbd>
      </div>
      <ul id={list} role="listbox" aria-label="Results">{all.map(option)}</ul>
      {!all.length && <p className="none" role="status">{people.isFetching ? "Looking..." : `Nothing matches "${text.trim()}".`}</p>}
      {found.length === 8 && <p className="none">There are more. Keep typing to narrow it down.</p>}
    </dialog>
  );
}
