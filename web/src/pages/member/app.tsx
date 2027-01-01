import { type ReactNode, useEffect, useRef } from "react";
import { Link, Navigate, NavLink, Route, Routes, useLocation } from "react-router";
import { Failure } from "../../api";
import { Failed, LinkButton, Offline, Toasts } from "../../ui";
import { Bill } from "./bill";
import { Bills } from "./bills";
import { Classes } from "./classes";
import { Code } from "./code";
import { useVisit } from "./data";
import { Account, Family } from "./family";
import { Bookings, Home } from "./home";
import { Membership } from "./membership";
import { Messages } from "./messages";
import { Papers, Signing } from "./papers";
import { Places } from "./places";
import { Programs } from "./programs";
import { Nothing, Waits } from "./parts";
import "./member.css";

const drawn = {
  home: "M3.500 10.500 12 4l8.500 6.500V20h-6v-6h-5v6h-6z",
  classes: "M4 5.500h16v15H4zM4 10h16M8.500 3v4M15.500 3v4",
  code: "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5M9 9h2v2H9zM13.500 9H15v1.500M9 13.500V15h1.500M13 13h2v2h-2z",
  account: "M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM4.500 20c.8-3.600 3.700-5.500 7.500-5.500s6.700 1.900 7.500 5.500",
  bills: "M6 3.500h12v17l-3-2-3 2-3-2-3 2zM9 8.500h6M9 12.500h6",
  messages: "M4 6.500h16v11H4zM4 7l8 6 8-6",
};
const Drawn = ({ name }: { name: keyof typeof drawn }) => <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={drawn[name]} /></svg>;

type Tab = [to: string, name: string, icon: keyof typeof drawn];
const tabs: Tab[] = [["/my", "Home", "home"], ["/my/classes", "Classes", "classes"], ["/my/code", "Door code", "code"], ["/my/bills", "Bills", "bills"], ["/my/account", "Account", "account"]];
/** A screen with room names them all in its bar, and a phone keeps the rest under Account. */
const rest = [["/my/membership", "Membership"], ["/my/family", "Family"], ["/my/papers", "Papers"]] as const;
const below = ["/my/account", "/my/bookings", "/my/places", "/my/sign", "/my/messages", ...rest.map((r) => r[0] as string)];
const titles = new Map<string, string>([...tabs.map((t) => [t[0], t[1]] as const), ...rest, ["/my/bookings", "Bookings"], ["/my/messages", "Messages"], ["/my/sign", "Sign"], ["/my/programs", "Programs"], ["/my/places", "Your places"]]);

/** What a member of the club sees. The club's name and color lead, and Harbor's own stay out of it. */
export function MemberApp({ above, phone }: { above?: ReactNode; /** It stands beside the staff's page, which has the window and its title. */ phone?: boolean }) {
  // Beside the staff's page the main part is theirs. A page has one.
  const Main = phone ? "div" : "main";
  const visit = useVisit(), { pathname } = useLocation(), main = useRef<HTMLDivElement>(null), first = useRef(true);
  useEffect(() => {
    if (phone) main.current?.scrollTo(0, 0); else window.scrollTo(0, 0);
    if (first.current) first.current = false;
    else main.current?.querySelector<HTMLElement>("h1")?.focus({ preventScroll: true });
    if (visit.data && !phone) document.title = [titles.get(pathname) ?? (pathname.startsWith("/my/bills/") && "Bill"), visit.data.club.name].filter(Boolean).join(" · ");
  }, [pathname, visit.data, phone]);
  // The copy is gone or was never made. The door of the demo says so, and leads back here.
  if (visit.error instanceof Failure && visit.error.status === 401) {
    // The staff's side has the same copy, and goes to the door for both.
    if (phone) return null;
    sessionStorage.setItem("harbor-after", pathname);
    return <Navigate to="/sign-in" replace />;
  }
  return (
    <div className="my">
      {above}
      <header className="m-bar">
        <Link to="/my" className="m-club"><span className="m-mark"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true"><path d="M3 10c2.500-3 4.500-3 6.500 0s4 3 6 0 3.500-3 5.500-1M3 16c2.500-3 4.500-3 6.500 0s4 3 6 0 3.500-3 5.500-1" /></svg></span>{visit.data?.club.name}</Link>
        <nav aria-label="Pages">{[...tabs.slice(0, 4), ...rest].map(([to, name]) => <NavLink key={to} to={to} end={to === "/my"}>{name}</NavLink>)}</nav>
        <NavLink to="/my/messages" className="m-mail" aria-label="Messages"><Drawn name="messages" /></NavLink>
      </header>
      <Main ref={main} className="m-main" id={phone ? "member" : "main"} tabIndex={-1}>
        {!phone && <Offline />}
        {visit.error ? <Failed error={visit.error} again={() => visit.refetch()} /> : !visit.data ? <Waits rows={4} tall /> : (
          <Routes>
            <Route path="/my" element={<Home />} />
            <Route path="/my/classes" element={<Classes />} />
            <Route path="/my/programs" element={<Programs />} />
            <Route path="/my/places" element={<Places />} />
            <Route path="/my/bookings" element={<Bookings />} />
            <Route path="/my/code" element={<Code />} />
            <Route path="/my/membership" element={<Membership />} />
            <Route path="/my/bills" element={<Bills />} />
            <Route path="/my/bills/:id" element={<Bill />} />
            <Route path="/my/family" element={<Family />} />
            <Route path="/my/account" element={<Account />} />
            <Route path="/my/papers" element={<Papers />} />
            <Route path="/my/sign" element={<Signing />} />
            <Route path="/my/messages" element={<Messages />} />
            <Route path="*" element={<><h1 tabIndex={-1}>Page not found</h1><Nothing>There is nothing at this address.</Nothing><LinkButton to="/my">Go to the first page</LinkButton></>} />
          </Routes>
        )}
      </Main>
      <nav className="m-tabs" aria-label="Pages">{tabs.map(([to, name, icon]) => <Link key={to} to={to} aria-current={pathname === to || (to === "/my/bills" && pathname.startsWith("/my/bills/")) || (to === "/my/classes" && pathname === "/my/programs") || (to === "/my/account" && below.includes(pathname)) ? "page" : undefined}><Drawn name={icon} /><span>{name}</span></Link>)}</nav>
      <Toasts by="member" />
    </div>
  );
}
