import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useDeferredValue, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask } from "./api";
import { areasFor } from "./areas";
import { acrossFrom } from "./beside";
import { may, useSession } from "./session";
import { Button, stateWord, useOptions } from "./ui";

type Choice = { key: string; to: string; name: string; note?: string | null; state?: string | null };

/** Finds a member or a page from anywhere. */
export function Palette({ onClose }: { onClose: () => void }) {
  const box = useRef<HTMLDialogElement>(null);
  const [text, setText] = useState("");
  const search = useDeferredValue(text.trim());
  const go = useNavigate();
  const list = useId(), field = useId();
  const session = useSession().data, members = may(session, ["people.read"]);
  const people = useQuery({
    queryKey: ["people", "find", search],
    queryFn: () => ask(api.GET("/v1/people", { params: { query: { search, limit: 8 } } })),
    enabled: search.length > 1 && members,
    placeholderData: keepPreviousData,
  });
  // Before the page is taken away, so focus goes back to where it was.
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  const pages: Choice[] = areasFor(session).flatMap((a) => a.pages).filter((p) => `${p.area} ${p.name} ${p.also ?? ""}`.toLowerCase().includes(text.trim().toLowerCase())).map((p) => ({ key: p.to, to: p.to, name: p.name, note: p.area === p.name ? undefined : p.area }));
  const failed = search.length > 1 && members && people.isError;
  const found: Choice[] = search.length > 1 && !failed ? (people.data?.people ?? []).map((p) => ({ key: p.id, to: `/members/${p.id}`, name: `${p.first_name} ${p.last_name}`, note: p.email ?? p.home_club, state: p.membership_state })) : [];
  const all = [...found, ...pages];
  const open = (c?: Choice) => { if (c) { onClose(); go(c.to); } };
  const { hand: chosen, setAt, press } = useOptions(all.length, (n) => open(all[n]));
  useEffect(() => { document.getElementById(`${list}-${chosen}`)?.scrollIntoView({ block: "nearest" }); }, [chosen, list]);
  const option = (c: Choice, n: number) => (
    <li key={c.key} id={`${list}-${n}`} role="option" aria-selected={n === chosen} onMouseMove={() => setAt(n)} onClick={() => open(c)}>
      <span className="name">{c.name}</span>{c.note && <span className="note">{c.note}</span>}{c.state && <span>{stateWord(c.state)}</span>}
    </li>
  );
  return (
    <dialog ref={box} className="palette" aria-label="Search" onCancel={(e) => { e.preventDefault(); onClose(); }} onMouseDown={(e) => e.target === box.current && !acrossFrom(box.current, e.clientX) && onClose()}>
      <input
        id={field} autoFocus role="combobox" aria-expanded="true" aria-controls={list} aria-activedescendant={all.length ? `${list}-${chosen}` : undefined} aria-label={members ? "Find a member or a page" : "Find a page"}
        placeholder={members ? "Name, email, phone or card number" : "Name of a page"} value={text} autoComplete="off" spellCheck={false}
        onChange={(e) => { setText(e.target.value); setAt(0); }} onKeyDown={press}
      />
      <ul id={list} role="listbox" aria-label="Results">{all.map(option)}</ul>
      {failed && <div className="none not-found" role="alert"><p><b className="problem">Members could not be searched.</b> The person you want may still be in Harbor.</p><Button small onClick={() => { void people.refetch(); document.getElementById(field)?.focus(); }}>Try again</Button></div>}
      {!all.length && !failed && <p className="none" role="status">{people.isFetching ? "Looking..." : `Nothing matches "${text.trim()}".`}</p>}
      {found.length === 8 && <p className="none">More results. Keep typing.</p>}
    </dialog>
  );
}
