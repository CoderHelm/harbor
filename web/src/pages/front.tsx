import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { ask, Failure } from "../api";
import { countries, likelyCountry } from "../countries";
import { frontDoor, HOSTING } from "../hosting";
import { Button, Choose, Failed, Field, Labelled, List, Loading, Logo, TextButton } from "../ui";
import "./front.css";

type Team = { id: string; name: string; host: string; state: "making" | "open" | "closed" };
type Standing = { email: string; base: string; teams: Team[] };

/** These are not in the published API, because only a server with many teams has them. */
async function call<T>(method: string, path: string, body?: object): Promise<T> {
  return ask(fetch(`/v1/hosting/${path}`, { method, headers: { "x-harbor-request": "1", "content-type": "application/json" }, body: body && JSON.stringify(body) }).then(async (response) => {
    const data = (await response.json().catch(() => undefined)) as T;
    return { response, data, error: data };
  }));
}

function Frame({ title, children }: { title: string; children: ReactNode }) {
  const heading = useRef<HTMLHeadingElement>(null);
  const first = useRef(true);
  useEffect(() => {
    document.title = `${title} · Harbor`;
    if (first.current) first.current = false;
    else heading.current?.focus();
  }, [title]);
  return (
    <div className="front">
      <header className="bar"><div className="wide"><Logo /></div></header>
      <main className="wide"><h1 ref={heading} tabIndex={-1}>{title}</h1>{children}</main>
    </div>
  );
}

/** The address all teams share: prove your email, see your teams, go to one or make a new one. */
export function Front() {
  const client = useQueryClient();
  // The code in a link is taken out of the address at once, so it is not left in the history.
  const [token] = useState(() => { const code = window.location.hash.slice(1); if (code) window.history.replaceState(null, "", "/"); return code; });
  const [error, setError] = useState<unknown>();
  const [arriving, setArriving] = useState(token !== "");
  const [making, setMaking] = useState(false);
  const [waiting, setWaiting] = useState<Team>();
  const tried = useRef(false);
  useEffect(() => {
    if (!token || tried.current) return;
    tried.current = true;
    call("POST", "session", { token }).then(() => client.clear(), setError).finally(() => setArriving(false));
  }, [token, client]);
  const me = useQuery({ queryKey: ["front"], queryFn: () => call<Standing>("GET", "session"), enabled: !arriving, retry: false });
  const leave = async () => { await call("DELETE", "session").catch(() => undefined); client.clear(); window.location.assign("/"); };

  if (arriving) return <Frame title="Signing you in"><p role="status" className="waiting"><span className="spinner" aria-hidden="true" />One moment.</p></Frame>;
  if (me.error instanceof Failure && me.error.status === 401) return <AskLink problem={error} />;
  if (me.error) return <Frame title="Harbor"><Failed error={me.error} again={() => me.refetch()} /></Frame>;
  if (!me.data) return <Frame title="Harbor"><Loading rows={3} /></Frame>;
  const { email, base, teams } = me.data;
  const foot = <p className="foot quiet">Signed in as {email}. <TextButton onClick={leave}>Sign out</TextButton></p>;
  if (waiting) return <Waiting team={waiting} foot={foot} />;
  if (making || !teams.length) return <NewTeam base={base} foot={foot} onMade={setWaiting} onBack={teams.length ? () => setMaking(false) : undefined} />;
  return <Teams teams={teams} foot={foot} onNew={() => setMaking(true)} onWait={setWaiting} />;
}

function AskLink({ problem }: { problem?: unknown }) {
  const [email, setEmail] = useState("");
  const [sent, setSent] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(problem);
  const field = error instanceof Failure && error.field === "email" ? error.message : undefined;
  const send = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await call("POST", "links", { email });
      setSent(email.trim());
    } catch (e) { setError(e); }
    setBusy(false);
  };
  if (sent) return (
    <Frame title="Check your email">
      <p>We sent a link to <strong>{sent}</strong>. It works once, for 20 minutes.</p>
      <p>Nothing there? Look in the spam folder, or <TextButton onClick={() => setSent(undefined)}>use another email</TextButton>.</p>
    </Frame>
  );
  return (
    <Frame title="Sign in to Harbor">
      <p>We email you a link. It opens your teams, or lets you make a new one.</p>
      <form noValidate onSubmit={send}>
        <Field label="Email" type="email" autoComplete="email" autoFocus value={email} error={field} onChange={(e) => setEmail(e.target.value)} />
        {error !== undefined && !field && <Failed error={error} />}
        <div className="actions"><Button type="submit" kind="main" busy={busy}>Email me a link</Button></div>
      </form>
    </Frame>
  );
}

function Teams({ teams, foot, onNew, onWait }: { teams: Team[]; foot: ReactNode; onNew: () => void; onWait: (team: Team) => void }) {
  const [error, setError] = useState<unknown>();
  const open = (team: Team) => {
    setError(undefined);
    if (team.state === "making") onWait(team);
    else enter(team.id).catch(setError);
  };
  const words = { open: "Open", making: "Being made", closed: "Closed" };
  return (
    <Frame title="Your teams">
      {error !== undefined && <Failed error={error} />}
      <div className="tidy">
        <List
          label="Your teams" rows={teams} id={(t) => t.id} first="Team" name={(t) => t.name} sub={(t) => t.host} open={open}
          columns={[{ name: "State", quiet: true, right: true, phone: true, cell: (t) => (t.state === "open" ? <span className="link" aria-hidden="true">Open</span> : words[t.state]) }]}
        />
      </div>
      <div className="actions"><Button onClick={onNew}>New team</Button></div>
      {foot}
    </Frame>
  );
}

const enter = async (id: string) => { window.location.assign((await call<{ url: string }>("POST", `teams/${id}/enter`, {})).url); };

/** An address made from a name, such as tidewater-clubs from "Tidewater Clubs". */
const addressOf = (name: string) => name.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40).replace(/-+$/, "");

function NewTeam({ base, foot, onMade, onBack }: { base: string; foot: ReactNode; onMade: (team: Team) => void; onBack?: () => void }) {
  const [form, setForm] = useState({ name: "", address: "", country: likelyCountry(), your_name: "" });
  // Until somebody chooses an address it follows the name.
  const [chosen, setChosen] = useState(false);
  const [error, setError] = useState<unknown>();
  const [busy, setBusy] = useState(false);
  const [asked, setAsked] = useState("");
  const [all] = useState(countries);
  useEffect(() => { const t = setTimeout(() => setAsked(form.address), 400); return () => clearTimeout(t); }, [form.address]);
  const free = useQuery({ queryKey: ["front", "address", asked], queryFn: () => call<{ address: string }>("GET", `addresses/${encodeURIComponent(asked)}`), enabled: asked.length > 2, retry: false });
  const set = (more: Partial<typeof form>) => { setError(undefined); setForm({ ...form, ...more }); };
  const wrong = (field: string) => (error instanceof Failure && error.field === field ? error.message : undefined);
  const settled = asked === form.address && asked.length > 2;
  const taken = settled && free.error instanceof Failure && free.error.field === "address" ? free.error.message : undefined;
  const make = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(undefined);
    try {
      onMade(await call<Team>("POST", "teams", form));
    } catch (e) { setError(e); setBusy(false); }
  };
  const fields = ["name", "address", "country", "your_name"];
  return (
    <Frame title="New team">
      <p>A team is your organization, with one club or many. It has its own staff and its own members.</p>
      <form noValidate onSubmit={make}>
        <Field label="Name of your organization" autoComplete="organization" autoFocus value={form.name} error={wrong("name")} onChange={(e) => set({ name: e.target.value, ...(!chosen && { address: addressOf(e.target.value) }) })} />
        <Labelled label="Address" error={wrong("address") ?? taken} hint={settled && free.data ? "This address is free." : "Your staff sign in here. It cannot be changed later."}>
          {(its) => <div className="at"><input {...its} value={form.address} autoCapitalize="none" autoComplete="off" spellCheck={false} onChange={(e) => { setChosen(e.target.value !== ""); set({ address: e.target.value.trim().toLowerCase() }); }} /><span>.{base}</span></div>}
        </Labelled>
        <Choose label="Country" value={form.country} error={wrong("country")} onChange={(e) => set({ country: e.target.value })}><option value="">Choose a country</option>{all.map((c) => <option key={c.code} value={c.code}>{c.name}</option>)}</Choose>
        <Field label="Your name" autoComplete="name" value={form.your_name} error={wrong("your_name")} onChange={(e) => set({ your_name: e.target.value })} />
        {error !== undefined && !fields.some(wrong) && <Failed error={error} />}
        <div className="actions">{onBack && <Button onClick={onBack}>Cancel</Button>}<Button type="submit" kind="main" busy={busy}>Make team</Button></div>
      </form>
      {foot}
    </Frame>
  );
}

/** Asks how far a new team is, and goes in when it is open. */
function Waiting({ team, foot }: { team: Team; foot: ReactNode }) {
  const [long, setLong] = useState(false);
  const [error, setError] = useState<unknown>();
  const going = useRef(false);
  const now = useQuery({ queryKey: ["front", "team", team.id], queryFn: () => call<Team>("GET", `teams/${team.id}`), refetchInterval: (q) => (q.state.data?.state === "open" ? false : 2000), initialData: team, staleTime: 0 });
  useEffect(() => { const t = setTimeout(() => setLong(true), 30_000); return () => clearTimeout(t); }, []);
  const open = now.data.state === "open";
  useEffect(() => {
    if (!open || going.current) return;
    going.current = true;
    enter(team.id).catch((e) => { going.current = false; setError(e); });
  }, [open, team.id]);
  return (
    <Frame title={`Making ${team.name}`}>
      {error !== undefined ? <Failed error={error} again={() => { setError(undefined); enter(team.id).catch(setError); }} /> : (
        <p role="status" className="waiting"><span className="spinner" aria-hidden="true" />{long ? "This takes longer than usual. You can close this page: we email you when it is ready." : "This takes a few seconds."}</p>
      )}
      {foot}
    </Frame>
  );
}

/** An address without a team that can be used now. */
export function NoTeam() {
  const again = HOSTING === "updating" || HOSTING === "making";
  useEffect(() => { if (!again) return; const t = setTimeout(() => window.location.reload(), 10_000); return () => clearTimeout(t); }, [again]);
  const [title, words] = {
    closed: ["This team is closed", "Nobody can sign in here now. Ask whoever looks after your team."],
    updating: ["Harbor is updating", "This takes a few minutes. The page opens by itself when it is done."],
    making: ["This team is being made", "This takes a minute. The page opens by itself when it is done."],
  }[HOSTING as string] ?? ["There is no team here", "Check the address, or find your team by your email."];
  return (
    <Frame title={title!}>
      <p role={again ? "status" : undefined}>{words}</p>
      {!again && <div className="ask"><div className="actions"><Button kind="main" onClick={() => window.location.assign(frontDoor())}>Find your team</Button></div></div>}
    </Frame>
  );
}
