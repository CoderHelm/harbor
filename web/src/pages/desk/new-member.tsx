import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { age, date, local, money } from "../../format";
import { useMay } from "../../session";
import { Button, DateField, Facts, Failed, Field, PersonField, Problem, type Someone } from "../../ui";
import { price, usePlans, useSettled } from "../memberships/data";
import { NextPayment } from "../memberships/effect";
import { Face, todayThere, useChange } from "./common";

type Club = Schemas["Club"];
const empty = { first_name: "", last_name: "", birth_date: null as string | null, phone: "", email: "" };

/** Somebody new, on one page: who they are, what they buy, and then what is still missing on the card that opens. */
export function NewMember({ club, onRead, onGuest, onClose }: { club: Club; onRead: (id: string) => void; onGuest: () => void; onClose: () => void }) {
  const [who, setWho] = useState(empty);
  const [made, setMade] = useState<{ id: string; name: string; first: string; young: boolean }>();
  const sells = useMay("memberships.sell", "memberships.write");
  const digits = who.phone.replace(/\D/g, ""), full = `${who.first_name} ${who.last_name}`.trim();
  // The surest thing they said so far.
  const looks = useSettled(digits.length >= 7 ? digits : who.email.includes("@") ? who.email.trim() : who.first_name.trim() && who.last_name.trim().length > 1 ? full : "", 300);
  const near = useQuery({ queryKey: ["desk-find", club.id, looks], enabled: looks !== "" && !made, queryFn: () => ask(api.GET("/v1/desk/find", { params: { query: { club_id: club.id, text: looks } } })) });
  const here = looks && !made ? near.data?.people.slice(0, 3) ?? [] : [];
  const add = useChange((_: null, key) => ask(api.POST("/v1/people", { headers: key, body: { first_name: who.first_name.trim(), last_name: who.last_name.trim(), birth_date: who.birth_date, phone: who.phone.trim() || null, email: who.email.trim() || null, home_club_id: club.id } })), {
    fresh: ["people", "overview"],
    done: (p) => { if (sells) setMade({ id: p.id, name: `${p.first_name} ${p.last_name}`, first: p.first_name, young: Boolean(p.birth_date && age(p.birth_date) < 18) }); else onRead(p.id); },
  });
  const set = (part: Partial<typeof empty>) => { setWho((w) => ({ ...w, ...part })); add.clear(); };
  const placed = ["first_name", "last_name", "birth_date", "email", "phone"].some(add.wrong);
  return (
    <article className="new-member" aria-label="New member">
      <header><h2 tabIndex={-1}>{made ? made.name : "New member"}</h2><Button onClick={() => (made ? onRead(made.id) : onClose())}>{made ? "Without a membership" : "Cancel"}</Button></header>
      {made ? <Buys club={club} person={made} onDone={() => onRead(made.id)} /> : (
        <form noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); add.go(null); }}>
          <div className="two">
            <Field label="First name" value={who.first_name} error={add.wrong("first_name")} autoFocus autoComplete="off" onChange={(e) => set({ first_name: e.target.value })} />
            <Field label="Last name" value={who.last_name} error={add.wrong("last_name")} autoComplete="off" onChange={(e) => set({ last_name: e.target.value })} />
            <Field label="Phone" type="tel" value={who.phone} error={add.wrong("phone")} autoComplete="off" onChange={(e) => set({ phone: e.target.value })} />
            <Field label="Email" type="email" value={who.email} error={add.wrong("email")} autoComplete="off" onChange={(e) => set({ email: e.target.value })} />
            <DateField label="Birth date" known value={who.birth_date} error={add.wrong("birth_date")} onChange={(birth_date) => set({ birth_date })} />
          </div>
          {here.length > 0 && (
            <section className="already" aria-label="Already here?">
              <h3>Already here?</h3>
              <ul>{here.map((p) => <li key={p.person_id}><Face id={p.person_id} name={p.name} photo={p.photo} /><span><strong>{p.name}</strong><small>{[p.birth_date && `Born ${date(p.birth_date)}`, p.plan ?? "No membership", p.home_club].filter(Boolean).join(", ")}</small></span><Button small onClick={() => onRead(p.person_id)}>Open</Button></li>)}</ul>
            </section>
          )}
          {add.error && !placed && <Failed error={add.error} />}
          <footer><Button type="submit" kind="main" busy={add.busy} disabled={!who.first_name.trim() || !who.last_name.trim()}>Add {who.first_name.trim() || "member"}</Button><Button onClick={onGuest}>Only a guest today</Button></footer>
        </form>
      )}
    </article>
  );
}

/** A membership for somebody Harbor knows already. */
export function JoinNow({ club, card, onDone, onClose }: { club: Club; card: Schemas["DeskCard"]; onDone: () => void; onClose: () => void }) {
  const name = `${card.first_name} ${card.last_name}`;
  return (
    <article className="new-member" aria-label={`Membership for ${name}`}>
      <header><h2 tabIndex={-1}>Membership for {name}</h2><Button onClick={onClose}>Cancel</Button></header>
      <Buys club={club} person={{ id: card.person_id, name, first: card.first_name, young: card.age != null && card.age < 18 }} onDone={onDone} />
    </article>
  );
}

/** The plan and what it costs today. */
function Buys({ club, person, onDone }: { club: Club; person: { id: string; name: string; first: string; young: boolean }; onDone: () => void }) {
  const plans = usePlans().filter((p) => !p.currency || p.currency === club.currency);
  const [plan, setPlan] = useState("");
  const [from, setFrom] = useState<string | null>(todayThere(club.time_zone));
  const [payer, setPayer] = useState<Someone | null>(person.young ? null : { id: person.id, name: person.name });
  const wish = plan && from && payer ? JSON.stringify({ plan_id: plan, club_id: club.id, holder_id: person.id, covers: [], payer_id: payer.id, starts_on: from, agreement_id: null }) : null, settled = useSettled(wish);
  const quote = useQuery({ queryKey: ["preview", "join", settled], enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0, queryFn: () => ask(api.POST("/v1/memberships/preview", { body: JSON.parse(settled!) })) });
  const q = wish && !quote.error ? quote.data : undefined;
  const start = useChange((_: null, key) => ask(api.POST("/v1/memberships", { headers: key, body: { ...JSON.parse(wish!), reason: "Joined at the front desk" } })), { fresh: ["people", "person", "held", "overview", "floor"], done: onDone });
  const failed = start.error ?? (wish ? quote.error : null);
  return (
    <form noValidate onSubmit={(e) => { e.preventDefault(); if (q && settled === wish) start.go(null); }}>
      <fieldset className="desk-plans"><legend>Membership</legend>
        {plans.map((p) => (
          <label key={p.id}><input type="radio" name="plan" checked={p.id === plan} onChange={() => setPlan(p.id)} /><span><strong>{p.name}</strong><small>{[p.people_covered > 1 && `Up to ${p.people_covered} people`, p.commitment_months ? `At least ${p.commitment_months} months` : "No commitment"].filter(Boolean).join(". ")}</small></span><span>{p.usual_minor != null && p.currency ? price(p.usual_minor, p.currency, p.billing_cadence) : ""}</span></label>
        ))}
      </fieldset>
      <div className="two">
        <DateField label="First day" value={from} from={todayThere(club.time_zone)} min={todayThere(club.time_zone)} onChange={setFrom} error={start.wrong("starts_on")} />
        {person.young && <PersonField label="Who pays" value={payer} onChange={setPayer} hint={`${person.first} is under 18.`} error={start.wrong("payer_id")} />}
      </div>
      {q && (
        <Facts rows={[
          ["First payment", <>{money(q.first_minor, q.currency)}{q.first_until && <small>{date(q.starts_on)} to {date(q.first_until)}</small>}</>],
          ["After that", q.cadence !== "once" && price(q.price_minor, q.currency, q.cadence)],
          ["Next payment", q.outlook.next_payment && q.outlook.next_payment.on > q.starts_on && <NextPayment of={q.outlook.next_payment} currency={q.currency} />],
          ["Commitment", q.commitment_ends_on ? `Until ${date(q.commitment_ends_on)}` : "None"],
        ]} />
      )}
      {q?.warnings.map((w) => <p key={w}><Problem>{local(w)}</Problem></p>)}
      {failed && !start.wrong("starts_on") && !start.wrong("payer_id") && <Failed error={failed} />}
      <footer><Button type="submit" kind="blue" busy={start.busy} disabled={!q || settled !== wish || quote.isPlaceholderData}>Start the membership</Button></footer>
    </form>
  );
}
