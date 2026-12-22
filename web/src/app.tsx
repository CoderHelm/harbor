import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { NavLink, Navigate, Route, Routes, useLocation } from "react-router";
import api, { ask, Failure } from "./api";
import { Palette } from "./palette";
import { Activity } from "./pages/activity";
import { Member } from "./pages/member";
import { Members } from "./pages/members";
import { Import, MoveData } from "./pages/move";
import { Overview } from "./pages/overview";
import { Plans } from "./pages/plans";
import { SignIn, signOut } from "./pages/sign-in";
import { Updates } from "./pages/updates";
import { applyTheme, type Theme, theme } from "./theme";
import { Empty, Failed, Icon, type IconName, LinkButton, Mark, Page } from "./ui";

export const places: { to: string; name: string; icon: IconName }[] = [
  { to: "/", name: "Overview", icon: "overview" },
  { to: "/members", name: "Members", icon: "members" },
  { to: "/plans", name: "Plans", icon: "plans" },
  { to: "/move", name: "Move data", icon: "move" },
  { to: "/activity", name: "Activity", icon: "activity" },
  { to: "/updates", name: "Updates", icon: "updates" },
];

export function App() {
  const { pathname } = useLocation();
  if (pathname === "/sign-in") return <SignIn />;
  return <SignedIn />;
}

function SignedIn() {
  const session = useQuery({ queryKey: ["session"], queryFn: () => ask(api.GET("/v1/session")), staleTime: 60_000 });
  const location = useLocation();
  if (session.error instanceof Failure && session.error.status === 401) {
    sessionStorage.setItem("harbor-after", location.pathname + location.search);
    return <Navigate to="/sign-in" replace />;
  }
  if (session.error) return <main className="alone"><Failed error={session.error} again={() => session.refetch()} /></main>;
  return <Shell name={session.data?.name} email={session.data?.email} />;
}

function Shell({ name, email }: { name?: string; email?: string }) {
  const [finding, setFinding] = useState(false);
  const [menu, setMenu] = useState(false);
  const { pathname } = useLocation();
  const main = useRef<HTMLElement>(null);
  const first = useRef(true);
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
    setMenu(false);
    window.scrollTo(0, 0);
    // A new page starts at its heading for someone using a screen reader.
    if (first.current) first.current = false;
    else main.current?.querySelector<HTMLElement>("h1")?.focus({ preventScroll: true });
  }, [pathname]);
  const mac = /Mac|iPhone|iPad/.test(navigator.userAgent);
  return (
    <div className="shell">
      <a className="skip" href="#main">Skip to content</a>
      <aside className={menu ? "side open" : "side"}>
        <div className="brand">
          <NavLink to="/" aria-label="Harbor, overview"><Mark /><span>Harbor</span></NavLink>
          <button type="button" className="icon-button menu-button" aria-expanded={menu} aria-controls="places" aria-label="Menu" onClick={() => setMenu(!menu)}><Icon name={menu ? "close" : "menu"} /></button>
        </div>
        <div id="places" className="places">
          <button type="button" className="find" onClick={() => setFinding(true)}>
            <Icon name="search" size={16} /><span>Find anything</span><kbd>{mac ? "⌘" : "Ctrl"} K</kbd>
          </button>
          <nav aria-label="Main">
            {places.map((p) => <NavLink key={p.to} to={p.to} end={p.to === "/"}><Icon name={p.icon} />{p.name}</NavLink>)}
          </nav>
          <Person name={name} email={email} />
        </div>
      </aside>
      <main id="main" ref={main} tabIndex={-1}>
        <Routes>
          <Route path="/" element={<Overview />} />
          <Route path="/members" element={<Members />} />
          <Route path="/members/:id" element={<Member key={pathname} />} />
          <Route path="/plans" element={<Plans />} />
          <Route path="/move" element={<MoveData />} />
          <Route path="/move/:id" element={<Import key={pathname} />} />
          <Route path="/activity" element={<Activity />} />
          <Route path="/updates" element={<Updates />} />
          <Route path="*" element={<Page title="Not found"><Empty title="There is nothing at this address" action={<LinkButton to="/">Go to the overview</LinkButton>} /></Page>} />
        </Routes>
      </main>
      {finding && <Palette onClose={() => setFinding(false)} />}
    </div>
  );
}

function Person({ name, email }: { name?: string; email?: string }) {
  const [now, setNow] = useState<Theme>(theme);
  const client = useQueryClient();
  const next: Record<Theme, Theme> = { system: "light", light: "dark", dark: "system" };
  const words: Record<Theme, string> = { system: "Like this device", light: "Light", dark: "Dark" };
  return (
    <div className="me">
      <div className="who"><strong>{name ?? "\u00a0"}</strong>{email && email !== name && <span>{email}</span>}</div>
      <button type="button" className="icon-button" title={`Colors: ${words[now]}`} aria-label={`Colors: ${words[now]}. Change`} onClick={() => { applyTheme(next[now]); setNow(next[now]); }}><Icon name="theme" /></button>
      <button type="button" className="icon-button" title="Sign out" aria-label="Sign out" onClick={() => signOut(client)}><Icon name="out" /></button>
    </div>
  );
}
