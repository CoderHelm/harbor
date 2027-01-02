import { useQuery } from "@tanstack/react-query";
import api, { ask, type Schemas } from "../../api";
import { useZone } from "../../club";
import { count, date, dayIn, many, money, month, monthName, soonIn } from "../../format";
import { useGoAfter } from "../../kept";
import { type Action, Button, type Col, Failed, Icon, LinkButton, List, Loading, Menu, Now, Page, Problem, Section } from "../../ui";
import { hasNext, LateMonths, NextRun, PricesOf } from "./by-itself";
import { NobodyCharges } from "./nobody";
import { type ClubLine, OneClub, less, useCan, useDo, WhoCan, Wrong } from "./shared";

export const runWord: Record<string, string> = { previewing: "Being worked out", ready: "Ready to look at", running: "Billing now", paused: "Paused", done: "Done", failed: "Could not be worked out", dropped: "Dropped" };
export const alive = (state: string) => ["previewing", "ready", "running", "paused"].includes(state);

/** How a run stands, in a table. One that Harbor starts by itself only waits for somebody when something is wrong. `brief` keeps it to one line. */
function Stands({ run: r, paused, brief }: { run: Schemas["RunRow"]; paused?: boolean; brief?: boolean }) {
  const zone = useZone(r.club_id);
  if (!r.by_itself || r.state !== "ready" || !r.due_at) return <>{runWord[r.state] ?? r.state}</>;
  const why = r.stopped?.split("\n").join(" ") ?? (r.needs_approval && !r.approved_by ? "Somebody has to approve it." : undefined);
  if (why) return <><Problem>Waits for you</Problem>{!brief && <small>{why}</small>}</>;
  return paused ? <>Paused<small>Harbor does not start it</small></> : <>{zone ? `Starts ${soonIn(r.due_at, zone)}` : "Starts soon"}{!brief && <small>Automatic</small>}</>;
}

/** With all clubs chosen: what waits for somebody at each, and how its last run went. */
const first = (c: ClubLine) => {
  const run = c.run?.left_over ?? 0;
  return [...waiting(c), { n: c.late, say: n(c.late, "payment in no payout yet", "payments in no payout yet") }, { n: run, say: n(run, "payer to look at in the newest run", "payers to look at in the newest run") }].find((w) => w.n > 0)?.say;
};
const newest = {
  sort: "-waits,name",
  views: [{ id: "all", name: "All" }, { id: "waiting", name: "To decide", empty: "No clubs need a decision", where: ["waits:empty:no"] }],
  columns: [
    { key: "waits", name: "Waiting", width: 90, right: true, sort: "waits", cell: (c) => (c.waits ? count(c.waits) : null) },
    { key: "first", name: "What to look at first", width: 330, cell: (c) => first(c) ?? <span className="quiet">Nothing</span>, phone: "below" },
    { key: "month", name: "Last run", width: 160, spare: 2, held: (c) => c.run, cell: ({ run }) => (run ? month(run.period_start, true) : <span className="quiet">None yet</span>) },
    { key: "state", name: "Status", width: 180, held: (c) => c.run, cell: ({ run }) => run && <span className={run.state === "done" ? "quiet" : run.state === "failed" ? "late" : "stands"}><Stands run={run} brief /></span> },
    { key: "payers", name: "Payers", width: 100, spare: 1, right: true, held: (c) => c.run, cell: ({ run }) => run && count(run.payers) },
    { key: "total", name: "Total", width: 150, right: true, held: (c) => c.run, cell: ({ run }) => run && money(run.total_minor, run.currency), phone: "right" },
  ] satisfies Col<ClubLine>[],
};

/** The runs of a club, and what waits for somebody. */
export const Runs = () => <OneClub title="Billing runs" every={newest}>{(club) => <Those key={club.id} club={club} />}</OneClub>;

function Those({ club }: { club: Schemas["Club"] }) {
  const go = useGoAfter(), can = useCan(club.id);
  const q = useQuery({ queryKey: ["billing", "overview", club.id], queryFn: () => ask(api.GET("/v1/billing", { params: { query: { club_id: club.id } } })), refetchInterval: (it) => (it.state.data?.runs.some((r) => ["running", "previewing"].includes(r.state)) ? 3000 : false) });
  const look = useDo((next: { month: string; compare: boolean }, key) => ask(api.POST("/v1/billing/runs", { headers: key, body: { club_id: club.id, month: next.month, compare: next.compare, needs_approval: false } })), (run) => go(`/billing/${run.id}`, "The billing run is being worked out."));
  if (q.error) return <Page title="Billing runs"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Billing runs"><Loading rows={8} /></Page>;
  const b = q.data, live = b.runs.find((r) => r.kind === "bill" && alive(r.state)), newest = b.runs.find((r) => r.kind === "bill" && r.started_at && !r.rest_of), below = newest?.far_below ? newest : undefined;
  // While Harbor bills by itself nobody has to work a month out. What it has ready is said on top.
  const itself = b.by_itself.bills && !b.by_itself.not_yet, said = live?.by_itself && live.state === "ready";
  const ask_ = (compare: boolean) => { if (!look.isPending) look.mutate({ month: b.next_month, compare }); };
  const named = month(b.next_month, true), onTop = hasNext(b.by_itself, live);
  const undecided = b.by_itself.bills === null || b.by_itself.bills === undefined;
  const more = (also: Action[]) => can("billing.write") && <Menu label="More" look="button plain icon-only" words={<Icon name="more" size={18} />} items={[...also, { name: "Compare with another system", do: () => ask_(true) }]} />;
  return (
    <Page title="Billing runs" about={club.name} actions={can("billing.write") && !onTop &&
      <>
        {!live && !itself && <Button kind={undecided ? "plain" : "main"} busy={look.isPending} onClick={() => ask_(false)}>Work out {named}</Button>}
        {more([])}
      </>
    }>
      <WhoCan to={live ? "compare a month with another system" : `work out ${named}`} needs={["billing.write"]} club={club.id} />
      <Wrong error={look.error} />
      <LateMonths plan={b.by_itself} />
      <NextRun plan={b.by_itself} club={club} live={live} more={more} waits={[{ n: b.debts }, ...waiting(b)].reduce((s, w) => s + w.n, 0)} />
      <PricesOf id={(said ? live : newest)?.id} />
      {!b.has_provider && <Now title="No payment provider is switched on" action={can("settings.manage") && <LinkButton to="/billing-setup/provider">Set one up</LinkButton>}><p>Members can be billed, but no card or bank account can be charged.</p><WhoCan to="set one up" needs={["settings.manage"]} club={club.id} /></Now>}
      {b.nobody_charges && <NobodyCharges of={b.nobody_charges} />}
      {b.returns && <Now problem title={b.returns.over ? "Too many bank debits come back" : "Many bank debits come back"}><p>Of {many(b.returns.debits, "debit")} in 60 days, {count(b.returns.unauthorized)} came back because the payer did not agree, {count(b.returns.administrative)} because the account is closed or wrong, and {count(b.returns.returned)} in all. The bank network allows 0.5, 3 and 15 percent.</p></Now>}
      {live && !said && <Now title={`${month(live.period_start, true)}: ${(runWord[live.state] ?? live.state).toLowerCase()}`} action={<LinkButton kind="main" to={`/billing/${live.id}`}>{live.state === "running" ? "Watch it" : "Open it"}</LinkButton>}><p>{money(live.total_minor, live.currency)} for {count(live.payers)} payers{live.state === "ready" || live.state === "previewing" ? ". Nobody has been billed yet." : "."}</p>{live.failure && <p>{live.failure}</p>}</Now>}
      {below && <Now title={`${month(below.period_start, true)} came to far less than the month before`} action={<LinkButton to={`/billing/${below.id}`}>Open it</LinkButton>}><p>{below.far_below}</p></Now>}
      <Section title="Needs attention"><Waiting overview={b} /></Section>
      <Section title="Runs">
        {!b.runs.length ? <p className="quiet">None yet. Working a month out bills nobody.</p> : (
          <List headed label="Runs" first="Month" rows={b.runs} id={(r) => r.id} to={(r) => `/billing/${r.id}`} name={(r) => month(r.period_start, true)} sub={(r) => (r.kind === "compare" ? "Only to compare" : r.started_by ? `${r.rest_of ? "Payers set aside before. " : ""}Started by ${r.started_by}` : null)} columns={[
            { name: "Status", cell: (r) => <><Stands run={r} paused={Boolean(b.by_itself.paused_at)} />{r.left_over ? <small><Problem>{count(r.left_over)} to look at</Problem></small> : null}</> },
            { name: "Finished", cell: (r) => r.finished_at && date(dayIn(r.finished_at, club.time_zone)) },
            { name: "Payers", right: true, cell: (r) => count(r.payers) },
            { name: "Total", right: true, phone: true, cell: (r) => <>{money(r.total_minor, r.currency)}{less(r) && <small>{money(r.charged_minor!, r.currency)} charged</small>}{r.not_billed_minor > 0 && <small>{money(r.not_billed_minor, r.currency)} not billed</small>}</> },
          ]} />
        )}
      </Section>
    </Page>
  );
}

type Thing = { say: string; to: string; more?: string; n: number };
const n = (many: number, one: string, more: string) => `${count(many)} ${many === 1 ? one : more}`;

/** What waits for somebody at a club. */
function waiting(b: Pick<Schemas["Waits"], "needs_person" | "answer_soon" | "waits_long" | "decide" | "write_offs" | "unanswered" | "look" | "unmatched" | "stopped"> & { left_out: Schemas["LeftOutOfRun"][]; no_last_day: number }) {
  const all: Thing[] = [
    { n: b.stopped, say: n(b.stopped, "billing run waits for a person", "billing runs wait for a person"), to: "/billing" },
    ...b.left_out.map((l) => ({ n: l.payers, say: `${n(l.payers, "payer was", "payers were")} not billed for ${monthName(l.month)}`, to: `/unbilled?month=${l.month}` })),
    { n: b.no_last_day, say: n(b.no_last_day, "member has no last billed day", "members have no last billed day"), to: "/unbilled" },
    { n: b.answer_soon, say: `${n(b.answer_soon, "dispute", "disputes")} to answer within three days`, to: "/owed?filter=decide" },
    { n: b.waits_long, say: `${n(b.waits_long, "payer has", "payers have")} waited for more than a week, since the provider did not try to charge them`, to: "/owed?filter=decide" },
    { n: b.needs_person, say: n(b.needs_person, "payer needs a call", "payers need a call"), to: "/owed?filter=person" },
    { n: b.decide, say: n(b.decide, "payment to decide on", "payments to decide on"), to: "/owed?filter=decide" },
    { n: b.write_offs, say: n(b.write_offs, "write off to approve", "write offs to approve"), to: "/owed?filter=write_off" },
    { n: b.unanswered, say: n(b.unanswered, "charge has no answer from the provider", "charges have no answer from the provider"), to: "/payments?state=open" },
    { n: b.look, say: n(b.look, "payment to look at", "payments to look at"), to: "/payments?state=look" },
    { n: b.unmatched, say: n(b.unmatched, "line in a payout that does not match", "lines in payouts that do not match"), to: "/matching" },
  ];
  return all;
}

function Waiting({ overview: b }: { overview: Schemas["BillingOverview"] }) {
  // Who owes comes first. The steps for it go on without anybody.
  const rows = [{ n: b.debts, say: n(b.debts, "payer owes money", "payers owe money"), more: money(b.debts_minor, b.currency), to: "/owed" } as Thing, ...waiting(b)].filter((r) => r.n > 0);
  if (!rows.length) return <p className="quiet">Nothing right now.</p>;
  return <List label="Needs attention" rows={rows} id={(r) => r.say} name={(r) => r.say} to={(r) => r.to} columns={[{ name: "Amount", right: true, phone: true, cell: (r) => r.more }]} />;
}
