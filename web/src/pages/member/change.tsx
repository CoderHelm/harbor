import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Failure, type Schemas } from "../../api";
import { date, every, local, many, money, phone } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, Choose, DateField, Dialog, Failed, TextButton, toast } from "../../ui";
import { call, dayAt, type Membership, next, renew, useClubs } from "./data";
import { SignButton } from "./papers";
import { Fact, Nothing, Part, Row, Waits } from "./parts";
import "./change.css";

type Ask = Schemas["ChangeAsk"];
type Options = Schemas["ChangeOptions"];
type Effect = Schemas["ChangeEffect"];
type Back = Schemas["TakeBackOption"];
type Open = { of: "freeze"; kind: string } | { of: "unfreeze" | "plan" | "leave" } | { of: "back"; back: Back };
type Its = { m: Membership; o: Options; today: string; open: (next?: Open) => void };

const sum = (m: Schemas["Money"]) => money(m.amount_minor, m.currency);
const cost = (m?: Schemas["Money"] | null) => (m && m.amount_minor > 0 ? sum(m) : "No fee");

const named = (f: Schemas["FreezeOption"]) => (f.kind === "ordinary" ? "Freeze" : /freeze/i.test(f.name) ? f.name : `${f.name} freeze`);

/** Limits and prices are those of the day a change begins, so another day asks again. */
const useOptions = (id: string, on?: string | null) =>
  useQuery({ queryKey: ["my", "options", id, on ?? ""], queryFn: () => call<Options>(`/memberships/${id}/options${on ? `?on=${on}` : ""}`), placeholderData: keepPreviousData });

/** What the member can change by themselves, and where to ask for the rest. */
export function Changes({ m }: { m: Membership }) {
  const options = useOptions(m.id), o = options.data, [open, setOpen] = useState<Open>();
  const zone = useClubs().data?.find((c) => c.id === m.club_id)?.time_zone ?? "UTC";
  const its = o && { m, o, today: dayAt(new Date(), zone), open: setOpen };
  const back: Record<string, string> = { cancel: "Keep my membership", freeze: "Call off the freeze", unfreeze: "Stay frozen as planned", change_plan: `Stay on ${m.plan}` };
  const planned = (b: Back) => ({ cancel: `Your last day is ${date(b.on)}`, freeze: `It begins on ${date(b.on)}`, unfreeze: `You come back on ${date(b.on)}`, change_plan: `You change to ${b.plan} on ${date(b.on)}` })[b.kind];
  return (
    <Part title="Change" asked={options} rows={3}>
      {o && (
        <>
          <ul>
            {o.take_back.map((b) => <Row key={b.change_id} title={back[b.kind]} text={planned(b)} onOpen={() => setOpen({ of: "back", back: b })} />)}
            {o.freezes.map((f) => {
              const no = f.no ? local(f.no) : f.needs_document ? `At the front desk. Bring: ${f.needs_document}` : f.ask_desk ? "At the front desk" : undefined;
              return <Row key={f.kind} title={named(f)} text={no ?? `${cost(f.fee)}${f.fee && !f.fee_once ? " a month" : ""}`} onOpen={no ? undefined : () => setOpen({ of: "freeze", kind: f.kind })} />;
            })}
            {o.unfreeze && <Row title="End the freeze" text={`You can come back from ${date(o.unfreeze.first_day)}`} onOpen={() => setOpen({ of: "unfreeze" })} />}
            {o.plans.length > 0 && <Row title="Change plan" text={many(o.plans.length, "other plan")} onOpen={() => setOpen({ of: "plan" })} />}
            {o.cancel && <Row title="End membership" text={o.cancel.ask_desk ? "At the front desk. See your last day and what it costs" : `Last day would be ${date(o.cancel.first_last_day)}`} onOpen={() => setOpen({ of: "leave" })} />}
          </ul>
          {o.note && <Nothing>{local(o.note)}</Nothing>}
          {o.plans_note && <Nothing>{local(o.plans_note)}</Nothing>}
          <Desk club={o.club} />
        </>
      )}
      {its && open?.of === "freeze" && <Freeze {...its} kind={open.kind} />}
      {its && open?.of === "unfreeze" && <Unfreeze {...its} />}
      {its && open?.of === "plan" && <Plan {...its} />}
      {its && open?.of === "leave" && (o.cancel?.ask_desk ? <LeaveAtDesk {...its} /> : <Leave {...its} />)}
      {its && open?.of === "back" && <Agree {...its} title={back[open.back.kind]!} ask={{ kind: "take_back", change_id: open.back.change_id }} label={back[open.back.kind]!} done="Saved." />}
    </Part>
  );
}

function Desk({ club }: { club: Options["club"] }) {
  if (!club.phone && !club.address) return null;
  return <p className="quiet m-desk">Front desk at {club.name}: {club.phone && <a href={`tel:${club.phone}`}>{phone(club.phone)}</a>}{club.phone && club.address && ", "}{club.address}</p>;
}

/** What it does and costs is said by the server for exactly these days, and what was read is what is sent back. */
function Agree({ m, open, title, ask, label, done, children }: Its & { title: string; ask: Ask | null; label: string; done: string; children?: ReactNode }) {
  const client = useQueryClient(), each = useKeptEach();
  const effect = useQuery({ queryKey: ["my", "effect", m.id, ask], enabled: Boolean(ask), retry: false, staleTime: 0, queryFn: () => call<Effect>(`/memberships/${m.id}/changes/preview`, ask) });
  const [busy, setBusy] = useState(false), [error, setError] = useState<{ about: string; was: unknown }>();
  const about = JSON.stringify(ask), shows = !effect.isFetching && !effect.error ? effect.data : undefined, paper = shows?.sign_first[0];
  // Other days are another change. The same days pressed twice are one.
  const save = async () => {
    if (!shows || !ask) return;
    setBusy(true);
    setError(undefined);
    try {
      const body = { ...ask, seen: shows.seen };
      await each(JSON.stringify(body), (key) => call<Effect>(`/memberships/${m.id}/changes`, body, key));
      toast(done);
      open();
    } catch (was) {
      setError({ about, was });
    } finally {
      setBusy(false);
      void renew(client);
    }
  };
  return (
    <Dialog title={title} onClose={() => open()}>
      {children}
      <section className="m-effect" aria-live="polite" aria-busy={effect.isFetching}>
        <h3>What changes</h3>
        {!ask ? <p className="quiet">Choose first.</p> : effect.isFetching ? <Waits rows={4} /> : effect.error ? <p className="problem">{local(effect.error.message)}</p> : <ul>{shows?.says.map((s) => <li key={s}>{local(s)}</li>)}</ul>}
        {paper && <p className="m-note">This plan has a paper to sign first: {paper.title}.</p>}
      </section>
      {error?.about === about && (error.was instanceof Failure && error.was.kind === "changed_since" ? <p className="problem" role="alert">{error.was.message}</p> : <Failed error={error.was} />)}
      <div className="m-foot">
        <Button onClick={() => open()}>{title === label ? "Close" : "Keep as it is"}</Button>
        {paper && ask?.kind === "change_plan" ? <SignButton paper={paper} plan={{ membership_id: m.id, plan_id: ask.plan_id }} /> : <Button kind="main" busy={busy} disabled={!shows} onClick={save}>{label}</Button>}
      </div>
    </Dialog>
  );
}

function Freeze({ kind, ...its }: Its & { kind: string }) {
  const first = its.o.freezes.find((f) => f.kind === kind)!;
  const [from, setFrom] = useState<string | null>(first.first_day);
  const f = useOptions(its.m.id, from).data?.freezes.find((x) => x.kind === kind) ?? first;
  const usual = Math.min(Math.max(30, f.least_days), f.most_days);
  const [until, setUntil] = useState<string | null>(next(first.first_day, usual - 1));
  const left = [f.days_left != null && `${many(f.days_left, "day")} left this year`, f.times_left != null && `${many(f.times_left, "freeze")} left this year`].filter(Boolean).join(", ");
  const move = (day: string | null) => {
    setFrom(day);
    if (day && (!until || until < next(day, f.least_days - 1) || until > next(day, f.most_days - 1))) setUntil(next(day, usual - 1));
  };
  return (
    <Agree {...its} title={named(f)} ask={from && until ? { kind: "freeze", from, until, freeze_kind: kind } : null} label={from ? `Freeze from ${date(from)}` : "Freeze"} done={from ? `Frozen from ${date(from)}.` : ""}>
      <div className="m-days">
        <DateField label="First day" from={its.today} value={from} min={first.first_day} onChange={move} />
        <DateField label="Last day" from={its.today} value={until} min={from ? next(from, f.least_days - 1) : undefined} max={from ? next(from, f.most_days - 1) : undefined} onChange={setUntil} />
      </div>
      <p className="quiet">{f.least_days === f.most_days ? many(f.least_days, "day") : `${f.least_days} to ${many(f.most_days, "day")}`}{left && `. ${left}`}</p>
    </Agree>
  );
}

function Unfreeze(its: Its) {
  const u = its.o.unfreeze!, [on, setOn] = useState<string | null>(u.first_day);
  return (
    <Agree {...its} title="End the freeze" ask={on ? { kind: "unfreeze", on } : null} label={on ? `Come back on ${date(on)}` : "Come back"} done={on ? `You are back on ${date(on)}.` : ""}>
      <DateField label="First day back" from={its.today} value={on} min={u.first_day} max={u.frozen_until ?? undefined} onChange={setOn} />
    </Agree>
  );
}

function Plan(its: Its) {
  const first = next(its.today, 1), [on, setOn] = useState<string | null>(first), [id, setId] = useState<string>();
  const now = useOptions(its.m.id, on), o = now.data ?? its.o, chosen = o.plans.find((p) => p.plan_id === id);
  return (
    <Agree {...its} title="Change plan" ask={chosen && on && !now.isPlaceholderData ? { kind: "change_plan", plan_id: chosen.plan_id, on: chosen.from } : null} label={chosen ? `Change to ${chosen.name}` : "Change plan"} done={chosen ? `You are on ${chosen.name} from ${date(chosen.from)}.` : ""}>
      <fieldset className="m-ways list">
        <legend>Your plan now is {its.m.plan}</legend>
        {o.plans.map((p) => (
          <label key={p.plan_id} className="m-way">
            <input type="radio" name="plan" checked={p.plan_id === id} onChange={() => setId(p.plan_id)} />
            <span>
              <b>{p.name}</b>
              <small>{p.first_price && p.first_price_until ? `${sum(p.first_price)} ${every[p.billing_cadence]} until ${date(p.first_price_until)}, then ${sum(p.price)}` : `${sum(p.price)} ${every[p.billing_cadence]}`}</small>
              <small>{p.commitment_months ? `Minimum term of ${many(p.commitment_months, "month")}` : "No minimum term"}{p.people_covered > 1 && `, for up to ${p.people_covered} people`}</small>
            </span>
          </label>
        ))}
      </fieldset>
      <DateField label="From" from={its.today} value={on} min={first} onChange={setOn} />
      {chosen && on && chosen.from !== on && <p className="quiet m-note">A change to this plan begins with a month, so it is from {date(chosen.from)}.</p>}
    </Agree>
  );
}

const notice = (days: number) => (days > 0 ? `This membership needs ${many(days, "day")} of notice.` : "No notice is needed.");
const free = (reasons: string[]) => reasons.length > 0 && <p className="quiet m-note">Leaving early can cost nothing for some reasons: {reasons.join(", ")}. The front desk can tell you.</p>;

function Leave(its: Its) {
  const c = its.o.cancel!, [early, setEarly] = useState(false), [why, setWhy] = useState("");
  const least = early && c.early ? c.early.last_day : c.first_last_day;
  const [day, setDay] = useState<string | null>(c.first_last_day);
  const choose = (soon: boolean) => { setEarly(soon); setDay(soon ? c.early!.last_day : c.first_last_day); };
  const freeze = its.o.freezes.find((f) => !f.no && !f.ask_desk);
  const instead = [c.offer.includes("freeze") && freeze && { text: "Freeze it instead", to: { of: "freeze", kind: freeze.kind } as Open }, c.offer.includes("plan") && its.o.plans.length > 0 && { text: "Change plan instead", to: { of: "plan" } as Open }].filter((x) => !!x);
  return (
    <Agree {...its} title="End membership" ask={day ? { kind: early ? "leave_early" : "cancel", last_day: day, reason_id: why || null } : null} label={day ? `End on ${date(day)}` : "End membership"} done={day ? `Your membership ends on ${date(day)}.` : ""}>
      {instead.length > 0 && <p className="m-note">{instead.map((x, n) => <span key={x.text}>{n > 0 && " or "}<TextButton onClick={() => its.open(x.to)}>{x.text}</TextButton></span>)}</p>}
      {c.early && (
        <fieldset className="m-ways">
          <legend>When would you like to leave?</legend>
          <label className="m-way"><input type="radio" name="when" checked={!early} onChange={() => choose(false)} /><span><b>{date(c.first_last_day)}</b><small>No fee</small></span></label>
          <label className="m-way"><input type="radio" name="when" checked={early} onChange={() => choose(true)} /><span><b>{date(c.early.last_day)}</b><small>{cost(c.early.fee)}</small></span></label>
        </fieldset>
      )}
      <DateField label="Last day" from={its.today} value={day} min={least} max={early && c.commitment_ends_on ? next(c.first_last_day, -1) : undefined} onChange={setDay} />
      <p className="quiet m-note">{notice(c.notice_days)}{c.commitment_ends_on && ` Your minimum term is until ${date(c.commitment_ends_on)}.`}</p>
      {c.early && free(c.free_for)}
      {c.reasons.length > 0 && <Choose label="Why are you leaving?" optional value={why} onChange={(e) => setWhy(e.target.value)}><option value="">Rather not say</option>{c.reasons.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>}
    </Agree>
  );
}

/** Leaving is never only refused: the member sees how, when and for how much. */
function LeaveAtDesk({ o, open }: Its) {
  const c = o.cancel!;
  return (
    <Dialog title="End membership" onClose={() => open()}>
      <p>{o.club.name} ends memberships at the front desk. Tell them there, or call them.</p>
      <dl>
        <Fact name="Last day">{date(c.first_last_day)}, if you tell them today. No fee</Fact>
        {c.early && <Fact name="Or earlier">{date(c.early.last_day)}. {cost(c.early.fee)}</Fact>}
        {o.club.phone && <Fact name="Phone"><a href={`tel:${o.club.phone}`}>{phone(o.club.phone)}</a></Fact>}
        {o.club.address && <Fact name="Address">{o.club.address}</Fact>}
      </dl>
      <p className="quiet m-note">{notice(c.notice_days)}{c.commitment_ends_on && ` Your minimum term is until ${date(c.commitment_ends_on)}.`}</p>
      {c.early && free(c.free_for)}
      <div className="m-foot"><Button onClick={() => open()}>Close</Button></div>
    </Dialog>
  );
}
