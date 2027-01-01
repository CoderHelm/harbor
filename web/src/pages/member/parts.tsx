import { createContext, type ReactNode, useContext, useId, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { Link } from "react-router";
import { Failure } from "../../api";
import { acrossFrom } from "../../beside";
import { Button, Failed, lettersOf } from "../../ui";
import { type Relative, usePicture } from "./data";

/** Whether these pages are the phone beside the staff's page. It stays a phone in a window of any width. */
export const Small = createContext(false);
const room = window.matchMedia("(min-width: 900px)");
const hear = (f: () => void) => { room.addEventListener("change", f); return () => room.removeEventListener("change", f); };
/** Whether a whole week fits side by side. */
export const useWide = () => { const wide = useSyncExternalStore(hear, () => room.matches); return !useContext(Small) && wide; };

const drawn = {
  home: "M4 10.500 12 4l8 6.500V20h-5.500v-5.500h-5V20H4z",
  classes: "M4 6h16v14H4zM4 10.500h16M8.500 3.500V7M15.500 3.500V7",
  code: "M4 8V4h4M16 4h4v4M20 16v4h-4M8 20H4v-4M8.500 8.500h3v3h-3zM14 8.500h1.500v1.500M8.500 14v1.500M13.500 13.500h2v2h-2z",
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
} as const;
export type Drawing = keyof typeof drawn;
export const Drawn = ({ name, size = 24 }: { name: Drawing; size?: number }) => (
  <svg className="icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={drawn[name]} /></svg>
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
export function Sheet({ title, photo, onClose, children }: { title: string; /** The picture that stands on top. */ photo?: string | null; onClose: () => void; children: ReactNode }) {
  const box = useRef<HTMLDialogElement>(null), id = useId();
  useLayoutEffect(() => {
    const dialog = box.current!;
    dialog.showModal();
    dialog.querySelector("h2")?.focus();
    return () => dialog.close();
  }, []);
  return (
    <dialog
      ref={box} className={photo === undefined ? "m-sheet" : "m-sheet m-with-photo"} aria-labelledby={id}
      onCancel={(e) => { if (e.target !== box.current) return; e.preventDefault(); onClose(); }}
      onClose={(e) => { if (e.target === box.current && !box.current.open) onClose(); }}
      onMouseDown={(e) => { if (e.target === box.current && !acrossFrom(box.current, e.clientX)) onClose(); }}
    >
      <div className="m-sheet-in">
        {photo !== undefined && <Photo id={photo} />}
        <h2 id={id} tabIndex={-1}>{title}</h2>
        {children}
      </div>
      <button type="button" className="m-x" aria-label="Close" onClick={onClose}><Drawn name="close" /></button>
    </dialog>
  );
}

/** One line of a list. With `onOpen` or `to` the whole line opens it. */
export function Row({ icon, lead, title, text, end, to, onOpen }: { icon?: Drawing; lead?: ReactNode; title: ReactNode; text?: ReactNode; end?: ReactNode; to?: string; onOpen?: () => void }) {
  const opens = Boolean(onOpen || to);
  const inner = <>{icon && <Drawn name={icon} />}{lead}<span className="m-what"><b>{title}</b>{text && <small>{text}</small>}</span>{end}{opens && <Drawn name="next" size={20} />}</>;
  return <li>{to ? <Link className="m-row" to={to}>{inner}</Link> : onOpen ? <button type="button" className="m-row" onClick={onOpen}>{inner}</button> : <div className="m-row">{inner}</div>}</li>;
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
      <Button kind={main ? "main" : undefined} small aria-label={label} busy={busy} onClick={go}>{children}</Button>
      {Boolean(error) && <small className="problem" role="alert">{error instanceof Failure ? error.message : "Something went wrong. Try again."}</small>}
    </span>
  );
}

/** Said and not seen: the words and commas that a line needs when it is read aloud. What is seen stays a part of its name. */
export const Aloud = ({ children = ", " }: { children?: ReactNode }) => <span className="hidden">{children}</span>;

export const Nothing = ({ children }: { children: ReactNode }) => <p className="m-nothing">{children}</p>;

/** The way back from a page that is found under another one. */
export const Back = ({ to = "/my/account", children = "You" }: { to?: string; children?: ReactNode }) => <p className="m-back"><Link to={to}><Drawn name="next" size={20} />{children}</Link></p>;
