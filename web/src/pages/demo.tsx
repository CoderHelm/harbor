import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { ask, Failure } from "../api";
import { clock, count } from "../format";
import { Button, Facts, Failed, Logo, Menu, TextButton } from "../ui";
import "./demo.css";

/** Whether the demo served this page. The server marks the page, so an install never asks. */
export const DEMO = "demo" in document.documentElement.dataset;
const INSTALL = "https://github.com/CoderHelm/harbor/blob/main/docs/install.md";
const ENDS = "harbor-demo-ends";

type Staff = { id: string; name: string; job: string };
type Visit = { ends_at: string; staff: Staff[] };
type Standing = { state: "ready" | "waking" | "making" | "full" | "enough"; next_at: string | null };

/** These are not in the published API, because only the demo has them. */
const call = async (path: string, body?: object) => {
  const response = await fetch(path, { method: body ? "POST" : "GET", headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: body && JSON.stringify(body) });
  return { response, data: (await response.json().catch(() => undefined)) as unknown };
};
const read = async (path: string, body?: object) => ask(call(path, body).then(({ response, data }) => ({ response, data, error: data })));

/** Above every page: what this is, when it goes, and who the visitor is. */
export function DemoBar({ name }: { name: string }) {
  const client = useQueryClient();
  const go = useNavigate();
  const visit = useQuery({ queryKey: ["visit"], queryFn: () => read("/v1/demo") as Promise<Visit>, staleTime: Infinity });
  const [problem, setProblem] = useState<string>();
  const ends = visit.data?.ends_at;
  useEffect(() => {
    if (!ends) return;
    sessionStorage.setItem(ENDS, ends);
    const over = setTimeout(() => { client.clear(); go("/sign-in", { replace: true }); }, Math.max(0, Date.parse(ends) - Date.now()));
    return () => clearTimeout(over);
  }, [ends, client, go]);
  const become = async (id: string) => {
    setProblem(undefined);
    try {
      await read("/v1/demo/staff", { id });
      window.location.assign("/");
    } catch (e) {
      setProblem(e instanceof Failure ? e.message : "That did not work. Try again.");
    }
  };
  const staff = visit.data?.staff ?? [];
  return (
    <div className="demo-bar" role="region" aria-label="About this demo">
      <div className="wide">
        <p><strong>Demo.</strong> Everyone here is invented.{ends && <> Your copy is deleted at {clock(ends)}.</>}{problem && <span role="alert" className="problem"> {problem}</span>}</p>
        {staff.length > 1 && <span>Signed in as <Menu look="link" label={`Signed in as ${name}. Change`} words={name} items={staff.map((s) => ({ name: `${s.name}, ${s.job.toLowerCase()}`, on: s.name === name, do: () => become(s.id) }))} /></span>}
        <a className="link" href={INSTALL}>Install Harbor</a>
      </div>
    </div>
  );
}

/** Who may come in and how messages leave is the same in every copy, so the pages about it are only for looking. The server refuses the rest. */
export const OnlyToSee = ({ path }: { path: string }) =>
  /^\/(settings|developers|updates|messages\/setup)(\/|$)/.test(path) ? <p className="demo-look"><strong>To look at only.</strong> Users, roles, sign-in, API keys, websites, the setup of messages and updates cannot be changed in the demo.</p> : null;

/** The door of the demo. It wakes nothing until somebody asks to come in. */
export function Welcome() {
  const client = useQueryClient();
  const go = useNavigate();
  const [had] = useState(() => sessionStorage.getItem(ENDS));
  const [standing, setStanding] = useState<Standing>();
  const [error, setError] = useState<unknown>();
  const [since, setSince] = useState<number>();
  const asking = useRef(0);
  const stop = useCallback(() => { asking.current++; setSince(undefined); }, []);
  useEffect(() => () => { asking.current++; }, []);
  const enter = async () => {
    const turn = ++asking.current;
    setError(undefined);
    setStanding(undefined);
    setSince(Date.now());
    let missed = 0;
    while (turn === asking.current) {
      const { response, data } = await call("/v1/demo", {}).catch(() => ({ response: undefined, data: undefined }));
      if (turn !== asking.current) return;
      const now = data as Standing | undefined;
      if (response?.ok && now?.state === "ready") {
        client.clear();
        sessionStorage.removeItem(ENDS);
        const after = sessionStorage.getItem("harbor-after");
        sessionStorage.removeItem("harbor-after");
        return go(after?.startsWith("/") && !after.startsWith("//") ? after : "/", { replace: true });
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
  const ways = (words: string) => <div className="actions"><Button kind="main" busy={since !== undefined} onClick={enter}>{words}</Button><a className="link" href={INSTALL}>Install Harbor</a></div>;
  if (standing?.state === "full") return <Door title="The demo is full"><p>Every copy is in use.{next && ` The next one is free at ${clock(next)}.`}</p>{ways("Try again")}</Door>;
  if (standing?.state === "enough") return <Door title="Too many copies are open"><p>Your connection has several copies of the demo open already. Use one of those{next && `, or start a new one at ${clock(next)}`}.</p>{ways("Try again")}</Door>;
  const over = had !== null && Date.parse(had) <= Date.now() + 5000;
  return (
    <Door title={over ? "Your copy has ended" : had ? "The demo was updated" : "Try Harbor"}>
      <p>{over ? "Three hours have passed, and everything in it was deleted." : had ? "A new version was installed, and the open copies were deleted." : "Work in the back office of Tidewater, an invented company with four clubs and 1,200 members."}</p>
      {error !== undefined && <Failed error={error} />}
      {ways(had ? "Start a new copy" : "Start the demo")}
      <Facts rows={[
        ["Account", "None needed. You are signed in as Grace Lin, general manager."],
        ["Your copy", "Only you can see it. It is deleted after three hours."],
        ["Real members", "Do not enter or upload real people. This is a public demo."],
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
      <p role="status">{gone >= 60 ? "This is taking longer than usual. Harbor is still trying." : making ? "This takes a few seconds, or up to a minute when many people start at once." : "The database stops when nobody uses the demo. Starting it takes about 15 seconds, or up to a minute after a quiet day."}</p>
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
