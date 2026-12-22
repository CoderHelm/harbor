import { type ReactNode, useEffect, useId, useRef } from "react";
import { createPortal } from "react-dom";
import { Link } from "react-router";
import { IconButton } from "./button";

/** One thing looked at beside its list. The list stays whole and usable. On a small screen it takes the page. */
export function SidePanel({ title, about, to, foot, onClose, children }: { title: string; about?: ReactNode; /** The full page of the same thing. */ to?: string; foot?: ReactNode; onClose: () => void; children: ReactNode }) {
  const head = useRef<HTMLHeadingElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  const id = useId();
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    const root = document.getElementById("root");
    const small = window.matchMedia("(max-width: 820px)");
    const cover = () => { if (root) root.inert = small.matches; };
    cover();
    small.addEventListener("change", cover);
    const press = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented && !document.querySelector("dialog[open], [popover]:popover-open")) close.current(); };
    window.addEventListener("keydown", press);
    return () => { small.removeEventListener("change", cover); window.removeEventListener("keydown", press); if (root) root.inert = false; if (before?.isConnected) before.focus(); };
  }, []);
  // Going to the next row keeps the panel and says the new name.
  useEffect(() => { head.current?.focus(); }, [title]);
  return createPortal(
    <aside className="drawer" aria-labelledby={id}>
      <header><div><h2 id={id} ref={head} tabIndex={-1}>{title}</h2>{about && <p className="quiet">{about}</p>}</div><IconButton icon="close" label="Close" onClick={onClose} /></header>
      <div>{children}{to && <p className="full"><Link className="link" to={to}>Open full page</Link></p>}</div>
      {foot && <footer>{foot}</footer>}
    </aside>,
    document.body,
  );
}
