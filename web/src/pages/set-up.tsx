import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import { Link, useLocation, useParams } from "react-router";
import api, { ask, type Schemas } from "../api";
import { ago, many } from "../format";
import { everywhere, type Session, useSession } from "../session";
import { Button, Columns, Empty, Facts, Failed, LinkButton, List, Loading, Now, Page, Problem, Section, TextButton } from "../ui";
import { DEMO } from "./demo";
import "./set-up.css";

type Step = Schemas["SetupStep"];
type Go = [to: string, words: string];

/** The name of each step, what it is for, and where it is done. A part of a step can be done somewhere else. */
const known: Record<string, { name: string; about: string; to?: Go; parts?: Record<string, Go> }> = {
  password: { name: "Your password", about: "The link that let you in works once. From then on you sign in with a password.", to: ["/account", "Open your account"] },
  address: { name: "Address and certificate", about: "Where your staff and your members find Harbor." },
  administrator: { name: "A second administrator", about: "Nobody is locked out when one of you loses a phone or leaves.", to: ["/settings/staff/invite", "Invite an administrator"], parts: { users: ["/settings/staff", "Open Users"] } },
  sign_in: { name: "Staff sign-in", about: "Microsoft, Okta or Google, so nobody has one more password.", to: ["/settings/sign-in", "Connect a provider"], parts: { ways: ["/settings/sign-in", "Open Sign-in"] } },
  alarms: { name: "Alarms", about: "An email when Harbor fails, before your members call." },
  backups: { name: "Backups", about: "A copy of everything, so that a mistake can be undone." },
  club: { name: "Your first club", about: "Its country, currency, time zone and opening hours.", to: ["/settings/clubs/new", "Add a club"], parts: { hours: ["/website/club_details", "Write opening hours"] } },
  plans: { name: "Plans and prices", about: "What people join, and what it costs at each club.", to: ["/plans", "Write a plan"], parts: { changes: ["/changes", "Open Changes"], prices: ["/prices", "Set a price"] } },
  data: { name: "Your data", about: "People, memberships and what they pay, from your old system.", to: ["/move", "Bring your data"] },
  payments: { name: "Payment provider", about: "It takes card and bank payments. Harbor never sees a card number.", to: ["/billing-setup/provider", "Open payment provider"], parts: { club: ["/set-up/club", "Go to your first club"] } },
  test_payment: { name: "A test payment", about: "One payment there and back, before a member pays.", to: ["/members/join", "Sell a membership"], parts: { payments: ["/payments", "Open Payments"] } },
  website: { name: "Members’ website", about: "Pages, news and hours that your website and app show.", to: ["/website/page", "Write a page"] },
};
const nameOf = (code: string) => known[code]?.name ?? code;
const words: Record<string, string> = { done: "Done", todo: "To do", waiting: "Waiting", unknown: "Not known", not_yet: "Not possible yet" };
const goTo = (s: Step) => (s.part && known[s.code]?.parts?.[s.part]) || known[s.code]?.to;

const Standing = ({ of: s }: { of: Step }) => s.later ? <>For later</> : s.state === "wrong" ? <Problem>Needs attention</Problem> : <>{words[s.state] ?? s.state}</>;

/** Whether somebody sees how far Harbor is set up. The demo is set up for everybody. */
const maySetUp = (session?: Session) => !DEMO && everywhere(session, "settings.manage");
export const useSetup = () => {
  const session = useSession().data;
  return useQuery({ enabled: maySetUp(session), queryKey: ["setup"], queryFn: () => ask(api.GET("/v1/setup")), staleTime: 0 });
};
const howFar = (all: Step[]) => `${all.filter((s) => s.state === "done").length} of ${many(all.length, "step")} are done.`;

const Steps = ({ steps, current }: { steps: Step[]; current?: string }) => (
  <List
    label="Steps" first="Step" rows={steps} id={(s) => s.code} current={current} to={(s) => `/set-up/${s.code}`} name={(s) => nameOf(s.code)} sub={current ? undefined : (s) => s.found}
    columns={[...(current ? [] : [{ name: "Who can do it", cell: (s: Step) => s.state === "done" || s.state === "not_yet" ? "" : s.who }]), { name: "State", quiet: true, right: true, phone: true, cell: (s) => <Standing of={s} /> }]}
  />
);

/** One step on a screen, with all of them beside it. Without a name in the address it is the first that is not done. */
export function SetUp() {
  const { step: asked } = useParams();
  const q = useSetup();
  if (q.error) return <Page title="Set up Harbor"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Set up Harbor"><Loading rows={8} /></Page>;
  const { steps, next } = q.data;
  const step = steps.find((s) => s.code === (asked ?? next));
  if (!step) {
    return (
      <Page title="Set up Harbor" about={asked ? undefined : howFar(steps)}>
        {asked ? <Empty title="There is no such step here" action={<LinkButton to="/set-up">Go to the steps</LinkButton>} /> : <div className="set-up-steps"><Steps steps={steps} /></div>}
      </Page>
    );
  }
  return (
    <Page title="Set up Harbor" about={howFar(steps)}>
      <Columns aside={<div className="set-up-steps"><Steps steps={steps} current={step.code} /></div>}><One key={step.code} step={step} all={q.data} /></Columns>
    </Page>
  );
}

const outside = ["address", "alarms", "backups"];

function One({ step: s, all }: { step: Step; all: Schemas["Setup"] }) {
  const client = useQueryClient();
  const { steps } = all, at = steps.indexOf(s), after = steps[at + 1], go = goTo(s);
  const settled = s.state === "done" || s.state === "not_yet";
  const leave = useMutation({
    mutationFn: (later: boolean) => ask(api.PUT("/v1/setup/steps/{step}", { params: { path: { step: s.code } }, body: { later } })),
    onSuccess: (now) => client.setQueryData(["setup"], now),
  });
  const look = useMutation({
    mutationFn: async () => {
      if (all.can_look && outside.includes(s.code)) {
        await ask(api.POST("/v1/setup/look"));
        // The function that looks needs some seconds to start.
        for (let n = 0; n < 24; n++) {
          await new Promise((done) => setTimeout(done, 5000));
          const now = await ask(api.GET("/v1/setup"));
          if (now.checked_at !== all.checked_at) return now;
        }
        return undefined;
      }
      return ask(api.GET("/v1/setup"));
    },
    onSuccess: (now) => { if (now) client.setQueryData(["setup"], now); },
  });
  const forward = after && <LinkButton kind={settled ? "main" : "plain"} to={`/set-up/${after.code}`}>Next: {nameOf(after.code)}</LinkButton>;
  return (
    <Section title={nameOf(s.code)} aside={<span className="quiet">Step {at + 1} of {steps.length}</span>}>
      <p className="set-up-about">{known[s.code]?.about}</p>
      <Facts rows={[
        ["Status", <><strong><Standing of={s} /></strong><br />{s.found}</>], ["What to do", s.mend], ["Time", !settled && s.takes], ["If nothing happens", !settled && s.otherwise], ["Who can do it", !settled && s.who],
        ["Last checked", outside.includes(s.code) && all.checked_at && ago(all.checked_at)], ["Left for later", s.later && `${s.later.by ? `By ${s.later.by}, ` : ""}${ago(s.later.at)}`],
      ]} />
      {!settled && !s.may && <p className="part quiet">You may not do this yourself. Ask somebody who can.</p>}
      {look.error && <Failed error={look.error} />}
      {leave.error && <Failed error={leave.error} />}
      <div className="actions part">
        {!settled && s.may && go && <LinkButton kind="main" to={go[0]} state={{ setUp: s.code }}>{go[1]}</LinkButton>}
        {!settled && (!go || s.state === "waiting" || outside.includes(s.code)) && <Button kind={go && s.may ? "plain" : "main"} busy={look.isPending} onClick={() => look.mutate()}>Check again</Button>}
        {settled ? forward : <Button busy={leave.isPending} onClick={() => leave.mutate(!s.later)}>{s.later ? "Take it up again" : "Leave for later"}</Button>}
        {!settled && after && <Link className="link" to={`/set-up/${after.code}`}>Next: {nameOf(after.code)}</Link>}
      </div>
      {outside.includes(s.code) && all.can_look && <p role="status" className="quiet">{look.isPending ? "Harbor is asking AWS. It waits up to two minutes, and you can go on with another step." : look.isSuccess && !look.data && "AWS has not answered in two minutes. Harbor asks again by itself every hour, so come back later."}</p>}
    </Section>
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

/** The first page of a Harbor with nobody in it. */
export const FirstDay = ({ name, setup, beside }: { name: string; setup: Schemas["Setup"]; beside?: ReactNode }) => {
  const list = <div className="set-up-steps"><h2 className="hidden">Steps</h2><Steps steps={setup.steps} /></div>;
  return (
    <Page title={`Welcome to ${name}`} about="Each step is checked, and any of them can wait. Nothing you bring in is saved until you have looked at it." actions={<LinkButton kind="main" to="/set-up">{setup.steps.some((s) => s.state === "done") ? "Go on" : "Begin"}</LinkButton>}>
      {beside ? <Columns aside={beside}>{list}</Columns> : list}
    </Page>
  );
};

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
  if (!code || there) return null;
  return (
    <div className="demo-bar" role="region" aria-label="Set up Harbor">
      <div className="wide">
        <p>Setting up: {nameOf(code)}</p>
        <Link className="link" to={`/set-up/${code}`}>Back to the steps</Link>
        <TextButton onClick={() => { sessionStorage.removeItem(KEY); setCode(null); }}>Close</TextButton>
      </div>
    </div>
  );
}

