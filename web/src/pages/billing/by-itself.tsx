import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { ask, sure, type Schemas } from "../../api";
import { useZone } from "../../club";
import { count, date, dayIn, hour, many, momentIn, money, month, todayIn } from "../../format";
import { useGoAfter } from "../../kept";
import { type Action, Button, Choose, Dialog, Facts, Failed, Field, LinkButton, Loading, Now, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { addMonths } from "../../ui/dates";
import { less, rightsOf, signed, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Plan = Schemas["BillingByItself"];
type Club = Schemas["Club"];

export const nth = (day: number) => { const n = new Intl.PluralRules("en", { type: "ordinal" }).select(day); return `${day}${{ one: "st", two: "nd", few: "rd" }[n as string] ?? "th"}`; };
export const hourOf = (h: number) => hour(`${String(h).padStart(2, "0")}:00`);
/** What a club chooses, with the month it would begin with. */
export const what = (day: number, at: number, first: string) => `On the ${nth(day)} at ${hourOf(at)} Harbor bills ${month(first, true).replace(/ \d+$/, "")} and charges the cards and bank accounts on file.`;
export const needs = ["settings.manage", "billing.write", "billing.read"];
const mayDecide = (can: (right: string) => boolean) => needs.every(can);

/** The day, the hour and the limit, with the choice itself. */
export function Decide({ plan: p, onClose }: { plan: Plan; onClose: () => void }) {
  const [on, setOn] = useState(p.bills ?? true), [day, setDay] = useState(String(p.day)), [at, setAt] = useState(p.hour), [limit, setLimit] = useState(String(p.limit_percent));
  const save = useDo((body: Schemas["DecideByItself"], key) => sure(() => api.PUT("/v1/clubs/{id}/billing/by-itself", { params: { path: { id: p.club_id }, header: { "If-Match": `"${p.version}"` } }, headers: key, body })), (now) => { toast(now.bills ? "Harbor bills this club by itself." : "Harbor does not bill this club by itself."); onClose(); });
  const chosen = Number(day), fine = chosen >= 1 && chosen <= 28;
  return (
    <Dialog title="Monthly billing" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending && fine) save.mutate({ bills: on, day: chosen, hour: at, limit_percent: Number(limit) }); }}>
        <Tick label="Harbor bills this club by itself" checked={on} onChange={(e) => setOn(e.target.checked)} />
        <div className="two">
          <Field label="Day of the month" name="day" inputMode="numeric" value={day} onChange={(e) => setDay(e.target.value.replace(/\D/g, "").slice(0, 2))} error={wrong(save.error, "day") ?? (day && !fine ? "From 1 to 28." : undefined)} />
          <Choose label="Hour" name="hour" value={at} onChange={(e) => setAt(Number(e.target.value))} error={wrong(save.error, "hour")}>{Array.from({ length: 24 }, (_, h) => <option key={h} value={h}>{hourOf(h)}</option>)}</Choose>
        </div>
        <Field label="Stop when the total is this many percent above last month" name="limit_percent" inputMode="numeric" value={limit} onChange={(e) => setLimit(e.target.value.replace(/\D/g, "").slice(0, 4))} error={wrong(save.error, "limit_percent")} hint="Then nobody is billed until a person has looked." />
        <p>{on ? fine && what(chosen, at, p.month) : "A person works out each month and starts it."}</p>
        <Wrong error={save.error} fields={["day", "hour", "limit_percent"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind={on && !p.bills ? "blue" : "main"} busy={save.isPending}>{on && !p.bills ? "Switch it on" : "Save"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** In the billing setup of a club. */
export function BillingDay({ club, zone }: { club: string; zone: string }) {
  const [asking, setAsking] = useState(false), can = useCan(club);
  const q = useQuery({ queryKey: ["billing", "by-itself", club], queryFn: () => ask(api.GET("/v1/clubs/{id}/billing/by-itself", { params: { path: { id: club } } })) });
  const p = q.data;
  return (
    <Section title="Monthly billing" aside={p && mayDecide(can) && p.not_yet !== "other_system" && <TextButton onClick={() => setAsking(true)}>{p.bills === null || p.bills === undefined ? "Decide" : "Change"}</TextButton>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !p ? <Loading rows={3} /> : (
        <>
          <p>{p.not_yet === "other_system" ? "Another system charges the members of this club." : p.bills ? what(p.day, p.hour, p.month) : p.bills === false ? "A person works out each month and starts it." : <Problem>Nobody has decided whether Harbor bills this club by itself.</Problem>}</p>
          {p.bills && <Facts rows={[["Stops at", `More than ${count(p.limit_percent)} percent above last month`], ["Switched on", p.decided_at && `${date(dayIn(p.decided_at, zone))}${p.decided_by ? ` by ${p.decided_by}` : ""}`]]} />}
        </>
      )}
      {asking && p && <Decide plan={p} onClose={() => setAsking(false)} />}
    </Section>
  );
}

type Live = Schemas["RunRow"] | undefined;
/** The run Harbor has worked out for the month that comes next. */
const worked = (p: Plan, live: Live) => (live?.by_itself && !live.rest_of && live.state === "ready" && live.period_start === p.month ? live : undefined);
/** Whether the next run is said on top, with its buttons. */
export const hasNext = (p: Plan, live: Live) => Boolean(p.bills && !p.not_yet && !p.paused_at && !worked(p, live)?.stopped);

const names = (months: string[]) => new Intl.ListFormat("en").format(months.map((m) => month(m, true)));

/** The months whose day passed without a run. */
export function LateMonths({ plan: p }: { plan: Plan }) {
  if (!p.late.length) return null;
  const all = p.late.map((l) => l.month), far = p.late.filter((l) => l.too_far).map((l) => l.month), near = all.filter((m) => !far.includes(m));
  return (
    <Now problem title={`${names(all)} ${all.length === 1 ? "is" : "are"} not billed`}>
      {near.length > 0 && <p>{p.paused_at ? `Billing is paused. After Go on, Harbor bills ${names(near)} with the next run.` : p.bills ? `The next run bills ${names(near)} as well.` : `Work ${names(near)} out and start the run.`}</p>}
      {far.length > 0 && <p>No billing run goes back to {names(far)}. Once a later month is billed, each member is listed under <Link to={far.length === 1 ? `/unbilled?month=${far[0]}` : "/unbilled"}>Months not billed</Link>. Bill {far.length === 1 ? "it" : "them"} there, or decide not to.</p>}
    </Now>
  );
}

/** Whether Harbor bills this run by itself, and when. A month that a person works out sooner is worked out anew at its hour. */
export const billsItself = (p: Plan | undefined, r: Schemas["BillingRun"]) => {
  if (r.kind !== "bill" || r.state !== "ready" || r.stopped || r.cannot_charge || (r.needs_approval && !r.approved_by)) return undefined;
  if (!p) return r.by_itself ? r.due_at ?? undefined : undefined;
  if (!p.bills || p.paused_at || p.not_yet) return undefined;
  return r.by_itself ? r.due_at ?? undefined : r.period_start === p.month ? p.next_at : undefined;
};

/** Harbor does not bill the club by itself, or not at the moment. It leads to what changes that. */
export function NotByItself({ plan: p, club }: { plan: Plan; club: { id: string; time_zone: string } }) {
  const can = useCan(club.id), [asking, setAsking] = useState(false);
  const act = useDo((action: string, key) => sure(() => api.POST("/v1/clubs/{id}/billing/by-itself", { params: { path: { id: club.id } }, headers: key, body: { action } })), () => toast("Harbor goes on by itself."));
  if (p.not_yet === "other_system") return null;
  if (!p.bills) {
    const nobody = p.bills === null || p.bills === undefined;
    return (
      <>
        <Now title={nobody ? "Nobody has decided whether Harbor bills this club by itself" : "Harbor does not bill this club by itself"} action={mayDecide(can) && <Button kind={nobody ? "blue" : "plain"} onClick={() => setAsking(true)}>Switch it on</Button>}>
          <p>{nobody ? what(p.day, p.hour, p.month) : "A person works out each month and starts it."}</p>
          {!mayDecide(can) && can("billing.read") && <p className="quiet">To switch it on, ask somebody whose role has {rightsOf(needs.filter((n) => !can(n)))}.</p>}
        </Now>
        {asking && <Decide plan={p} onClose={() => setAsking(false)} />}
      </>
    );
  }
  if (!p.paused_at) return null;
  return (
    <Now problem title="Nothing is billed by itself" action={can("billing.write") && <Button kind="blue" busy={act.isPending} onClick={() => { if (!act.isPending) act.mutate("go_on"); }}>Go on</Button>}>
      <p>{p.paused_why ?? `${p.paused_by ?? "Somebody"} paused it on ${momentIn(p.paused_at, club.time_zone)}.`}</p>
      <Wrong error={act.error} />
      <WhoCan to="let it go on" needs={["billing.write"]} club={club.id} />
    </Now>
  );
}

/** What comes next, on top of the billing runs. `more` makes the menu beside its buttons, with what else can be done. */
export function NextRun({ plan: p, club, live, waits, more }: { plan: Plan; club: Club; live: Live; waits: number; more: (also: Action[]) => ReactNode }) {
  const go = useGoAfter(), can = useCan(club.id);
  const own = worked(p, live);
  const run = useQuery({ queryKey: ["billing", "run", own?.id], enabled: Boolean(own), queryFn: () => ask(api.GET("/v1/billing/runs/{id}", { params: { path: { id: own!.id } } })) }).data;
  const act = useDo((action: string, key) => sure(() => api.POST("/v1/clubs/{id}/billing/by-itself", { params: { path: { id: club.id } }, headers: key, body: { action } })), () => toast("Paused. No run starts by itself."));
  const early = useDo((_: void, key) => ask(api.POST("/v1/billing/runs", { headers: key, body: { club_id: club.id, month: p.month, compare: false, needs_approval: false } })), (r) => go(`/billing/${r.id}`, "The billing run is being worked out.", { state: { start: true } }));
  if (p.not_yet === "other_system") return null;
  if (!p.bills || p.paused_at) return <NotByItself plan={p} club={club} />;
  if (p.not_yet === "first_run") return <Now title="A person starts the first run after the move"><p>It begins with a small group. A month in which nobody has anything to pay ends by itself. After the first run, Harbor bills by itself on the {nth(p.day)} at {hourOf(p.hour)}.</p></Now>;
  if (own?.stopped) return (
    <Now problem title={`Harbor did not bill ${month(own.period_start, true)}`} action={<LinkButton kind="main" to={`/billing/${own.id}`}>Open it</LinkButton>}><Reasons of={own.stopped} /></Now>
  );
  const difference = run && run.net_minor - run.previous_minor;
  // The server works out no month after the next one.
  const near = p.month <= addMonths(`${todayIn(club.time_zone).slice(0, 7)}-01`, 1);
  const waiting = own?.needs_approval && !own.approved_by, which = dayIn(p.next_at, club.time_zone).slice(0, 7) === p.month.slice(0, 7) ? "" : ` It bills ${month(p.month, true)}.`;
  return (
    <section className="next-run" aria-label="Next run">
      <header>
        <div><h2>Next run: {momentIn(p.next_at, club.time_zone)}</h2><p className="quiet">{waiting ? "It waits until somebody approves it." : own ? "Automatic. The amounts are worked out again at that hour." : "Automatic. The amounts are worked out three days before."}{which}</p></div>
        {can("billing.write") && <div className="actions">
          <Button busy={act.isPending} onClick={() => { if (!act.isPending) act.mutate("pause"); }}>Pause</Button>
          {waiting && <LinkButton to={`/billing/${own.id}`}>Open it</LinkButton>}
          {more(waiting || (!own && (live || !near)) ? [] : [{ name: "Run now", do: () => (own ? go(`/billing/${own.id}`, undefined, { state: { start: true } }) : !early.isPending && early.mutate()) }])}
        </div>}
      </header>
      <dl>
        <div><dt>Payers</dt><dd>{own ? <Link className="link" to={`/billing/${own.id}`}>{count(own.payers)}</Link> : <span className="quiet">Not yet known</span>}</dd></div>
        <div><dt>{own && less(own) ? "Billed" : "Total"}</dt><dd>{own ? money(own.total_minor, own.currency) : <span className="quiet">Not yet known</span>}</dd></div>
        {own && less(own) && <div><dt>Charged</dt><dd>{money(own.charged_minor!, own.currency)}</dd></div>}
        {own && own.not_billed_payers > 0 && <div><dt>Waits for an answer</dt><dd><Link className="link" to={`/billing/${own.id}?waits=1#payers`}>{money(own.not_billed_minor, own.currency)}</Link></dd></div>}
        <div><dt>Difference to last month</dt><dd>{difference !== undefined && own ? signed(difference, own.currency) : <span className="quiet">Not yet known</span>}</dd></div>
        <div><dt>Needs attention</dt><dd>{waits ? <Problem>{count(waits)}</Problem> : "Nothing"}</dd></div>
      </dl>
      <Wrong error={act.error ?? early.error} />
    </section>
  );
}

/** The prices of plans and extras in a run that are far above what they cost before. One answer holds for everybody who pays the price. */
export const PriceQuestions = ({ run: r }: { run: Schemas["BillingRun"] }) => (r.kind === "bill" ? <>{r.prices.map((p) => <PriceQuestion key={`${p.about_id} ${p.price_minor}`} run={r} price={p} />)}<OneByOne run={r} /></> : null);

/** Whoever has an amount that is asked about at them alone, so that an answer to a price does not look like the last one. */
function OneByOne({ run: r }: { run: Schemas["BillingRun"] }) {
  const { payers: n, first } = r.asked_one_by_one;
  if (!n) return null;
  const who = [...first.map((f) => f.payer ?? "Unknown"), ...(n > first.length ? [many(n - first.length, "other")] : [])];
  const others = r.prices.some((p) => !p.wrong_by);
  return (
    <Now problem title={`${many(n, others ? "more question" : "question")}: ${n === 1 ? "is the amount" : "are the amounts"} right for ${new Intl.ListFormat("en").format(who)}?`} action={<LinkButton to={`/billing/${r.id}?waits=1#payers`}>{n === 1 ? "See the question" : "See the questions"}</LinkButton>}>
      <p>Far above the usual one. {n === 1 ? "This payer is" : `These ${count(n)} payers are`} not billed until somebody answers.</p>
    </Now>
  );
}

/** What a price was before, for everybody who is asked about. */
const before = (p: Schemas["PriceQuestion"], currency: string) => {
  const least = money(p.was_minor ?? 0, currency), most = money(p.was_most_minor ?? 0, currency);
  return p.was_prices > 2 ? `between ${least} and ${most}` : p.was_prices === 2 ? `${least} or ${most}` : least;
};

export function PriceQuestion({ run: r, price: p }: { run: Schemas["BillingRun"]; price: Schemas["PriceQuestion"] }) {
  const can = useCan(r.club_id), zone = useZone(r.club_id), price = money(p.price_minor, r.currency), fee = p.kind === "fee", joining = p.kind === "joining";
  const say = useDo(
    (is_right: boolean, key) => ask(api.POST("/v1/billing/runs/{id}/prices", { params: { path: { id: r.id } }, headers: key, body: { about_id: p.about_id, price_minor: p.price_minor, is_right } })),
    (now) => toast(now.prices.some((x) => x.about_id === p.about_id && x.price_minor === p.price_minor) ? joining ? "Nobody is billed this fee. Let it go under Months not billed." : fee ? "Nobody is billed this fee. Let it go or undo it at each member." : "Nobody is billed at this price. Undo it on the page of each member." : "Confirmed. Harbor bills them by itself."),
  );
  const send = (is_right: boolean) => () => { if (!say.isPending) say.mutate(is_right); };
  const title = `${p.name} ${p.was_minor ? `went from ${before(p, r.currency)} to ${price}` : `costs ${price}`} at ${many(p.members, "member")}. ${p.wrong_by ? "The price is wrong." : "Is that right?"}`;
  return (
    <Now problem title={title} action={can("billing.write") && <>{!p.wrong_by && <Button busy={say.isPending} onClick={send(false)}>No</Button>}<Button kind="main" busy={say.isPending} onClick={send(true)}>{p.wrong_by ? "It is right" : "Yes"}</Button></>}>
      <p>{p.first_day && `From ${date(p.first_day)}. `}{p.changed_by && `Changed by ${p.changed_by}${p.changed_at && zone ? ` on ${momentIn(p.changed_at, zone)}` : ""}.`}</p>
      <p>{p.wrong_by ? joining ? `${p.wrong_by} said so, and nobody is billed this fee. Let it go under Months not billed, one member at a time, and correct it on the plan. Harbor bills the rest the next day.` : `${p.wrong_by} said so, and nobody is billed ${fee ? "this fee. Let it go, or undo it and enter it again, on the page" : "at this price. Undo it on the page"} of each member, one at a time. Harbor bills whoever is corrected the next day.` : `${p.members === 1 ? "This member is" : `These ${count(p.members)} are`} not billed until somebody answers.${p.waits_with > 0 ? ` ${p.waits_with === 1 ? "1 payer who shares a membership with them waits" : `${count(p.waits_with)} payers who share a membership with them wait`} too.` : ""}`}</p>
      {p.wrong_by && <p><Link className="link" to={`/billing/${r.id}?about=${p.about_id}#payers`}>Show {p.members === 1 ? "the member" : `these ${count(p.members)} members`}</Link></p>}
      <Wrong error={say.error} />
      <WhoCan to="answer" needs={["billing.write"]} club={r.club_id} />
    </Now>
  );
}

/** The same questions for a run that is only known by its id. */
export function PricesOf({ id }: { id: string | undefined }) {
  const run = useQuery({ queryKey: ["billing", "run", id], enabled: Boolean(id), queryFn: () => ask(api.GET("/v1/billing/runs/{id}", { params: { path: { id: id! } } })) }).data;
  return run ? <PriceQuestions run={run} /> : null;
}

/** Why Harbor did not start a run, a line for each reason. */
export const Reasons = ({ of }: { of: string }) => <>{of.split("\n").map((why) => <p key={why}>{why}</p>)}</>;
