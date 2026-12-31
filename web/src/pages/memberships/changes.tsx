import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { Fragment, useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { date, local, many, money } from "../../format";
import { Choose, DateField, Dialog, Failed, Field, Loading, MoneyField, PersonField, type Someone, TextButton, Tick } from "../../ui";
import { addDays, addMonths } from "../../ui/dates";
import { Change, From, noPrice, NotForSale, OwnPrice, priced, useExcepts, type Wish } from "./ask";
import { covered, type Held, holds, price, useChoices, useFamily, usePlansForSale } from "./data";

type Its = { held: Held; onClose: () => void };
const first = (m: Held) => (m.today < m.starts_on ? m.starts_on : m.today);
/** The day the next payment is for, when a change disturbs nothing already paid. */
const nextTurn = (m: Held) => { const on = m.outlook.next_payment?.on; return on && on > first(m) ? on : first(m); };
const startDays = (m: Held) => [{ name: "Today", day: m.today }, ...(nextTurn(m) > m.today ? [{ name: `Next payment, ${date(nextTurn(m))}`, day: nextTurn(m) }] : [])];

type Way = Schemas["FreezeWay"];
/** What is left of a kind of freeze in the year, and what it costs, in one line. */
const leftOf = (w: Way, currency: string) => [
  w.days_left != null && `${many(w.days_left, "day")} left ${w.own_year ? "in this membership year" : "in twelve months"}`,
  w.times_left != null && `${many(w.times_left, "freeze")} left`,
  w.max_days != null && `${many(w.max_days, "day")} at most at a time`,
  w.fee_minor > 0 ? `${money(w.fee_minor, currency)} ${w.fee_once ? "once" : "a month"}` : "no cost",
].filter(Boolean).join(", ");
const upper = (text: string) => text.slice(0, 1).toUpperCase() + text.slice(1);

export function Freeze({ held, onClose }: Its) {
  const [code, setCode] = useState("");
  const [chosen, setFrom] = useState<string | null>();
  const [last, setLast] = useState<string | null>();
  const [open, setOpen] = useState(false);
  const [free, setFree] = useState(false);
  const [seen, setSeen] = useState(false);
  const [beyond, setBeyond] = useState(false);
  const excepts = useExcepts(held.club_id);
  const ways = useQuery({
    queryKey: ["preview", held.id, "freezes", chosen ?? null], placeholderData: keepPreviousData,
    queryFn: () => ask(api.GET("/v1/memberships/{id}/freezes", { params: { path: { id: held.id }, query: { on: chosen ?? undefined } } })),
  });
  if (!ways.data) return <Dialog title="Freeze" onClose={onClose}>{ways.error ? <Failed error={ways.error} again={() => void ways.refetch()} /> : <Loading rows={3} low />}</Dialog>;
  const kinds = ways.data;
  const kind = kinds.find((k) => k.code === code) ?? kinds.find((k) => !k.no) ?? kinds[0];
  if (!kind) return <Dialog title="Freeze" onClose={onClose}><p>No kind of freeze is offered for {held.plan} at {held.club}.</p></Dialog>;
  const from = chosen === undefined ? kind.first_day : chosen;
  // As long as was asked for, and never past what the rule allows.
  const fit = (day: string) => (kind.longest && day > kind.longest ? kind.longest : day < kind.shortest ? kind.shortest : day);
  const months = (n: number) => addDays(addMonths(from ?? held.today, n), -1);
  const until = last === undefined ? fit(months(1)) : last;
  const quick = [1, 2, 3].map((n) => ({ name: n === 1 ? "1 month" : `${n} months`, day: months(n) })).filter((q) => fit(q.day) === q.day);
  const endless = beyond || (kind.max_days == null && kind.days_a_year == null);
  const wish: Wish | null = from && (open || until) ? { on: from, change: { kind: "freeze", freeze_kind: kind.code, until: open ? null : until, fee_minor: free ? 0 : null, paper_seen: seen } } : null;
  return (
    <Change held={held} title="Freeze" button={open || !until ? "Freeze" : `Freeze until ${date(until)}`} wish={wish} onClose={onClose} said={() => `Frozen from ${date(from!)}${open ? "" : ` to ${date(until!)}`}.`}>
      {(wrong) => (
        <>
          <Choose label="Kind" value={kind.code} onChange={(e) => { setCode(e.target.value); setLast(undefined); setSeen(false); }} error={wrong("freeze_kind")} hint={kind.no ? local(kind.no) : upper(leftOf(kind, held.currency))}>
            {kinds.map((k) => <option key={k.code} value={k.code} disabled={!beyond && Boolean(k.no)}>{k.no ? `${k.name}: ${local(k.no)}` : k.name}</option>)}
          </Choose>
          <div className="two">
            <DateField label="First day" value={from} onChange={(day) => { setFrom(day); setLast(undefined); }} from={held.today} min={beyond ? undefined : kind.first_day} error={wrong("on")}
              why={(day) => (!beyond && kind.begins_with_month && !day.endsWith("-01") ? "It begins on the first day of a month." : undefined)} />
            {open ? <Tick label="No last day yet" checked onChange={() => setOpen(false)} /> : (
              <div className="field">
                <DateField label="Last day" value={until} onChange={setLast} from={held.today} min={beyond ? from ?? undefined : kind.shortest} max={beyond ? undefined : kind.longest ?? undefined} quick={quick} error={wrong("until")} />
                {endless && <Tick label="No last day yet" checked={false} onChange={() => setOpen(true)} />}
              </div>
            )}
          </div>
          {!beyond && excepts && <div><TextButton onClick={() => setBeyond(true)}>Choose something the rule does not allow</TextButton></div>}
          {kind.paper && <Tick label={`${kind.paper}: I have seen it`} checked={seen} onChange={(e) => setSeen(e.target.checked)} />}
          {kind.fee_minor > 0 && excepts && <Tick label="Without the fee" checked={free} onChange={(e) => setFree(e.target.checked)} />}
        </>
      )}
    </Change>
  );
}

export const Unfreeze = ({ held, onClose }: Its) => {
  const [from, setFrom] = useState<string | null>(held.today);
  return (
    <Change held={held} title="End the freeze" button="End the freeze" wish={from ? { on: from, change: { kind: "unfreeze" } } : null} onClose={onClose} said={() => `Active again from ${date(from!)}.`}>
      {(wrong) => <From held={held} label="First day back" value={from} onChange={setFrom} wrong={wrong} quick={[{ name: "Today", day: held.today }, { name: "Tomorrow", day: addDays(held.today, 1) }]} />}
    </Change>
  );
};

export function End({ held, onClose }: Its) {
  const committed = held.outlook.commitment_ends_on && held.outlook.commitment_ends_on > held.today && held.starts_on <= held.today;
  const back = held.cool_off_until && held.cool_off_until >= held.today;
  const [how, setHow] = useState<"cancel" | "buy_out" | "cool_off">("cancel");
  const notice = addDays(held.today, held.notice_days);
  const earliest = how === "buy_out" ? notice : held.earliest_end;
  const [picked, setPicked] = useState<string | null>();
  const [fee, setFee] = useState<number | null>(null);
  const last = picked === undefined ? earliest : picked;
  const pending = held.today < held.starts_on;
  const month = addDays(`${addMonths(held.today, 1).slice(0, 8)}01`, -1);
  const [instead, setInstead] = useState<string>();
  if (instead) return instead === "freeze" ? <Freeze held={held} onClose={onClose} /> : <ChangePlan held={held} onClose={onClose} />;
  const offers = pending ? [] : held.leaving.offer.filter((o) => o !== "freeze" || held.freeze_kinds.length > 0);
  const wish: Wish | null = how === "cool_off" || pending ? { change: how === "cool_off" ? { kind: "cool_off" } : { kind: "cancel", last_day: null } }
    : last ? { change: how === "buy_out" ? { kind: "buy_out", last_day: last, fee_minor: fee } : { kind: "cancel", last_day: last } } : null;
  return (
    <Change held={held} title="End the membership" button={how === "cool_off" ? "Take it back" : pending ? "Call it off" : "End the membership"} wish={wish} onClose={onClose} said={(e) => (e.after.ends_on ? `Ends on ${date(e.after.ends_on)}.` : "Called off. Nothing is owed.")}>
      {(wrong) => (
        <>
          {offers.length > 0 && <p className="quiet">Offer first: {offers.map((o, n) => <Fragment key={o}>{n > 0 && ", or "}<TextButton onClick={() => setInstead(o)}>{o === "freeze" ? "a freeze" : "another plan"}</TextButton></Fragment>)}</p>}
          {(committed || back) && !pending && (
            <Choose label="How" value={how} onChange={(e) => { setHow(e.target.value as typeof how); setPicked(undefined); }}>
              <option value="cancel">Cancel with notice</option>
              {committed && <option value="buy_out">Pay {held.leaving.early} to leave before {date(held.outlook.commitment_ends_on!)}</option>}
              {back && <option value="cool_off">Take the purchase back, until {date(held.cool_off_until!)}</option>}
            </Choose>
          )}
          {how !== "cool_off" && !pending && (
            <div className="two">
              <DateField label="Last day" value={last} onChange={setPicked} from={held.today} min={held.today} quick={[{ name: "By the terms", day: earliest }, { name: "End of the month", day: month }, { name: "Today", day: held.today }]} error={wrong("last_day")} />
              {how === "buy_out" && <MoneyField label="Another fee" optional currency={held.currency} value={fee} onChange={setFee} error={wrong("fee_minor")} />}
            </div>
          )}
        </>
      )}
    </Change>
  );
}

export function ChangePlan({ held, onClose }: Its) {
  const people = covered(held);
  const [id, setId] = useState("");
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const [own, setOwn] = useState(noPrice);
  const [by, setBy] = useState(false);
  const [code, setCode] = useState("");
  const plans = (usePlansForSale(held.club_id, from).data ?? []).filter((p) => p.id !== held.plan_id);
  const [keep, setKeep] = useState(people.map((p) => p.person_id));
  const plan = plans.find((p) => p.id === id && p.price);
  const fewer = plan && plan.people_covered < people.length;
  const set = by ? priced(own) : {};
  const wish = plan && from && set && (!fewer || keep.length <= plan.people_covered) ? { on: from, change: { kind: "change_plan", plan_id: id, keep: fewer ? keep : null, code: by ? null : code.trim() || null, ...set } } as Wish : null;
  return (
    <Change held={held} title="Change plan" button={plan ? `Change to ${plan.name}` : "Change plan"} wish={wish} onClose={onClose} said={() => `${plan!.name} from ${date(from!)}.`}>
      {(wrong) => (
        <>
          <div className="two">
            <Choose label={`From ${held.plan} to`} value={id} onChange={(e) => setId(e.target.value)} error={wrong("plan_id")}><option value="">Choose a plan</option>{plans.map((p) => p.price && <option key={p.id} value={p.id}>{p.name}, {price(p.price.price_minor, p.price.currency, p.billing_cadence)}</option>)}</Choose>
            <From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} />
          </div>
          {fewer && (
            <fieldset>
              <legend>{plan.name} covers {plan.people_covered === 1 ? "one person" : `up to ${plan.people_covered} people`}. Who stays?</legend>
              {people.map((p) => <Tick key={p.person_id} label={p.name} checked={keep.includes(p.person_id)} disabled={p.role === "holder"} onChange={(e) => setKeep((k) => (e.target.checked ? [...k, p.person_id] : k.filter((x) => x !== p.person_id)))} />)}
            </fieldset>
          )}
          <NotForSale plans={plans} />
          {plan && !by && <Field label="Code of an offer" optional value={code} onChange={(e) => setCode(e.target.value)} error={wrong("code")} autoComplete="off" maxLength={60} />}
          <Tick label="Another price than the plan has" checked={by} onChange={(e) => setBy(e.target.checked)} />
          {by && <OwnPrice value={own} onChange={setOwn} currency={held.currency} wrong={wrong} />}
        </>
      )}
    </Change>
  );
}

export function ChangePrice({ held, onClose }: Its) {
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const [own, setOwn] = useState(noPrice);
  const [ends, setEnds] = useState(false);
  const [until, setUntil] = useState<string | null>(null);
  const set = priced(own);
  const wish = set && from && (!ends || until) ? { on: from, change: { kind: "price", until: ends ? until : null, ...set } } as Wish : null;
  return (
    <Change held={held} title="Change the price" button="Change the price" wish={wish} onClose={onClose} said={() => `${money(set!.price_minor, held.currency)} from ${date(from!)}.`}>
      {(wrong) => (
        <>
          <p className="quiet">Now {price(held.price_minor, held.currency, held.cadence)}.</p>
          <OwnPrice value={own} onChange={setOwn} currency={held.currency} wrong={wrong} />
          <From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} />
          <Tick label="Only for a while" checked={ends} onChange={(e) => setEnds(e.target.checked)} />
          {ends && <DateField label="Last day" value={until} onChange={setUntil} from={held.today} min={from ?? held.today} quick={[3, 6, 12].map((n) => ({ name: `${n} months`, day: addDays(addMonths(from ?? held.today, n), -1) }))} error={wrong("until")} />}
        </>
      )}
    </Change>
  );
}

export function MoveClub({ held, onClose }: Its) {
  const clubs = useClub().clubs.filter((c) => c.id !== held.club_id);
  const [id, setId] = useState(clubs.length === 1 ? clubs[0]!.id : "");
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const [minor, setMinor] = useState<number | null>(null);
  const [how, setHow] = useState<"keep" | "theirs" | "other">("keep");
  const club = clubs.find((c) => c.id === id);
  const same = club?.currency === held.currency;
  const pays = how === "keep" && !same ? "theirs" : how;
  return (
    <Change held={held} title="Move to another club" button={club ? `Move to ${club.name}` : "Move"} wish={club && from && (pays !== "other" || minor !== null) ? { on: from, change: { kind: "transfer_club", club_id: id, price_minor: pays === "other" ? minor : null, take_price: pays === "theirs" } } : null} onClose={onClose} said={() => `At ${club!.name} from ${date(from!)}.`}>
      {(wrong) => (
        <>
          <div className="two">
            <Choose label={`From ${held.club} to`} value={id} onChange={(e) => setId(e.target.value)} error={wrong("club_id")}><option value="">Choose a club</option>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
            <From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} />
          </div>
          {club && (
            <div className="two">
              <Choose label="Price" value={pays} onChange={(e) => setHow(e.target.value as typeof how)}>
                {same && <option value="keep">The one they have</option>}
                <option value="theirs">The one published for {club.name}</option>
                <option value="other">Another one</option>
              </Choose>
              {pays === "other" && <MoneyField label="Price there" currency={club.currency} value={minor} onChange={setMinor} error={wrong("price_minor")} />}
            </div>
          )}
        </>
      )}
    </Change>
  );
}

/** The people in the household who may be meant, for a field that finds a person. */
function useNear(id: string, without: string[]): Someone[] {
  const family = useFamily(id).data;
  const all = [...(family?.homes.flatMap((h) => h.people.map((p) => ({ id: p.person_id, name: p.name }))) ?? []), ...(family?.ties.map((t) => ({ id: t.person_id, name: t.name })) ?? [])];
  return all.filter((p, n) => !without.includes(p.id) && all.findIndex((x) => x.id === p.id) === n);
}

export function GiveTo({ held, onClose }: Its) {
  const [who, setWho] = useState<Someone | null>(null);
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const near = useNear(held.holder_id ?? "", [held.holder_id ?? ""]);
  return (
    <Change held={held} title="Transfer membership" button={who ? `Transfer to ${who.name}` : "Transfer"} wish={who && from ? { on: from, change: { kind: "transfer_person", person_id: who.id, payer_id: null } } : null} onClose={onClose} said={() => `${who!.name} holds it from ${date(from!)}.`}>
      {(wrong) => <><PersonField label="Who takes it over" value={who} onChange={setWho} first={near} error={wrong("person_id")} /><From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} /></>}
    </Change>
  );
}

export function ChangePayer({ held, onClose }: Its) {
  const [who, setWho] = useState<Someone | null>(null);
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const near = useNear(held.holder_id ?? held.payer_id, [held.payer_id]);
  return (
    <Change held={held} title="Change who pays" button={who ? `${who.name} pays` : "Change who pays"} wish={who && from ? { on: from, change: { kind: "change_payer", payer_id: who.id } } : null} onClose={onClose} said={() => `${who!.name} pays from ${date(from!)}.`}>
      {(wrong) => <><p className="quiet">{held.payer} pays now.</p><PersonField label="Who pays" value={who} onChange={setWho} first={near} error={wrong("payer_id")} /><From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} /></>}
    </Change>
  );
}

export function AddPerson({ held, onClose }: Its) {
  const [who, setWho] = useState<Someone | null>(null);
  const [from, setFrom] = useState<string | null>(first(held));
  const near = useNear(held.holder_id ?? held.payer_id, covered(held).map((p) => p.person_id));
  return (
    <Change held={held} title="Add a person" button={who ? `Add ${who.name}` : "Add"} wish={who && from ? { on: from, change: { kind: "add_person", person_id: who.id } } : null} onClose={onClose} said={() => `${who!.name} is covered from ${date(from!)}.`}>
      {(wrong) => <><PersonField label="Who" value={who} onChange={setWho} first={near} error={wrong("person_id")} /><From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={[{ name: "Today", day: held.today }]} /></>}
    </Change>
  );
}

export function RemovePerson({ held, onClose }: Its) {
  const people = covered(held).filter((p) => p.role !== "holder");
  const [id, setId] = useState(people.length === 1 ? people[0]!.person_id : "");
  const [from, setFrom] = useState<string | null>(addDays(first(held), 1));
  const who = people.find((p) => p.person_id === id);
  return (
    <Change held={held} title="Remove a person" button={who ? `Remove ${who.name}` : "Remove"} wish={who && from ? { on: from, change: { kind: "remove_person", person_id: id } } : null} onClose={onClose} said={() => `${who!.name} is not covered from ${date(from!)}.`}>
      {(wrong) => <><Choose label="Who" value={id} onChange={(e) => setId(e.target.value)} error={wrong("person_id")}><option value="">Choose</option>{people.map((p) => <option key={p.person_id} value={p.person_id}>{p.name}</option>)}</Choose><From held={held} label="First day without" value={from} onChange={setFrom} wrong={wrong} quick={[{ name: "Today", day: held.today }, ...startDays(held).slice(1)]} /></>}
    </Change>
  );
}

export function FreeDays({ held, onClose }: Its) {
  const [from, setFrom] = useState<string | null>(first(held));
  const [until, setUntil] = useState<string | null>(addDays(first(held), 6));
  const days = (n: number) => ({ name: `${n} days`, day: addDays(from ?? held.today, n - 1) });
  return (
    <Change held={held} title="Add free days" button={until ? `Free until ${date(until)}` : "Add free days"} wish={from && until ? { on: from, change: { kind: "free_days", until } } : null} onClose={onClose} said={() => `Nothing to pay from ${date(from!)} to ${date(until!)}.`}>
      {(wrong) => <div className="two"><From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} /><DateField label="Last day" value={until} onChange={setUntil} from={held.today} min={from ?? held.today} quick={[7, 14, 30].map(days)} error={wrong("until")} /></div>}
    </Change>
  );
}

export function LastDay({ held, onClose }: Its) {
  const [open, setOpen] = useState(false);
  const now = held.outlook.ends_on;
  const [day, setDay] = useState<string | null>(null);
  return (
    <Change held={held} title="Change the last day" button={open ? "Let it go on" : "Change the last day"} wish={open || day ? { change: { kind: "extend", ends_on: open ? null : day } } : null} onClose={onClose} said={() => (open ? "It goes on with no last day." : `Runs until ${date(day!)}.`)}>
      {(wrong) => <><p className="quiet">{now ? `Ends on ${date(now)} now.` : "It has no last day now."}</p>{!open && <DateField label="Last day" value={day} onChange={setDay} from={held.today} min={held.today} quick={now ? [1, 3, 12].map((n) => ({ name: n === 1 ? "1 month more" : `${n} months more`, day: addMonths(now, n) })) : []} error={wrong("ends_on")} />}{now && <Tick label="No last day" checked={open} onChange={(e) => setOpen(e.target.checked)} />}</>}
    </Change>
  );
}

export function AddExtra({ held, onClose }: Its) {
  const known = useChoices()?.addons.filter((a) => a.currency === held.currency) ?? [];
  const [name, setName] = useState("");
  const [minor, setMinor] = useState<number | null>(null);
  const [cadence, setCadence] = useState("monthly");
  const [frozen, setFrozen] = useState(false);
  const [from, setFrom] = useState<string | null>(first(held));
  const [ends, setEnds] = useState(false);
  const [until, setUntil] = useState<string | null>(null);
  const write = (text: string) => { setName(text); const a = known.find((k) => k.name === text); if (a) { setMinor(a.price_minor); setCadence(a.cadence); setFrozen(a.while_frozen); } };
  const wish: Wish | null = name.trim() && minor !== null && from && (!ends || until) ? { on: from, change: { kind: "add_addon", name: name.trim(), price_minor: minor, cadence, until: ends ? until : null, while_frozen: frozen } } : null;
  return (
    <Change held={held} title="Add an extra" button={name.trim() ? `Add ${name.trim()}` : "Add"} wish={wish} onClose={onClose} said={() => `${name.trim()} from ${date(from!)}.`}>
      {(wrong) => (
        <>
          <Field label="Extra" list="extras" value={name} onChange={(e) => write(e.target.value)} hint="Such as a locker." error={wrong("name")} autoComplete="off" />
          <datalist id="extras">{known.map((k) => <option key={k.name} value={k.name}>{price(k.price_minor, k.currency, k.cadence)}</option>)}</datalist>
          <div className="two">
            <MoneyField label="Price" currency={held.currency} value={minor} onChange={setMinor} error={wrong("price_minor")} />
            <Choose label="Paid" value={cadence} onChange={(e) => setCadence(e.target.value)} error={wrong("cadence")}><option value="monthly">Every month</option><option value="yearly">Every year</option><option value="once">Once</option></Choose>
          </div>
          <From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} />
          <Tick label="Goes on during a freeze" checked={frozen} onChange={(e) => setFrozen(e.target.checked)} />
          <Tick label="Only for a while" checked={ends} onChange={(e) => setEnds(e.target.checked)} />
          {ends && <DateField label="Last day" value={until} onChange={setUntil} from={held.today} min={from ?? held.today} error={wrong("until")} />}
        </>
      )}
    </Change>
  );
}

export const extras = (m: Held) => m.addons.filter((a) => !a.to || a.to >= m.today);

export function EndExtra({ held, onClose }: Its) {
  const all = extras(held);
  const [id, setId] = useState(all.length === 1 ? all[0]!.id : "");
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const which = all.find((a) => a.id === id);
  return (
    <Change held={held} title="End an extra" button={which ? `End ${which.name}` : "End"} wish={which && from ? { on: from, change: { kind: "end_addon", addon_id: id } } : null} onClose={onClose} said={() => `${which!.name} is over from ${date(from!)}.`}>
      {(wrong) => <><Choose label="Extra" value={id} onChange={(e) => setId(e.target.value)} error={wrong("addon_id")}><option value="">Choose</option>{all.map((a) => <option key={a.id} value={a.id}>{a.name}, {price(a.price_minor, held.currency, a.cadence)}</option>)}</Choose><From held={held} label="First day without" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} /></>}
    </Change>
  );
}

/** Agreements this person may use, through their own job or that of somebody at home. */
export function useAgreements(person: string, plan: string, day: string) {
  const all = useQuery({ queryKey: ["companies", "of", person], queryFn: () => ask(api.GET("/v1/people/{id}/company-agreements", { params: { path: { id: person } } })), enabled: person !== "" }).data ?? [];
  return all.filter((a) => (!a.plan_id || a.plan_id === plan) && a.starts_on <= day && (!a.ends_on || a.ends_on >= day)).map((a) => ({ id: a.id, name: `${a.company}, ${a.name}`, percent: a.basis_points / 100 }));
}

export function CompanyPays({ held, onClose }: Its) {
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const all = useAgreements(held.holder_id ?? "", held.plan_id, from ?? held.today);
  const [id, setId] = useState("");
  const chosen = all.find((a) => a.id === id) ?? (all.length === 1 ? all[0] : undefined);
  return (
    <Change held={held} title="A company pays a part" button="Start the company's part" wish={chosen && from ? { on: from, change: { kind: "start_share", agreement_id: chosen.id } } : null} onClose={onClose} said={() => `The company pays ${chosen!.percent}% from ${date(from!)}.`}>
      {(wrong) => (
        <>
          {all.length ? <Choose label="Agreement" value={chosen?.id ?? ""} onChange={(e) => setId(e.target.value)} error={wrong("agreement_id")}><option value="">Choose</option>{all.map((a) => <option key={a.id} value={a.id}>{a.name}, {a.percent}%</option>)}</Choose>
            : <p>Nobody here is on the list of a company that pays for this plan. Add them under Members, Companies.</p>}
          <From held={held} label="First day" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} />
        </>
      )}
    </Change>
  );
}

export function CompanyStops({ held, onClose }: Its) {
  const [from, setFrom] = useState<string | null>(nextTurn(held));
  const share = held.shares.find((s) => holds(s, held.today));
  return (
    <Change held={held} title={`${share?.company ?? "The company"} stops paying`} button="End the company's part" wish={from ? { on: from, change: { kind: "end_share" } } : null} onClose={onClose} said={() => `The member pays all of it from ${date(from!)}.`}>
      {(wrong) => <From held={held} label="First day without" value={from} onChange={setFrom} wrong={wrong} quick={startDays(held)} />}
    </Change>
  );
}
