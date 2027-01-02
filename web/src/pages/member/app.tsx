import { type ReactNode, useEffect, useLayoutEffect, useRef } from "react";
import { Link, Navigate, Route, Routes, useLocation, useNavigationType } from "react-router";
import { Failure } from "../../api";
import { Failed, LinkButton, Offline } from "../../ui";
import { Toasts } from "../../ui/toast";
import { Answers } from "./asked";
import { Bill } from "./bill";
import { Bills } from "./bills";
import { Bookings } from "./bookings";
import { Classes } from "./classes";
import { Code } from "./code";
import { useLook, useMe, useVisit } from "./data";
import { dress } from "./look";
import { Family } from "./family";
import { Home } from "./home";
import { Membership } from "./membership";
import { Messages } from "./messages";
import { NotYet } from "./not-yet";
import { Papers, Signing } from "./papers";
import { type Drawing, Drawn, Mark, Nothing, Small, useBeside, useWide, Waits } from "./parts";
import { Details } from "./details";
import { Spaces } from "./spaces";
import { You } from "./you";
import "../../fonts/instrument-sans.css";
import "./member.css";

const tabs: [to: string, name: string, icon: Drawing][] = [["/my", "Home", "home"], ["/my/classes", "Classes", "classes"], ["/my/code", "Door code", "code"], ["/my/account", "You", "you"]];
/** Everything else is found under You. */
const under = ["/my/membership", "/my/family", "/my/bills", "/my/papers", "/my/sign", "/my/messages", "/my/details"];
/** A list with one thing opened from it, which is a page of its own on a phone and has its own button at the foot. */
const lists = ["/my/classes", "/my/spaces"];
const one = (pathname: string) => lists.some((l) => pathname.startsWith(`${l}/`));
/** How far down each page was read, by its place in the history. */
const seen = new Map<string, number>();
const titles = new Map<string, string>([...tabs.map((t) => [t[0], t[1]] as const), ["/my/bookings", "Bookings"], ["/my/spaces", "Courts and fields"], ["/my/membership", "Membership"], ["/my/family", "Family"], ["/my/bills", "Bills"], ["/my/papers", "Papers"], ["/my/messages", "Messages"], ["/my/sign", "Sign"], ["/my/details", "Your details"]]);

/** What a member of the club sees. The club's name and color lead, and Harbor's own stay out of it. */
export function MemberApp({ above, phone }: { above?: ReactNode; /** It stands beside the staff's page, which has the window and its title. */ phone?: boolean }) {
  // Beside the staff's page the main part is theirs. A page has one.
  const Main = phone ? "div" : "main";
  const visit = useVisit(), look = useLook(), me = useMe(), soon = Boolean(me.data?.not_yet), { pathname } = useLocation(), page = useRef<HTMLDivElement>(null), was = useRef(pathname);
  const { key } = useLocation(), how = useNavigationType(), wide = useWide(), beside = useBeside();
  useLayoutEffect(() => {
    const box = phone ? page.current! : window, at = () => (phone ? page.current!.scrollTop : window.scrollY);
    // The way back leads to where somebody was in the list. Beside the week a class opens without moving it.
    const stays = beside && lists.some((l) => [was.current, pathname].every((p) => p.startsWith(l)));
    if (was.current !== pathname && !stays) box.scrollTo(0, how === "POP" ? (seen.get(key) ?? 0) : 0);
    // Only once somebody has gone to another page.
    if (was.current !== pathname) (page.current?.querySelector<HTMLElement>(".m-panel h1") ?? page.current?.querySelector<HTMLElement>("h1"))?.focus({ preventScroll: true });
    was.current = pathname;
    const keep = () => { seen.set(key, at()); };
    box.addEventListener("scroll", keep, { passive: true });
    return () => box.removeEventListener("scroll", keep);
  }, [pathname, key, how, beside, phone]);
  useEffect(() => {
    if (visit.data && !phone) document.title = [titles.get(pathname) ?? (pathname.startsWith("/my/bills/") ? "Bill" : pathname.startsWith("/my/classes/") ? "Class" : one(pathname) ? "Courts and fields" : undefined), visit.data.club.name].filter(Boolean).join(", ");
  }, [pathname, visit.data, phone]);
  // The copy is gone or was never made. The door of the demo says so, and leads back here.
  if (visit.error instanceof Failure && visit.error.status === 401) {
    // The staff's side has the same copy, and goes to the door for both.
    if (phone) return null;
    sessionStorage.setItem("harbor-after", pathname);
    return <Navigate to="/sign-in" replace />;
  }
  const here = (to: string) => (pathname === to || (to === "/my/classes" && (one(pathname) || lists.includes(pathname))) || (to === "/my" && pathname === "/my/bookings") || (to === "/my/account" && under.some((u) => pathname === u || pathname.startsWith(`${u}/`))) ? "page" : undefined);
  return (
    <Small value={Boolean(phone)}>
      <div {...dress(look?.shades)}>
        {above}
        <div className="m-page" ref={page}>
          <header className="m-bar">
            <Link to="/my" className="m-club"><Mark logo={look?.logo} /><b>{visit.data?.club.name}</b></Link>
            {!soon && <><nav aria-label="Pages">{tabs.map(([to, name]) => <Link key={to} to={to} aria-current={here(to)}>{name}</Link>)}</nav>
            {me.data && <Link to="/my/account" className="m-me" aria-label={`You, ${me.data.preferred_name || me.data.first_name} ${me.data.last_name}`}>{me.data.preferred_name || me.data.first_name} {me.data.last_name}</Link>}</>}
          </header>
          <Main className="m-main" id={phone ? "member" : "main"} tabIndex={-1}>
            {!phone && <Offline />}
            {visit.error ? <Failed error={visit.error} again={() => visit.refetch()} /> : !visit.data || me.isPending ? <Waits rows={4} /> : soon ? <NotYet /> : (
              <Routes>
                <Route path="/my" element={<Home />} />
                <Route path="/my/classes/:id?" element={<Classes />} />
                <Route path="/my/spaces/:id?" element={<Spaces />} />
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
        {/* A class or a court has its own button at the foot of the page */}
        {!soon && (wide || !one(pathname)) && <nav className="m-tabs" aria-label="Pages">{tabs.map(([to, name, icon]) => <Link key={to} to={to} aria-current={here(to)}><Drawn name={icon} size={22} /><span>{name}</span></Link>)}</nav>}
        {visit.data && !soon && <Answers />}
        <Toasts by="member" />
      </div>
    </Small>
  );
}
