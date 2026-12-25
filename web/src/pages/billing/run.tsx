import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import api, { ask, Failure, sure, type Schemas } from "../../api";
import { choose, useOnly } from "../../club";
import { ago, count, date, many, money, month } from "../../format";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Menu, More, Now, Page, Problem, Search, Section, SidePanel, Sum, TextButton, Tick, toast } from "../../ui";
import { feeWords, SettleFee, settles } from "./account";
import { Comparisons } from "./compare";
import { runWord } from "./runs";
import { how, NothingHere, signed, Sure, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Run = Schemas["BillingRun"];
type Item = Schemas["RunItem"];

const change: Record<string, (n: number) => string> = {
  started: (n) => `${many(n, "membership")} started`, ended: (n) => `${many(n, "membership")} ended`, frozen: (n) => `${many(n, "membership")} frozen`, back: (n) => `${count(n)} back from a freeze`,
  price: (n) => `${many(n, "price")} changed`, part_month: (n) => `${count(n)} billed for a part of the month`, yearly: (n) => `${many(n, "yearly payment")}`, once: (n) => `${many(n, "single payment")}`,
  caught_up: (n) => `${count(n)} with days from before`, billed: (n) => `${count(n)} billed already`, shared: (n) => `${many(n, "bill")} shared differently`,
  extra: (n) => `${many(n, "extra")} added, ended or changed`, free_days: (n) => `${count(n)} with a different number of free days`, leaving: (n) => `${count(n)} paying to leave early`,
  booking_fee: (n) => `${many(n, "payer")} with other fees for late cancels and no shows`,
  desk: (n) => `${many(n, "payer")} with something else bought at the desk`,
  corrected: (n) => `${count(n)} corrected for days billed before`,
  left_out: (n) => `${count(n)} changed after the preview and left out`,
};
const odd: Record<string, string> = {
  no_method: "No way to pay is chosen", not_corrected: "Billed days that are not corrected", expired: "Card has expired", owes: "Owes from before", gap: "Was not billed for more than a month", nobody: "Nobody is on the membership", free: "Pays nothing", below_zero: "Comes to less than zero", large: "Far more than others pay",
};
const oddWords = (all: string[]) => all.map((o, n) => { const text = odd[o] ?? o; return n ? text[0]!.toLowerCase() + text.slice(1) : text; }).join(", ");
const itemWord: Record<string, string> = { new: "Waiting", invoiced: "Billed, not charged yet", charging: "Being charged", paid: "Paid", pending: "On its way", declined: "Refused", unknown: "No answer yet", billed: "Invoice sent", nothing: "Nothing to pay", held: "Held back", gone: "Nothing owed any more" };
const bad = ["declined", "unknown", "held"];
const leftOver: Record<string, string> = { not_billed: "Not billed", no_price: "Nothing says what it costs", not_paid: "Not paid", unknown: "No answer from the provider", paid_too_much: "Paid more than the bill", cost_changed: "Costs something else now", credit_unclear: "A credit to explain", payment_open: "The payment for those days is still open", other_club: "Has moved to another club", other_system: "Still charged by the other system" };
const excuse: Record<string, string> = { endless_freeze: "Frozen, and nothing ends it", frozen: "Frozen", free: "Free of charge", paid_ahead: "Paid ahead", billed_before: "Billed by the system before" };
const settled: Record<string, string> = { paid: "Paid", on_its_way: "On its way", invoiced: "Sent an invoice" };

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

const said = (r: Run) => (r.kind === "compare" ? "Only to compare. It cannot bill anyone." : r.state === "ready" ? "Nobody has been billed yet." : r.state === "done" ? `Done on ${date((r.finished_at ?? r.created_at).slice(0, 10))}.` : `${runWord[r.state]}.`);

function Worked({ run: r, named }: { run: Run; named: string }) {
  const [params, setParams] = useSearchParams();
  const pick = (name: string, value: string) => setParams(params.get(name) === value ? {} : { [name]: value }, { replace: true, preventScrollReset: true });
  const opens = (name: string, value: string, words: ReactNode) => <button type="button" className="link" aria-pressed={params.get(name) === value} onClick={() => { pick(name, value); document.getElementById("payers")?.scrollIntoView({ behavior: "smooth" }); }}>{words}</button>;
  const c = r.currency, can = useCan(r.club_id), waits = r.needs_approval && !r.approved_by && r.state === "ready";
  const next = waits ? "approve it" : { ready: "start billing", running: "pause it", paused: "go on billing" }[r.state];
  return (
    <Page title={money(r.total_minor, c)} about={`${named} at ${r.club}. ${said(r)}`} actions={r.kind === "bill" && can("billing.write") && <Actions run={r} named={named} />}>
      {["running", "paused"].includes(r.state) && r.failure && <Now problem title={r.state === "paused" ? "Harbor paused this run" : "Not everybody is done yet"}><p>{r.failure}</p></Now>}
      {r.kind === "bill" && next && <WhoCan to={next} needs={waits ? ["billing.write", "billing.refund"] : ["billing.write"]} club={r.club_id} />}
      {["running", "paused"].includes(r.state) && <Progress run={r} />}
      {waits && <Now title="Somebody else has to approve this run"><p>Whoever worked it out cannot approve it.</p></Now>}
      {r.booking_changes.length > 0 && <Booked run={r} />}
      {r.state === "done" && <Check run={r} />}
      {r.kind === "compare" && <Comparisons run={r} />}
      <div className="halves">
        <div>
          <Section title="Why it changed">
            <Sum
              lines={[["Last month before tax", money(r.previous_minor, c)], ...r.by_change.map((x): [ReactNode, ReactNode] => [opens("change", x.key, change[x.key]?.(x.count) ?? x.key), signed(x.amount_minor, c)]), ["Tax", money(r.tax_minor, c)]]}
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
          {r.odd.length > 0 && (
            <Section title="People to look at">
              <List headed first="Why" label="People to look at" rows={r.odd} id={(o) => o.key} name={(o) => odd[o.key] ?? o.key} open={(o) => { pick("odd", o.key); document.getElementById("payers")?.scrollIntoView({ behavior: "smooth" }); }} columns={[
                { name: "Payers", right: true, phone: true, cell: (o) => count(o.count) }, { name: "Amount", right: true, cell: (o) => money(o.amount_minor, c) },
              ]} />
            </Section>
          )}
        </div>
        <div>
          <Section title="How it is paid"><Sum lines={r.by_how.map((x) => [opens("how", x.key, <>{how[x.key] ?? x.key}, {many(x.count, "payer")}</>), money(x.amount_minor, c)])} total={["Total", money(r.total_minor, c)]} /></Section>
          <Section title="What it is for"><Sum lines={[...r.by_line.map((x): [ReactNode, ReactNode] => [opens("line", x.key, x.key), money(x.amount_minor, c)]), ["Tax", money(r.tax_minor, c)]]} total={["Total", money(r.total_minor, c)]} /></Section>
        </div>
      </div>
      <Payers run={r} />
    </Page>
  );
}

const taxChanges = (r: Run) => r.booking_changes.filter((b) => b.tax_category !== b.was_tax_category).length;
const bookedTitle = (r: Run) => { const n = taxChanges(r); return n ? `Tax changes for ${many(n, "product")}` : `The account changes for ${many(r.booking_changes.length, "product")}`; };
const asks = (r: Run) => r.booking_changes.length > 0 && !r.bookings_confirmed_at;

/** Products that this run books in another way than the one before. */
function Booked({ run: r }: { run: Run }) {
  const c = r.currency, [every, setEvery] = useState(false), rows = every ? r.booking_changes : r.booking_changes.slice(0, 20);
  return (
    <Section title={bookedTitle(r)}>
      <p className="quiet">{r.bookings_confirmed_at ? `Confirmed by ${r.bookings_confirmed_by}, ${ago(r.bookings_confirmed_at)}.` : "Since the last run somebody changed how these are booked. Whoever lets this run go ahead confirms it once."}</p>
      <List label="Products that change" first="Product" rows={rows} id={(b) => b.product_id} name={(b) => b.product} short={(b) => `${b.was_tax}, then ${b.tax}`} columns={[
        { name: "Tax before", cell: (b) => b.was_tax }, { name: "Tax now", cell: (b) => b.tax }, { name: "Account before", cell: (b) => b.was_account }, { name: "Account now", cell: (b) => b.account },
        { name: "Tax in this run", right: true, cell: (b) => signed(b.tax_difference_minor, c) }, { name: "Payers pay", right: true, phone: true, cell: (b) => signed(b.more_minor, c) },
      ]} />
      {!every && r.booking_changes.length > rows.length && <p><TextButton onClick={() => setEvery(true)}>Show all {count(r.booking_changes.length)}</TextButton></p>}
    </Section>
  );
}

/** Asked once, by whoever approves the run or starts it. */
const Confirm = ({ run: r, yes, onChange }: { run: Run; yes: boolean; onChange: (yes: boolean) => void }) => asks(r) && (
  <><p><strong>{bookedTitle(r)}.</strong> Payers pay {signed(r.booking_changes.reduce((sum, b) => sum + b.more_minor, 0), r.currency)} because of it.</p><Tick label="I looked at them and they are right" checked={yes} onChange={(e) => onChange(e.target.checked)} /></>
);

function Actions({ run: r, named }: { run: Run; named: string }) {
  const [asking, setAsking] = useState<"approve" | "start" | "few" | "drop">(), [right, setRight] = useState(false);
  const act = useDo(
    (body: Partial<Schemas["RunAction"]> & { action: string }, key) => sure(() => api.POST("/v1/billing/runs/{id}", { params: { path: { id: r.id }, header: { "If-Match": `"${r.version}"` } }, headers: key, body: { first_accounts: [], confirm_bookings: false, ...body } })),
    (now) => { setAsking(undefined); toast({ running: "Billing has started.", paused: "Paused. Nobody new is billed.", dropped: "Dropped. Nobody was billed.", ready: "Approved." }[now.state] ?? "Done."); },
  );
  const does = (action: string) => () => { if (!act.isPending) act.mutate({ action }); };
  const waits = r.needs_approval && !r.approved_by, approves = useCan(r.club_id)("billing.refund");
  return (
    <>
      {act.error && !asking && <Wrong error={act.error} />}
      {r.state === "ready" && <Menu words="More" items={[...(waits ? [] : [{ name: "Bill a few first", do: () => setAsking("few" as const) }]), { name: "Drop this run", do: () => setAsking("drop" as const) }]} />}
      {r.state === "ready" && (waits ? approves && <Button kind="main" busy={act.isPending} onClick={asks(r) ? () => setAsking("approve") : does("approve")}>Approve</Button> : <Button kind="blue" onClick={() => setAsking("start")}>Start billing</Button>)}
      {r.state === "running" && <Button kind="main" busy={act.isPending} onClick={does("pause")}>Pause</Button>}
      {r.state === "paused" && <Button kind="blue" busy={act.isPending} onClick={does("resume")}>Go on billing</Button>}
      {asking === "start" && (
        <Sure title={`Bill ${named}?`} button={`Bill ${money(r.total_minor, r.currency)}`} blue busy={act.isPending} error={act.error} onYes={() => act.mutate({ action: "start", confirm_bookings: right })} onClose={() => setAsking(undefined)}>
          <Confirm run={r} yes={right} onChange={setRight} />
          <p>{many(r.payers, "payer")} will be billed now.</p>
          <Facts rows={r.by_how.map((x) => [how[x.key] ?? x.key, `${money(x.amount_minor, r.currency)} from ${count(x.count)}`])} />
          <p className="quiet">You can pause it. Whoever was charged by then stays charged.</p>
        </Sure>
      )}
      {asking === "approve" && <Sure title={`Approve ${named}?`} button="Approve" blue busy={act.isPending} error={act.error} onYes={() => act.mutate({ action: "approve", confirm_bookings: right })} onClose={() => setAsking(undefined)}><Confirm run={r} yes={right} onChange={setRight} /></Sure>}
      {asking === "few" && <Few run={r} confirm={<Confirm run={r} yes={right} onChange={setRight} />} busy={act.isPending} error={act.error} onYes={(first) => act.mutate({ action: "start", first, confirm_bookings: right })} onClose={() => setAsking(undefined)} />}
      {asking === "drop" && <Sure title="Drop this run?" button="Drop it" busy={act.isPending} error={act.error} onYes={does("drop")} onClose={() => setAsking(undefined)}><p>Nobody has been billed. You can work the month out again at any time.</p></Sure>}
    </>
  );
}

function Few({ run: r, confirm, busy, error, onYes, onClose }: { run: Run; confirm: ReactNode; busy: boolean; error: unknown; onYes: (first: number) => void; onClose: () => void }) {
  const [first, setFirst] = useState("5");
  const n = Number(first);
  return (
    <Dialog title="Bill a few first" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!busy && n > 0) onYes(n); }}>
        <Field label="How many payers" name="first" inputMode="numeric" value={first} onChange={(e) => setFirst(e.target.value.replace(/\D/g, ""))} error={wrong(error, "first") ?? (first && !n ? "At least one." : undefined)} hint={`Of ${count(r.payers)}. Billing then pauses, so you can look at the result.`} />
        {confirm}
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

const onAccountWords: Record<string, string> = {
  not_billed: "On no bill yet", other_system: "Another system charges this payer", other_currency: "Sold in another currency",
};

/** Every membership of the month: billed, excused, or to look at. */
function Check({ run: r }: { run: Run }) {
  const [asking, setAsking] = useState<Schemas["LeftOver"]>(), [waiving, setWaiving] = useState<Schemas["BookingFee"]>(), can = useCan(r.club_id);
  const q = useQuery({ queryKey: ["billing", "check", r.id], queryFn: () => ask(api.GET("/v1/billing/runs/{id}/check", { params: { path: { id: r.id } } })) });
  if (q.error) return <Section title="Was anybody missed?"><Failed error={q.error} again={() => q.refetch()} /></Section>;
  if (!q.data) return <Section title="Was anybody missed?"><Loading rows={2} /></Section>;
  const c = q.data, below = c.credit_left.length + c.old_days.length + c.booking_fees.length + c.on_account.length;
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
            { name: "Why", phone: true, cell: (l) => <><Problem>{leftOver[l.reason] ?? l.reason}</Problem>{l.note && <small>{l.note}</small>}{l.days > 0 && (!l.note || l.in_the_way.length > 0) && <small>{many(l.days, "day")} of the month</small>}{l.in_the_way.map((p) => p.person_id && <Link key={p.person_id} to={`/members/${p.person_id}/payments`}>{p.name}</Link>)}{l.credit_id && can("billing.write") && <TextButton onClick={() => setAsking(l)}>Say what it was for</TextButton>}</> },
            { name: "Amount", right: true, cell: (l) => (l.amount_minor ? money(l.amount_minor, r.currency) : null) },
          ]} />
          {c.listed.some((l) => l.reason === "not_billed") && <BillTheRest run={r} />}
          {c.listed.some((l) => ["not_billed", "other_system"].includes(l.reason) && l.amount_minor > 0) && <p className="quiet">What is not billed is shown by its price, whoever pays it, before any tax that is added.</p>}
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
            { name: "Why", cell: (f) => <Problem>{feeWords[f.reason]}</Problem> }, { name: "Fee", right: true, phone: true, cell: (f) => money(f.amount_minor, r.currency) },
          ]} />
          {!settles(can) && <WhoCan to="settle a fee" needs={["billing.write"]} club={r.club_id} />}
          {c.booking_fees.length > 100 && <p className="quiet">The first 100 of {count(c.booking_fees.length)}.</p>}
        </Section>
      )}
      {c.on_account.length > 0 && (
        <Section title="Bought on account and on no bill">
          <p className="quiet">{money(c.on_account_minor, r.currency)} was bought at the desk before the preview.</p>
          <List label="Bought on account and on no bill" rows={c.on_account.slice(0, 100)} id={(o) => `${o.sale_id} ${o.account_id}`} name={(o) => o.payer ?? "Somebody"} sub={(o) => `Receipt ${o.number}, ${date(o.on)}`} columns={[
            { name: "Why", cell: (o) => <Problem>{onAccountWords[o.reason]}</Problem> }, { name: "Amount", right: true, phone: true, cell: (o) => money(o.amount_minor, r.currency) },
          ]} />
          {c.on_account.length > 100 && <p className="quiet">The first 100 of {count(c.on_account.length)}.</p>}
        </Section>
      )}
      {waiving && <SettleFee fee={waiving} club={r.club_id} currency={r.currency} onClose={() => setWaiving(undefined)} />}
      {asking && <WhatFor row={asking} currency={r.currency} onClose={() => setAsking(undefined)} />}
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
      <Button busy={look.isPending} onClick={() => { if (!look.isPending) look.mutate(); }}>Work out what is left</Button>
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
  const query = { state: get("state"), how: get("how"), change: get("change"), odd: get("odd"), line: get("line"), search: search.trim() || undefined, limit: Math.min(shown, 200) };
  const q = useQuery({
    queryKey: ["billing", "items", r.id, r.state === "running" ? r.version : r.state, query], placeholderData: keepPreviousData, refetchInterval: r.state === "running" ? 3000 : false,
    queryFn: () => ask(api.GET("/v1/billing/runs/{id}/items", { params: { path: { id: r.id }, query } })),
  });
  const items = q.data?.items ?? [], one = items.find((i) => i.id === open);
  const chosen = query.change ? (change[query.change]?.(q.data?.count ?? 0) ?? query.change) : query.odd ? odd[query.odd] : query.how ? how[query.how] : query.line ?? (query.state ? itemWord[query.state] : undefined);
  const started = r.state !== "ready" && r.kind === "bill";
  return (
    <div id="payers">
      <Section title={chosen ?? "Everyone"} aside={chosen && <Link to="." replace preventScrollReset>Show everyone</Link>}>
        <Search label="Find a payer" hint="Find a payer" value={search} onChange={setSearch} results={q.data && items.length > 0 && <span role="status">{many(q.data.count, "payer")}, {money(q.data.total_minor, r.currency)}</span>}>
          {started && <select aria-label="Status" value={query.state ?? ""} onChange={(e) => setParams(e.target.value ? { state: e.target.value } : {}, { replace: true, preventScrollReset: true })}><option value="">Any status</option>{r.by_state.map((s) => <option key={s.key} value={s.key}>{itemWord[s.key] ?? s.key}</option>)}</select>}
        </Search>
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={6} /> : !items.length ? <NothingHere /> : (
          <>
            <List label="Payers" first="Payer" rows={items} id={(i) => i.id} name={(i) => i.payer ?? "Unknown"} sub={(i) => [...new Set(i.lines.map((l) => l.description))].join(", ") || "Nothing to pay"} short={(i) => (started ? (bad.includes(i.state) ? <Problem>{itemWord[i.state]}</Problem> : i.note && itemWord[i.state]) : i.odd.length > 0 && <Problem>{oddWords(i.odd)}</Problem>)} open={(i) => setOpen(i.id)} current={open} old={q.isPlaceholderData} columns={[
              { name: started ? "Status" : "Look at", cell: (i) => (started ? <>{bad.includes(i.state) ? <Problem>{itemWord[i.state]}</Problem> : itemWord[i.state]}{i.note && <small>{i.note}</small>}</> : i.odd.length > 0 && <Problem>{oddWords(i.odd)}</Problem>) },
              { name: "Pays with", cell: (i) => i.method ?? how[i.how] },
              { name: "Last month", right: true, cell: (i) => money(i.previous_minor, i.currency) },
              { name: "This month", right: true, cell: (i) => money(i.net_minor, i.currency) },
              { name: "With tax", right: true, phone: true, cell: (i) => money(i.total_minor, i.currency) },
            ]} />
            {q.data.count > items.length && items.length < 200 && <More busy={q.isFetching} load={() => setShown(shown + PAGE * 3)} />}
            {items.length === 200 && q.data.count > 200 && <p className="quiet">The largest 200. Search to find anybody else.</p>}
          </>
        )}
      </Section>
      {one && <OnePayer item={one} onClose={() => setOpen(undefined)} />}
    </div>
  );
}

function OnePayer({ item: i, onClose }: { item: Item; onClose: () => void }) {
  const kinds: Record<string, string> = { started: "Started", ended: "Ended", frozen: "Frozen", back: "Back from a freeze", price: "New price", part_month: "A part of the month", yearly: "Yearly payment", once: "Single payment", caught_up: "Days from before", billed: "Billed already", shared: "Shared differently", extra: "Extras", free_days: "Free days", leaving: "Leaving early", booking_fee: "Late cancels and no shows", desk: "On account", corrected: "Correction of days billed before", left_out: "Left out, changed after the preview" };
  const back = i.lines.filter((l) => l.to_credit);
  return (
    <SidePanel title={i.payer ?? "Unknown"} about={itemWord[i.state]} to={i.person_id ? `/members/${i.person_id}/payments` : undefined} onClose={onClose} foot={i.invoice_id && <LinkButton to={`/invoices/${i.invoice_id}`}>Open invoice {i.invoice}</LinkButton>}>
      {i.note && <p className="problem">{i.note}</p>}
      <Sum lines={[...i.lines.filter((l) => !l.to_credit).map((l): [ReactNode, ReactNode] => [<>{l.description}{(l.detail || l.from) && <small>{l.detail ?? `${date(l.from!)} to ${date(l.to!)}`}</small>}</>, money(l.net_minor, i.currency)]), ["Tax", money(i.tax_minor, i.currency)]]} total={["This month", money(i.total_minor, i.currency)]} />
      {back.length > 0 && <div className="part"><h3>Goes back as credit</h3><Sum lines={back.map((l): [ReactNode, ReactNode] => [<>{l.description}{l.detail && <small>{l.detail}</small>}</>, money(-(l.net_minor + l.tax_minor), i.currency)])} total={["Credit with tax", money(i.credit_minor, i.currency)]} />{i.credit_note_id && <p><Link className="link" to={`/invoices/${i.credit_note_id}`}>Open the credit note</Link></p>}</div>}
      {i.changes.length > 0 && <div className="part"><h3>Since last month</h3><Sum lines={[["Last month before tax", money(i.previous_minor, i.currency)], ...i.changes.map((c): [ReactNode, ReactNode] => [`${kinds[c.kind] ?? c.kind}: ${c.plan}${c.person ? `, ${c.person}` : ""}`, signed(c.amount_minor, i.currency)])]} total={["This month before tax", money(i.net_minor, i.currency)]} /></div>}
      {i.odd.length > 0 && <div className="part"><h3>Look at</h3>{i.odd.map((o) => <p key={o} className="problem">{odd[o] ?? o}</p>)}</div>}
    </SidePanel>
  );
}
