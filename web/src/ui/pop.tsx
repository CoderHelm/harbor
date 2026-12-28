import { Fragment, type HTMLAttributes, type KeyboardEvent, type ReactNode, type RefObject, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { Icon } from "./icon";

/** Something small that opens at a button: a menu, a calendar, a list to choose from. It lies on top of everything, dialogs too. */
export function Pop({ at, end, onClose, children, className = "", ...rest }: HTMLAttributes<HTMLDivElement> & { at: RefObject<HTMLElement | null>; end?: boolean; onClose: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useLayoutEffect(() => {
    const pop = box.current!;
    pop.showPopover();
    let over: boolean | undefined;
    const place = () => {
      const a = at.current?.getBoundingClientRect(), p = pop.getBoundingClientRect();
      if (!a) return;
      const below = window.innerHeight - a.bottom - 12, above = a.top - 12;
      // A list grows and shrinks while one types, so it keeps the side it opened on.
      over ??= (pop.classList.contains("finder") ? 400 : p.height) > below && above > below;
      pop.style.setProperty("--room", `${Math.max(120, over ? above : below)}px`);
      pop.classList.toggle("above", over);
      pop.style.top = `${over ? a.top - 4 - p.height : a.bottom + 4}px`;
      pop.style.left = `${Math.max(8, Math.min(end ? a.right - p.width : a.left, window.innerWidth - p.width - 8))}px`;
    };
    place();
    const watch = new ResizeObserver(place);
    watch.observe(pop);
    const outside = (e: PointerEvent) => { const t = e.target as Node; if (!pop.contains(t) && !at.current?.contains(t)) close.current(); };
    window.addEventListener("scroll", place, true);
    window.addEventListener("resize", place);
    document.addEventListener("pointerdown", outside);
    return () => { watch.disconnect(); window.removeEventListener("scroll", place, true); window.removeEventListener("resize", place); document.removeEventListener("pointerdown", outside); };
  }, [at, end]);
  return <div {...rest} ref={box} popover="manual" className={`pop ${className}`}>{children}</div>;
}

export type Action = { name: string; do?: () => void; to?: string; /** Starts a new group. */ line?: boolean; /** The same, with a name over it. */ group?: string; /** For a menu that chooses one of several. */ on?: boolean; /** A second line. */ note?: string };

/** A button with a menu. Arrows move, typing jumps, Escape goes back to the button. `look` is the class of the button, and `label` its name when `words` are not enough. */
export function Menu({ label, words, look = "button plain", items, end = true, foot, tab }: { /** A line under the choices. */ foot?: string; /** -1 where the arrows of a table lead to the same another way. */ tab?: number; label?: string; words: ReactNode; look?: string; items: Action[]; end?: boolean }) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLSpanElement>(null);
  const typed = useRef({ text: "", at: 0 });
  const id = useId();
  const button = () => wrap.current?.querySelector("button");
  const all = () => [...(document.getElementById(id)?.querySelectorAll<HTMLElement>("[role^=menuitem]") ?? [])];
  // The button is in sight. In a column that stays in place the browser would still scroll to where it belongs.
  const close = () => { setOpen(false); button()?.focus({ preventScroll: true }); };
  useEffect(() => { if (open) (all().find((i) => i.ariaChecked === "true") ?? all()[0])?.focus(); }, [open]);
  const press = (e: KeyboardEvent) => {
    const list = all(), n = list.indexOf(document.activeElement as HTMLElement);
    const to = { ArrowDown: (n + 1) % list.length, ArrowUp: (n - 1 + list.length) % list.length, Home: 0, End: list.length - 1 }[e.key];
    if (to !== undefined) { e.preventDefault(); list[to]?.focus(); }
    else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); }
    else if (e.key === "Tab") setOpen(false);
    else if (e.key.length === 1 && e.key !== " " && !e.metaKey && !e.ctrlKey) {
      const t = typed.current;
      t.text = e.timeStamp - t.at < 600 ? t.text + e.key.toLowerCase() : e.key.toLowerCase();
      t.at = e.timeStamp;
      list.find((i) => i.textContent?.toLowerCase().startsWith(t.text))?.focus();
    }
  };
  return (
    <span className="menu-of" ref={wrap}>
      <button
        type="button" className={look} tabIndex={tab} aria-haspopup="menu" aria-expanded={open} aria-controls={open ? id : undefined}
        onClick={() => setOpen(!open)} onKeyDown={(e) => { if (e.key === "ArrowDown" && !open) { e.preventDefault(); setOpen(true); } }}
      >
        {label ? <><span aria-hidden="true">{words}</span><span className="hidden">{label}</span></> : words}
      </button>
      {open && (
        <Pop at={wrap} end={end} id={id} role="menu" aria-label={label ?? (typeof words === "string" ? words : undefined)} aria-describedby={foot && `${id}-foot`} className="menu" onClose={() => setOpen(false)} onKeyDown={press}>
          {items.map((i) => {
            const said = { role: i.on === undefined ? "menuitem" : "menuitemradio", "aria-checked": i.on, tabIndex: -1 };
            const inside = <>{i.note ? <span>{i.name}<small>{i.note}</small></span> : i.name}{i.on && <Icon name="check" size={16} />}</>;
            return (
              <Fragment key={i.name}>
                {i.group ? <p role="presentation">{i.group}</p> : i.line && <hr />}
                {i.to ? <Link {...said} to={i.to} onClick={() => setOpen(false)}>{inside}</Link> : <button type="button" {...said} onClick={() => { close(); i.do?.(); }}>{inside}</button>}
              </Fragment>
            );
          })}
          {foot && <p role="presentation" id={`${id}-foot`} className="foot">{foot}</p>}
        </Pop>
      )}
    </span>
  );
}

/** Which of a list is in hand, and the keys that move it. Focus stays in the field. */
export function useOptions(length: number, choose: (n: number) => void) {
  const [at, setAt] = useState(0);
  const hand = Math.max(0, Math.min(at, length - 1));
  const press = (e: KeyboardEvent) => {
    const to = { ArrowDown: Math.min(hand + 1, length - 1), ArrowUp: Math.max(hand - 1, 0) }[e.key];
    if (to !== undefined) { e.preventDefault(); setAt(to); }
    else if (e.key === "Enter" && length) { e.preventDefault(); choose(hand); }
  };
  return { hand, setAt, press };
}

export type Option = { value: string; name: string; note?: string };

/** A list to choose one thing from, with a field to type in when it is long. */
export function Options({ at, end, label, options, find, value, onChoose, onClose }: { at: RefObject<HTMLElement | null>; end?: boolean; label: string; options: Option[]; /** The field is there also when the list is short, since it grows. */ find?: boolean; value?: string; onChoose: (value: string) => void; onClose: () => void }) {
  const [text, setText] = useState("");
  const long = find || options.length > 8;
  const shown = options.filter((o) => o.name.toLowerCase().includes(text.trim().toLowerCase()));
  const o = useOptions(shown.length, (n) => { onClose(); onChoose(shown[n]!.value); });
  const id = useId();
  const box = useRef<HTMLElement>(null);
  const start = useRef(options.findIndex((x) => x.value === value));
  const { setAt } = o;
  useEffect(() => { box.current?.focus(); setAt(Math.max(0, start.current)); }, [setAt]);
  useEffect(() => { document.getElementById(`${id}-${o.hand}`)?.scrollIntoView({ block: "nearest" }); }, [id, o.hand]);
  const press = (e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); } else if (e.key === "Tab") onClose(); else o.press(e); };
  const hand = shown.length ? `${id}-${o.hand}` : undefined;
  return (
    <Pop at={at} end={end} onClose={onClose} className="options" onKeyDown={press}>
      {long && <input ref={(e) => { box.current = e; }} role="combobox" aria-expanded="true" aria-controls={id} aria-activedescendant={hand} aria-label={label} placeholder="Type to find" value={text} autoComplete="off" spellCheck={false} onChange={(e) => { setText(e.target.value); o.setAt(0); }} />}
      <ul id={id} ref={long ? undefined : (e) => { box.current = e; }} role="listbox" aria-label={label} tabIndex={long ? undefined : 0} aria-activedescendant={long ? undefined : hand}>
        {shown.map((x, n) => <li key={x.value} id={`${id}-${n}`} role="option" aria-selected={n === o.hand} onMouseMove={() => o.setAt(n)} onClick={() => { onClose(); onChoose(x.value); }}><span className="name">{x.name}</span>{x.note && <span className="note">{x.note}</span>}{x.value === value && <Icon name="check" size={16} />}</li>)}
      </ul>
      {!shown.length && <p className="none" role="status">Nothing matches "{text.trim()}".</p>}
    </Pop>
  );
}
