import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Link } from "react-router";
import { IconButton } from "./button";
import { Icon } from "./icon";

/**
 * One thing beside its list. The page gets narrower and stays in use, and on a phone the panel covers it.
 * With `follows` the focus stays in the list, so that arrows walk on and the panel shows each row.
 */
export function Panel({ title, about, to, foot, tools, follows, onClose, children }: { title: string; about?: ReactNode; /** The full page of the same thing. */ to?: string; foot?: ReactNode; /** Small buttons beside the cross. */ tools?: ReactNode; follows?: boolean; onClose: () => void; children: ReactNode }) {
  const [place, setPlace] = useState<HTMLElement | null>(null);
  const head = useRef<HTMLHeadingElement>(null);
  const close = useRef(onClose), stays = useRef(follows);
  close.current = onClose; stays.current = follows;
  const id = useId();
  useEffect(() => setPlace(document.getElementById("beside") ?? document.body), []);
  useEffect(() => {
    if (!place) return;
    const before = document.activeElement as HTMLElement | null, small = window.matchMedia("(max-width: 820px)");
    const press = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented && !document.querySelector("dialog[open], [popover]:popover-open")) { e.preventDefault(); close.current(); } };
    // On a phone it covers the page, so what lies below cannot be reached.
    const main = document.getElementById("main"), cover = () => { if (main) main.inert = small.matches; };
    if (!stays.current || small.matches) head.current?.focus({ preventScroll: true });
    cover();
    small.addEventListener("change", cover);
    window.addEventListener("keydown", press);
    return () => { small.removeEventListener("change", cover); window.removeEventListener("keydown", press); if (main) main.inert = false; if (before?.isConnected && (document.activeElement === document.body || place.contains(document.activeElement))) before.focus({ preventScroll: true }); };
  }, [place]);
  if (!place) return null;
  return createPortal(
    <aside className="panel" aria-labelledby={id}>
      <header><div><h2 id={id} ref={head} tabIndex={-1}>{title}</h2>{about && <p>{about}</p>}</div><div>{tools}{to && <Link className="icon-button" to={to} title="Open the full page" aria-label="Open the full page"><Icon name="open" /></Link>}<IconButton icon="close" label="Close" onClick={onClose} /></div></header>
      <div className="panel-body">{children}</div>
      {foot && <footer>{foot}</footer>}
    </aside>,
    place,
  );
}
