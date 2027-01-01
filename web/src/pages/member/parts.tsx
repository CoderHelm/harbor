import { createContext, type ReactNode, useContext, useId, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { Link } from "react-router";
import { Failure } from "../../api";
import { acrossFrom } from "../../beside";
import { Button, Failed, lettersOf } from "../../ui";
import { type Relative, usePicture } from "./data";

/** Whether these pages are the phone beside the staff's page. It stays a phone in a window of any width. */
export const Small = createContext(false);
/** Whether the window has so much room. The phone beside the staff's page never has it. */
const atLeast = (px: number) => {
  const room = window.matchMedia(`(min-width: ${px}px)`), hear = (f: () => void) => { room.addEventListener("change", f); return () => room.removeEventListener("change", f); };
  return () => { const has = useSyncExternalStore(hear, () => room.matches); return !useContext(Small) && has; };
};
/** A whole week fits side by side. */
export const useWide = atLeast(900);
/** A class fits beside the week. With less room it is a page of its own, and the week stays readable. */
export const useBeside = atLeast(1400);

const drawn = {
  home: "M4 10.500 12 4l8 6.500V20h-5.500v-5.500h-5V20H4z",
  classes: "M4 6h16v14H4zM4 10.500h16M8.500 3.500V7M15.500 3.500V7",
  code: "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h2v2h-2zM18 18h2v2h-2zM18 14h2M14 18v2",
  bookings: "M5 4h14v16l-7-4-7 4z",
  you: "M12 11.500a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM4.500 20.500c.8-3.700 3.700-5.500 7.500-5.500s6.700 1.800 7.500 5.500",
  mail: "M4 6h16v12H4zM4 7l8 6 8-6",
  tick: "M5 12.500l4.500 4.500L19 7.500",
  clock: "M12 20.500a8.500 8.500 0 1 0 0-17 8.500 8.500 0 0 0 0 17zM12 7.500V12l3 2",
  close: "M6 6l12 12M18 6 6 18",
  next: "M9 5l7 7-7 7",
  bill: "M6 3.500h12v17l-3-2-3 2-3-2-3 2zM9 8.500h6M9 12.500h6",
  card: "M3.500 6h17v12.500h-17zM3.500 10h17M7 15h4",
  paper: "M4 20l4-1L19 8l-3-3L5 16zM14 7l3 3",
  phone: "M6 3.500h3l1.500 4.500-2 1.500a11 11 0 0 0 5.500 5.500l1.500-2 4.500 1.500v3c0 1.500-1 2.500-2.500 2.500C10 20 4 14 4 6c0-1.500.5-2.500 2-2.500z",
  way: "M12 21s7-6.300 7-11.500a7 7 0 1 0-14 0C5 14.700 12 21 12 21zM12 12a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5z",
  family: "M8.500 11a3.200 3.200 0 1 0 0-6.400 3.200 3.200 0 0 0 0 6.400zM2.500 19c.5-3.200 2.800-5 6-5s5.500 1.800 6 5M16 10.500a2.500 2.500 0 1 0 0-5M17 14c2.500.3 4 2 4.500 4.500",
  pause: "M8.500 5.500v13M15.500 5.500v13",
  back: "M15 5l-7 7 7 7",
  down: "M6 9l6 6 6-6",
  sift: "M4 7h10M18 7h2M4 17h2M10 17h10M16 5v4M8 15v4",
} as const;
export type Drawing = keyof typeof drawn;
export const Drawn = ({ name, size = 24 }: { name: Drawing; size?: number }) => (
  <svg className="icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={drawn[name]} /></svg>
);

/** Where staff read a picture from while they choose it. A member has no library. */
export const Library = createContext<((id: string) => string) | undefined>(undefined);

/** The picture of a class or of the club. Without one it is a calm field in the color of the club, and never an empty frame. */
export function Photo({ id }: { id?: string | null }) {
  const own = useContext(Library), asked = usePicture(own ? undefined : id), src = id && (own ? own(id) : asked.data);
  return src ? <img className="m-photo" src={src} alt="" /> : <i className={id && !own && asked.isPending ? "m-photo m-coming" : "m-photo m-plain"} aria-hidden="true" />;
}

/** The round mark of the club, with its logo when it has one. */
export function Mark({ logo }: { logo?: string | null }) {
  const own = useContext(Library), asked = usePicture(own ? undefined : logo).data, src = logo && (own ? own(logo) : asked);
  return <span className="m-mark">{src ? <img src={src} alt="" /> : <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" aria-hidden="true"><path d="M3 9c3-3 6 3 9 0s6 3 9 0M3 15c3-3 6 3 9 0s6 3 9 0" /></svg>}</span>;
}

export const Face = ({ who }: { who: Pick<Relative, "name" | "color"> }) => <span className={`m-face ${who.color}`} aria-hidden="true">{lettersOf(who.name).slice(0, 1)}</span>;

/** One thing above the page: a class, a question, a way to pay. It comes from below on a phone and stands in the middle of a wide window. */
export function Sheet({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const box = useRef<HTMLDialogElement>(null), id = useId();
  useLayoutEffect(() => {
    const dialog = box.current!;
    dialog.showModal();
    dialog.querySelector("h2")?.focus();
    return () => dialog.close();
  }, []);
  return (
    <dialog
      ref={box} className="m-sheet" aria-labelledby={id}
      onCancel={(e) => { if (e.target !== box.current) return; e.preventDefault(); onClose(); }}
      onClose={(e) => { if (e.target === box.current && !box.current.open) onClose(); }}
      onMouseDown={(e) => { if (e.target === box.current && !acrossFrom(box.current, e.clientX)) onClose(); }}
    >
      <div className="m-sheet-in">
        <h2 id={id} tabIndex={-1}>{title}</h2>
        {children}
      </div>
      <button type="button" className="m-x" aria-label="Close" onClick={onClose}><Drawn name="close" /></button>
    </dialog>
  );
}

/** One line of a list. With `onOpen` or `to` the whole line opens it. */
export function Row({ title, text, end, to, onOpen, on }: { title: ReactNode; text?: ReactNode; /** The one fact or action at the right. */ end?: ReactNode; to?: string; onOpen?: () => void; /** What it opens is shown beside the list. */ on?: boolean }) {
  const inner = <><span className="m-what m-all"><b>{title}</b>{text && <small>{text}</small>}</span>{end && <><Aloud /><span className="m-end">{end}</span></>}{(onOpen || to) && <Drawn name="next" size={18} />}</>;
  return <li>{to ? <Link className="m-row" to={to}>{inner}</Link> : onOpen ? <button type="button" className="m-row" aria-current={on || undefined} onClick={onOpen}>{inner}</button> : <div className="m-row">{inner}</div>}</li>;
}

export const Fact = ({ name, children }: { name: string; children: ReactNode }) => <div><dt>{name}</dt><dd>{children}</dd></div>;

/** A part of a page with its own heading. While it loads it holds its place, so nothing jumps. */
export function Part({ title, end, rows = 2, asked, children }: { title: string; end?: ReactNode; rows?: number; asked?: Asked; children: ReactNode }) {
  return (
    <section className="m-part">
      <header><h2>{title}</h2>{end}</header>
      {asked?.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : asked?.isPending ? <Waits rows={rows} /> : children}
    </section>
  );
}

type Asked = { isPending: boolean; error: unknown; refetch: () => unknown };
/** Of several answers a part needs, the one that went wrong, or one still on its way. */
export const both = (...asked: [Asked, ...Asked[]]) => asked.find((a) => a.error) ?? asked.find((a) => a.isPending) ?? asked[0];

/** Keeps the place of what is on its way. It does not move. */
export const Waits = ({ rows = 3, tall }: { rows?: number; tall?: boolean }) => (
  <div className={tall ? "m-waits m-tall" : "m-waits"} role="status"><span className="hidden">Loading</span>{Array.from({ length: rows }, (_, n) => <i key={n} />)}</div>
);

/** A button at the end of a line that does its work at once. What went wrong stands below it. */
export function Goes({ busy, error, go, label, main, children }: { busy: boolean; error: unknown; go: () => void; label?: string; main?: boolean; children: ReactNode }) {
  return (
    <span className="m-goes">
      {main ? <Button kind="main" aria-label={label} busy={busy} onClick={go}>{children}</Button> : <button type="button" className="m-word" aria-label={label} aria-disabled={busy || undefined} onClick={busy ? undefined : go}>{busy && <span className="spinner" aria-hidden="true" />}{children}</button>}
      {Boolean(error) && <small className="problem" role="alert">{error instanceof Failure ? error.message : "Something went wrong. Try again."}</small>}
    </span>
  );
}

/** Said and not seen: the words and commas that a line needs when it is read aloud. What is seen stays a part of its name. */
export const Aloud = ({ children = ", " }: { children?: ReactNode }) => <span className="hidden">{children}</span>;

export const Nothing = ({ children }: { children: ReactNode }) => <p className="m-nothing">{children}</p>;

/** The way back from a page that is found under another one. */
export const Back = ({ to = "/my/account", children = "You" }: { to?: string; children?: ReactNode }) => <p><Link className="m-up" to={to}><Drawn name="back" size={18} />{children}</Link></p>;
