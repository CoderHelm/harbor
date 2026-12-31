import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link } from "react-router";
import { Failure, type Schemas } from "../../api";
import { date, many, money } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, Dialog, Failed, LinkButton } from "../../ui";
import { call, hour, next, renew, said, say, useMe, useNames, useVisit, weekday } from "./data";
import { Fact, Nothing, Row, Waits } from "./parts";
import { PaySheet } from "./pay";
import type { Place } from "./places";
import { usePeople, Who } from "./who";

type Part = { id: string; name: string; choice: string | null; starts_on: string | null; ends_on: string | null; full: boolean };
/** A program with a price, as the club shows it to members. */
export type Program = {
  id: string; club_id: string; name: string; activity: string; about: string | null; starts_on: string; ends_on: string; min_age: number | null; max_age: number | null;
  state: "open" | "waitlist" | "full"; places_left: number; can_wait: boolean; price_minor: number; currency: string; tax_included: boolean;
  parts: Part[]; meets: { weekdays: number[]; at_time: string; minutes: number; part_id: string | null }[];
};
/** The same with everybody it could be for, and why somebody can't have a place now. */
type Whole = Program & { people: { person_id: string; why: string | null; place_id: string | null; place: "enrolled" | "waiting" | null }[] };
type Quote = Schemas["PlaceQuote"] & { given_up: string };
/** What became of the place, and of its money. `unsure` when no answer came: then nobody says it was paid, or that it was not. */
type Done = { place: Place; money: "none" | "paid" | "on_its_way" | "not_paid" | "unsure"; told?: string };

const list = new Intl.ListFormat(undefined, { type: "conjunction" });
const ages = (p: Program) => (p.min_age && p.max_age ? `${p.min_age} to ${p.max_age}` : p.min_age ? `${p.min_age} and older` : p.max_age ? `up to ${p.max_age}` : undefined);
export const span = (from: string, to: string) => (from === to ? date(from) : `${date(from)} to ${date(to)}`);
const room = (p: Program) => ({ open: `${many(p.places_left, "place")} left`, waitlist: "Full, with a waitlist", full: "Full" })[p.state];
/** Mon and Wed, 4:00 PM, 45 min. The first of January 2024 was a Monday. */
const meets = (m: Program["meets"][number]) => said(list.format(m.weekdays.map((d) => weekday(next("2024-01-01", d - 1)))), hour(`2024-01-01T${m.at_time}:00Z`, "UTC"), `${m.minutes} min`);

/** What a club has for sale. The page of classes shows it as well. */
export function ProgramList({ club }: { club?: string }) {
  const asked = useQuery({ queryKey: ["my", "programs", club], enabled: Boolean(club), queryFn: () => call<Program[]>(`/programs?club_id=${club}`) });
  const [open, setOpen] = useState<Program>();
  return (
    <>
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : !asked.data ? <Waits rows={4} tall /> : asked.data.length === 0 ? <Nothing>No programs to join at the moment.</Nothing>
        : <ul>{asked.data.map((p) => <Row key={p.id} title={p.name} text={said(span(p.starts_on, p.ends_on), ages(p) && `ages ${ages(p)}`)} end={<span className="m-offer"><b>{money(p.price_minor, p.currency)}</b><small>{room(p)}</small></span>} onOpen={() => setOpen(p)} />)}</ul>}
      {open && <ProgramSheet id={open.id} name={open.name} onClose={() => setOpen(undefined)} />}
    </>
  );
}

export function Programs() {
  const club = useVisit().data?.club;
  return (
    <>
      <header className="m-head"><h1 tabIndex={-1}>Programs</h1><Link className="link" to="/my/places">Your places</Link></header>
      <p className="quiet">{club?.name}</p>
      <ProgramList club={club?.id} />
    </>
  );
}

/** A program, for whom, what it costs, and the yes to it. With `waiting` it is the place somebody waited for. */
export function ProgramSheet({ id, name, waiting, onClose }: { id: string; name: string; waiting?: Place; onClose: () => void }) {
  const client = useQueryClient(), me = useMe().data?.id, names = useNames(), people = usePeople("book_for"), each = useKeptEach();
  const asked = useQuery({ queryKey: ["my", "program", id], queryFn: () => call<Whole>(`/programs/${id}`), staleTime: 0 }), p = asked.data;
  const [picked, setWho] = useState<string>(), [parts, setParts] = useState<string[]>(waiting?.part_ids ?? []), [agreed, setAgreed] = useState<string>();
  const [busy, setBusy] = useState(false), [error, setError] = useState<unknown>(), [done, setDone] = useState<Done>(), [paying, setPaying] = useState(false);
  const own = (person: string) => p?.people.find((x) => x.person_id === person);
  const rest = people.filter((x) => own(x.id)).map((x) => { const o = own(x.id)!; return { ...x, why: (o.place === "enrolled" ? "Has a place" : o.place === "waiting" ? "On the waitlist" : o.why) ?? undefined }; });
  const free = rest.filter((x) => !x.why), who = waiting ? waiting.person_id : (free.find((x) => x.id === picked) ?? free[0])?.id;
  const wait = !waiting && Boolean(p) && (p!.state !== "open" || p!.parts.some((x) => x.full && parts.includes(x.id)));
  const choices = [...new Set(p?.parts.map((x) => x.choice).filter((c): c is string => Boolean(c)))], plain = p?.parts.filter((x) => !x.choice) ?? [];
  const chosen = Boolean(waiting) || ((plain.length === 0 || plain.some((x) => parts.includes(x.id))) && choices.every((c) => p!.parts.some((x) => x.choice === c && parts.includes(x.id))));
  const quote = useQuery({ queryKey: ["my", "program", id, "quote", who], enabled: Boolean(p && who) && !wait && !done, staleTime: 0, queryFn: () => call<Quote>(`/programs/${id}/quote?person_id=${who}`) }), q = quote.data;
  const changed = () => setError(undefined);
  const pick = (ids: string[]) => { setParts(ids); changed(); };

  /** Pays what the bill has open with the card on file. The place stays, whatever becomes of the money. */
  const pay = async (place: Place): Promise<Done> => {
    const bill = place.bill;
    if (!bill || bill.open_minor <= 0) return { place, money: bill ? "paid" : "none" };
    try {
      const { state } = await each(`pay ${bill.id}`, (key) => call<{ state: "paid" | "on_its_way" }>("/payments", { club_id: place.club_id, invoice_id: bill.id, amount_minor: bill.open_minor, card: null }, key));
      return { place, money: state };
    } catch (e) {
      // Harbor said no, so nothing was taken. Any other failure may have come after the money moved.
      return e instanceof Failure && e.status >= 400 && e.status < 500 ? { place, money: "not_paid", told: e.message } : { place, money: "unsure" };
    }
  };
  /** One key for one yes, so pressing twice, or again after a lost answer, takes one place and pays once. */
  const take = async () => {
    if (!who || !p) return;
    setBusy(true);
    setError(undefined);
    try {
      const body = { person_id: who, part_ids: [...parts].sort(), seen: wait ? null : (q?.seen ?? null), agreed: !wait && agreed === q?.seen, or_wait: wait };
      const place = await each(JSON.stringify(body), (key) => call<Place>(`/programs/${id}/places`, body, key));
      if (place.state === "waiting") { say(`${who === me ? "You are" : `${names.get(who)} is`} number ${place.in_line ?? 1} on the waitlist for ${p.name}.`); onClose(); } else setDone(await pay(place));
    } catch (e) {
      setError(e);
      // Another price is another question.
      if (e instanceof Failure && e.kind === "price_changed") setAgreed(undefined);
    } finally {
      setBusy(false);
      void renew(client);
    }
  };
  const again = async () => { if (!done) return; setBusy(true); setDone(await pay(done.place)); setBusy(false); void renew(client); };

  if (done && paying && done.place.bill) {
    const b = done.place.bill;
    return <PaySheet bill={{ club_id: done.place.club_id, currency: b.currency, amount_minor: b.open_minor, invoice_id: b.id }} onPaid={(state) => { setDone({ place: done.place, money: state }); }} onClose={() => setPaying(false)} />;
  }
  if (done) return <After done={done} name={p?.name ?? name} who={done.place.person_id === me ? undefined : names.get(done.place.person_id)} busy={busy} onAgain={again} onCard={() => setPaying(true)} onClose={onClose} />;
  const sum = q && money(q.left_minor, q.currency);
  return (
    <Dialog title={p?.name ?? name} onClose={onClose}>
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : !p ? <Waits rows={4} /> : (
        <>
          <dl>
            <Fact name="Dates">{waiting ? span(waiting.first_on, waiting.last_on) : span(p.starts_on, p.ends_on)}</Fact>
            {p.meets.map((m) => <Fact key={`${m.part_id}${m.weekdays}${m.at_time}`} name={p.parts.find((x) => x.id === m.part_id)?.name ?? "Time"}>{meets(m)}</Fact>)}
            {ages(p) && <Fact name="Ages">{ages(p)}</Fact>}
            {waiting ? <Fact name="For">{names.get(waiting.person_id)}</Fact> : <Fact name="Places">{room(p)}</Fact>}
          </dl>
          {p.about && <p className="m-about">{p.about}</p>}
          {!waiting && rest.length > 0 && <Who legend="Who is it for?" people={rest} value={who} onChange={(x) => { setWho(x); setAgreed(undefined); changed(); }} />}
          {!waiting && plain.length > 0 && <Pick legend="Which parts?">{plain.map((x) => <label key={x.id}><input type="checkbox" checked={parts.includes(x.id)} onChange={(e) => pick(e.target.checked ? [...parts, x.id] : parts.filter((y) => y !== x.id))} /><PartName x={x} /></label>)}</Pick>}
          {!waiting && choices.map((c) => { const of = p.parts.filter((x) => x.choice === c); return <Pick key={c} legend={c}>{of.map((x) => <label key={x.id}><input type="radio" name={`choice ${c}`} checked={parts.includes(x.id)} onChange={() => pick([...parts.filter((y) => !of.some((o) => o.id === y)), x.id])} /><PartName x={x} /></label>)}</Pick>; })}
          {who && !wait && chosen && (quote.error ? <Failed error={quote.error} again={() => quote.refetch()} /> : !q ? <Waits rows={3} /> : <Price q={q} agreed={agreed === q.seen} onAgree={(yes) => { setAgreed(yes ? q.seen : undefined); changed(); }} />)}
          {who && wait && (p.can_wait ? <p className="m-about">Nothing is charged while you wait.</p> : <p className="m-about">The waitlist is full too. Please ask the front desk.</p>)}
          {error !== undefined && <Failed error={error} />}
          {who && (wait ? p.can_wait && <div className="m-foot"><Button kind="main" busy={busy} disabled={!chosen} onClick={take}>Join waitlist for {names.get(who)}</Button></div>
            : !q?.why_not && <div className="m-foot"><Button kind="main" busy={busy} disabled={!chosen || !q || quote.isFetching || (q.total_minor > 0 && agreed !== q.seen)} onClick={take}>{!chosen ? "Choose the parts first" : q && q.left_minor > 0 ? `Take the place and pay ${sum}` : "Take the place"}</Button></div>)}
        </>
      )}
    </Dialog>
  );
}

const Pick = ({ legend, children }: { legend: string; children: ReactNode }) => <fieldset className="m-who"><legend>{legend}</legend>{children}</fieldset>;
const PartName = ({ x }: { x: Part }) => <span>{x.name}{(x.full || x.starts_on) && <small>{said(x.starts_on && x.ends_on && span(x.starts_on, x.ends_on), x.full && "full")}</small>}</span>;

/** What it comes to, what happens when the place is given up, and the words the member agrees to. */
function Price({ q, agreed, onAgree }: { q: Quote; agreed: boolean; onAgree: (yes: boolean) => void }) {
  if (q.why_not) return <p className="m-about">{q.why_not}</p>;
  if (q.total_minor === 0) return <p className="m-about">There is nothing to pay.</p>;
  const sum = (minor: number) => money(minor, q.currency);
  return (
    <div className="m-price">
      <dl>
        <Fact name="Price">{sum(q.amount_minor)}</Fact>
        {q.tax_minor > 0 && <Fact name={q.tax_included ? "Tax included" : "Tax"}>{sum(q.tax_minor)}</Fact>}
        {q.credit_minor > 0 && <Fact name="Your credit">{sum(-q.credit_minor)}</Fact>}
        <Fact name="To pay">{sum(q.left_minor)}</Fact>
      </dl>
      <p>{q.given_up}</p>
      {q.agreement && <p>{q.agreement}</p>}
      <label className="m-agree"><input type="checkbox" checked={agreed} onChange={(e) => onAgree(e.target.checked)} />I agree</label>
    </div>
  );
}

/** The place is there. What became of the money is said as Harbor knows it, and nothing more. */
function After({ done: { place, money: state, told }, name, who, busy, onAgain, onCard, onClose }: { done: Done; name: string; who?: string; busy: boolean; onAgain: () => void; onCard: () => void; onClose: () => void }) {
  const b = place.bill, sum = b && money(b.total_minor, b.currency);
  return (
    <Dialog title={name} onClose={onClose}>
      <p className="m-paid" role="status">{who ? `${who} has` : "You have"} a place in {name}.</p>
      {state === "paid" && <p className="m-about">{sum} paid.</p>}
      {state === "on_its_way" && <p className="m-about">The payment is on its way. Don't pay again.</p>}
      {state === "unsure" && <p className="m-about">No answer came about the payment. Ask again here. It is never paid twice.</p>}
      {state === "not_paid" && <Failed error={new Failure(told ?? "Nothing was taken.", 409)} />}
      <div className="m-foot">
        {b && <LinkButton to={`/my/bills/${b.id}`}>See the bill</LinkButton>}
        {state === "not_paid" ? <Button kind="main" onClick={onCard}>Pay with another card</Button> : state === "unsure" ? <Button kind="main" busy={busy} onClick={onAgain}>Ask again</Button> : <Button kind="main" onClick={onClose}>Done</Button>}
      </div>
    </Dialog>
  );
}
