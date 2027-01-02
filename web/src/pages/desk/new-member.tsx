import { keepPreviousData, useQueries, useQuery } from "@tanstack/react-query";
import { type FormEvent, useEffect, useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { age, count, date, local, money } from "../../format";
import { useOpen } from "../../kept";
import { useCan } from "../billing/shared";
import { Button, DateField, Failed, Field, Loading, PersonField, Problem, type Someone, toast } from "../../ui";
import { atFirst, price, useSettled } from "../memberships/data";
import { Face, Sure, todayThere, useChange } from "./common";

type Club = Schemas["Club"];
const empty = { first_name: "", last_name: "", birth_date: null as string | null, phone: "", email: "" };

/** Somebody new, on one page: who they are, what they buy, and then what is still missing on the card that opens. */
export function NewMember({ club, onRead, onGuest, onClose }: { club: Club; onRead: (id: string) => void; onGuest: () => void; onClose: () => void }) {
  const open = useOpen(), [who, setWho] = useState(empty);
  const [made, setMade] = useState<{ id: string; name: string; first: string; young: boolean }>();
  const sells = useCan(club.id)("memberships.sell");
  const [second, setSecond] = useState(false);
  const digits = who.phone.replace(/\D/g, ""), email = who.email.trim(), full = `${who.first_name} ${who.last_name}`.trim();
  // Each is looked for by itself, the surest first.
  const looks = useSettled(JSON.stringify([digits.length >= 7 ? digits : "", email.includes("@") ? email : "", who.first_name.trim() && who.last_name.trim().length > 1 ? full : ""]), 300);
  const near = useQueries({ queries: (JSON.parse(looks) as string[]).map((text) => ({ queryKey: ["desk-find", club.id, text], enabled: text !== "" && !made, queryFn: () => ask(api.GET("/v1/desk/find", { params: { query: { club_id: club.id, text } } })) })) });
  const all = made ? [] : near.flatMap((n) => n.data?.people ?? []);
  const here = [...all.filter((p) => p.same), ...all].filter((p, n, every) => every.findIndex((x) => x.person_id === p.person_id) === n).slice(0, 3), same = here.filter((p) => p.same);
  const add = useChange((_: null, key) => ask(api.POST("/v1/people", { headers: key, body: { first_name: who.first_name.trim(), last_name: who.last_name.trim(), birth_date: who.birth_date, phone: who.phone.trim() || null, email: who.email.trim() || null, home_club_id: club.id } })), {
    fresh: ["people", "overview"],
    done: (p) => { if (sells) setMade({ id: p.id, name: `${p.first_name} ${p.last_name}`, first: p.first_name, young: Boolean(p.birth_date && age(p.birth_date) < 18) }); else if (open()) onRead(p.id); if (!open()) toast(`${p.first_name} ${p.last_name} is added.`); },
  });
  const set = (part: Partial<typeof empty>) => { setWho((w) => ({ ...w, ...part })); setSecond(false); add.clear(); };
  const placed = ["first_name", "last_name", "birth_date", "email", "phone"].some(add.wrong);
  return (
    <article className="new-member" aria-label="New member">
      <header><h2 tabIndex={-1}>{made ? made.name : "New member"}</h2><Button onClick={() => (made ? onRead(made.id) : onClose())}>{made ? "Without a membership" : "Cancel"}</Button></header>
      {made ? <Buys club={club} person={made} onDone={() => { if (open()) onRead(made.id); }} /> : (
        <form noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (same.length) setSecond(true); else add.go(null); }}>
          <div className="two">
            <Field label="First name" value={who.first_name} error={add.wrong("first_name")} autoFocus autoComplete="off" onChange={(e) => set({ first_name: e.target.value })} />
            <Field label="Last name" value={who.last_name} error={add.wrong("last_name")} autoComplete="off" onChange={(e) => set({ last_name: e.target.value })} />
            <Field label="Phone" type="tel" value={who.phone} error={add.wrong("phone")} autoComplete="off" onChange={(e) => set({ phone: e.target.value })} />
            <Field label="Email" type="email" value={who.email} error={add.wrong("email")} autoComplete="off" onChange={(e) => set({ email: e.target.value })} />
            <DateField label="Birth date" known value={who.birth_date} error={add.wrong("birth_date")} onChange={(birth_date) => set({ birth_date })} />
          </div>
          {add.error && !placed && <Failed error={add.error} />}
          {here.length > 0 && (
            <section className="already" aria-label="Already in Harbor?">
              <h3>{same.length ? `${same[0]!.name} has this ${same[0]!.matched === "email" ? "email" : "phone number"} already` : "Already in Harbor?"}</h3>
              <ul>{here.map((p) => <li key={p.person_id}><Face id={p.person_id} name={p.name} photo={p.photo} /><span><strong>{p.name}</strong><small>{[p.same ? (p.matched === "email" ? "Same email" : "Same phone number") : p.birth_date && `Born ${date(p.birth_date)}`, p.plan ?? "No membership", p.home_club].filter(Boolean).join(", ")}</small></span><Button small={!p.same} kind={p.same && p === same[0] ? "main" : undefined} onClick={() => onRead(p.person_id)}>Open{p.same && ` ${p.name.split(" ")[0]}`}</Button></li>)}</ul>
            </section>
          )}
          <footer><Button type="submit" kind={same.length ? undefined : "main"} busy={add.busy} disabled={!who.first_name.trim() || !who.last_name.trim()}>{same.length ? "Add as a second person" : `Add ${who.first_name.trim() || "member"}`}</Button><Button onClick={onGuest}>Only a guest today</Button></footer>
        </form>
      )}
      {second && <Sure title={`Add ${full} as a second person?`} does="Add as a second person" busy={add.busy} onClose={() => setSecond(false)} onDo={() => { setSecond(false); add.go(null); }}><p>{same.map((p) => p.name).join(" and ")} {same.length > 1 ? "have" : "has"} the same {same[0]?.matched === "email" ? "email" : "phone number"}. One person with two records can be billed twice.</p></Sure>}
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
  const [text, setText] = useState("");
  const wanted = useSettled(text.trim(), 200);
  const found = useQuery({ queryKey: ["desk-plans", club.id, wanted], placeholderData: keepPreviousData, staleTime: 60_000, queryFn: () => ask(api.GET("/v1/desk/plans", { params: { query: { club_id: club.id, text: wanted || undefined } } })) });
  const [chosen, setChosen] = useState<Schemas["DeskPlan"]>();
  const plan = chosen?.id, listed = found.data?.plans ?? [];
  // What was chosen stays in sight, also when other letters are typed.
  const plans = chosen && !listed.some((p) => p.id === plan) ? [chosen, ...listed] : listed;
  const [from, setFrom] = useState<string | null>(todayThere(club.time_zone));
  const [payer, setPayer] = useState<Someone | null>(person.young ? null : { id: person.id, name: person.name });
  const wish = plan && from && payer ? JSON.stringify({ plan_id: plan, club_id: club.id, holder_id: person.id, covers: [], payer_id: payer.id, starts_on: from, agreement_id: null }) : null, settled = useSettled(wish);
  const quote = useQuery({ queryKey: ["preview", "join", settled], enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0, queryFn: () => ask(api.POST("/v1/memberships/preview", { body: JSON.parse(settled!) })) });
  const q = wish && !quote.error ? quote.data : undefined;
  const first = q?.outlook.next_payment;
  const start = useChange((_: null, key) => ask(api.POST("/v1/memberships", { headers: key, body: { ...JSON.parse(wish!), reason: "Joined at the front desk", shown: q!.plan_price, shown_joining_fee: q!.joining_fee?.amount_minor } })), { fresh: ["people", "person", "held", "overview", "floor"], done: onDone });
  // The price that counts now has to be on the page before somebody presses again.
  const { refetch } = quote, late = start.error instanceof Failure && start.error.kind === "price_changed";
  useEffect(() => { if (late) void refetch(); }, [late, refetch]);
  const failed = start.error ?? (wish ? quote.error : null);
  return (
    <form className="buys" noValidate onSubmit={(e) => { e.preventDefault(); if (q && settled === wish && !quote.isPlaceholderData) start.go(null); }}>
      <fieldset className="desk-plans"><legend>Membership</legend>
        {(found.data ? wanted !== "" || found.data.total > listed.length : false) && <input type="search" aria-label="Find a membership" placeholder={`Find one of ${count(Math.max(found.data!.total, listed.length))}`} autoComplete="off" spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); if (listed[0] && !found.isPlaceholderData && wanted === text.trim()) setChosen(listed[0]); } }} />}
        {found.error ? <Failed error={found.error} again={() => found.refetch()} /> : !found.data && <Loading rows={4} />}
        {plans.map((p) => (
          <label key={p.id}><input type="radio" name="plan" checked={p.id === plan} disabled={p.price_minor == null} onChange={() => setChosen(p)} /><span><strong>{p.name}</strong><small>{[p.people_covered > 1 && `Up to ${p.people_covered} people`, p.commitment_months ? `At least ${p.commitment_months} months` : "No commitment"].filter(Boolean).join(". ")}</small></span><span>{p.price_minor != null ? price(p.price_minor, p.currency, p.cadence) : <span className="quiet">No price yet</span>}</span></label>
        ))}
        {found.data && !listed.length && <p className="quiet" role="status">No membership by that name.</p>}
      </fieldset>
      <div className="two">
        <DateField label="First day" value={from} from={todayThere(club.time_zone)} min={todayThere(club.time_zone)} onChange={setFrom} error={start.wrong("starts_on")} />
        {person.young && <PersonField label="Who pays" value={payer} onChange={setPayer} hint={`${person.first} is under 18.`} error={start.wrong("payer_id")} />}
      </div>
      {q && (
        <section className="first-bill" aria-label="First bill">
          <h3>First bill{first && first.on > q.starts_on && ` on ${date(first.on)}`}</h3>
          <dl>
            {first?.parts.map((x, n) => <div key={n}><dt>{local(x.text)}{x.days ? `, ${count(x.days)} of ${count(x.of_days!)} days` : ""}{x.company_minor > 0 && <small>{q.company ?? "The company"} pays {money(x.company_minor, q.currency)}</small>}</dt><dd>{money(x.amount_minor, q.currency)}</dd></div>)}
            {first && first.parts.length > 1 && <div className="total"><dt>Total</dt><dd>{money(first.amount_minor, q.currency)}</dd></div>}
          </dl>
          {first?.tax_included_minor != null && <p className="quiet">Includes {money(first.tax_included_minor, q.currency)} tax</p>}
          <p className="quiet">{[first ? "It will be billed in the next billing run. Nothing is charged now." : "There is nothing to pay.", q.cadence !== "once" && `After that ${[...atFirst(q.plan_price, q.cadence), price(q.price_minor, q.currency, q.cadence)].join(", then ")}.`, q.commitment_ends_on && `The commitment ends on ${date(q.commitment_ends_on)}.`].filter(Boolean).join(" ")}</p>
        </section>
      )}
      {q?.warnings.map((w) => <p key={w}><Problem>{local(w)}</Problem></p>)}
      {failed && !start.wrong("starts_on") && !start.wrong("payer_id") && <Failed error={failed} />}
      <footer>{q && <span>First bill <strong>{money(first?.amount_minor ?? 0, q.currency)}</strong></span>}<Button type="submit" kind="main" busy={start.busy} disabled={!q || settled !== wish || quote.isPlaceholderData}>Start the membership</Button></footer>
    </form>
  );
}
