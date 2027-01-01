import { useQueryClient } from "@tanstack/react-query";
import { type ComponentType, type ReactNode, useEffect, useRef } from "react";
import { Navigate, Route, Routes, useLocation, useParams } from "react-router";
import { Failure } from "./api";
import { areasFor, firstOf, placeOf, places } from "./areas";
import { KnownClubs, useClubList } from "./club";
import { useRegionWaits } from "./scope";
import { Blank, Frame } from "./frame";
import { HOSTED, HOSTING } from "./hosting";
import { Sign } from "./pages/desk/sign";
import { Stop } from "./pages/desk/stop";
import { PutBack } from "./pages/billing/put-back";
import { PayLink } from "./pages/pay-link";
import { useWhoCharges, WhoCharges } from "./pages/who-charges";
import { Asleep, DEMO, DemoBar, isTurning, MemberBar, useTurning, Welcome } from "./pages/demo";
import { Front, NoTeam } from "./pages/front";
import { MemberApp } from "./pages/member/app";
import { Closed, Door } from "./pages/settings/door";
import { Needs, NoRole } from "./pages/settings/entry";
import { Profile } from "./pages/settings/profile";
import { SettingUp } from "./pages/set-up";
import { PasskeysWait } from "./pages/settings/passkeys";
import { EmergencyBar, EmergencyNotices, RoleWaits } from "./pages/settings/rule";
import { SignIn } from "./pages/sign-in";
import { TeamBar } from "./pages/team";
import { keepSession, type Session, useSession } from "./session";
import { renew } from "./release";
import { Empty, Failed, Guard, LinkButton, Loading, Logo, Offline, Page, PageBroken, speaking, UnderTitle } from "./ui";

/** A view is a part of its page, so going to one is no change of page. */
const pageOf = (pathname: string) => pathname.split("/").slice(0, 3).join("/");

/** Under every page is a net, so nobody is left with an empty screen, before the sign in as well as after it. */
export function App() {
  const { key, pathname } = useLocation();
  const client = useQueryClient();
  const page = pageOf(pathname), last = useRef(page);
  useEffect(() => {
    if (last.current === page) return;
    last.current = page;
    // The page that was left first gets to send what it still has to save.
    const t = setTimeout(() => renew(speaking() || client.isMutating() > 0), 0);
    return () => clearTimeout(t);
  }, [page, client]);
  return <Guard turn={key} broken={() => <div className="sign-in"><header className="bar"><div className="wide"><Logo /></div></header><main><PageBroken /></main></div>}><Which /></Guard>;
}

function Which() {
  const { pathname } = useLocation();
  if (HOSTING === "front") return <Front />;
  if (HOSTING && !HOSTED) return <NoTeam />;
  if (pathname === "/sign-in") return DEMO ? <Welcome /> : <SignIn />;
  if (pathname === "/pay") return <PayLink />;
  if (pathname === "/sign") return <Sign />;
  if (pathname === "/stop") return <Stop />;
  // Only the demo shows the club as a member sees it. No other server answers these pages.
  if (DEMO && /^\/my(\/|$)/.test(pathname)) return <MemberApp above={<MemberBar />} />;
  return <SignedIn />;
}

function SignedIn() {
  const session = useSession();
  const location = useLocation();
  if (session.error instanceof Failure && (session.error.kind === "locked" || session.error.kind === "checking")) return <Closed kind={session.error.kind} />;
  if (session.error instanceof Failure && session.error.status === 401) {
    localStorage.removeItem("harbor-in");
    keepSession();
    sessionStorage.setItem("harbor-after", location.pathname + location.search);
    return <Navigate to="/sign-in" replace />;
  }
  if (session.error) return <main className="wide"><Failed error={session.error} again={() => session.refetch()} /></main>;
  if (session.data) { localStorage.setItem("harbor-in", "yes"); if (!isTurning()) keepSession(session.data); }
  if (!session.data) return DEMO ? <Asleep>{null}</Asleep> : <Blank />;
  if (!Object.keys(session.data.permissions).length) return session.data.waiting_roles?.length ? <RoleWaits session={session.data} /> : <NoRole session={session.data} />;
  const told = session.data.emergency ? <EmergencyBar session={session.data} /> : <><EmergencyNotices session={session.data} /><PasskeysWait session={session.data} /></>;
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
  const waits = useRegionWaits(clubs.data?.length ?? 0);
  if (clubs.data && !waits) return <KnownClubs value={clubs.data}>{children}</KnownClubs>;
  return clubs.error ? <Failed error={clubs.error} again={() => clubs.refetch()} /> : <Loading rows={6} />;
}

function Shell({ session, above }: { session: Session; above?: ReactNode }) {
  const { key, pathname } = useLocation();
  const main = useRef<HTMLElement>(null);
  const fresh = useRef(true);
  const here = placeOf(pathname);
  const areas = areasFor(session), first = firstOf(session);
  const page = pageOf(pathname);
  // The lines about who charges stand under the title, so the page is shown together with them and not pushed down by them.
  const known = useWhoCharges(here?.area === "Billing"), still = useTurning(session.name);
  useEffect(() => {
    window.scrollTo(0, 0);
    // A new page starts at its heading for someone using a screen reader.
    if (fresh.current) fresh.current = false;
    else main.current?.querySelector<HTMLElement>("h1")?.focus({ preventScroll: true });
  }, [page]);
  return (
    <Frame session={session} above={<>{above}<SettingUp /></>} alone={here?.alone} still={still}>
      <main id="main" className={here?.alone ? undefined : known ? "wide" : "wide held"} ref={main} tabIndex={-1}>
        <Offline />
        <Guard turn={key} broken={() => <PageBroken />}>
          <UnderTitle value={here?.area === "Billing" && <><PutBack /><WhoCharges /></>}><WithClubs>
            <Routes>
              {places.flatMap((p) => [
                <Route key={p.to} path={p.to} element={p.to === "/" && first && first !== "/" ? <Navigate to={first} replace /> : <Needs session={session} any={p.needs} only={p.only}><Needs session={session} any={p.and}><p.page /></Needs></Needs>} />,
                ...Object.entries(p.inner ?? {}).map(([path, inner]) => <Route key={p.to + path} path={`${p.to}/${path}`} element={<Needs session={session} any={p.below?.[path] ?? p.needs} only={p.only}><Fresh page={inner} /></Needs>} />),
              ])}
              <Route path="/account" element={<Profile />} />
              <Route path="/settings" element={<Navigate to={areas.find((a) => a.name === "Settings")?.pages[0]?.to ?? "/account"} replace />} />
              <Route path="*" element={<Page title="Not found"><Empty title="There is nothing at this address" action={<LinkButton to="/">Go to the overview</LinkButton>} /></Page>} />
            </Routes>
          </WithClubs></UnderTitle>
        </Guard>
      </main>
    </Frame>
  );
}
