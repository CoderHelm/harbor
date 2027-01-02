import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useLocation, useNavigate } from "react-router";
import api, { ask, Failure } from "../api";
import { fetch } from "../release";
import { opens, placeOf } from "../areas";
import { phone, putBeside, staffShown, useBeside } from "../beside";
import { clock, count } from "../format";
import { INSTALL } from "../hosting";
import { keepSession } from "../session";
import { Button, Facts, Failed, Icon, Logo, Menu, TextButton } from "../ui";
import { TryThis } from "./try-this";
import "./demo.css";

/** Whether the demo served this page. The server marks the page, so an install never asks. */
export const DEMO = "demo" in document.documentElement.dataset;
const ENDS = "harbor-demo-ends";
/** The page somebody asked for before they were let in. */
const AFTER = "harbor-after";

/** Where the staff's side was left, to go back to it. */
let left = "/";
const MEMBER = "/my";
const isMember = (address: string) => /^\/my(\/|$|\?)/.test(address);

type Visit = { ends_at: string };

/** Whom a visitor can be. The server has the same people under the same words, and decides. */
const roles = [
  { as: "administrator", job: "Administrator", who: "Grace Lin", does: "Everything, with staff, rights and activity", first: "/" },
  { as: "regional-manager", job: "Regional manager", who: "Nora Whitfield", does: "Three of the four clubs", first: "/" },
  { as: "club-manager", job: "Club manager", who: "Maya Lund", does: "One club, its people, classes and money", first: "/" },
  { as: "front-desk", job: "Front desk", who: "Jo Ek", does: "Check in, sales and bookings at one club", first: "/desk" },
  { as: "coach", job: "Coach", who: "Priya Santoro", does: "Own classes, and who is booked", first: "/my-day" },
  { as: "billing", job: "Billing", who: "Ines Duarte", does: "Failed payments, invoices and refunds", first: "/owed" },
] as const;
type Role = (typeof roles)[number];
const roleOf = (address: string) => roles.find((r) => r.as === new URL(address, location.origin).searchParams.get("as"));
type Standing = { state: "ready" | "waking" | "making" | "full" | "enough"; next_at: string | null };

/** These are not in the published API, because only the demo has them. */
const call = async (path: string, body?: object) => {
  const response = await fetch(path, { method: body ? "POST" : "GET", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: body && JSON.stringify(body) });
  return { response, data: (await response.json().catch(() => undefined)) as unknown };
};
const read = async (path: string, body?: object) => ask(call(path, body).then(({ response, data }) => ({ response, data, error: data })));

/** A change of role ends with the page loaded again, and what is pressed before that would be lost. So no page stands there meanwhile. */
let turning = false;
const told = new Set<() => void>();
const turn = (to: boolean) => { turning = to; for (const tell of told) tell(); };
const hear = (tell: () => void) => { told.add(tell); return () => { told.delete(tell); }; };
/** An answer about the last role may still arrive meanwhile. It is not kept, or the next page would open as that role. */
export const isTurning = () => turning;
/** Whether somebody else is about to be signed in than `name`, by the menu of roles or by the address. */
export function useTurning(name: string) {
  const { pathname, search } = useLocation(), now = useSyncExternalStore(hear, () => turning), asked = roleOf(pathname + search);
  return DEMO && (now || (asked !== undefined && asked.who !== name));
}

/** Where somebody goes on in another role: the same page when they may see it, or the first of the role. */
async function landing(address: string, role: Role, was?: Role) {
  const url = new URL(address, location.origin);
  url.searchParams.delete("as");
  const session = await ask(api.GET("/v1/session"));
  const place = placeOf(url.pathname);
  return url.origin === location.origin && url.pathname !== (was?.first ?? "/") && place && opens(session, place) ? url.pathname + url.search : role.first;
}

/** When this copy goes. Whoever is still in it then comes to the door. */
function useEnds() {
  const client = useQueryClient(), go = useNavigate();
  const ends = useQuery({ queryKey: ["visit"], queryFn: () => read("/v1/demo") as Promise<Visit>, staleTime: Infinity }).data?.ends_at;
  useEffect(() => {
    if (!ends) return;
    sessionStorage.setItem(ENDS, ends);
    const over = setTimeout(() => { client.clear(); go("/sign-in", { replace: true }); }, Math.max(0, Date.parse(ends) - Date.now()));
    return () => clearTimeout(over);
  }, [ends, client, go]);
  return ends;
}

/** The two sides of one club, one at a time or next to each other. Both are always in sight, so nobody has to look for the other. */
function Sides({ member }: { member?: boolean }) {
  const client = useQueryClient(), go = useNavigate(), { pathname, search } = useLocation(), beside = useBeside();
  const turnTo = (to: string) => {
    if (member) phone.at = pathname; else left = pathname + search;
    // What was done on one side is seen on the other at once.
    void client.invalidateQueries({ refetchType: "none" });
    void go(to);
  };
  // What a member does is seen best in the calendar, so nobody is left on the overview with it.
  const both = () => {
    if (beside) return;
    const at = member ? left : pathname + search;
    putBeside(true);
    if (member || at === "/") turnTo(at === "/" ? "/schedule" : at);
  };
  return (
    <span className="sides" role="group" aria-label="Side of the club">
      <button type="button" aria-pressed={!member && !beside} onClick={() => { putBeside(false); if (member) turnTo(left); }}>Run the club</button>
      <button type="button" aria-pressed={Boolean(member)} onClick={() => { putBeside(false); if (!member) turnTo(beside ? phone.at : MEMBER); }}>Member</button>
      <button type="button" className="two-up" aria-pressed={beside} onClick={both}>Side by side</button>
    </span>
  );
}

/** The same bar above the member's side. */
export function MemberBar() {
  const ends = useEnds();
  return (
    <div className="demo-bar above" role="region" aria-label="About this demo">
      <Sides member />
      <p className="if-room">You see the club as one of its members does.</p>
      <span className="rest">{ends && <span>Deleted at {clock(ends)}</span>}<a href={INSTALL}>Install Harbor</a></span>
    </div>
  );
}

/** Above every page: what this is, as whom it is seen, and when it goes. */
export function DemoBar({ name }: { name: string }) {
  const go = useNavigate();
  const here = useLocation();
  const role = roles.find((r) => r.who === name);
  const asked = roleOf(here.pathname + here.search);
  // Who may come in is the same in every copy, and the server refuses to change it.
  const looking = /^\/(settings|updates)(\/|$)/.test(here.pathname);
  const ends = useEnds();
  useEffect(staffShown, []);
  const [problem, setProblem] = useState<string>();
  const become = useCallback(async (next: Role) => {
    setProblem(undefined);
    turn(true);
    try {
      await read("/v1/demo/staff", { as: next.as });
      keepSession();
      // Loaded again, so that nothing the last role saw stays.
      window.location.replace(await landing(location.pathname + location.search, next, role));
    } catch (e) {
      turn(false);
      if (!(e instanceof Failure && e.kind === "signed_out")) {
        // Whoever is signed in goes on, at an address that asks for nobody else.
        const stays = new URL(location.href);
        stays.searchParams.delete("as");
        go(stays.pathname + stays.search, { replace: true });
        return setProblem(e instanceof Failure ? e.message : "That did not work. Try again.");
      }
      // The copy is gone. The first page says so, and offers whom they wanted to be.
      const wanted = new URL(location.href);
      wanted.searchParams.set("as", next.as);
      keepSession();
      sessionStorage.setItem(AFTER, wanted.pathname + wanted.search);
      go("/sign-in", { replace: true });
    }
  }, [role, go]);
  // A link can name the role to look with.
  useEffect(() => {
    if (!asked) return;
    if (asked !== role) void become(asked);
    else {
      const search = new URLSearchParams(here.search);
      search.delete("as");
      go({ pathname: here.pathname, search: search.toString() }, { replace: true });
    }
  }, [asked, role, become, go, here.pathname, here.search]);
  return (
    <div className="demo-bar above" role="region" aria-label="About this demo">
      <Sides />
      <p><span className="if-room">Viewing as </span><Menu look="as" label={`Viewing as ${role?.job ?? name}. Change`} words={<>{role?.job ?? name}<Icon name="down" size={14} /></>} end={false} foot={ends && `This copy is deleted at ${clock(ends)}.`} items={roles.map((r) => ({ name: r.job, note: r.does, on: r === role, do: () => { if (r !== role) void become(r); } }))} /></p>
      {role && <TryThis as={role.as} />}
      {problem ? <span role="alert">{problem}</span> : looking && <span className="if-room">View only on this page</span>}
      <span className="rest">{ends && <span>Deleted at {clock(ends)}</span>}<a href={INSTALL}>Install Harbor</a></span>
    </div>
  );
}

type Side = "staff" | "member";
const doors: { by: Side; name: string; does: string }[] = [
  { by: "staff", name: "Run the club", does: "The front desk, the calendar, members and money, as the administrator." },
  { by: "member", name: "Be a member", does: "Book a class, show your door code, pay a bill or freeze your membership." },
];

/** The door of the demo. It wakes nothing until somebody asks to come in. */
export function Welcome() {
  const client = useQueryClient();
  const go = useNavigate();
  const [had] = useState(() => sessionStorage.getItem(ENDS));
  const [standing, setStanding] = useState<Standing>();
  const [error, setError] = useState<unknown>();
  const [since, setSince] = useState<number>();
  const [asked] = useState(() => roleOf(sessionStorage.getItem(AFTER) ?? "/"));
  const [role, setRole] = useState<Role>(asked ?? roles[0]);
  // Which of the two doors was pressed, or none when a role was.
  const [door, setDoor] = useState<Side | undefined>(() => (isMember(sessionStorage.getItem(AFTER) ?? "/") ? "member" : undefined));
  const asking = useRef(0);
  const stop = useCallback(() => { asking.current++; setSince(undefined); }, []);
  useEffect(() => () => { asking.current++; }, []);
  const enter = async (as: Role, by?: Side) => {
    setRole(as);
    setDoor(by);
    const turn = ++asking.current;
    setError(undefined);
    setStanding(undefined);
    setSince(Date.now());
    let missed = 0;
    while (turn === asking.current) {
      const { response, data } = await call(`/v1/demo?as=${as.as}`, {}).catch(() => ({ response: undefined, data: undefined }));
      if (turn !== asking.current) return;
      const now = data as Standing | undefined;
      if (response?.ok && now?.state === "ready") {
        client.clear();
        sessionStorage.removeItem(ENDS);
        const after = sessionStorage.getItem(AFTER) ?? "/";
        sessionStorage.removeItem(AFTER);
        left = "/";
        phone.at = MEMBER;
        if (by === "member") return go(isMember(after) ? after : MEMBER, { replace: true });
        return go(await landing(after, as).catch(() => as.first), { replace: true });
      }
      if (now?.state) setStanding(now);
      if (now?.state === "full" || now?.state === "enough") return stop();
      // A server that is only just starting may miss a request or two.
      if (!now?.state && (++missed > 3 || (response && response.status < 500))) {
        setError(new Failure((data as { detail?: string } | undefined)?.detail ?? "The demo does not answer. Try again in a minute.", response?.status ?? 0));
        return stop();
      }
      await new Promise((r) => setTimeout(r, 2500));
    }
  };
  // Most visits are let in at once, and the page stays as it is for them.
  if (since && standing) return <Waiting since={since} making={standing.state === "making"} onStop={stop} />;
  const next = standing?.next_at;
  const ways = (words: string) => <div className="actions"><Button kind="main" busy={since !== undefined} onClick={() => enter(role, door)}>{words}</Button><a className="link" href={INSTALL}>Install Harbor</a></div>;
  if (standing?.state === "full") return <Door title="The demo is full"><p>Every copy is in use.{next && ` The next one is free at ${clock(next)}.`}</p>{ways("Try again")}</Door>;
  if (standing?.state === "enough") return <Door title="Too many copies are open"><p>Your connection has several copies of the demo open already. Use one of those{next && `, or start a new one at ${clock(next)}`}.</p>{ways("Try again")}</Door>;
  const over = had !== null && Date.parse(had) <= Date.now() + 5000;
  return (
    <Door title={over ? "Your copy has ended" : had ? "The demo was updated" : "Try Harbor"}>
      <p>{over ? "Three hours have passed, and everything in it was deleted." : had ? "A new version was installed, and the open copies were deleted." : "Tidewater is an invented company with four clubs and 1,200 members. Run it, or look at it as one of its members. You can change sides at any time."}</p>
      {error !== undefined && <Failed error={error} />}
      {asked && ways(`Start as ${asked.job.toLowerCase()}`)}
      <div className="doors">
        {doors.map((d) => <button key={d.by} type="button" aria-disabled={since !== undefined || undefined} onClick={() => { if (since === undefined) void enter(roles[0], d.by); }}><b>{d.name}</b><span className="does">{d.does}</span>{since !== undefined && door === d.by ? <span className="spinner" /> : <Icon name="next" />}</button>)}
      </div>
      <h2 className="roles-title">Or start in one job</h2>
      <ul className="roles" aria-label="Start as">
        {roles.map((r) => <li key={r.as}><button type="button" aria-disabled={since !== undefined || undefined} onClick={() => { if (since === undefined) void enter(r); }}><b>{r.job}</b><span>{r.does}</span>{since !== undefined && !door && r === role ? <span className="spinner" /> : <Icon name="next" />}</button></li>)}
      </ul>
      <Facts rows={[
        ["Account", "None needed."],
        ["Your copy", "Only you can see it. It is deleted after three hours."],
        ["Real members", "Do not enter or upload real people. This is a public demo."],
        ["Your own", <a className="link" href={INSTALL}>Install Harbor</a>],
      ]} />
    </Door>
  );
}

function Door({ title, children }: { title: string; children: ReactNode }) {
  const heading = useRef<HTMLHeadingElement>(null);
  const first = useRef(true);
  useEffect(() => {
    document.title = `${title} · Harbor`;
    if (first.current) first.current = false;
    else heading.current?.focus();
  }, [title]);
  return (
    <div className="demo-door">
      <header className="bar"><div className="wide"><Logo /></div></header>
      <main className="wide"><h1 ref={heading} tabIndex={-1}>{title}</h1>{children}</main>
    </div>
  );
}

/** What a demo that was asleep is doing, and how long it has taken so far. */
function Waiting({ since, making, onStop }: { since: number; making?: boolean; onStop?: () => void }) {
  const [, tick] = useState(0);
  useEffect(() => { const t = setInterval(() => tick((n) => n + 1), 1000); return () => clearInterval(t); }, []);
  const gone = Math.max(0, Math.floor((Date.now() - since) / 1000));
  return (
    <Door title={making ? "Making your copy" : "Starting the demo"}>
      <p role="status">{gone >= 60 ? "This is taking longer than usual. Harbor is still trying." : making ? "This takes a few seconds, or up to a minute when many people start at once." : "This takes about 15 seconds, or up to a minute after a quiet day."}</p>
      <div className="so-far"><progress aria-label={making ? "Making your copy" : "Starting"} /><span className="quiet">{count(gone)} s</span></div>
      {onStop && <div className="actions"><Button onClick={onStop}>Stop waiting</Button></div>}
    </Door>
  );
}

/** For somebody who comes back after the database stopped behind them. */
export function Asleep({ children }: { children: ReactNode }) {
  const [since] = useState(() => Date.now());
  const [slow, setSlow] = useState(false);
  useEffect(() => { const t = setTimeout(() => setSlow(true), 2500); return () => clearTimeout(t); }, []);
  return slow ? <Waiting since={since} /> : children;
}

/** In place of the box for a club's own files. */
export function InventedFiles({ onChosen, onOwn }: { onChosen: (files: File[]) => void; onOwn: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>();
  const use = async () => {
    setBusy(true);
    setError(undefined);
    try {
      const reply = await fetch("/v1/demo/old-system.zip");
      if (!reply.ok) throw new Failure("The invented files could not be fetched. Try again.", reply.status);
      onChosen([new File([await reply.blob()], "saltmarsh-export.zip", { type: "application/zip" })]);
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <h3>Import an invented club</h3>
      <p className="quiet">Two spreadsheets from the old system of Saltmarsh: 160 members and their agreements, with a few errors to find.</p>
      <Button kind="main" busy={busy} onClick={use}>Import Saltmarsh</Button>
      <p className="demo-files"><a href="/v1/demo/old-system.zip" download>Download the files</a><TextButton onClick={onOwn}>Choose other files</TextButton></p>
      {error !== undefined && <Failed error={error} />}
    </>
  );
}

export const NoRealPeople = () => <p><strong>Do not upload real members.</strong> This is a public demo. To import your own export, <a href={INSTALL}>install Harbor</a>.</p>;
