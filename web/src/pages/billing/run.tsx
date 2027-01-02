import { keepPreviousData, useIsFetching, useQuery } from "@tanstack/react-query";
import { Fragment, type ReactNode, useEffect, useRef, useState } from "react";
import { Link, useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import api, { ask, Failure, sure, type Schemas } from "../../api";
import { choose, useDay, useOnly, useZone } from "../../club";
import { clockIn, count, date, local, many, momentIn, money, month, sameClock, soonIn, zoneName } from "../../format";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Menu, More, Now, Page, Problem, Search, Section, SidePanel, Sum, TextButton, toast } from "../../ui";
import { Credit, feeWords, SettleFee, settles } from "./account";
import { billsItself, NotByItself, PriceQuestion, PriceQuestions, Reasons } from "./by-itself";
import { Comparisons } from "./compare";
import { runWord } from "./runs";
import { WorksAgain } from "./works-again";
import { how, leftOut, less, NothingHere, priceWords, signed, Sure, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Run = Schemas["BillingRun"];
type Item = Schemas["RunItem"];

const change: Record<string, (n: number) => string> = {
  started: (n) => `${many(n, "membership")} started`, ended: (n) => `${many(n, "membership")} ended`, frozen: (n) => `${many(n, "membership")} frozen`, back: (n) => `${count(n)} back from a freeze`,
  price: (n) => `${many(n, "price")} changed`, part_month: (n) => `${count(n)} billed for a part of the month`, yearly: (n) => `${many(n, "yearly payment")}`, once: (n) => `${many(n, "single payment")}`,
  caught_up: (n) => `${count(n)} with days from before`, billed: (n) => `${count(n)} billed already`, shared: (n) => `${many(n, "bill")} shared differently`,
  extra: (n) => `${many(n, "extra")} added, ended or changed`, free_days: (n) => `${count(n)} with a different number of free days`, joining: (n) => `${many(n, "joining fee")} added or paid last month`, leaving: (n) => `${count(n)} paying to leave early`,
  booking_fee: (n) => `${many(n, "payer")} with other fees for late cancels and no shows`,
  corrected: (n) => `${count(n)} corrected for days billed before`,
  left_out: (n) => `${many(n, "membership")} left out`,
};
const odd: Record<string, string> = {
  waits: "Has money that waits for a decision",
  no_method: "No way to pay is chosen", not_corrected: "Billed days that are not corrected", expired: "Card has expired", owes: "Owes from before", gap: "Was not billed for more than a month", nobody: "Nobody is on the membership", free: "Pays nothing", part_free: "Has a free membership", below_zero: "Comes to less than zero", large: "Far more than others pay", raised: "A price far above the usual one",
};
const inPart = (i: Item) => i.billed_in_part.map((m) => (m.person ? `${m.plan} of ${m.person}` : m.plan)).join(", ");
/** Why a payer waits, in a few words. */
const asks = (i: Item) => {
  if (!i.waits_for.length) return "The old system billed a part of the month";
  const others = i.waits_for.filter((w) => w.id !== i.id).map((w) => w.payer ?? "Unknown");
  if (others.length === i.waits_for.length) return `Shares a membership with ${others.join(" and ")}`;
  return [...(i.said_paid_to ? [`The other system says this is paid up to ${date(i.said_paid_to)}`] : []), ...i.raised.map((p) => priceWords(p, i.currency)), ...(i.odd.includes("large") ? [odd.large!] : [])].join(", ");
};
const oddWords = (all: string[]) => all.map((o, n) => { const text = odd[o] ?? o; return n ? text[0]!.toLowerCase() + text.slice(1) : text; }).join(", ");
const itemWord: Record<string, string> = { new: "Waiting", invoiced: "Billed, not charged yet", charging: "Being charged", paid: "Paid", pending: "On its way", declined: "Refused", unknown: "No answer yet", billed: "Invoice sent", nothing: "Nothing to pay", held: "Held back", gone: "Nothing owed any more" };
const bad = ["declined", "unknown", "held"];
/** Somebody has to answer before this payer is billed at all. */
const waits = (i: Item) => i.waits_for.length > 0 || (i.billed_in_part.length > 0 && !i.lines.length && i.state === "new");
/** One of their memberships waits, and the others are billed. */
const oneWaits = (i: Item) => !waits(i) && i.billed_in_part.length > 0 && i.state === "new";
/** Where the question is that this payer waits for. Without one it is an amount to confirm, beside the list. */
const question = (i: Item, all: Item[], club: string) => {
  if (!i.waits_for.length) return i.billed_in_part.length ? `/unbilled?club=${club}&asked=${i.billed_in_part[0]!.membership_id}` : undefined;
  const about = i.said_paid_to ? i : all.find((o) => o.said_paid_to && i.waits_for.some((w) => w.id === o.id));
  return about && `/owed?filter=decide&asked=${[...new Set(about.lines.flatMap((l) => l.membership_id ?? []))].slice(0, 20).join(",")}`;
};
const leftOver: Record<string, string> = { not_billed: "Not billed", no_last_day: "No last billed day", no_price: "Nothing says what it costs", not_paid: "Not paid", unknown: "No answer from the provider", paid_too_much: "Paid more than the bill", fixed_above: "Billed more than their fixed amount", cost_changed: "Costs something else now", credit_unclear: "A credit to explain", payment_open: "The payment for those days is still open", other_club: "Has moved to another club", other_system: "Still charged by the other system" };
const excuse: Record<string, string> = { endless_freeze: "Frozen, and nothing ends it", frozen: "Frozen", free: "Free of charge", paid_ahead: "Paid ahead", billed_before: "Billed by the system before", by_hand: "Billed by hand afterwards", let_go: "Somebody decided not to bill it" };
const settled: Record<string, string> = { paid: "Paid", written_off: "Written off", on_its_way: "On its way", invoiced: "Sent an invoice" };

export function RunPage() {
  const { id = "" } = useParams();
  const q = useQuery({
    queryKey: ["billing", "run", id], queryFn: () => ask(api.GET("/v1/billing/runs/{id}", { params: { path: { id } } })),
    refetchInterval: (it) => (["previewing", "running"].includes(it.state.data?.state ?? "") ? 1500 : false),
  });
  const go = useNavigate();
  useOnly(q.data?.club_id ?? "", (id) => { choose(id); go("/billing"); });
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such run" action={<LinkButton to="/billing">Go to billing runs</LinkButton>} /></Page>;
  if (q.error) return <Page title="Billing run"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Billing run"><Loading rows={8} /></Page>;
  const r = q.data, named = month(r.period_start, true);
  if (r.state === "previewing") return <Page title={named} about={r.club}><Section title="Working it out"><p className="quiet" role="status">This takes up to a minute. Nobody is billed.</p><progress aria-label="Working it out" /></Section></Page>;
  if (r.state === "failed") return <Page title={named} about={r.club}><Failed error={new Failure(r.failure ?? "The month could not be worked out. Nothing was billed.", 0)} /><p className="part"><LinkButton to="/billing">Back to billing runs</LinkButton></p></Page>;
  return <Worked key={r.id} run={r} named={named} />;
}

const said = (r: Run, day: (moment: string) => string, hour?: string, zone?: string) => (hour ? `Billed automatically${zone ? ` on ${soonIn(hour, zone)}` : ""}.` : r.kind === "compare" ? "Only to compare. It cannot bill anyone." : r.state === "ready" ? "Nobody has been billed yet." : r.state === "done" ? `Done on ${date(day(r.finished_at ?? r.created_at))}.${r.payers || r.not_billed_payers ? "" : " Nobody had anything to pay, so nobody was billed."}` : r.state === "dropped" && r.stopped ? r.stopped : `${runWord[r.state]}.`);

function Worked({ run: r, named }: { run: Run; named: string }) {
  const [params, setParams] = useSearchParams();
  const pick = (name: string, value: string) => setParams(params.get(name) === value ? {} : { [name]: value }, { replace: true, preventScrollReset: true });
  const opens = (name: string, value: string, words: ReactNode) => <button type="button" className="link" aria-pressed={params.get(name) === value} onClick={() => { pick(name, value); document.getElementById("payers")?.scrollIntoView({ behavior: "smooth" }); }}>{words}</button>;
  const c = r.currency, can = useCan(r.club_id), zone = useZone(r.club_id), day = useDay(r.club_id), waits = r.needs_approval && !r.approved_by && r.state === "ready";
  const waiting = r.state === "ready" && r.not_billed_payers > 0 ? [{ key: "waits_for", count: r.not_billed_payers, amount_minor: r.not_billed_minor }] : [];
  const plan = useQuery({ queryKey: ["billing", "by-itself", r.club_id], enabled: r.kind === "bill" && r.state === "ready", queryFn: () => ask(api.GET("/v1/clubs/{id}/billing/by-itself", { params: { path: { id: r.club_id } } })) });
  const p = plan.data, hour = billsItself(p, r);
  const next = waits ? "approve it" : { ready: hour ? "bill it sooner" : "start billing", running: "pause it", paused: "go on billing" }[r.state];
  return (
    <Page title={money(r.total_minor, c)} about={`${named} at ${r.club}. ${less(r) ? `${money(r.charged_minor!, c)} is charged to cards and bank accounts. ` : ""}${said(r, day, hour, zone)}${r.not_billed_payers > 0 ? ` Not billed in this run: ${leftOut(r)}.${r.state === "ready" ? " They wait for an answer." : ""}` : ""}`} actions={r.kind === "bill" && can("billing.write") && <Actions run={r} named={named} plan={p} known={!plan.isLoading} />}>
      {p && zone && r.kind === "bill" && r.state === "ready" && <NotByItself plan={p} club={{ id: r.club_id, time_zone: zone }} />}
      {["running", "paused"].includes(r.state) && r.failure && <Now problem title={r.state === "paused" ? "Harbor paused this run" : "Not everybody is done yet"}><p>{r.failure}{r.tries_again_at && zone && ` Trying again at ${clockIn(r.tries_again_at, zone)}${sameClock(r.tries_again_at, zone) ? "" : ` ${zoneName(r.tries_again_at, zone)}`}.`}</p>{r.refused && <p>Put the key right first. To go on is to say that the provider accepts it again.</p>}</Now>}
      {r.state === "ready" && r.cannot_charge && !r.stopped && <Now problem title="This run cannot start"><p>{r.cannot_charge} See the <Link to="/billing-setup/provider">payment provider</Link>.</p></Now>}
      {r.no_last_day > 0 && <Now title={`${many(r.no_last_day, "membership")} without a last billed day`}><p>{r.no_last_day === 1 ? "It" : "They"} came from another system, and nobody has said until when that system billed {r.no_last_day === 1 ? "it" : "them"}. Harbor bills nothing for {r.no_last_day === 1 ? "it" : "them"} until then. <Link to={`/unbilled?club=${r.club_id}`}>See who</Link></p></Now>}
      {r.kind === "bill" && next && <WhoCan to={next} needs={waits ? ["billing.write", "billing.refund"] : ["billing.write"]} club={r.club_id} />}
      {["running", "paused"].includes(r.state) && <Progress run={r} />}
      {r.stopped && r.state === "ready" && <Now problem title="Harbor did not start this run"><Reasons of={r.stopped} /><p>Nobody has been billed. Put right what is named, and Harbor starts it within the hour. If it is right as it is, start it yourself.</p></Now>}
      <PriceQuestions run={r} />
      {r.far_below && <Now title="Far less than the month before"><p>{r.far_below}</p></Now>}
      {waits && (r.by_itself ? <Now title="Somebody has to approve this run"><p>Harbor starts it when it is approved{r.due_at && zone ? `, not before ${momentIn(r.due_at, zone)}` : ""}.</p></Now> : <Now title="Somebody else has to approve this run"><p>Whoever worked it out cannot approve it.</p></Now>)}
      {r.state === "done" && <Check run={r} />}
      {r.kind === "compare" && <Comparisons run={r} />}
      <div className="halves">
        <div>
          <Section title="Why it changed">
            <Sum
              lines={[[<>Last month before tax{waiting.length > 0 && <small>Without those who wait for an answer</small>}</>, money(r.previous_minor, c)], ...r.by_change.map((x): [ReactNode, ReactNode] => [opens("change", x.key, change[x.key]?.(x.count) ?? x.key), signed(x.amount_minor, c)]), ["Tax", money(r.tax_minor, c)]]}
              total={["This month", money(r.total_minor, c)]}
            />
          </Section>
          {r.corrections.count > 0 && (
            <Section title="Corrections of days billed before">
              <Facts rows={[
                ["Memberships", opens("line", "Corrections", count(r.corrections.count))],
                ["Bills go up by", r.corrections.more_minor !== 0 && money(r.corrections.more_minor, c)],
                ["Bills go down by", r.corrections.less_minor !== 0 && money(-r.corrections.less_minor, c)],
                ["Goes back as credit", r.corrections.to_credit_minor !== 0 && money(r.corrections.to_credit_minor, c)],
              ]} />
            </Section>
          )}
          {(r.odd.length > 0 || waiting.length > 0) && (
            <Section title="People to look at">
              <List headed first="Why" label="People to look at" rows={[...waiting, ...r.odd]} id={(o) => o.key} name={(o) => (o.key === "waits_for" ? "Waits for an answer" : odd[o.key] ?? o.key)} open={(o) => { if (o.key === "waits_for") pick("waits", "1"); else pick("odd", o.key); document.getElementById("payers")?.scrollIntoView({ behavior: "smooth" }); }} columns={[
                { name: "Payers", right: true, phone: true, cell: (o) => count(o.count) }, { name: "Amount", right: true, cell: (o) => money(o.amount_minor, c) },
              ]} />
            </Section>
          )}
        </div>
        <div>
          <Section title="How it is paid"><Sum lines={r.by_how.map((x) => [opens("how", x.key, <>{how[x.key] ?? x.key}, {many(x.count, "payer")}</>), money(x.amount_minor, c)])} total={less(r) ? [<>Billed<small>Charged to cards and bank accounts</small></>, <>{money(r.total_minor, c)}<small>{money(r.charged_minor!, c)}</small></>] : ["Total", money(r.total_minor, c)]} /></Section>
          <Section title="What it is for"><Sum lines={[...r.by_line.map((x): [ReactNode, ReactNode] => [opens("line", x.key, x.key), money(x.amount_minor, c)]), ["Tax", money(r.tax_minor, c)]]} total={["Total", money(r.total_minor, c)]} /></Section>
        </div>
      </div>
      <Payers run={r} />
    </Page>
  );
}

function Actions({ run: r, named, plan: p, known }: { run: Run; named: string; plan: Schemas["BillingByItself"] | undefined; known: boolean }) {
  const location = useLocation(), [asking, setAsking] = useState<"start" | "few" | "drop" | "again" | undefined>(r.state === "ready" && (location.state as { start?: boolean } | null)?.start ? "start" : undefined);
  const act = useDo(
    (body: Partial<Schemas["RunAction"]> & { action: string }, key) => sure(() => api.POST("/v1/billing/runs/{id}", { params: { path: { id: r.id }, header: { "If-Match": `"${r.version}"` } }, headers: key, body: { first_accounts: [], ...body } })),
    (now) => { setAsking(undefined); toast({ running: r.state === "running" ? "Trying again now." : "Billing has started.", paused: "Paused. Nobody new is billed.", dropped: "Dropped. Nobody was billed.", ready: "Approved." }[now.state] ?? "Done."); },
  );
  const does = (action: string) => () => { if (!act.isPending) act.mutate({ action }); };
  const [, setParams] = useSearchParams();
  const toQuestions = () => {
    setAsking(undefined);
    setParams({ waits: "1" }, { replace: true, preventScrollReset: true });
    document.getElementById("payers")?.scrollIntoView({ behavior: "smooth" });
  };
  const waits = r.needs_approval && !r.approved_by, approves = useCan(r.club_id)("billing.refund");
  const hour = billsItself(p, r), begin = { name: hour || r.by_itself ? "Run now" : "Start billing", do: () => setAsking("start" as const) };
  // A button to start it stands on the page only where Harbor waits for a person.
  const hidden = Boolean(hour || (p && !p.not_yet && (p.paused_at || p.bills === null || p.bills === undefined))), starts = !waits && !r.cannot_charge;
  return (
    <>
      {act.error && !asking && <Wrong error={act.error} />}
      {r.state === "ready" && known && !(waits && r.by_itself) && <Menu words="More" items={[...(starts && hidden ? [begin] : []), ...(!starts ? [] : [{ name: "Bill a few first", do: () => setAsking("few" as const) }]), ...(r.by_itself ? [] : [{ name: "Drop this run", do: () => setAsking("drop" as const) }])]} />}
      {r.state === "ready" && waits && approves && <Button kind="main" busy={act.isPending} onClick={does("approve")}>Approve</Button>}
      {r.state === "ready" && known && starts && !hidden && <Button kind="blue" onClick={begin.do}>{begin.name}</Button>}
      {r.state === "running" && <Button kind="main" busy={act.isPending} onClick={does("pause")}>Pause</Button>}
      {r.state === "running" && r.tries_again_at && <Button kind="blue" busy={act.isPending} onClick={does("resume")}>Try now</Button>}
      {r.state === "paused" && <Button kind="blue" busy={act.isPending} onClick={r.refused ? () => setAsking("again") : does("resume")}>Go on billing</Button>}
      {asking === "again" && <WorksAgain club={r.club_id} onClose={() => setAsking(undefined)} />}
      {asking === "start" && (
        <Sure title={`Bill ${named}?`} button={`Bill ${money(r.total_minor, r.currency)}`} blue busy={act.isPending} error={act.error} onYes={() => act.mutate({ action: "start" })} onClose={() => setAsking(undefined)}>
          <p>{many(r.payers, "payer")} will be billed now.{less(r) && ` ${money(r.charged_minor!, r.currency)} is charged to cards and bank accounts.`}</p>
          <Facts rows={r.by_how.map((x): [string, string] => [how[x.key] ?? x.key, `${money(x.amount_minor, r.currency)} from ${count(x.count)}`])} />
          {r.not_billed_payers > 0 && <p>Not billed in this run: {leftOut(r)}. They wait for an answer. <button type="button" className="link" onClick={toQuestions}>See the questions</button></p>}
          <p className="quiet">You can pause it. Whoever was charged by then stays charged.</p>
        </Sure>
      )}
      {asking === "few" && <Few run={r} busy={act.isPending} error={act.error} onYes={(first) => act.mutate({ action: "start", first })} onClose={() => setAsking(undefined)} />}
      {asking === "drop" && <Sure title="Drop this run?" button="Drop it" busy={act.isPending} error={act.error} onYes={does("drop")} onClose={() => setAsking(undefined)}><p>Nobody has been billed. You can work the month out again at any time.</p></Sure>}
    </>
  );
}

function Few({ run: r, busy, error, onYes, onClose }: { run: Run; busy: boolean; error: unknown; onYes: (first: number) => void; onClose: () => void }) {
  const [first, setFirst] = useState("5");
  const n = Number(first);
  return (
    <Dialog title="Bill a few first" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!busy && n > 0) onYes(n); }}>
        <Field label="How many payers" name="first" inputMode="numeric" value={first} onChange={(e) => setFirst(e.target.value.replace(/\D/g, ""))} error={wrong(error, "first") ?? (first && !n ? "At least one." : undefined)} hint={`Of ${count(r.payers)}. Billing then pauses, so you can look at the result.`} />
        <Wrong error={error} fields={["first"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="blue" busy={busy}>Bill {n > 0 ? many(n, "payer") : "them"}</Button></footer>
      </form>
    </Dialog>
  );
}

function Progress({ run: r }: { run: Run }) {
  const all = r.by_state.reduce((s, x) => s + x.count, 0), left = r.by_state.filter((x) => ["new", "invoiced", "charging"].includes(x.key)).reduce((s, x) => s + x.count, 0);
  const got = r.by_state.find((x) => x.key === "paid")?.amount_minor ?? 0;
  return (
    <section className="run-progress" aria-label="Progress">
      <progress value={all - left} max={all || 1} aria-label={`${count(all - left)} of ${count(all)} payers done`} />
      <p>{count(all - left)} of {count(all)} payers done. {money(got, r.currency)} paid.{r.first_only && r.state === "running" && " It pauses after the first few."}</p>
    </section>
  );
}

/** Every membership of the month: billed, excused, or to look at. */
function Check({ run: r }: { run: Run }) {
  const [asking, setAsking] = useState<Schemas["LeftOver"]>(), [waiving, setWaiving] = useState<Schemas["BookingFee"]>(), can = useCan(r.club_id);
  const q = useQuery({ queryKey: ["billing", "check", r.id], queryFn: () => ask(api.GET("/v1/billing/runs/{id}/check", { params: { path: { id: r.id } } })) });
  if (q.error) return <Section title="Was anybody missed?"><Failed error={q.error} again={() => q.refetch()} /></Section>;
  if (!q.data) return <Section title="Was anybody missed?"><Loading rows={2} /></Section>;
  const c = q.data, below = c.credit_left.length + c.old_days.length + c.booking_fees.length;
  return (
    <>
      <Section title="Was anybody missed?">
        <Facts rows={[
          ["Memberships", count(c.memberships)],
          ...c.billed.map((t): [string, ReactNode] => [settled[t.key] ?? t.key, `${count(t.count)}, ${money(t.amount_minor, r.currency)} before tax`]),
          ...c.excused.map((t): [string, ReactNode] => [excuse[t.key] ?? t.key, count(t.count)]),
          ["To look at", c.listed.length ? <Problem>{count(c.listed.length)}</Problem> : "Nobody"],
          ["Also to look at", below > 0 && <Problem>{below === 1 ? "1 other thing" : `${count(below)} other things`}, listed below</Problem>],
        ]} />
      </Section>
      {c.listed.length > 0 && (
        <Section title="To look at">
          <List label="To look at" rows={c.listed.slice(0, 100)} id={(l) => l.membership_id} name={(l) => l.payer ?? "Unknown"} sub={(l) => l.plan} to={(l) => (l.person_id ? `/members/${l.person_id}/payments` : "/owed")} columns={[
            { name: "Why", phone: true, cell: (l) => <><Problem>{leftOver[l.reason] ?? l.reason}</Problem>{l.note && <small>{l.note}</small>}{l.days > 0 && (!l.note || l.in_the_way.length > 0) && <small>{many(l.days, "day")} of the month</small>}{l.in_the_way.map((p) => p.person_id && <Link key={p.person_id} to={`/members/${p.person_id}/payments`}>{p.name}</Link>)}{l.credit_id && can("billing.write") && <TextButton onClick={() => setAsking(l)}>Say what it was for</TextButton>}{l.reason === "fixed_above" && can("billing.write") && <TextButton onClick={() => setAsking(l)}>Give credit</TextButton>}</> },
            { name: "Amount", right: true, cell: (l) => (l.amount_minor ? money(l.amount_minor, r.currency) : null) },
          ]} />
          {c.listed.some((l) => ["not_billed", "no_last_day", "other_system"].includes(l.reason) && l.amount_minor > 0) && <p className="part quiet">What is not billed is shown by its price, whoever pays it, before any tax that is added.</p>}
          {c.listed.some((l) => l.reason === "no_last_day") && <p className="part quiet">A member without a last billed day isn't billed yet. Load the memberships again with that day.</p>}
          {c.listed.some((l) => l.reason === "not_billed") && <BillTheRest run={r} />}
          {c.listed.some((l) => l.credit_id) && <WhoCan to="say what a credit was for" needs={["billing.write"]} club={r.club_id} />}
          {c.listed.length > 100 && <p className="quiet">The first 100 of {count(c.listed.length)}.</p>}
        </Section>
      )}
      {c.endless_freezes.length > 0 && (
        <Section title="Frozen, and nothing ends it">
          <p className="quiet">They are billed again only after somebody ends the freeze.</p>
          <List label="Frozen, and nothing ends it" rows={c.endless_freezes.slice(0, 100)} id={(l) => l.membership_id} name={(l) => l.payer ?? "Unknown"} sub={(l) => l.plan} to={(l) => (l.person_id ? `/members/${l.person_id}` : "/owed")} columns={[
            { name: "Frozen in this month", right: true, phone: true, cell: (l) => many(l.days, "day") },
          ]} />
          {c.endless_freezes.length > 100 && <p className="quiet">The first 100 of {count(c.endless_freezes.length)}.</p>}
        </Section>
      )}
      <Names title="Credit left with nobody to bill" about="Their membership ended, so no bill uses this credit. Give the money back." rows={c.credit_left} what="Credit" cell={(l) => money(l.amount_minor, r.currency)} />
      <Names title="Changed for days another system billed" about="Harbor never corrects these days." rows={c.old_days} what="Days" cell={(l) => count(l.days)} />
      <Names title="Corrected with the next run" rows={c.corrected_next} what="Amount" cell={(l) => signed(l.amount_minor, r.currency)} />
      {c.booking_fees.length > 0 && (
        <Section title="Booking fees to look at">
          {c.booking_fees_minor > 0 && <p className="quiet">{money(c.booking_fees_minor, r.currency)} for late cancels and no shows is on no bill.</p>}
          <List label="Booking fees to look at" rows={c.booking_fees.slice(0, 100)} id={(f) => f.booking_id} name={(f) => f.person} sub={(f) => `${f.what}, ${date(f.on)}`} open={settles(can) ? setWaiving : undefined} columns={[
            { name: "Why", cell: (f) => <>{f.waits ? feeWords[f.reason] : <Problem>{feeWords[f.reason]}</Problem>}{f.waits && <small>{local(f.waits)}</small>}</> }, { name: "Fee", right: true, phone: true, cell: (f) => money(f.amount_minor, r.currency) },
          ]} />
          {!settles(can) && <WhoCan to="settle a fee" needs={["billing.write"]} club={r.club_id} />}
          {c.booking_fees.length > 100 && <p className="quiet">The first 100 of {count(c.booking_fees.length)}.</p>}
        </Section>
      )}
      {waiving && <SettleFee fee={waiving} club={r.club_id} currency={r.currency} onClose={() => setWaiving(undefined)} />}
      {asking?.credit_id && <WhatFor row={asking} currency={r.currency} onClose={() => setAsking(undefined)} />}
      {asking?.reason === "fixed_above" && <GiveBack row={asking} onClose={() => setAsking(undefined)} />}
    </>
  );
}

/** The same month once more. Only what is on no bill yet is in it. */
function BillTheRest({ run: r }: { run: Run }) {
  const go = useNavigate(), can = useCan(r.club_id)("billing.write");
  const look = useDo((_: void, key) => ask(api.POST("/v1/billing/runs", { headers: key, body: { club_id: r.club_id, month: r.period_start, compare: false, needs_approval: false } })), (run) => go(`/billing/${run.id}`));
  if (!can) return <WhoCan to="bill what is left" needs={["billing.write"]} club={r.club_id} />;
  return (
    <div className="part">
      <p className="quiet">Whoever is not billed yet can be billed for the same month. Nobody is billed twice, and you see who it is first.</p>
      <p className="part"><Button busy={look.isPending} onClick={() => { if (!look.isPending) look.mutate(); }}>Work out what is left</Button></p>
      <Wrong error={look.error} />
    </div>
  );
}

function Names({ title, about, rows, what, cell }: { title: string; about?: string; rows: Schemas["LeftOver"][]; what: string; cell: (row: Schemas["LeftOver"]) => ReactNode }) {
  if (!rows.length) return null;
  return (
    <Section title={title}>
      {about && <p className="quiet">{about}</p>}
      <List label={title} rows={rows.slice(0, 100)} id={(l) => l.membership_id} name={(l) => l.payer ?? "Unknown"} sub={(l) => l.plan} to={(l) => (l.person_id ? `/members/${l.person_id}/payments` : "/owed")} columns={[{ name: what, right: true, phone: true, cell }]} />
      {rows.length > 100 && <p className="quiet">The first 100 of {count(rows.length)}.</p>}
    </Section>
  );
}

/** Credit for whoever was billed more than their part, who can be a company. */
function GiveBack({ row: l, onClose }: { row: Schemas["LeftOver"]; onClose: () => void }) {
  const q = useQuery({ queryKey: ["billing", "account", l.account_id], queryFn: () => ask(api.GET("/v1/billing/accounts/{id}", { params: { path: { id: l.account_id } } })) });
  if (q.data) return <Credit account={q.data} for={l.membership_id} onClose={onClose} />;
  return <Dialog title="Give credit" onClose={onClose}>{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={3} />}</Dialog>;
}

/** A credit from before may have paid for the same days already. Only a person knows. */
function WhatFor({ row: l, currency, onClose }: { row: Schemas["LeftOver"]; currency: string; onClose: () => void }) {
  const [days, setDays] = useState("");
  const say = useDo((_: void, key) => ask(api.POST("/v1/billing/credits/{id}", { params: { path: { id: l.credit_id! } }, headers: key, body: { membership_id: days === "days" ? l.membership_id : null } })), () => { toast("Saved."); onClose(); });
  return (
    <Dialog title="What was the credit for?" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (days && !say.isPending) say.mutate(); }}>
        <p>{l.note}</p>
        <Choose label="It was for" value={days} onChange={(e) => setDays(e.target.value)}><option value="">Choose</option><option value="days">These days of {l.plan}</option><option value="else">Something else</option></Choose>
        {days && <p className="quiet">{days === "days" ? "It counts when the days are corrected, so nobody gets the money twice." : `The next run corrects the days by ${signed(l.amount_minor, currency)}.`}</p>}
        <Wrong error={say.error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending} disabled={!days}>Save</Button></footer>
      </form>
    </Dialog>
  );
}

const PAGE = 50;
function Payers({ run: r }: { run: Run }) {
  const [params, setParams] = useSearchParams();
  const [shown, setShown] = useState(PAGE);
  const [open, setOpen] = useState<string>();
  const [search, setSearch] = useState("");
  const get = (name: string) => params.get(name) ?? undefined;
  const query = { state: get("state"), how: get("how"), change: get("change"), odd: get("odd"), line: get("line"), about: get("about"), waits: get("waits") ? true : undefined, search: search.trim() || undefined, limit: Math.min(shown, 200) };
  const q = useQuery({
    queryKey: ["billing", "items", r.id, r.state === "running" ? r.version : r.state, query], placeholderData: keepPreviousData, refetchInterval: r.state === "running" ? 3000 : false,
    queryFn: () => ask(api.GET("/v1/billing/runs/{id}/items", { params: { path: { id: r.id }, query } })),
  });
  const items = q.data?.items ?? [], one = items.find((i) => i.id === open);
  const chosen = query.waits ? "Waits for an answer" : query.about ? `Asked about: ${r.prices.find((p) => p.about_id === query.about)?.name ?? "a high price"}` : query.change ? (change[query.change]?.(q.data?.count ?? 0) ?? query.change) : query.odd ? odd[query.odd] : query.how ? how[query.how] : query.line ?? (query.state ? itemWord[query.state] : undefined);
  const started = r.state !== "ready" && r.kind === "bill";
  const asked = (i: Item, words: string) => { const to = question(i, items, r.club_id); return <Problem>{to ? <Link to={to}>{words}</Link> : words}</Problem>; };
  // A link from another page comes to this list, once what stands above it is there.
  const here = useRef<HTMLDivElement>(null), { hash, key } = useLocation(), above = useIsFetching({ queryKey: ["billing", "check", r.id] }), ready = Boolean(q.data) && !above;
  const came = useRef("");
  useEffect(() => { if (ready && hash === "#payers" && came.current !== key) { came.current = key; here.current?.scrollIntoView({ block: "start" }); } }, [ready, hash, key]);
  return (
    <div id="payers" ref={here}>
      <Section title={chosen ?? "Everyone"} aside={chosen && <Link to="." replace preventScrollReset>Show everyone</Link>}>
        <Search label="Find a payer" hint="Find a payer" value={search} onChange={setSearch} results={q.data && items.length > 0 && <span role="status">{many(q.data.count, "payer")}{!chosen && !query.search && r.nothing_to_pay > 0 && `, ${count(r.nothing_to_pay)} with nothing to pay`}, {money(q.data.total_minor, r.currency)}{!chosen && !query.search && r.state === "ready" && r.not_billed_minor > 0 && `, of which ${money(r.not_billed_minor, r.currency)} waits for an answer`}{["card", "bank"].includes(query.how ?? "") && less(q.data) && ` billed, ${money(q.data.charged_minor!, r.currency)} charged`}</span>}>
          {started && <select aria-label="Status" value={query.state ?? ""} onChange={(e) => setParams(e.target.value ? { state: e.target.value } : {}, { replace: true, preventScrollReset: true })}><option value="">Any status</option>{r.by_state.map((s) => <option key={s.key} value={s.key}>{itemWord[s.key] ?? s.key}</option>)}</select>}
        </Search>
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={6} /> : !items.length ? <NothingHere /> : (
          <>
            <List label="Payers" first="Payer" rows={items} id={(i) => i.id} name={(i) => i.payer ?? "Unknown"} sub={(i) => [...new Set(i.lines.map((l) => l.description))].join(", ") || (waits(i) ? inPart(i) : "Nothing to pay")} short={(i) => (waits(i) || oneWaits(i) ? asked(i, waits(i) ? "Waits for an answer" : "One membership waits for an answer") : started ? (bad.includes(i.state) ? <Problem>{itemWord[i.state]}</Problem> : i.note && itemWord[i.state]) : i.odd.length > 0 && <Problem>{oddWords(i.odd)}</Problem>)} open={(i) => setOpen(i.id)} current={open} old={q.isPlaceholderData} columns={[
              { name: started ? "Status" : "Look at", cell: (i) => (waits(i) ? <>{asked(i, "Waits for an answer")}<small>{[asks(i), ...i.odd.filter((o) => o !== "large" && o !== "raised").map((o) => odd[o] ?? o)].join(". ")}</small></> : oneWaits(i) ? <>{asked(i, `${inPart(i)} waits for an answer`)}<small>{["The others are billed", ...(i.odd.length ? [oddWords(i.odd)] : [])].join(". ")}</small></> : started ? <>{bad.includes(i.state) ? <Problem>{itemWord[i.state]}</Problem> : itemWord[i.state]}{i.note && <small>{i.note}</small>}</> : i.odd.length > 0 && <Problem>{oddWords(i.odd)}</Problem>) },
              { name: "Pays with", cell: (i) => i.method ?? how[i.how] },
              { name: "Last month", right: true, cell: (i) => money(i.previous_minor, i.currency) },
              { name: "This month", right: true, cell: (i) => (waits(i) && !i.lines.length ? "" : money(i.net_minor, i.currency)) },
              { name: "With tax", right: true, phone: true, cell: (i) => waits(i) && !i.lines.length ? "" : <>{money(i.total_minor, i.currency)}{Boolean(i.credit_used_minor) && <small>{money(i.total_minor - i.credit_used_minor!, i.currency)} {["card", "bank"].includes(i.how) ? "charged" : "left to pay"}</small>}</> },
            ]} />
            {q.data.count > items.length && items.length < 200 && <More busy={q.isFetching} load={() => setShown(shown + PAGE * 3)} />}
            {items.length === 200 && q.data.count > 200 && <p className="quiet">The largest 200. Search to find anybody else.</p>}
          </>
        )}
      </Section>
      {one && <OnePayer item={one} run={r} onClose={() => setOpen(undefined)} show={(w) => { setSearch(w.payer ?? ""); setOpen(w.id); }} />}
    </div>
  );
}

/** An amount far above the usual one, and the button that says it is right. */
function Confirm({ item: i, run: r }: { item: Item; run: Run }) {
  const can = useCan(r.club_id), zone = useZone(r.club_id);
  const yes = useDo((_: void, key) => ask(api.POST("/v1/billing/runs/{id}/items/{item}/confirm", { params: { path: { id: r.id, item: i.id } }, headers: key, body: { total_minor: i.total_minor } })), () => toast("Confirmed. Harbor bills it by itself."));
  const all = r.prices.filter((p) => i.raised.some((x) => x.about_id === p.about_id && x.price_minor === p.price_minor));
  if (!i.confirmed_at && all.length > 0 && !i.odd.includes("large") && i.raised.every((p) => p.for_all)) return <>{all.map((p) => <PriceQuestion key={`${p.about_id} ${p.price_minor}`} run={r} price={p} />)}</>;
  if (i.confirmed_at) return <p className="quiet">{i.confirmed_by ?? "Somebody"} confirmed this amount{zone && ` on ${momentIn(i.confirmed_at, zone)}`}.</p>;
  return (
    <div className="part">
      <h3>Is this amount right?</h3>
      <Facts rows={[["This month with tax", money(i.total_minor, i.currency)], ["Last month before tax", money(i.previous_minor, i.currency)]]} />
      {i.raised.map((p) => <Facts key={p.own_id} rows={[[p.kind === "corrected" ? `Billed later for days before, ${p.name}` : p.name, money(p.price_minor, i.currency)], ["Price before", p.was_minor !== null && p.was_minor !== undefined && money(p.was_minor, i.currency)], ["Usual price", p.usual_minor !== null && p.usual_minor !== undefined && money(p.usual_minor, i.currency)], ["Changed by", p.changed_by && `${p.changed_by}${p.changed_at && zone ? `, ${momentIn(p.changed_at, zone)}` : ""}`]]} />)}
      {can("billing.write") && <p className="confirm"><Button kind="main" busy={yes.isPending} onClick={() => { if (!yes.isPending) yes.mutate(); }}>Confirm {money(i.total_minor, i.currency)}</Button></p>}
      <p className="quiet">If it is wrong, change the price on the membership.</p>
      <Wrong error={yes.error} />
      <WhoCan to="confirm it" needs={["billing.write"]} club={r.club_id} />
    </div>
  );
}

function OnePayer({ item: i, run: r, onClose, show }: { item: Item; run: Run; onClose: () => void; show: (w: Schemas["WaitsFor"]) => void }) {
  const whom = i.waits_for.some((w) => w.id === i.id) ? [] : i.waits_for;
  const kinds: Record<string, string> = { started: "Started", ended: "Ended", frozen: "Frozen", back: "Back from a freeze", price: "New price", part_month: "A part of the month", yearly: "Yearly payment", once: "Single payment", caught_up: "Days from before", billed: "Billed already", shared: "Shared differently", extra: "Extras", free_days: "Free days", joining: "Joining fee", leaving: "Leaving early", booking_fee: "Late cancels and no shows", corrected: "Correction of days billed before", left_out: "Left out, changed after the preview" };
  const back = i.lines.filter((l) => l.to_credit);
  return (
    <SidePanel title={i.payer ?? "Unknown"} about={waits(i) ? "Waits for an answer" : itemWord[i.state]} to={i.person_id ? `/members/${i.person_id}/payments` : undefined} onClose={onClose} foot={i.invoice_id && <LinkButton to={`/invoices/${i.invoice_id}`}>Open invoice {i.invoice}</LinkButton>}>
      {i.note && <p className="problem">{i.note}</p>}
      {i.said_paid_to && <p>The other system says this is paid up to {date(i.said_paid_to)}. <Link className="link" to={question(i, [], r.club_id) ?? "/owed?filter=decide"}>See the questions</Link></p>}
      {i.billed_in_part.length > 0 && <p>Waits for an answer, because the old system billed a part of the month: {inPart(i)}.{i.lines.length > 0 && " The other memberships are billed."} <Link className="link" to={`/unbilled?club=${r.club_id}&asked=${i.billed_in_part[0]!.membership_id}`}>Open Months not billed</Link></p>}
      {whom.length > 0 && <p>Not billed until somebody answers for {whom.map((w, n) => <Fragment key={w.id}>{n > 0 && " and "}<button type="button" className="link" onClick={() => show(w)}>{w.payer ?? "Unknown"}</button></Fragment>)}, who shares a membership with this payer. They are billed together.</p>}
      {r.kind === "bill" && ["new", "held"].includes(i.state) && i.odd.some((o) => o === "large" || o === "raised") && <Confirm item={i} run={r} />}
      {(i.lines.length > 0 || !waits(i)) && <Sum lines={[...i.lines.filter((l) => !l.to_credit).map((l): [ReactNode, ReactNode] => [<>{l.description}{(l.detail || l.from) && <small>{l.detail ?? `${date(l.from!)} to ${date(l.to!)}`}</small>}</>, money(l.net_minor, i.currency)]), ["Tax", money(i.tax_minor, i.currency)]]} total={["This month", money(i.total_minor, i.currency)]} />}
      {Boolean(i.credit_used_minor) && <Sum lines={[["Paid from account credit", money(-i.credit_used_minor!, i.currency)]]} total={[["card", "bank"].includes(i.how) ? "Charged" : "Left to pay", money(i.total_minor - i.credit_used_minor!, i.currency)]} />}
      {i.waits_minor > 0 && <p>{money(i.waits_minor, i.currency)} of theirs is waiting for a decision. <Link className="link" to="/payments?state=look">Open payments to look at</Link></p>}
      {back.length > 0 && <div className="part"><h3>Goes back as credit</h3><Sum lines={back.map((l): [ReactNode, ReactNode] => [<>{l.description}{l.detail && <small>{l.detail}</small>}</>, money(-(l.net_minor + l.tax_minor), i.currency)])} total={["Credit with tax", money(i.credit_minor, i.currency)]} />{i.credit_note_id && <p><Link className="link" to={`/invoices/${i.credit_note_id}`}>Open the credit note</Link></p>}</div>}
      {i.changes.length > 0 && <div className="part"><h3>Since last month</h3><Sum lines={[["Last month before tax", money(i.previous_minor, i.currency)], ...i.changes.map((c): [ReactNode, ReactNode] => [`${kinds[c.kind] ?? c.kind}: ${c.plan}${c.person ? `, ${c.person}` : ""}`, signed(c.amount_minor, i.currency)])]} total={["This month before tax", money(i.net_minor, i.currency)]} /></div>}
      {i.odd.length > 0 && <div className="part"><h3>Look at</h3>{i.odd.map((o) => <p key={o} className="problem">{odd[o] ?? o}</p>)}</div>}
    </SidePanel>
  );
}
