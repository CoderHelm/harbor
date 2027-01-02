import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { Failure, type Schemas } from "../../api";
import { every, many, money, phone } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, Choose, DateField, Failed } from "../../ui";
import { isAsked } from "./asked";
import { call, dated, dayAt, local as inWords, type Membership, next, renew, said, say } from "./data";
import { SignFirst } from "./papers";
import { Fact, Nothing, Part, Row, Sheet, Waits } from "./parts";
import { useReceipts } from "./receipts";

type Ask = Schemas["ChangeAsk"];
type Options = Schemas["ChangeOptions"];
type Effect = Schemas["ChangeEffect"];
type Back = Schemas["TakeBackOption"];
type Open = { of: "freeze"; kind: string } | { of: "unfreeze" | "plan" | "leave" } | { of: "back"; back: Back };
type Its = { m: Membership; o: Options; today: string; /** A day as it is read. */ date: (day: string) => string; open: (next?: Open) => void };

const sum = (m: Schemas["Money"]) => money(m.amount_minor, m.currency);
const cost = (m?: Schemas["Money"] | null, what = "") => (m && m.amount_minor > 0 ? `${sum(m)}${what}` : "No fee");
const early = " for leaving early";
const feeOf = (f: Schemas["FreezeOption"]) => `${cost(f.fee)}${f.fee && !f.fee_once ? " a month" : ""}`;
const named = (f: Schemas["FreezeOption"]) => (f.kind === "ordinary" ? "Freeze" : /freeze/i.test(f.name) ? f.name : `${f.name} freeze`);

/** Limits and prices are those of the day a change begins, so another day asks again. */
const useOptions = (id: string, on?: string | null) =>
  useQuery({ queryKey: ["my", "options", id, on ?? ""], queryFn: () => call<Options>(`/memberships/${id}/options${on ? `?on=${on}` : ""}`), placeholderData: keepPreviousData });

/** The way to the bill that is late, and back to the freeze once it is paid. */
function PayFirst({ m, kind, late, today }: { m: Membership; kind: string; late?: Schemas["Money"] | null; today: string }) {
  const due = useReceipts().data?.pages.flatMap((p) => p.receipts).filter((r) => r.state === "open" && r.club_id === m.club_id && r.due_on && r.due_on < today) ?? [];
  return <Link className="m-word" to={due.length === 1 ? `/my/bills/${due[0]!.id}` : "/my/bills"} state={{ then: `/my/membership?${new URLSearchParams({ of: m.id, freeze: kind })}` }}>{late ? `Pay ${sum(late)}` : "See your bills"}</Link>;
}

/** What the member can change by themselves, and where to ask for the rest. */
export function Changes({ m, zone }: { m: Membership; zone: string }) {
  const [at, setAt] = useSearchParams(), kind = at.get("of") === m.id && at.get("freeze");
  const options = useOptions(m.id), o = options.data, [open, setOpen] = useState<Open | undefined>(kind ? { of: "freeze", kind } : undefined);
  const today = dayAt(new Date(), zone), date = (day: string) => dated(day, today), local = (text: string) => inWords(text, today);
  const its = o && { m, o, today, date, open: (next?: Open) => { setOpen(next); if (kind) setAt({}, { replace: true }); } };
  const back: Record<string, string> = { cancel: "Keep my membership", freeze: "Call off the freeze", unfreeze: "Stay frozen as planned", change_plan: `Stay on ${m.plan}` };
  const planned = (b: Back) => ({ cancel: `Your last day is ${date(b.on)}`, freeze: `It begins on ${date(b.on)}`, unfreeze: `You come back on ${date(b.on)}`, change_plan: `You change to ${b.plan} on ${date(b.on)}` })[b.kind];
  const asks = o && (o.note || o.plans_note || o.cancel?.ask_desk || o.freezes.some((f) => f.ask_desk));
  return (
    <Part title="Change" asked={options} rows={3}>
      {o && (
        <>
          <ul>
            {o.take_back.map((b) => <Row key={b.change_id} title={back[b.kind]} text={planned(b)} onOpen={() => setOpen({ of: "back", back: b })} />)}
            {o.freezes.map((f) => {
              const no = f.no ? local(f.no) : f.needs_document ? `At the front desk. Bring: ${f.needs_document}` : f.ask_desk ? "At the front desk" : undefined;
              return <Row key={f.kind} title={named(f)} text={no ?? feeOf(f)} end={f.no && f.pay_first && <PayFirst m={m} kind={f.kind} late={f.pay_first} today={today} />} onOpen={no ? undefined : () => setOpen({ of: "freeze", kind: f.kind })} />;
            })}
            {o.unfreeze && <Row title="End the freeze" text={`You can come back from ${date(o.unfreeze.first_day)}`} onOpen={() => setOpen({ of: "unfreeze" })} />}
            {o.plans.length > 0 && <Row title="Change plan" text={many(o.plans.length, "other plan")} onOpen={() => setOpen({ of: "plan" })} />}
            {o.cancel && <Row title="End membership" text={o.cancel.ask_desk ? "At the front desk" : `Last day would be ${date(o.cancel.first_last_day)}`} onOpen={() => setOpen({ of: "leave" })} />}
            {asks && o.club.phone && <Row title="Front desk" text={o.club.address} end={<a className="m-word" href={`tel:${o.club.phone}`}>{phone(o.club.phone)}</a>} />}
          </ul>
          {o.note && <Nothing>{local(o.note)}</Nothing>}
          {o.plans_note && <Nothing>{local(o.plans_note)}</Nothing>}
        </>
      )}
      {its && open?.of === "freeze" && o.freezes.some((f) => f.kind === open.kind && !f.no && !f.ask_desk) && <Freeze {...its} kind={open.kind} />}
      {its && open?.of === "unfreeze" && <Unfreeze {...its} />}
      {its && open?.of === "plan" && <Plan {...its} />}
      {its && open?.of === "leave" && (o.cancel?.ask_desk ? <LeaveAtDesk {...its} /> : <Leave {...its} />)}
      {its && open?.of === "back" && <Agree {...its} title={back[open.back.kind]!} ask={{ kind: "take_back", change_id: open.back.change_id }} label={back[open.back.kind]!} done="Saved." />}
    </Part>
  );
}

/** What it does and costs is said by the server for exactly these days, and what was read is what is sent back. */
function Agree({ m, o, today, open, title, ask, label, done, first = "Choose the days first.", costs, after, children }: Its & { title: string; ask: Ask | null; label: string; done: string; /** What is missing while there is nothing to show. */ first?: string; /** The price, right under the button, where what changes is longer than the screen. */ costs?: (fee?: Schemas["Money"] | null) => string; after?: ReactNode; children?: ReactNode }) {
  const local = (text: string) => inWords(text, today), client = useQueryClient(), each = useKeptEach(), about = JSON.stringify(ask);
  const effect = useQuery({ queryKey: ["my", "effect", m.id, ask], enabled: Boolean(ask), retry: false, staleTime: 0, queryFn: () => call<Effect>(`/memberships/${m.id}/changes/preview`, ask) });
  const [busy, setBusy] = useState(false), [error, setError] = useState<{ about: string; was: unknown }>();
  const shows = !effect.isFetching && !effect.error ? effect.data : undefined, paper = shows?.sign_first[0];
  // Other days are another change. The same days pressed twice are one.
  const save = async () => {
    if (!shows || !ask) return;
    setBusy(true);
    setError(undefined);
    try {
      const body = { ...ask, seen: shows.seen };
      await each(JSON.stringify(body), (key) => call<Effect>(`/memberships/${m.id}/changes`, body, key));
      say(done);
      open();
    } catch (was) {
      if (isAsked(was)) { say(was.message); open(); } else setError({ about, was });
    } finally {
      setBusy(false);
      void renew(client);
    }
  };
  const wrong = error?.about === about ? error.was : undefined, again = wrong instanceof Failure && wrong.kind === "changed_since";
  return (
    <Sheet title={title} onClose={() => open()}>
      {children}
      <section className="m-effect" aria-live="polite" aria-busy={effect.isFetching}>
        <h3>What changes</h3>
        {!ask ? <p className="m-note">{first}</p> : effect.isFetching ? <Waits rows={4} /> : effect.error ? <><p className="problem">{local(effect.error.message)}</p>{ask.kind === "freeze" && effect.error instanceof Failure && effect.error.kind === "pay_first" && <PayFirst m={m} kind={ask.freeze_kind ?? "ordinary"} late={o.freezes.find((f) => f.kind === ask.freeze_kind)?.pay_first} today={today} />}</> : <ul>{shows?.says.map((s) => <li key={s}>{local(s)}</li>)}</ul>}
      </section>
      {after}
      <div className="m-foot">
        {wrong !== undefined && !again && <Failed error={wrong} />}
        {paper && ask?.kind === "change_plan"
          ? <><SignFirst ask={{ for_plan: { membership_id: m.id, plan_id: ask.plan_id } }} back={{ to: `/my/membership?of=${m.id}`, name: "membership" }}>Sign: {paper.title}</SignFirst><p>This plan asks for it before you change.</p></>
          : <Button kind="main" busy={busy} disabled={!shows} onClick={save}>{label}</Button>}
        {again ? <p className="m-red" role="alert">{wrong.message}</p> : shows && costs && <p>{costs(shows.fee)}</p>}
        {ask?.kind !== "take_back" && <button type="button" className="m-word" onClick={() => open()}>Keep as it is</button>}
      </div>
    </Sheet>
  );
}

function Freeze({ kind, ...its }: Its & { kind: string }) {
  const { date } = its;
  const first = its.o.freezes.find((f) => f.kind === kind)!;
  const [from, setFrom] = useState<string | null>(first.first_day);
  const f = useOptions(its.m.id, from).data?.freezes.find((x) => x.kind === kind) ?? first;
  const usual = Math.min(Math.max(30, f.least_days), f.most_days);
  const [until, setUntil] = useState<string | null>(next(first.first_day, usual - 1));
  const left = said(f.days_left != null && `${many(f.days_left, "day")} left this year`, f.times_left != null && `${many(f.times_left, "freeze")} left this year`);
  const move = (day: string | null) => {
    setFrom(day);
    if (day && (!until || until < next(day, f.least_days - 1) || until > next(day, f.most_days - 1))) setUntil(next(day, usual - 1));
  };
  return (
    <Agree {...its} title={kind === "ordinary" ? "Freeze membership" : named(f)} ask={from && until ? { kind: "freeze", from, until, freeze_kind: kind } : null} label={from ? `Freeze from ${date(from)}` : "Freeze"} done={from ? `Frozen from ${date(from)}.` : ""}>
      <div className="m-pair">
        <DateField label="First day" from={its.today} value={from} min={first.first_day} onChange={move} />
        <DateField label="Last day" from={its.today} value={until} min={from ? next(from, f.least_days - 1) : undefined} max={from ? next(from, f.most_days - 1) : undefined} onChange={setUntil} />
      </div>
      <p className="m-note">{f.least_days === f.most_days ? many(f.least_days, "day") : `${f.least_days} to ${many(f.most_days, "day")}`}{left && `. ${left}`}</p>
    </Agree>
  );
}

function Unfreeze(its: Its) {
  const { date } = its, u = its.o.unfreeze!, [on, setOn] = useState<string | null>(u.first_day);
  return (
    <Agree {...its} title="End the freeze" ask={on ? { kind: "unfreeze", on } : null} label={on ? `Come back on ${date(on)}` : "Come back"} done={on ? `You are back on ${date(on)}.` : ""} first="Choose the day first.">
      <DateField label="First day back" from={its.today} value={on} min={u.first_day} max={u.frozen_until ?? undefined} onChange={setOn} />
    </Agree>
  );
}

function Plan(its: Its) {
  const { date } = its, first = next(its.today, 1), [on, setOn] = useState<string | null>(first), [id, setId] = useState<string>();
  const now = useOptions(its.m.id, on), o = now.data ?? its.o, chosen = o.plans.find((p) => p.plan_id === id);
  return (
    <Agree {...its} title="Change plan" ask={chosen && on && !now.isPlaceholderData ? { kind: "change_plan", plan_id: chosen.plan_id, on: chosen.from } : null} label={chosen ? `Change to ${chosen.name}` : "Change plan"} done={chosen ? `You are on ${chosen.name} from ${date(chosen.from)}.` : ""} first={chosen ? "Choose the day first." : "Choose a plan first."}>
      <fieldset className="m-cards">
        <legend>Your plan now is {its.m.plan}</legend>
        {o.plans.map((p) => (
          <label key={p.plan_id} className="m-person">
            <span>
              <b>{p.name}</b>
              <small>{p.first_price && p.first_price_until ? `${sum(p.first_price)} ${every[p.billing_cadence]} until ${date(p.first_price_until)}, then ${sum(p.price)}` : `${sum(p.price)} ${every[p.billing_cadence]}`}</small>
              <small>{p.commitment_months ? `Minimum term of ${many(p.commitment_months, "month")}` : "No minimum term"}{p.people_covered > 1 && `, for up to ${p.people_covered} people`}</small>
            </span>
            <input type="radio" name="plan" checked={p.plan_id === id} onChange={() => setId(p.plan_id)} /><i className="m-box m-round" aria-hidden="true" />
          </label>
        ))}
      </fieldset>
      <DateField label="From" from={its.today} value={on} min={first} onChange={setOn} />
      {chosen && on && chosen.from !== on && <p className="m-note">A change to this plan begins with a month, so it is from {date(chosen.from)}.</p>}
    </Agree>
  );
}

const rules = (c: Schemas["CancelOption"], date: Its["date"]) => `${c.notice_days > 0 ? `This membership needs ${many(c.notice_days, "day")} of notice.` : "No notice is needed."}${c.commitment_ends_on ? ` Your minimum term is until ${date(c.commitment_ends_on)}.` : ""}`;
/** A name stands inside a sentence here. Letters that are short for something stay as they are. */
const inside = (name: string) => (/^\p{Lu}(?!\p{Lu})/u.test(name) ? name[0]!.toLowerCase() + name.slice(1) : name);
const free = (c: Schemas["CancelOption"]) => (c.early && c.free_for.length > 0 ? ` Leaving early is free for some reasons: ${c.free_for.map(inside).join(", ")}. Ask the front desk.` : "");

function Leave(its: Its) {
  const { date } = its, c = its.o.cancel!, [way, setWay] = useState<"free" | "early" | "other">("free"), [other, setOther] = useState<string | null>(null), [why, setWhy] = useState("");
  const day = way === "other" ? other : way === "early" ? c.early!.last_day : c.first_last_day;
  const freeze = c.offer.includes("freeze") && its.o.freezes.find((f) => !f.no && !f.ask_desk), plans = c.offer.includes("plan") && its.o.plans.length;
  const choice = (is: typeof way, what: string, fee?: string) => <label className="m-person"><span><b>{what}</b>{fee && <small>{fee}</small>}</span><input type="radio" name="when" checked={way === is} onChange={() => setWay(is)} /><i className="m-box m-round" aria-hidden="true" /></label>;
  return (
    <Agree {...its} title="End membership" ask={day ? { kind: day < c.first_last_day ? "leave_early" : "cancel", last_day: day, reason_id: why || null } : null} label={day ? `End on ${date(day)}` : "End membership"} done={day ? `Your membership ends on ${date(day)}.` : ""} first="Choose the day first."
      costs={(fee) => (fee ? `${cost(fee, early)}, on your next bill` : "No fee for leaving")}
      after={<>
        {c.reasons.length > 0 && <Choose label="Why are you leaving?" optional value={why} onChange={(e) => setWhy(e.target.value)}><option value="">Rather not say</option>{c.reasons.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>}
        {(freeze || plans) && <section><div className="m-effect"><h3>Or stay another way</h3></div><ul>
          {freeze && <Row title="Freeze" text={feeOf(freeze)} onOpen={() => its.open({ of: "freeze", kind: freeze.kind })} />}
          {plans && <Row title="Change plan" text={many(plans, "other plan")} onOpen={() => its.open({ of: "plan" })} />}
        </ul></section>}
      </>}>
      <fieldset className="m-cards"><legend>Your last day</legend>
        {choice("free", date(c.first_last_day), "No fee")}
        {c.early && choice("early", date(c.early.last_day), cost(c.early.fee, early))}
        {choice("other", "Another day")}
      </fieldset>
      {way === "other" && <DateField label="Last day" from={its.today} value={other} min={c.early?.last_day ?? c.first_last_day} onChange={setOther} />}
      <p className="m-note">{rules(c, date)}{free(c)}</p>
    </Agree>
  );
}

/** Leaving is never only refused: the member sees how, when and for how much. */
function LeaveAtDesk({ o, date, open }: Its) {
  const c = o.cancel!;
  return (
    <Sheet title="End membership" onClose={() => open()}>
      <p className="m-note">{o.club.name} ends memberships at the front desk. These are the days if you tell them today.</p>
      <dl className="m-dl">
        <Fact name="Last day">{date(c.first_last_day)}, no fee</Fact>
        {c.early && <Fact name="Or earlier">{date(c.early.last_day)}, {cost(c.early.fee, early)}</Fact>}
        {o.club.phone && <Fact name="Phone"><a href={`tel:${o.club.phone}`}>{phone(o.club.phone)}</a></Fact>}
        {o.club.address && <Fact name="Address">{o.club.address}</Fact>}
      </dl>
      <p className="m-note">{rules(c, date)}{free(c)}</p>
    </Sheet>
  );
}
