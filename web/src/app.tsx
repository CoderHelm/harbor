import { useQueryClient } from "@tanstack/react-query";
import { type ComponentType, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link, Navigate, NavLink, Route, Routes, useLocation, useParams } from "react-router";
import { Failure } from "./api";
import { areasFor, placeOf, places } from "./areas";
import { KnownClubs, useClubList, useShown } from "./club";
import { frontDoor, HOSTED, HOSTING } from "./hosting";
import { Palette } from "./palette";
import { PayLink } from "./pages/pay-link";
import { WhoCharges } from "./pages/who-charges";
import { Asleep, DEMO, DemoBar, Welcome } from "./pages/demo";
import { Front, NoTeam } from "./pages/front";
import { Closed, Door } from "./pages/settings/door";
import { Needs, NoRole } from "./pages/settings/entry";
import { Profile } from "./pages/settings/profile";
import { EmergencyBar, EmergencyNotices, RoleWaits } from "./pages/settings/rule";
import { SignIn, signOut } from "./pages/sign-in";
import { TeamBar } from "./pages/team";
import { type Session, useSession } from "./session";
import { applyTheme, type Theme, theme } from "./theme";
import { type Action, Empty, Failed, Icon, Keys, lettersOf, LinkButton, Loading, Logo, Menu, Offline, Options, Page, Toasts, useLine } from "./ui";

export function App() {
  const { pathname } = useLocation();
  if (HOSTING === "front") return <Front />;
  if (HOSTING && !HOSTED) return <NoTeam />;
  if (pathname === "/sign-in") return DEMO ? <Welcome /> : <SignIn />;
  if (pathname === "/pay") return <PayLink />;
  return <SignedIn />;
}

function SignedIn() {
  const session = useSession();
  const location = useLocation();
  if (session.error instanceof Failure && (session.error.kind === "locked" || session.error.kind === "checking")) return <Closed kind={session.error.kind} />;
  if (session.error instanceof Failure && session.error.status === 401) {
    sessionStorage.setItem("harbor-after", location.pathname + location.search);
    return <Navigate to="/sign-in" replace />;
  }
  if (session.error) return <main className="wide"><Failed error={session.error} again={() => session.refetch()} /></main>;
  if (!session.data) return DEMO ? <Asleep>{null}</Asleep> : null;
  if (!Object.keys(session.data.permissions).length) return session.data.waiting_roles.length ? <RoleWaits session={session.data} /> : <NoRole session={session.data} />;
  const told = session.data.emergency ? <EmergencyBar session={session.data} /> : <EmergencyNotices session={session.data} />;
  return <><Shell session={session.data} above={DEMO ? <DemoBar name={session.data.name} /> : <>{told}{HOSTED && <TeamBar />}</>} /><Door session={session.data} /></>;
}

/** One person after another is a new page, and not the same one with old answers in it. */
function Fresh({ page: Its }: { page: ComponentType }) {
  const { id } = useParams();
  return <Its key={id} />;
}

/** Pages write days and hours of a club, so they wait until the clubs and their clocks are known. */
function WithClubs({ children }: { children: ReactNode }) {
  const clubs = useClubList();
  if (clubs.data) return <KnownClubs value={clubs.data}>{children}</KnownClubs>;
  return clubs.error ? <Failed error={clubs.error} again={() => clubs.refetch()} /> : <Loading rows={6} />;
}

function Shell({ session, above }: { session: Session; above?: ReactNode }) {
  const [finding, setFinding] = useState(false);
  const { pathname } = useLocation();
  const main = useRef<HTMLElement>(null);
  const first = useRef(true);
  const here = placeOf(pathname);
  const areas = areasFor(session);
  // A view is a part of its page, so going to one moves nothing.
  const page = pathname.split("/").slice(0, 3).join("/");
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setFinding((open) => !open);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  useEffect(() => {
    window.scrollTo(0, 0);
    // A new page starts at its heading for someone using a screen reader.
    if (first.current) first.current = false;
    else main.current?.querySelector<HTMLElement>("h1")?.focus({ preventScroll: true });
  }, [page]);
  return (
    <>
      <a className="skip" href="#main">Skip to content</a>
      {above}
      {!here?.alone && <Bars session={session} onFind={() => setFinding(true)} />}
      <main id="main" className={here?.alone ? undefined : "wide"} ref={main} tabIndex={-1}>
        <Offline />
        {here?.area === "Billing" && <WhoCharges />}
        <WithClubs>
          <Routes>
            {places.flatMap((p) => [
              <Route key={p.to} path={p.to} element={p.to === "/" && !areas.some((a) => a.pages.includes(p)) && areas[0] ? <Navigate to={areas[0].pages[0]!.to} replace /> : <Needs session={session} any={p.needs}><p.page /></Needs>} />,
              ...Object.entries(p.inner ?? {}).map(([path, inner]) => <Route key={p.to + path} path={`${p.to}/${path}`} element={<Needs session={session} any={p.needs}><Fresh page={inner} /></Needs>} />),
            ])}
            <Route path="/account" element={<Profile />} />
            <Route path="/settings" element={<Navigate to={areas.find((a) => a.name === "Settings")?.pages[0]?.to ?? "/account"} replace />} />
            <Route path="*" element={<Page title="Not found"><Empty title="There is nothing at this address" action={<LinkButton to="/">Go to Today</LinkButton>}>It may have moved, or a letter may be missing. Search finds every page and person.</Empty></Page>} />
          </Routes>
        </WithClubs>
      </main>
      <Toasts />
      <Keys />
      {finding && <Palette onClose={() => setFinding(false)} />}
    </>
  );
}

/** The black bar with the areas, and the white one with the pages of the area that is open. */
function Bars({ session, onFind }: { session: Session; onFind: () => void }) {
  const { pathname } = useLocation();
  const [open, setOpen] = useState(false);
  const [now, setNow] = useState<Theme>(theme);
  const client = useQueryClient();
  const menu = useRef<HTMLButtonElement>(null);
  useEffect(() => { setOpen(false); }, [pathname]);
  const here = placeOf(pathname);
  const { name } = session;
  const areas = areasFor(session);
  const area = areas.find((a) => a.name === here?.area);
  const link = (a: (typeof areas)[number]) => <Link key={a.name} to={a.pages[0]!.to} aria-current={a === area ? "page" : undefined}>{a.name}</Link>;
  const colors: [Theme, string][] = [["system", "Colors of this device"], ["light", "Light"], ["dark", "Dark"]];
  const account: Action[] = [{ name: "Your account", to: "/account" }, ...colors.map(([t, word], n) => ({ name: word, line: n === 0, on: t === now, do: () => { applyTheme(t); setNow(t); } })), ...(HOSTED ? [{ name: "Your organizations", line: true, do: () => window.location.assign(frontDoor()) }] : []), { name: "Sign out", line: true, do: () => signOut(client) }];
  return (
    <header>
      <div className="bar">
        <div className="wide">
          <Link to="/" className="home" aria-label="Harbor, today"><Logo /></Link>
          <nav aria-label="Areas">{areas.filter((a) => a.name !== "Settings").map(link)}</nav>
          <button type="button" onClick={onFind}>Search</button>
          <span className="only-large">{areas.filter((a) => a.name === "Settings").map(link)}</span>
          <span className="only-large"><Menu label={`Account of ${name}`} words={lettersOf(name)} look="account" items={account} /></span>
          <button type="button" className="only-small" ref={menu} aria-expanded={open} aria-controls="menu" onClick={() => setOpen(!open)}>{open ? "Close" : "Menu"}</button>
        </div>
        {open && (
          <div id="menu" className="wide" onKeyDown={(e) => { if (e.key === "Escape") { setOpen(false); menu.current?.focus(); } }}>
            <nav aria-label="Areas">{areas.map(link)}</nav>
            <Menu label={`Account of ${name}`} words={name} look="named" end={false} items={account} />
          </div>
        )}
      </div>
      <div className="pages">
        <div className="wide">
          <b>{area?.name ?? (pathname === "/account" ? "Your account" : "Harbor")}</b>
          {area && area.pages.length > 1 && <Pages area={area} here={here?.to} />}
          <Club />
        </div>
      </div>
    </header>
  );
}

/** The pages of an area. On a large screen those without room are under More, and the open one always stays in sight. */
function Pages({ area, here }: { area: ReturnType<typeof areasFor>[number]; here?: string }) {
  const nav = useRef<HTMLElement>(null);
  const [out, setOut] = useState("");
  useLine(nav);
  useLayoutEffect(() => {
    const el = nav.current!, row = el.parentElement!, club = () => row.querySelector(":scope > .club")!, links = [...el.querySelectorAll<HTMLElement>(":scope > a")];
    const wide = (e: Element) => e.getBoundingClientRect().width;
    const measure = () => {
      const gap = parseFloat(getComputedStyle(el).columnGap), end = row.getBoundingClientRect().right - parseFloat(getComputedStyle(row).paddingRight);
      let room = end - wide(club()) - gap - el.getBoundingClientRect().left + gap;
      const all = links.map((a) => wide(a) + gap);
      if (all.reduce((sum, w) => sum + w, 0) <= room) return setOut("");
      room -= wide(el.lastElementChild!) + gap;
      const open = area.pages.findIndex((p) => p.to === here);
      room -= all[open] ?? 0;
      const first = all.findIndex((w, n) => n !== open && (room -= w) < 0);
      setOut(area.pages.filter((_, n) => first >= 0 && n >= first && n !== open).map((p) => p.to).join(" "));
    };
    const sized = new ResizeObserver(measure);
    for (const e of [row, club(), ...links]) sized.observe(e);
    // The club is another element once the clubs are known
    const known = new MutationObserver(() => { sized.observe(club()); measure(); });
    known.observe(row, { childList: true });
    measure();
    return () => { sized.disconnect(); known.disconnect(); };
  }, [area.pages.map((p) => p.to).join(" "), here]);
  const rest = out.split(" ");
  return (
    <nav aria-label={area.name} ref={nav}>
      {area.pages.map((p) => <NavLink key={p.to} to={p.to} data-words={p.name} end={p.to === "/"} className={rest.includes(p.to) ? "out" : undefined}>{p.name}</NavLink>)}
      <span className={out ? "more" : "more out"}><Menu label={`More in ${area.name}`} words={<>More<Icon name="down" size={16} /></>} look="club" items={area.pages.filter((p) => rest.includes(p.to)).map((p) => ({ name: p.name, to: p.to }))} /></span>
    </nav>
  );
}

/** The club somebody works in. With only one there is nothing to choose, so it is just said. */
function Club() {
  const { clubs, club, id, one, choose } = useShown();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  if (clubs.length < 2) return <span className="club"><span>{clubs[0]?.name}</span></span>;
  return (
    <>
      <button type="button" className="club" ref={button} aria-haspopup="listbox" aria-expanded={open} aria-label={`Club: ${club?.name ?? "All clubs"}. Change`} onClick={() => setOpen(!open)}><span>{club?.name ?? "All clubs"}</span><Icon name="down" size={16} /></button>
      {open && <Options at={button} end label="Club" value={id} options={[...(one ? [] : [{ value: "", name: "All clubs" }]), ...clubs.map((c) => ({ value: c.id, name: c.name }))]} onChoose={choose} onClose={() => { setOpen(false); button.current?.focus(); }} />}
    </>
  );
}
