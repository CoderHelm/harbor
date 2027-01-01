import { type ReactNode, useEffect, useRef } from "react";
import { Link, Navigate, NavLink, Route, Routes, useLocation } from "react-router";
import { Failure } from "../../api";
import { Failed, LinkButton, Offline } from "../../ui";
import { Toasts } from "../../ui/toast";
import { Answers } from "./asked";
import { Bill } from "./bill";
import { Bills } from "./bills";
import { Bookings } from "./bookings";
import { Classes } from "./classes";
import { Code } from "./code";
import { useMe, useVisit } from "./data";
import { Family } from "./family";
import { Home } from "./home";
import { Membership } from "./membership";
import { Messages } from "./messages";
import { NotYet } from "./not-yet";
import { Papers, Signing } from "./papers";
import { type Drawing, Drawn, Nothing, Small, Waits } from "./parts";
import { Details } from "./details";
import { You } from "./you";
import "./member.css";

const tabs: [to: string, name: string, icon: Drawing][] = [["/my", "Home", "home"], ["/my/classes", "Classes", "classes"], ["/my/code", "Door code", "code"], ["/my/bookings", "Bookings", "bookings"], ["/my/account", "You", "you"]];
/** Everything else is found under You. */
const under = ["/my/membership", "/my/family", "/my/bills", "/my/papers", "/my/sign", "/my/messages", "/my/details"];
const titles = new Map<string, string>([...tabs.map((t) => [t[0], t[1]] as const), ["/my/membership", "Membership"], ["/my/family", "Family"], ["/my/bills", "Bills"], ["/my/papers", "Papers"], ["/my/messages", "Messages"], ["/my/sign", "Sign"], ["/my/details", "Your details"]]);

/** What a member of the club sees. The club's name and color lead, and Harbor's own stay out of it. */
export function MemberApp({ above, phone }: { above?: ReactNode; /** It stands beside the staff's page, which has the window and its title. */ phone?: boolean }) {
  // Beside the staff's page the main part is theirs. A page has one.
  const Main = phone ? "div" : "main";
  const visit = useVisit(), me = useMe(), soon = Boolean(me.data?.not_yet), { pathname } = useLocation(), page = useRef<HTMLDivElement>(null), was = useRef(pathname);
  useEffect(() => {
    if (phone) page.current?.scrollTo(0, 0); else window.scrollTo(0, 0);
    // Only once somebody has gone to another page.
    if (was.current !== pathname) page.current?.querySelector<HTMLElement>("h1")?.focus({ preventScroll: true });
    was.current = pathname;
    if (visit.data && !phone) document.title = [titles.get(pathname) ?? (pathname.startsWith("/my/bills/") && "Bill"), visit.data.club.name].filter(Boolean).join(", ");
  }, [pathname, visit.data, phone]);
  // The copy is gone or was never made. The door of the demo says so, and leads back here.
  if (visit.error instanceof Failure && visit.error.status === 401) {
    // The staff's side has the same copy, and goes to the door for both.
    if (phone) return null;
    sessionStorage.setItem("harbor-after", pathname);
    return <Navigate to="/sign-in" replace />;
  }
  const here = (to: string) => (pathname === to || (to === "/my/account" && under.some((u) => pathname === u || pathname.startsWith(`${u}/`))) ? "page" : undefined);
  return (
    <Small value={Boolean(phone)}>
      <div className="my">
        {above}
        <div className="m-page" ref={page}>
          <header className="m-bar">
            <Link to="/my" className="m-club"><span className="m-mark"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" aria-hidden="true"><path d="M3 9c3-3 6 3 9 0s6 3 9 0M3 15c3-3 6 3 9 0s6 3 9 0" /></svg></span><b>{visit.data?.club.name}</b></Link>
            {!soon && <><nav aria-label="Pages">{tabs.filter((t) => t[2] !== "code").map(([to, name]) => <Link key={to} to={to} aria-current={here(to)}>{name}</Link>)}</nav>
            <LinkButton kind="main" small to="/my/code"><Drawn name="code" size={20} />Door code</LinkButton>
            <NavLink to="/my/messages" className="m-mail" aria-label="Messages"><Drawn name="mail" /></NavLink></>}
          </header>
          <Main className="m-main" id={phone ? "member" : "main"} tabIndex={-1}>
            {!phone && <Offline />}
            {visit.error ? <Failed error={visit.error} again={() => visit.refetch()} /> : !visit.data || me.isPending ? <Waits rows={4} tall /> : soon ? <NotYet /> : (
              <Routes>
                <Route path="/my" element={<Home />} />
                <Route path="/my/classes" element={<Classes />} />
                <Route path="/my/bookings" element={<Bookings />} />
                <Route path="/my/code" element={<Code />} />
                <Route path="/my/membership" element={<Membership />} />
                <Route path="/my/bills" element={<Bills />} />
                <Route path="/my/bills/:id" element={<Bill />} />
                <Route path="/my/family" element={<Family />} />
                <Route path="/my/account" element={<You />} />
                <Route path="/my/papers" element={<Papers />} />
                <Route path="/my/sign" element={<Signing />} />
                <Route path="/my/messages" element={<Messages />} />
                <Route path="/my/details" element={<Details />} />
                <Route path="*" element={<><h1 tabIndex={-1}>Page not found</h1><Nothing>There is nothing at this address.</Nothing><LinkButton to="/my">Go to the first page</LinkButton></>} />
              </Routes>
            )}
          </Main>
        </div>
        {!soon && <nav className="m-tabs" aria-label="Pages">{tabs.map(([to, name, icon]) => <Link key={to} to={to} className={icon === "code" ? "m-to-code" : undefined} aria-current={here(to)}><i><Drawn name={icon} size={icon === "code" ? 28 : 24} /></i><span>{name}</span></Link>)}</nav>}
        {visit.data && !soon && <Answers />}
        <Toasts by="member" />
      </div>
    </Small>
  );
}
