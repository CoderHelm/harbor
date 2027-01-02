import { createContext, type ReactNode, type RefObject, useContext, useEffect, useRef, useState } from "react";
import { Link, NavLink, useLocation, useNavigate } from "react-router";
import { Failure } from "../api";
import { clock, count } from "../format";
import { Button } from "./button";
import { Icon } from "./icon";
import { Menu, Options } from "./pop";
import { parted } from "./words";

/** What every page of an area says, such as who charges at a club. It stands under the title. */
export const UnderTitle = createContext<ReactNode>(undefined);

/** The head of a page: its name, one plain fact, and at most one black button. `initials` is for the page of a person. */
export function Page({ title, beside, views, about, standing, actions, initials, fill, children }: { title: string; /** Beside the title, such as the arrows to another week. */ beside?: ReactNode; /** The views of a list, in one line with the title. */ views?: ReactNode; about?: ReactNode; /** What is true of a person, with a dot between. What is empty is left out. */ standing?: ReactNode[]; actions?: ReactNode; initials?: string; /** Takes the whole height under the bar, and what is in it scrolls by itself. */ fill?: boolean; children: ReactNode }) {
  useEffect(() => { document.title = `${title} · Harbor`; }, [title]);
  const says = useContext(UnderTitle);
  const head = (
    <>
      <header className={initials ? "top person" : "top"}>
        {initials && <span className="initials" aria-hidden="true">{lettersOf(initials)}</span>}
        <div>{beside ? <div className="title-row"><h1 tabIndex={-1}>{title}</h1>{beside}</div> : <h1 tabIndex={-1}>{title}</h1>}{about && <p>{parted(about)}</p>}{standing && <div className="standing">{standing.filter(Boolean).map((s, n) => <span key={n}>{s}</span>)}</div>}</div>
        {views}
        {actions && <div className="actions">{actions}</div>}
      </header>
      {says}
    </>
  );
  return fill ? <div className="whole">{head}<div className="whole-in">{children}</div></div> : <>{head}{children}</>;
}

/** Ana Reyes is AR. */
export function lettersOf(name: string) {
  const words = name.split(/\s+/).filter(Boolean);
  return [words[0], words.length > 1 ? words.at(-1) : ""].map((w) => (w ? [...w][0] : "")).join("").toUpperCase();
}

/** A line of links that scrolls when it is too long, as on a phone. The open one is in sight, and an edge that hides more fades out. */
export function useLine(line: RefObject<HTMLElement | null>) {
  const { pathname } = useLocation();
  useEffect(() => {
    const el = line.current;
    if (!el) return;
    const edges = () => {
      el.toggleAttribute("data-before", el.scrollLeft > 1);
      el.toggleAttribute("data-after", el.scrollLeft + el.clientWidth < el.scrollWidth - 1);
    };
    const show = () => {
      const tab = el.querySelector("[aria-current], .here")?.getBoundingClientRect(), box = el.getBoundingClientRect(), room = 32;
      if (tab && el.scrollWidth > el.clientWidth) el.scrollLeft += Math.max(0, tab.right + room - box.right) || Math.min(0, tab.left - room - box.left);
      edges();
    };
    const sized = new ResizeObserver(show);
    sized.observe(el);
    el.addEventListener("scroll", edges, { passive: true });
    return () => { sized.disconnect(); el.removeEventListener("scroll", edges); };
  }, [line, pathname]);
}

export type ListView = { key: string; name: string; to: string; on: boolean; /** How many wait, only where that is work. */ waits?: number; /** Found behind the button, not in the line. */ later?: boolean; note?: string };
const MOST = 4;

/** The views of a long list, in one line with the title. More than four are not read, so the others are behind a button, where one types part of the name. */
export function ViewLine({ views, most = MOST }: { views: ListView[]; /** How many stand in the line. */ most?: number }) {
  const line = useRef<HTMLElement>(null), button = useRef<HTMLButtonElement>(null), go = useNavigate(), [open, setOpen] = useState(false);
  useLine(line);
  const tabs = views.filter((v) => !v.later).slice(0, most), others = views.filter((v) => !tabs.includes(v)), here = others.find((v) => v.on);
  return (
    <nav className="view-line" aria-label="Views" ref={line}>
      {tabs.map((v) => <Link key={v.key} to={v.to} aria-current={v.on ? "page" : undefined}>{v.name}{v.waits ? <span className="waits"><span aria-hidden="true">{count(v.waits)}</span><span className="hidden">, {count(v.waits)} waiting</span></span> : null}</Link>)}
      {others.length > 0 && <button type="button" ref={button} aria-haspopup="listbox" aria-expanded={open} aria-current={here ? "page" : undefined} onClick={() => setOpen(!open)}>{here ? <><span className="hidden">Views, now </span>{here.name}</> : "Views"}<Icon name="down" size={14} /></button>}
      {open && <Options at={button} label="Find a view" find options={others.map((v) => ({ value: v.key, name: v.name, note: v.note }))} value={here?.key} onChoose={(k) => { button.current?.focus(); void go(others.find((v) => v.key === k)!.to); }} onClose={() => setOpen(false)} />}
    </nav>
  );
}

/** Views of a list and tabs of a page. Each has its own address, so back works and a link opens the same one. What is more than four stands behind one button. */
export function Views({ label, items }: { label: string; items: { to: string; name: string; /** Only for work that waits for somebody, with the words for it: 3 to approve. */ waits?: { count: number; words: string }; on?: boolean; end?: boolean }[] }) {
  const bar = useRef<HTMLElement>(null), { pathname } = useLocation();
  useLine(bar);
  const more = items.slice(MOST).map((t) => ({ name: t.name, to: t.to, on: t.on ?? (pathname === t.to || (!t.end && pathname.startsWith(`${t.to}/`))) })), here = more.find((t) => t.on);
  return (
    <nav
      className="views" aria-label={label} ref={bar}
      onKeyDown={(e) => {
        const all = [...bar.current!.querySelectorAll("a")], n = all.indexOf(document.activeElement as HTMLAnchorElement);
        const to = { ArrowRight: n + 1, ArrowLeft: n - 1, Home: 0, End: all.length - 1 }[e.key];
        if (to !== undefined) { e.preventDefault(); all[(to + all.length) % all.length]?.focus(); }
      }}
    >
      {items.slice(0, MOST).map((t) => {
        const inside = <>{t.name}{t.waits && t.waits.count > 0 && <span className="waits"><span aria-hidden="true">{t.waits.count}</span><span className="hidden">, {t.waits.count} {t.waits.words}</span></span>}</>;
        return t.on === undefined ? <NavLink key={t.to} to={t.to} end={t.end} replace>{inside}</NavLink> : <Link key={t.to} to={t.to} replace aria-current={t.on ? "page" : undefined}>{inside}</Link>;
      })}
      {more.length > 0 && <Menu look={here ? "tab here" : "tab"} end={false} label={here ? `More, now ${here.name}` : "More"} words={<>{here?.name ?? "More"}<Icon name="down" size={14} /></>} items={more} />}
    </nav>
  );
}

/** A heading with a black line under it, and what belongs to it. `aside` is its links, at the right. */
export const Section = ({ title, aside, acts, children }: { title: string; aside?: ReactNode; /** Its buttons, where changing it is daily work. */ acts?: ReactNode; children: ReactNode }) => <section className="section"><header><h2>{title}</h2>{aside && <div className="links">{aside}</div>}{acts && <div className="acts">{acts}</div>}</header>{children}</section>;

/** The page of one thing: its sections, and a narrow column of short facts beside them, each an Aside. */
export const Columns = ({ aside, children }: { aside: ReactNode; children: ReactNode }) => <div className="columns"><div>{children}</div><aside aria-label="Details">{aside}</aside></div>;
export const Aside = ({ title, action, children }: { title: string; /** Changes what stands in it. */ action?: ReactNode; children: ReactNode }) => <div className="aside">{action ? <header><h3>{title}</h3>{action}</header> : <h3>{title}</h3>}{children}</div>;

/** Label and value rows. An empty value leaves its row out. */
export const Facts = ({ rows, wide }: { rows: [name: string, value: ReactNode][]; /** Two beside each other where there is room. */ wide?: boolean }) => <dl className={wide ? "facts paired" : "facts"}>{rows.filter(([, v]) => v !== null && v !== undefined && v !== false && v !== "").map(([name, value]) => <div key={name}><dt>{name}</dt><dd>{parted(value)}</dd></div>)}</dl>;

/** The only box on a page, for the one thing that needs doing now. */
export const Now = ({ title, problem, action, label, children }: { title: ReactNode; problem?: boolean; action?: ReactNode; label?: string; children?: ReactNode }) =>
  <section className="now" aria-label={label}><div><h2 className={problem ? "problem" : undefined}>{title}</h2>{children}</div>{action && <div className="actions">{action}</div>}</section>;

/** What a sum is made of. The last line is the sum. */
export const Sum = ({ lines, total }: { lines: [name: ReactNode, amount: ReactNode][]; total: [name: ReactNode, amount: ReactNode] }) =>
  <dl className="sum">{[...lines, total].map(([name, amount], n) => <div key={n}><dt>{name}</dt><dd>{amount}</dd></div>)}</dl>;

/** Stays at the foot of the page while something is about to be saved or done. */
export const Finish = ({ children, actions }: { children: ReactNode; actions: ReactNode }) => <div className="finish"><p role="status">{children}</p><div className="actions">{actions}</div></div>;

/** Nothing here yet, or nothing that fits a search: what it is, and the way on. */
export const Empty = ({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) => <div className="empty"><h2>{title}</h2>{children && <p>{children}</p>}{action}</div>;

/** What went wrong and what to do now, where it happened. A page somebody may not see is no error, and is not tried again. */
export function Failed({ error, again }: { error: unknown; again?: () => void }) {
  const refused = error instanceof Failure && error.status === 403;
  // Nobody knows yet is not a failure, and doing it again may do it twice.
  const calm = refused || (error instanceof Failure && ["still_checking", "done_there"].includes(error.kind ?? ""));
  const said = error instanceof Failure ? error.message : "Something went wrong. Try again.";
  return (
    <div className="failed" role="alert">
      <p className={calm && (again || !refused) ? undefined : "problem"}>{again && !calm ? said.replace(/ Try again\.$/, "") : said}</p>
      {again && !calm && <Button small onClick={again}>Try again</Button>}
    </div>
  );
}

/** Holds the place of what is coming, so nothing jumps. Shows only when it takes a moment. */
export function Loading({ rows = 6, label = "Loading", low }: { rows?: number; label?: string; /** For rows of one line. */ low?: boolean }) {
  const [long, setLong] = useState(false);
  useEffect(() => { const t = setTimeout(() => setLong(true), 10_000); return () => clearTimeout(t); }, []);
  return (
    <div className={low ? "loading low" : "loading"} role="status" aria-label={label}>
      {long && <p>This takes longer than usual.</p>}
      {Array.from({ length: rows }, (_, n) => <span key={n} />)}
    </div>
  );
}

export function Offline() {
  const [since, setSince] = useState<string | undefined>(() => (navigator.onLine ? undefined : new Date().toISOString()));
  useEffect(() => {
    const off = () => setSince(new Date().toISOString()), on = () => setSince(undefined);
    window.addEventListener("offline", off);
    window.addEventListener("online", on);
    return () => { window.removeEventListener("offline", off); window.removeEventListener("online", on); };
  }, []);
  return <div role="status">{since && <p className="offline">No connection. Last updated at {clock(since)} or earlier.</p>}</div>;
}
