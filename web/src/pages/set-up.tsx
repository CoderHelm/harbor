import { queryOptions, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import { Link, useLocation, useParams } from "react-router";
import api, { ask, Failure, type Schemas } from "../api";
import { ago, date, many } from "../format";
import { useKept } from "../kept";
import { everywhere, type Session, useSession } from "../session";
import { Button, Columns, Empty, Facts, Failed, Icon, LinkButton, List, Loading, Now, Page, Problem, Section, TextButton } from "../ui";
import { DEMO } from "./demo";
import { Copy } from "./settings/parts";
import "./set-up.css";

type Step = Schemas["SetupStep"];
type Go = [to: string, words: string];

/** The name of each step, and where it is done. A part of a step can be done somewhere else. */
const known: Record<string, { name: string; to?: Go; parts?: Record<string, Go>; read?: Go }> = {
  address: { name: "Address and certificate" },
  alarms: { name: "Alarms", read: ["https://harborforclubs.com/docs/alarms/", "What Harbor raises an alarm for"] },
  backups: { name: "Backups" },
  password: { name: "Your password", to: ["/account", "Open your account"] },
  administrator: { name: "A second administrator", to: ["/settings/staff/invite", "Invite an administrator"], parts: { users: ["/settings/staff", "Open Staff"] } },
  sign_in: { name: "Staff sign-in", to: ["/settings/sign-in", "Connect a provider"], parts: { ways: ["/settings/sign-in", "Open Sign in"] } },
  club: { name: "Your first club", to: ["/settings/clubs/new", "Add a club"], parts: { hours: ["/settings/club-hours", "Write opening hours"] } },
  plans: { name: "Plans and prices", to: ["/plans", "Write a plan"], parts: { changes: ["/changes", "Open Approvals"], prices: ["/prices", "Set a price"] } },
  data: { name: "Your data", to: ["/move", "Bring your data"] },
  payments: { name: "Payment provider", to: ["/billing-setup/provider", "Open payment provider"], parts: { club: ["/settings/clubs/new", "Add a club"] } },
  test_payment: { name: "A test payment", to: ["/members/join", "Sell a membership"], parts: { payments: ["/payments", "Open Payments"] } },
  billing: { name: "Monthly billing", to: ["/billing-setup", "Choose the billing day"], parts: { club: ["/settings/clubs/new", "Add a club"], runs: ["/billing", "Open Billing runs"], clubs: ["/billing-setup/days", "Choose the billing day"] } },
  doors: { name: "Desks and doors", to: ["/access/doors", "Add a desk or a door"], parts: { club: ["/settings/clubs/new", "Add a club"], machines: ["/access/machines", "Open Machines"] } },
  pay_ways: { name: "Ways to pay", to: ["/sales?show=ways", "Choose ways to pay"], parts: { club: ["/settings/clubs/new", "Add a club"] } },
  papers: { name: "Waivers and contracts", to: ["/documents/texts", "Write a text"], parts: { texts: ["/documents/texts", "Open Texts"], rules: ["/documents/rules", "Choose who signs"] } },
  messages: { name: "Messages to members", to: ["/messages/setup", "Set up messages"], parts: { club: ["/settings/clubs/new", "Add a club"] } },
};
const groups: [name: string, codes: string[]][] = [
  ["Your AWS account", ["address", "alarms", "backups"]], ["Your people", ["password", "administrator", "sign_in"]], ["Your club", ["club", "plans", "data", "payments", "test_payment", "billing"]],
  ["Your front desk", ["doors", "pay_ways", "papers", "messages"]],
];
const nameOf = (code: string) => known[code]?.name ?? code;
const words: Record<string, string> = { done: "Done", todo: "To do", waiting: "Waiting", unknown: "Not known", not_yet: "Not possible yet" };
const goTo = (s: Step) => (s.part && known[s.code]?.parts?.[s.part]) || known[s.code]?.to;

const Standing = ({ of: s }: { of: Step }) => s.later ? <>For later</> : s.state === "wrong" ? <Problem>Needs attention</Problem> : <>{words[s.state] ?? s.state}</>;

const settled = (s: Step) => s.state === "done" || s.state === "not_yet";
/** Only AWS can say how these stand. */
const outside = (s: Step) => ["address", "alarms", "backups"].includes(s.code);

/** Whether somebody sees how far Harbor is set up. The demo is set up for everybody, and in an emergency only the sign-in is repaired. */
const maySetUp = (session?: Session) => !DEMO && !session?.emergency && everywhere(session, "settings.manage");
/**
 * How far Harbor is set up. A failure is an answer too, or a page that waits for it and then shows a part that asks again never ends.
 * So neither another try nor another part of the page asks at once. What asks again is `every`, a save, coming back to the window, and a press.
 */
const steps = queryOptions({ queryKey: ["setup"], queryFn: () => ask(api.GET("/v1/setup", { signal: AbortSignal.timeout(20_000) })), retry: false, retryOnMount: false });
export const useSetup = (every?: number) => {
  const session = useSession().data;
  return useQuery({ ...steps, enabled: maySetUp(session) && (every !== undefined || !session?.setup?.finished), staleTime: 0, refetchInterval: every });
};
/** The server writes a day as 2027-01-31, and everybody reads it as they are used to. */
const said = (text: string) => text.replace(/\b\d{4}-\d\d-\d\d\b/g, date);
const howFar = (all: Step[]) => `${all.filter((s) => s.state === "done").length} of ${many(all.length, "step")} are done.`;

/** How many steps are left that nobody put off, and whether every one is settled. It comes with who is signed in, so no page asks for it. */
export function useLeft() {
  const session = useSession(), known = session.data?.setup;
  // Only a new Harbor, where nothing has looked yet, is asked once.
  const looked = useQuery({ ...steps, enabled: maySetUp(session.data) && !known, staleTime: Infinity });
  if (!maySetUp(session.data)) return undefined;
  const its = looked.data?.steps.filter((s) => s.code !== "password");
  if (known && (!its || session.dataUpdatedAt > looked.dataUpdatedAt)) return known;
  return its && { left: its.filter((s) => s.on_today).length, finished: its.every(settled) };
}

/** How many steps are left, at the top of every page until there are none. */
export function StepsLeft() {
  const left = useLeft()?.left;
  return left ? <Link to="/set-up" className="steps-left">{many(left, "step")} left</Link> : null;
}

/** Every step on one page. The first that is not done is open, or the one in the address. */
export function SetUp() {
  const { step: asked } = useParams();
  const q = useSetup(10_000);
  // It is asked again by itself. Until that has an answer, the page still says what happened.
  if (!q.data) return <Page title="Set up Harbor">{q.isFetched ? <Failed error={new Failure("The steps could not be loaded. Try again.", 0)} again={() => q.refetch()} /> : <Loading rows={8} />}</Page>;
  const { steps, next } = q.data;
  if (asked && !steps.some((s) => s.code === asked)) {
    return <Page title="Set up Harbor"><Empty title="There is no such step here" action={<LinkButton to="/set-up">Go to the steps</LinkButton>} /></Page>;
  }
  const put = steps.filter((s) => s.later).length;
  return (
    <Page title="Set up Harbor" about={next ? `${howFar(steps)} Harbor checks each one by itself while this page is open.` : undefined}>
      {!next && (put
        ? <Now title={`${many(put, "step")} for later`}><p>Everything else is done. Open a step to take it up again.</p></Now>
        : <Now title="Harbor is set up"><p>This page is no longer in the menu. It comes back when a step needs somebody.</p></Now>)}
      <Guide key={asked} all={q.data} asked={asked} />
    </Page>
  );
}

function Guide({ all, asked }: { all: Schemas["Setup"]; asked?: string }) {
  const { steps, next } = all;
  const [open, setOpen] = useState(asked ?? next ?? undefined);
  // While the page is open AWS is asked every minute. However many have it open, the server passes on one. The answer comes with the steps.
  useQuery({
    queryKey: ["look-at-install"], enabled: all.can_look, refetchInterval: 60_000, retry: false,
    queryFn: async () => { await ask(api.POST("/v1/setup/look")); return true; },
  });
  return (
    <div className="guide">
      {groups.map(([name, codes]) => ({ name, its: steps.filter((s) => codes.includes(s.code)) })).filter((g) => g.its.length).map(({ name, its }) => (
        <section key={name} aria-label={name}>
          <header><h2>{name}</h2><p className="quiet">{its.every(settled) ? "Done" : `${its.filter(settled).length} of ${its.length} done`}</p></header>
          <ol>{its.map((s) => <One key={s.code} step={s} all={all} open={s.code === open} onOpen={setOpen} />)}</ol>
        </section>
      ))}
    </div>
  );
}

function One({ step: s, all, open, onOpen }: { step: Step; all: Schemas["Setup"]; open: boolean; onOpen: (code?: string) => void }) {
  const id = `step-${s.code}`, done = s.state === "done";
  return (
    <li className={open ? "open" : undefined}>
      <h3>
        <button type="button" aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => onOpen(open ? undefined : s.code)}>
          <span className={done ? "mark done" : "mark"} aria-hidden="true">{done ? <Icon name="check" size={14} /> : all.steps.indexOf(s) + 1}</span>
          <span className="name">{nameOf(s.code)}</span>
          {!open && <span className="found">{said(s.found)}</span>}
          <span className="standing"><Standing of={s} /></span>
          <Icon name="down" />
        </button>
      </h3>
      {open && <div id={id} className="inside"><Inside step={s} all={all} onOpen={onOpen} /></div>}
    </li>
  );
}

function Inside({ step: s, all, onOpen }: { step: Step; all: Schemas["Setup"]; onOpen: (code: string) => void }) {
  const client = useQueryClient();
  const go = goTo(s), read = known[s.code]?.read, { next } = all, fromAws = all.can_look && outside(s);
  const leave = useKept(
    (later: boolean, key) => ask(api.PUT("/v1/setup/steps/{step}", { params: { path: { step: s.code } }, headers: key, body: { later } })),
    (now, later) => { client.setQueryData(["setup"], now); if (later && now.next) onOpen(now.next); },
  );
  const look = useMutation({
    mutationFn: async () => {
      if (!fromAws) return ask(api.GET("/v1/setup"));
      await ask(api.POST("/v1/setup/look"));
      // The function that looks needs some seconds to start.
      for (let n = 0; n < 24; n++) {
        await new Promise((done) => setTimeout(done, 5000));
        const now = await ask(api.GET("/v1/setup"));
        if (now.checked_at !== all.checked_at) return now;
      }
      return undefined;
    },
    onSuccess: (now) => { if (now) client.setQueryData(["setup"], now); },
  });
  if (settled(s)) {
    return (
      <>
        <p>{said(s.found)}</p>
        {fromAws && <Checked at={all.checked_at} />}
        {next && <div className="actions"><Button kind="main" onClick={() => onOpen(next)}>Go on: {nameOf(next)}</Button></div>}
      </>
    );
  }
  const values = s.copy.length > 0 && <div className="to-copy">{s.copy.map((c) => <Copy key={c.name} label={c.name} text={c.value} />)}</div>;
  return (
    <>
      <p><strong>{said(s.found)}</strong></p>
      {s.mend && <p>{s.mend}</p>}
      {s.state !== "waiting" && values}
      {!s.may && <p className="quiet">You may not do this yourself. {s.who} can.</p>}
      {look.error && <Failed error={look.error} />}
      {leave.error && <Failed error={leave.error} />}
      <div className="actions">
        {s.may && go && <LinkButton kind="main" to={go[0]} state={{ setUp: s.code }}>{go[1]}</LinkButton>}
        {(!go || s.state === "waiting") && <Button busy={look.isPending} onClick={() => look.mutate()}>Check again</Button>}
        <TextButton disabled={leave.isPending} onClick={() => leave.mutate(!s.later)}>{s.later ? "Take it up again" : "Leave for later"}</TextButton>
        {read && <a className="link" href={read[0]} target="_blank" rel="noreferrer">{read[1]}</a>}
      </div>
      {fromAws && <Checked at={all.checked_at} />}
      <details open={s.late}>
        <summary>Not working?</summary>
        {s.state === "waiting" && values}
        <Facts rows={[["How long", s.takes], ["What to try", s.otherwise], ["Who can do it", s.who], ["Left for later", s.later && `${s.later.by ? `By ${s.later.by}, ` : ""}${ago(s.later.at)}`]]} />
      </details>
    </>
  );
}

/** When AWS was last looked at, or why there is no new answer. The page asks every minute, so an old one is on its way or did not come. */
function Checked({ at }: { at?: string | null }) {
  const [now, setNow] = useState(Date.now), [since] = useState(Date.now);
  useEffect(() => { const tick = setInterval(() => setNow(Date.now()), 5000); return () => clearInterval(tick); }, []);
  const last = at ? `The last answer is from ${ago(at)}.` : "";
  return (
    <p className="quiet" role="status">
      {at && now - Date.parse(at) < 150_000 ? `Checked ${ago(at)}.` : now - since < 150_000 ? `Harbor is asking AWS now. ${last}` : `AWS does not answer. ${last} Harbor asks again every minute.`}
    </p>
  );
}

/** What is left to set up, on the first page. Two steps stay in a line of their own until they are done. */
export function SetUpToday() {
  const setup = useSetup().data;
  if (!setup) return null;
  const { steps, next } = setup;
  const stay = steps.filter((s) => s.on_today && s.later);
  return (
    <>
      {next && <Now title="Set up Harbor" label="Set up Harbor" action={<LinkButton kind="main" to="/set-up">Go on</LinkButton>}><p>{howFar(steps)} Next: {nameOf(next)}.</p></Now>}
      {stay.length > 0 && <Section title="Left for later"><List label="Left for later" rows={stay} id={(s) => s.code} to={(s) => `/set-up/${s.code}`} name={(s) => nameOf(s.code)} sub={(s) => s.found} columns={[{ name: "State", quiet: true, right: true, phone: true, cell: (s) => (s.state === "wrong" ? <Problem>Needs attention</Problem> : words[s.state]) }]} /></Section>}
    </>
  );
}

/** The first page of a Harbor with nobody in it is the guide itself. */
export function FirstDay({ name, beside }: { name: string; beside?: ReactNode }) {
  const all = useSetup(10_000).data;
  if (!all) return null;
  return (
    <Page title={`Welcome to ${name}`} about="Harbor checks each step by itself, and any of them can wait. Nothing you bring in is saved until you have looked at it.">
      {beside ? <Columns aside={beside}><Guide all={all} /></Columns> : <Guide all={all} />}
    </Page>
  );
}

const KEY = "harbor-set-up";
/** Above the page that a step led to, the way back to it. */
export function SettingUp() {
  const { pathname, state } = useLocation();
  const [code, setCode] = useState(() => sessionStorage.getItem(KEY));
  const from = (state as { setUp?: string } | null)?.setUp;
  const there = pathname === "/" || pathname.startsWith("/set-up");
  useEffect(() => {
    if (from) { sessionStorage.setItem(KEY, from); setCode(from); }
    else if (there) { sessionStorage.removeItem(KEY); setCode(null); }
  }, [from, there]);
  return !code || there ? null : <Back code={code} onClose={() => { sessionStorage.removeItem(KEY); setCode(null); }} />;
}

function Back({ code, onClose }: { code: string; onClose: () => void }) {
  // Whoever is at a step sees it leave the count where they finish it, not when they come back.
  useSetup(10_000);
  return (
    <div className="demo-bar" role="region" aria-label="Set up Harbor">
      <div className="wide">
        <p>Setting up: {nameOf(code)}</p>
        <Link className="link" to={`/set-up/${code}`}>Back to the steps</Link>
        <TextButton onClick={onClose}>Close</TextButton>
      </div>
    </div>
  );
}
