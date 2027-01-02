import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { ask, Failure } from "../api";
import { fetch } from "../release";
import { countries, likelyCountry } from "../countries";
import { frontDoor, HOSTING, INSTALL, OURS } from "../hosting";
import { moment } from "../format";
import { Button, Choose, Dialog, Failed, Field, Labelled, List, Loading, Logo, TextButton, Tick } from "../ui";
import "./front.css";

type Team = { id: string; name: string; host: string; state: "making" | "open" | "closed"; step: "database" | "accounts" | "rest" | null; slow: boolean; ends_at: string | null };
type Standing = { email: string; base: string; teams: Team[]; may_make: boolean; terms: string | null };
type Opening = { open: boolean; terms: string | null; base: string };
type Form = { name: string; address: string; country: string; your_name: string; agreed: boolean };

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
      <main><h1 ref={heading} tabIndex={-1}>{title}</h1>{children}</main>
    </div>
  );
}

const useMe = (enabled = true) => useQuery({ queryKey: ["front"], queryFn: () => call<Standing>("GET", "session"), enabled, retry: false });
const signedOut = (error: unknown) => error instanceof Failure && error.status === 401;
const About = ({ email }: { email: string }) => {
  const client = useQueryClient();
  const leave = async () => { await call("DELETE", "session").catch(() => undefined); client.clear(); window.location.assign("/"); };
  return <p className="foot quiet">Signed in as {email}. <TextButton onClick={leave}>Sign out</TextButton></p>;
};

/** The address all teams share: prove your email, see your teams, go to one or make a new one. */
export const Front = () => (window.location.pathname.replace(/\/$/, "") === "/start" ? <Start /> : <Find />);

function Find() {
  const client = useQueryClient();
  // The code in a link is taken out of the address at once, so it is not left in the history.
  const [token] = useState(() => { const code = window.location.hash.slice(1); if (code) window.history.replaceState(null, "", "/"); return code; });
  const [error, setError] = useState<unknown>();
  const [arriving, setArriving] = useState(token !== "");
  const [waiting, setWaiting] = useState<Team>();
  const tried = useRef(false);
  useEffect(() => {
    if (!token || tried.current) return;
    tried.current = true;
    call("POST", "session", { token }).then(() => client.clear(), setError).finally(() => setArriving(false));
  }, [token, client]);
  const me = useMe(!arriving);
  if (arriving) return <Frame title="Signing you in"><p role="status" className="waiting"><span className="spinner" aria-hidden="true" />One moment.</p></Frame>;
  if (signedOut(me.error)) return <AskLink problem={error} />;
  if (me.error) return <Frame title="Harbor"><Failed error={me.error} again={() => me.refetch()} /></Frame>;
  if (!me.data) return <Frame title="Harbor"><Loading rows={3} /></Frame>;
  const foot = <About email={me.data.email} />;
  if (waiting) return <Waiting team={waiting} foot={foot} />;
  return <Teams teams={me.data.teams} mayMake={me.data.may_make} foot={foot} onWait={setWaiting} />;
}

const newTeam = () => window.location.assign("/start");

/** From nothing to a working Harbor, by oneself: the form, a code that proves the email, and the wait. */
function Start() {
  const client = useQueryClient();
  const [form, setForm] = useState<Form>(() => ({ name: "", address: "", country: likelyCountry(), your_name: "", agreed: false }));
  const [asked, setAsked] = useState<{ email: string; id: string }>();
  const [refused, setRefused] = useState<unknown>();
  const [made, setMade] = useState<Team>();
  const start = useQuery({ queryKey: ["start"], queryFn: () => call<Opening>("GET", "start"), retry: false });
  const me = useMe();
  const make = async () => {
    const team = await call<Team>("POST", "teams", form);
    client.setQueryData(["front", "team", team.id], team);
    setMade(team);
  };
  if (start.error) return <Frame title="Start with Harbor"><Failed error={start.error} again={() => start.refetch()} /></Frame>;
  if (me.error && !signedOut(me.error)) return <Frame title="Start with Harbor"><Failed error={me.error} again={() => me.refetch()} /></Frame>;
  if (!start.data || (!me.data && !me.error)) return <Frame title="Start with Harbor"><Loading rows={3} /></Frame>;
  const foot = me.data && <About email={me.data.email} />;
  if (made) return <Waiting team={made} foot={foot} />;
  if (!(me.data ? me.data.may_make : start.data.open)) return (
    <Frame title="By invitation">
      {start.data.base === OURS
        ? <p>To have your organization here, <a className="link" href="https://github.com/CoderHelm/harbor/issues/new?title=Hosting">ask us on GitHub</a>. That page is public, so don't include any member names.</p>
        : <p>To set up your organization here, ask the person who runs this server.</p>}
      <p>Or have Harbor in your own AWS account. <a className="link" href={INSTALL}>Host it yourself</a></p>
      <p>Were you invited, or is your organization here already? <a className="link" href="/">Sign in</a></p>
      {foot}
    </Frame>
  );
  if (asked) return (
    <Code
      asked={asked} onAgain={(id) => setAsked({ ...asked, id })} onBack={() => setAsked(undefined)}
      onProven={async () => {
        // Whatever is wrong with the form now is shown at the form.
        try { await make(); } catch (e) { setRefused(e); }
        await client.invalidateQueries({ queryKey: ["front"] });
        setAsked(undefined);
      }}
    />
  );
  return (
    <NewTeam
      form={form} setForm={setForm} base={start.data.base} terms={start.data.terms} proven={!!me.data} foot={foot} refused={refused}
      onDone={async (email) => { if (me.data) return make(); setAsked({ email, id: (await call<{ id: string }>("POST", "codes", { email })).id }); }}
    />
  );
}

function Code({ asked, onAgain, onBack, onProven }: { asked: { email: string; id: string }; onAgain: (id: string) => void; onBack: () => void; onProven: () => Promise<void> }) {
  const [code, setCode] = useState("");
  const [error, setError] = useState<unknown>();
  const [busy, setBusy] = useState(false);
  const [again, setAgain] = useState(false);
  const wrong = error instanceof Failure && error.field === "code" ? error.message : undefined;
  const send = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await call("POST", "session", { id: asked.id, code });
    } catch (e) { setError(e); setBusy(false); return; }
    await onProven();
  };
  const another = async () => {
    setError(undefined);
    try { onAgain((await call<{ id: string }>("POST", "codes", { email: asked.email })).id); setAgain(true); setCode(""); } catch (e) { setError(e); }
  };
  return (
    <Frame title="Check your email">
      <p role="status">We sent {again ? "a new code" : "a code"} to <strong>{asked.email}</strong>. It works for 20 minutes.</p>
      <form noValidate onSubmit={send}>
        <Field label="Code" inputMode="numeric" autoComplete="one-time-code" autoFocus maxLength={6} value={code} error={wrong} onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))} />
        {error !== undefined && !wrong && <Failed error={error} />}
        <div className="actions"><Button type="submit" kind="main" busy={busy}>Create organization</Button></div>
      </form>
      <p className="foot quiet">Didn't get it? Check your spam folder, or <TextButton onClick={another}>send another code</TextButton>.</p>
      <p className="quiet"><TextButton onClick={onBack}>Back</TextButton></p>
    </Frame>
  );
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
      <p>Didn't get it? Check your spam folder, or <TextButton onClick={() => setSent(undefined)}>use another email</TextButton>.</p>
    </Frame>
  );
  return (
    <Frame title="Sign in to Harbor">
      <p>We'll email you a link that opens your organization, so you don't have to remember its address.</p>
      <form noValidate onSubmit={send}>
        <Field label="Email" type="email" autoComplete="email" autoFocus value={email} error={field} onChange={(e) => setEmail(e.target.value)} />
        {error !== undefined && !field && <Failed error={error} />}
        <div className="actions"><Button type="submit" kind="main" busy={busy}>Email me a link</Button></div>
      </form>
    </Frame>
  );
}

function Teams({ teams, mayMake, foot, onWait }: { teams: Team[]; mayMake: boolean; foot: ReactNode; onWait: (team: Team) => void }) {
  const client = useQueryClient();
  const [error, setError] = useState<unknown>();
  const [closed, setClosed] = useState<Team>();
  const [busy, setBusy] = useState(false);
  const open = (team: Team) => {
    setError(undefined);
    if (team.state === "making") onWait(team);
    else if (team.ends_at) setClosed(team);
    else enter(team.id).catch(setError);
  };
  const back = async (team: Team) => {
    setBusy(true);
    try { await call("POST", `teams/${team.id}/open`, {}); await enter(team.id); } catch (e) { setError(e); setBusy(false); setClosed(undefined); client.invalidateQueries({ queryKey: ["front"] }); }
  };
  const words = { open: "Open", making: "Being set up", closed: "Closed" };
  if (!teams.length) return (
    <Frame title="No organizations yet">
      <p>{mayMake ? "There is no organization with your email." : "There is no organization with your email. Ask your administrator to invite you."}</p>
      {mayMake && <div className="actions"><Button kind="main" onClick={newTeam}>New organization</Button></div>}
      {foot}
    </Frame>
  );
  return (
    <Frame title="Your organizations">
      {error !== undefined && <Failed error={error} />}
      <div className="tidy">
        <List
          label="Your organizations" rows={teams} id={(t) => t.id} first="Organization" name={(t) => t.name} sub={(t) => t.host} open={open}
          columns={[{ name: "State", quiet: true, right: true, phone: true, cell: (t) => (t.state === "open" ? <span className="link" aria-hidden="true">Open</span> : words[t.state]) }]}
        />
      </div>
      {mayMake && <div className="actions"><Button onClick={newTeam}>New organization</Button></div>}
      {foot}
      {closed && (
        <Dialog title={`${closed.name} is closed`} onClose={() => setClosed(undefined)}>
          <p>Everything in it is deleted on {moment(closed.ends_at!)}. Until then an administrator can open it again.</p>
          <div className="actions end"><Button onClick={() => setClosed(undefined)}>Keep it closed</Button><Button kind="main" busy={busy} onClick={() => back(closed)}>Open it again</Button></div>
        </Dialog>
      )}
    </Frame>
  );
}

const enter = async (id: string) => { window.location.assign((await call<{ url: string }>("POST", `teams/${id}/enter`, {})).url); };

/** An address made from a name, such as tidewater-clubs from "Tidewater Clubs". */
const addressOf = (name: string) => name.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40).replace(/-+$/, "");

type Filling = { form: Form; setForm: (form: Form) => void; base: string; terms: string | null; proven: boolean; foot: ReactNode; refused: unknown; onDone: (email: string) => Promise<void> };
function NewTeam({ form, setForm, base, terms, proven, foot, refused, onDone }: Filling) {
  // Until somebody chooses an address it follows the name.
  const [chosen, setChosen] = useState(form.address !== addressOf(form.name));
  const [email, setEmail] = useState("");
  const [error, setError] = useState<unknown>(refused);
  const [busy, setBusy] = useState(false);
  const [asked, setAsked] = useState("");
  const [all] = useState(countries);
  useEffect(() => { const t = setTimeout(() => setAsked(form.address), 400); return () => clearTimeout(t); }, [form.address]);
  const free = useQuery({ queryKey: ["front", "address", asked], queryFn: () => call<{ address: string }>("GET", `addresses/${encodeURIComponent(asked)}`), enabled: asked.length > 2, retry: false });
  const set = (more: Partial<Form>) => { setError(undefined); setForm({ ...form, ...more }); };
  const wrong = (field: string) => (error instanceof Failure && error.field === field ? error.message : undefined);
  const settled = asked === form.address && asked.length > 2;
  const taken = settled && free.error instanceof Failure && free.error.field === "address" ? free.error.message : undefined;
  const go = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const empty = !form.name.trim() ? new Failure("Give a name.", 0, "name") : !form.your_name.trim() ? new Failure("Give your name.", 0, "your_name") : !form.country ? new Failure("Choose a country.", 0, "country") : terms && !form.agreed ? new Failure("Read the terms and agree to them first.", 0, "agreed") : undefined;
    setError(empty);
    if (empty || taken) return;
    setBusy(true);
    try { await onDone(email.trim()); } catch (e) { setError(e); setBusy(false); }
  };
  const fields = ["name", "address", "country", "your_name", "email", "agreed"];
  return (
    <Frame title={proven ? "New organization" : "Start with Harbor"}>
      <p>Your organization gets its own Harbor, with its own staff and members, for one club or many.</p>
      <form noValidate onSubmit={go}>
        <Field label="Name of your organization" autoComplete="organization" autoFocus value={form.name} error={wrong("name")} onChange={(e) => set({ name: e.target.value, ...(!chosen && { address: addressOf(e.target.value) }) })} />
        <Labelled label="Address" error={wrong("address") ?? taken} hint={settled && free.data ? "This address is free." : "Your staff sign in here. It cannot be changed later."}>
          {(its) => <div className="at"><input {...its} value={form.address} autoCapitalize="none" autoComplete="off" spellCheck={false} onChange={(e) => { setChosen(e.target.value !== ""); set({ address: e.target.value.trim().toLowerCase() }); }} /><span>.{base}</span></div>}
        </Labelled>
        <Choose label="Country" value={form.country} error={wrong("country")} onChange={(e) => set({ country: e.target.value })}><option value="">Choose</option>{all.map((c) => <option key={c.code} value={c.code}>{c.name}</option>)}</Choose>
        <Field label="Your name" autoComplete="name" value={form.your_name} error={wrong("your_name")} onChange={(e) => set({ your_name: e.target.value })} />
        {!proven && <Field label="Your email" type="email" autoComplete="email" hint="We'll send a code to this address." value={email} error={wrong("email")} onChange={(e) => { setError(undefined); setEmail(e.target.value); }} />}
        {terms && (
          <div>
            <Tick label={<span>I agree to the <a className="link" href={terms} target="_blank" rel="noreferrer">terms</a></span>} checked={form.agreed} aria-invalid={wrong("agreed") ? true : undefined} aria-describedby={wrong("agreed") ? "agreed-error" : undefined} onChange={(e) => set({ agreed: e.target.checked })} />
            {wrong("agreed") && <p id="agreed-error" className="problem">{wrong("agreed")}</p>}
          </div>
        )}
        {error !== undefined && !fields.some(wrong) && <Failed error={error} />}
        <div className="actions"><Button type="submit" kind="main" busy={busy}>{proven ? "Create organization" : "Continue"}</Button></div>
      </form>
      {foot ?? <p className="foot quiet">Is your organization here already? <a className="link" href="/">Sign in</a></p>}
    </Frame>
  );
}

/** Asks how far a new team is, and goes in when it is open. */
function Waiting({ team, foot }: { team: Team; foot: ReactNode }) {
  const [long, setLong] = useState(false);
  const [error, setError] = useState<unknown>();
  const going = useRef(false);
  const steps = [["database", "A database of its own"], ["accounts", "Sign in for your staff"], ["rest", "Opening it"]] as const;
  const now = useQuery({ queryKey: ["front", "team", team.id], queryFn: () => call<Team>("GET", `teams/${team.id}`), refetchInterval: (q) => (q.state.data?.state === "open" ? false : 2000), initialData: team, staleTime: 0 });
  useEffect(() => { const t = setTimeout(() => setLong(true), 150_000); return () => clearTimeout(t); }, []);
  const open = now.data.state === "open";
  const at = open ? steps.length : Math.max(0, steps.findIndex(([step]) => step === now.data.step));
  useEffect(() => {
    if (!open || going.current) return;
    going.current = true;
    enter(team.id).catch((e) => { going.current = false; setError(e); });
  }, [open, team.id]);
  return (
    <Frame title={`Setting up ${team.name}`}>
      {error !== undefined ? <Failed error={error} again={() => { setError(undefined); enter(team.id).catch(setError); }} /> : (
        <>
          <p role="status">{now.error ? "Harbor can't be reached right now. Setup continues on its own." : long || now.data.slow ? "This is taking longer than usual. Setup continues on its own." : "This takes a minute or two."} You can close this page. We email you when it is ready.</p>
          <ol className="making">
            {steps.map(([step, words], n) => <li key={step} aria-current={n === at ? "step" : undefined}><span>{words}</span>{n < at ? "Done" : n === at ? <span className="spinner" role="img" aria-label="Now" /> : <span className="quiet">Next</span>}</li>)}
          </ol>
        </>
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
    closed: ["This organization is closed", "Nobody can sign in here right now. Ask your administrator."],
    updating: ["Harbor is updating", "This takes a few minutes. This page will open when it's ready."],
    making: ["This organization is being set up", "This takes a minute. This page will open when it's ready."],
  }[HOSTING as string] ?? ["There is no organization here", "Check the address, or find your organization with your email."];
  return (
    <Frame title={title!}>
      <p role={again ? "status" : undefined}>{words}</p>
      {!again && <div className="ask"><div className="actions"><Button kind="main" onClick={() => window.location.assign(frontDoor())}>Find your organization</Button></div></div>}
    </Frame>
  );
}
