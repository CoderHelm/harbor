import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Link, useLocation } from "react-router";
import api, { ask, read } from "./api";
import { areasFor, parts, type Place, placeOf } from "./areas";
import { frontDoor, HOSTED } from "./hosting";
import { among, type Found } from "./lists";
import { Palette } from "./palette";
import { signOut } from "./pages/sign-in";
import { useScope } from "./scope";
import { may, type Session } from "./session";
import { applyTheme, type Theme, theme } from "./theme";
import { type Action, command, Icon, type IconName, Keys, lettersOf, Menu, PickerButton, Pop, Toasts } from "./ui";
import { count, many } from "./format";
import "./frame.css";

const FOLD = "harbor-menu-folded";
const icons: Record<string, IconName> = { Overview: "overview", "Front desk": "desk", Calendar: "calendar", Members: "people", Billing: "billing", Products: "plans", Reports: "reports", Settings: "settings" };
type Area = ReturnType<typeof areasFor>[number];

/** The frame of every page: the menu at the left, one thin bar on top, and room at the right for a panel. */
export function Frame({ session, above, alone, children }: { session: Session; above?: ReactNode; alone?: boolean; children: ReactNode }) {
  const { pathname } = useLocation();
  const [finding, setFinding] = useState(false);
  const [folded, setFolded] = useState(() => localStorage.getItem(FOLD) !== null);
  const [open, setOpen] = useState(false);
  const top = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const areas = areasFor(session), here = placeOf(pathname);
  useEffect(() => setOpen(false), [pathname]);
  // What lies above the frame is measured, since everything that stays in sight counts from below it.
  useLayoutEffect(() => {
    const el = top.current;
    if (!el) return;
    const measure = () => document.documentElement.style.setProperty("--above", `${el.offsetHeight}px`);
    const sized = new ResizeObserver(measure);
    sized.observe(el);
    measure();
    return () => { sized.disconnect(); document.documentElement.style.removeProperty("--above"); };
  }, []);
  useEffect(() => {
    const press = (e: KeyboardEvent) => { if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); setFinding((f) => !f); } };
    window.addEventListener("keydown", press);
    return () => window.removeEventListener("keydown", press);
  }, []);
  const fold = () => { if (folded) localStorage.removeItem(FOLD); else localStorage.setItem(FOLD, "yes"); setFolded(!folded); };
  const settings = here?.area === "Settings" && areas.find((a) => a.name === "Settings");
  return (
    <>
      <a className="skip" href="#main">Skip to content</a>
      <div className="over" ref={top}>{above}</div>
      {alone ? children : (
        <div className={folded ? "frame folded" : "frame"} data-open={open || undefined}>
          <header className="topbar">
            <button type="button" ref={button} className="icon-button only-small" aria-expanded={open} aria-controls="menu" aria-label={open ? "Close the menu" : "Menu"} onClick={() => setOpen(!open)}><Icon name={open ? "close" : "menu"} /></button>
            <ScopeSwitch />
            <button type="button" className="find" onClick={() => setFinding(true)}><Icon name="search" size={16} /><span>Search members, invoices, products</span><kbd aria-hidden="true">{command} K</kbd></button>
            <div className="tools">
              <Approvals session={session} />
              <Jobs />
              <Account session={session} />
            </div>
          </header>
          <nav id="menu" className="side" aria-label="Menu" onKeyDown={(e) => { if (e.key === "Escape" && open) { setOpen(false); button.current?.focus(); } }}>
            {settings ? <SettingsMenu area={settings} here={here} back={areas[0]?.pages[0]?.to ?? "/"} folded={folded} /> : <AreaMenu areas={areas} here={here} folded={folded} />}
            <footer>
              {!settings && areas.some((a) => a.name === "Settings") && <Link className="area" to="/settings" title="Settings"><Icon name="settings" /><span>Settings</span></Link>}
              <button type="button" className="area fold" aria-pressed={folded} aria-label={folded ? "Unfold the menu" : "Fold the menu"} title={folded ? "Unfold the menu" : undefined} onClick={fold}><Icon name="fold" /><span>Fold the menu</span></button>
            </footer>
          </nav>
          {children}
          <div id="beside" />
        </div>
      )}
      <Toasts />
      <Keys />
      {finding && <Palette onClose={() => setFinding(false)} />}
    </>
  );
}

const item = (p: Place, here?: Place) => <li key={p.to}><Link to={p.to} aria-current={p === here ? "page" : undefined}>{p.name}</Link></li>;

/** The areas with the pages of the open one. When there are few, all of them stand open. */
function AreaMenu({ areas, here, folded }: { areas: Area[]; here?: Place; folded: boolean }) {
  const daily = areas.filter((a) => a.name !== "Settings");
  const all = daily.reduce((n, a) => n + a.pages.length, 0) <= 16;
  const [also, setAlso] = useState<string[]>([]);
  return (
    <ul className="areas">
      {daily.map((a) => {
        const its = a.name === here?.area, one = a.pages.length === 1, open = its || all || also.includes(a.name);
        if (one) return <li key={a.name}><Link className="area" to={a.pages[0]!.to} title={folded ? a.name : undefined} aria-current={its ? "page" : undefined}><Icon name={icons[a.name]!} /><span>{a.pages[0]!.name}</span></Link></li>;
        if (folded) return <li key={a.name}><Folded area={a} here={its ? here : undefined} /></li>;
        return (
          <li key={a.name}>
            {all ? <span className="area name"><Icon name={icons[a.name]!} /><span>{a.name}</span></span>
              : <button type="button" className={its ? "area its" : "area"} aria-expanded={open} disabled={its} onClick={() => setAlso(open ? also.filter((x) => x !== a.name) : [...also, a.name])}><Icon name={icons[a.name]!} /><span>{a.name}</span>{!its && <Icon name={open ? "up" : "down"} size={14} />}</button>}
            {open && <ul>{a.pages.map((p) => item(p, here))}</ul>}
          </li>
        );
      })}
    </ul>
  );
}

/** An area of the folded menu: its pages open beside it. */
function Folded({ area, here }: { area: Area; here?: Place }) {
  return <Menu label={area.name} end={false} look={here ? "area its" : "area"} words={<Icon name={icons[area.name]!} />} items={area.pages.map((p) => ({ name: p.name, to: p.to }))} />;
}

/** The settings take the place of the menu, with a search of their own over every one of them. */
function SettingsMenu({ area, here, back, folded }: { area: Area; here?: Place; back: string; folded: boolean }) {
  const [text, setText] = useState("");
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  const shown = area.pages.filter((p) => words.every((w) => `${p.name} ${p.part} ${p.also ?? ""}`.toLowerCase().includes(w)));
  if (folded) return <ul className="areas"><li><Link className="area" to={back} title="Back"><Icon name="back" /></Link></li><li><Folded area={area} here={here} /></li></ul>;
  return (
    <>
      <Link className="area" to={back}><Icon name="back" /><span>Settings</span></Link>
      <input type="search" aria-label="Find a setting" placeholder="Find a setting" value={text} onChange={(e) => setText(e.target.value)} />
      <ul className="areas settings">
        {parts.map((part) => { const its = shown.filter((p) => p.part === part); return its.length > 0 && <li key={part}><span className="part">{part}</span><ul>{its.map((p) => item(p, here))}</ul></li>; })}
      </ul>
      {!shown.length && <p className="none" role="status">No setting is called "{text}".</p>}
    </>
  );
}

const LATEST = "harbor-scopes";
/** What is shown everywhere: every club, a region or one club. The last ones used stand first. */
function ScopeSwitch() {
  const scope = useScope();
  const { regions, all: clubs } = scope;
  const rows = useMemo(() => {
    const zone = (z: string) => z.split("/").at(-1)!.replaceAll("_", " ");
    const all: Found[] = [
      { id: "all", name: clubs.length > 1 ? `All ${count(clubs.length)} clubs` : "All clubs" },
      ...regions.map((r) => ({ id: `region:${r.id}`, name: r.name, detail: many(r.clubs.length, "club"), group: "regions" })),
      ...clubs.map((c) => ({ id: `club:${c.id}`, name: c.name, detail: [regions.find((r) => r.clubs.includes(c.id))?.name ?? zone(c.time_zone), c.currency].join(", "), group: "clubs" })),
    ];
    const last = JSON.parse(localStorage.getItem(LATEST) ?? "[]") as string[];
    const first = clubs.length > 8 ? last.flatMap((id) => all.find((r) => r.id === id) ?? []).map((r) => ({ ...r, group: "recent" })) : [];
    return [...first, ...all.filter((r) => !first.some((f) => f.id === r.id))];
  }, [clubs, regions, scope.param]);
  const now = scope.kind === "all" ? "all" : `${scope.kind}:${scope.id}`;
  const words = <span className="scope-name">{scope.name || "\u00a0"}</span>;
  if (clubs.length < 2) return <span className="scope">{words}</span>;
  return (
    <PickerButton
      look="scope" label={`Shown: ${scope.name}. Change`} words={words} value={[now]} find={among(`scope ${now}`, rows)}
      onChange={([id = "all"]) => {
        const last = JSON.parse(localStorage.getItem(LATEST) ?? "[]") as string[];
        if (id !== "all") localStorage.setItem(LATEST, JSON.stringify([id, ...last.filter((x) => x !== id)].slice(0, 4)));
        const [kind, of] = id.split(":") as ["region" | "club", string];
        scope.choose(id === "all" ? "all" : kind, of);
      }}
    />
  );
}

/** Everything that waits for a second person. */
function Approvals({ session }: { session: Session }) {
  const on = may(session, ["content.read"]);
  const waiting = useQuery({ queryKey: ["content", "reviews"], queryFn: () => ask(api.GET("/v1/content/reviews")), enabled: on, staleTime: 60_000 });
  const n = waiting.data?.length ?? 0;
  if (!on) return null;
  return <Link className="icon-button" to="/changes" title="Approvals" aria-label={n ? `Approvals, ${n} to approve` : "Approvals"}><Icon name="approve" />{n > 0 && <span className="mark-count" aria-hidden="true">{n > 99 ? "99+" : n}</span>}</Link>;
}

type Job = { id: string; name: string; state: "waiting" | "running" | "done" | "failed" | "stopped"; done: number; total: number; failed: number; file?: string | null };
/** What runs by itself: long changes and exports. The page can be left. */
function Jobs() {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const jobs = useQuery({ queryKey: ["jobs"], queryFn: () => read<Job[]>("/v1/jobs", { mine: "true" }), retry: false, staleTime: 5_000, refetchInterval: (q) => (q.state.data?.some((j) => j.state === "running" || j.state === "waiting") ? 5_000 : false) });
  const all = Array.isArray(jobs.data) ? jobs.data : [];
  const going = all.filter((j) => j.state === "running" || j.state === "waiting").length;
  if (!all.length) return null;
  return (
    <>
      <button type="button" className="icon-button" ref={button} title="Running work" aria-expanded={open} aria-label={going ? `Running work, ${going} going` : "Running work"} onClick={() => setOpen(!open)}><Icon name="jobs" />{going > 0 && <span className="mark-dot" aria-hidden="true" />}</button>
      {open && (
        <Pop at={button} end className="jobs" role="dialog" aria-label="Running work" onClose={() => setOpen(false)}>
          <ul>{all.slice(0, 8).map((j) => (
            <li key={j.id}>
              <b>{j.name}</b>
              <span>{j.state === "running" ? `${count(j.done)} of ${count(j.total)}` : j.state === "waiting" ? "Waiting" : j.state === "done" ? (j.failed ? `Done, ${count(j.failed)} not possible` : "Done") : j.state === "failed" ? <span className="problem">Failed</span> : "Stopped"}</span>
              {j.state === "running" && <progress max={j.total} value={j.done} aria-label={j.name} />}
              {j.file && <a className="link" href={j.file}>Download</a>}
            </li>
          ))}</ul>
        </Pop>
      )}
    </>
  );
}

function Account({ session }: { session: Session }) {
  const client = useQueryClient();
  const [now, setNow] = useState<Theme>(theme);
  const colors: [Theme, string][] = [["system", "Colors of this device"], ["light", "Light"], ["dark", "Dark"]];
  const items: Action[] = [
    { name: "Your account", to: "/account", note: session.email || session.name },
    ...colors.map(([t, word], n) => ({ name: word, line: n === 0, on: t === now, do: () => { applyTheme(t); setNow(t); } })),
    ...(HOSTED ? [{ name: "Your organizations", line: true, do: () => window.location.assign(frontDoor()) }] : []),
    { name: "Sign out", line: true, do: () => signOut(client) },
  ];
  return <Menu label={`Account of ${session.name}`} words={lettersOf(session.name)} look="account" items={items} />;
}

/** The frame before anybody is known. index.html draws the same, so nothing moves when the page takes over. */
export const Blank = () => <div className="frame blank" aria-hidden="true"><div className="topbar" /><div className="side" /><div /></div>;
