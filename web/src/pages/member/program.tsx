import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { Failure } from "../../api";
import { money } from "../../format";
import { useKept, useKeptEach } from "../../kept";
import { Button, Failed } from "../../ui";
import { few } from "./coming";
import { call, date, dayAt, fullDay, inLine, longDay, next, renew, said, say, span, until } from "./data";
import { Drawn, Fact, Nothing, Sheet, Waits } from "./parts";
import { PaySheet } from "./pay";
import { type Person, usePeople } from "./who";

type Part = { id: string; name: string; /** Parts with the same one are one question, and one of them is picked. */ choice: string | null; starts_on: string | null; ends_on: string | null; full: boolean };
/** A program with a price, as the club shows it to members. */
export type Program = {
  id: string; club_id: string; name: string; activity: string; about: string | null; starts_on: string; ends_on: string; min_age: number | null; max_age: number | null;
  state: "open" | "waitlist" | "full"; places_left: number; can_wait: boolean; price_minor: number; currency: string; tax_included: boolean; /** Tax comes on top of the price. */ tax_added: boolean;
  /** In the list, where one of the family has a place or waits: whether another one could still join. */ more?: boolean | null;
  parts: Part[]; meets: { weekdays: number[]; at_time: string; minutes: number; part_id: string | null }[];
};
type Whole = Program & { people: { person_id: string; /** Why they can't get a place now. */ why: string | null; place: "enrolled" | "waiting" | null }[] };
type Quote = {
  amount_minor: number; tax_minor: number; tax_included: boolean; total_minor: number; /** Pays the bill at once, as far as it goes. */ credit_minor: number; left_minor: number; currency: string;
  /** What happens to the money when the place is given up. */ given_up: string; /** What the member agrees to. The same words are kept with their yes. Null when nothing is to pay. */ agreement: string | null; /** Why it can't be paid here. */ why_not: string | null; /** Sent back with the yes, so nobody takes a place at another price. */ seen: string;
};
/** A place that was bought, or one that somebody waits for. The bill is only there for whoever pays it. */
export type Place = {
  id: string; program_id: string; person_id: string; state: "held" | "waiting" | "ended"; name: string; club_id: string; time_zone: string; first_on: string; last_on: string; part_ids: string[];
  in_line: number | null; /** One is free, and nobody waits longer. */ free: boolean; /** Until when it is kept for them, where the club keeps it for a time. */ kept_until?: string | null; ended_at: string | null;
  bill: { id: string; total_minor: number; open_minor: number; off_minor: number; currency: string; decided: "waits" | "kept" | "taken_off" | "changed" | null } | null;
};
/** What became of a place and of its money. `unsure` when no answer came: then nobody says that it was paid, or that it was not. */
type Done = { place: Place; money: "none" | "paid" | "on_its_way" | "not_paid" | "unsure"; told?: unknown };

export const usePlaces = () => useQuery({ queryKey: ["my", "places"], queryFn: () => call<Place[]>("/places") });

export const ages = (p: Program) => (p.min_age && p.max_age ? `${p.min_age} to ${p.max_age}` : p.min_age ? `${p.min_age} and older` : p.max_age ? `up to ${p.max_age}` : undefined);
/** February 15 to April 25, and with its year when that is another one. */
export function days(from: string, to: string, zone: string) {
  const year = dayAt(Date.now(), zone).slice(0, 4), day = (d: string) => ([from, to].every((x) => x.slice(0, 4) === year) ? longDay(d) : date(d));
  return from === to ? day(from) : `${day(from)} to ${day(to)}`;
}
/** The first of January 2024 was a Monday. */
const named = (n: number) => fullDay(next("2024-01-01", n - 1));
/** Monday, 4:40 to 5:10 PM, or Monday to Friday, 9:00 AM to 12:00 PM. */
export function meets({ weekdays: on, at_time, minutes }: Program["meets"][number]) {
  const from = `2000-01-01T${at_time.slice(0, 5)}:00Z`, run = on.length > 2 && on.every((d, n) => !n || d === on[n - 1]! + 1);
  const which = run ? `${named(on[0]!)} to ${named(on.at(-1)!)}` : on.length > 1 ? `${on.slice(0, -1).map(named).join(", ")} and ${named(on.at(-1)!)}` : named(on[0]!);
  return `${which}, ${span({ starts_at: from, ends_at: new Date(Date.parse(from) + minutes * 60_000).toISOString() }, "UTC")}`;
}
/** When it is, where that is one time for everybody. */
export const usual = (p: Program) => { const all = [...new Set(p.meets.map(meets))]; return all.length === 1 ? all[0] : undefined; };

/** A free place, and until when it is kept. */
export const kept = (p: Place, a = "A") => `${a} place is free${p.kept_until ? `, kept until ${until(p.kept_until, p.time_zone)}` : ""}`;
/** What is paid for stays in sight: once the name above this has left the page, one small line of it stands at the top. */
function Stays({ name }: { name: string }) {
  const line = useRef<HTMLDivElement>(null), [on, setOn] = useState(false);
  useEffect(() => {
    const at = line.current!, seen = new IntersectionObserver(([e]) => setOn(!e!.isIntersecting), { rootMargin: `-${Number.parseFloat(getComputedStyle(at).top) || 0}px 0px 0px` });
    seen.observe(at.previousElementSibling!);
    return () => seen.disconnect();
  }, []);
  return <div ref={line} className="m-stays" data-on={on || undefined} aria-hidden="true"><b>{name}</b></div>;
}
/** Kai, Lena and Quinn. */
const everyone = (names: string[]) => (names.length < 2 ? names.join() : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`);
/** One sentence stands beside a name as a few words do, without its full stop. */
const short = (why?: string) => why?.replace(/^([^.]+)\.$/, "$1");

/** A program: when it is, who has a place, who it is for, and what it costs. The price and what happens when the place is given up stand before the yes. What came of it is said on the same page. */
export function ProgramPage({ id, zone, all }: { id: string; zone: string; /** The way to the list. */ all: string }) {
  const client = useQueryClient(), each = useKeptEach(), people = usePeople("book_for"), top = useRef<HTMLHeadingElement>(null);
  const asked = useQuery({ queryKey: ["my", "program", id], queryFn: () => call<Whole>(`/programs/${id}`), staleTime: 0, retry: false }), p = asked.data, places = usePlaces();
  const [picked, setPicked] = useState<string | null>(), [chosen, setParts] = useState<string[]>([]), [agreed, setAgreed] = useState<string>();
  const [busy, setBusy] = useState(false), [error, setError] = useState<unknown>(), [done, setDone] = useState<Done>(), [paying, setPaying] = useState<Place>(), [leaving, setLeaving] = useState<Place>();
  useEffect(() => { if (done) top.current?.focus(); }, [done]);

  const own = places.data?.filter((x) => x.program_id === id && x.state !== "ended") ?? [], alone = people.length === 1;
  const rows = people.map((who) => { const its = p?.people.find((x) => x.person_id === who.id); return { who, why: its?.why ?? undefined, has: its?.place, place: own.find((x) => x.person_id === who.id) }; });
  // Whoever waited and can have a place now stands with those to choose from.
  const stays = rows.filter((r) => (r.has || r.place) && !r.place?.free), cannot = rows.filter((r) => r.why && !r.has && !r.place), free = p ? rows.filter((r) => r.place?.free || (!r.why && !r.has && !r.place)) : [];
  // Nobody chosen is a choice as well, once somebody of the family has a place.
  const going = picked === null ? undefined : free.find((r) => r.who.id === picked) ?? free.find((r) => r.place) ?? (stays.length || done ? undefined : free[0]), who = going?.who;
  // Whoever waited takes the parts they waited for.
  const waited = going?.place, parts = waited?.part_ids ?? chosen, wait = Boolean(p && !waited && (p.state !== "open" || p.parts.some((x) => x.full && parts.includes(x.id))));
  const choices = [...new Set(p?.parts.flatMap((x) => x.choice ?? []))], plain = p?.parts.filter((x) => !x.choice) ?? [];
  const ready = Boolean(waited) || ((!plain.length || plain.some((x) => parts.includes(x.id))) && choices.every((c) => p!.parts.some((x) => x.choice === c && parts.includes(x.id))));
  // A full part can't be chosen while another one can. Where none is left, they are chosen to wait for.
  const shut = (x: Part) => x.full && p!.state === "open" && p!.parts.some((y) => y.choice === x.choice && !y.full);
  const quote = useQuery({ queryKey: ["my", "program", id, "quote", who?.id], enabled: Boolean(who) && !wait && !busy, staleTime: 0, queryFn: () => call<Quote>(`/programs/${id}/quote?person_id=${who!.id}`) }), q = who && !wait ? quote.data : undefined;
  const choose = (person: string) => { setPicked(person); setAgreed(undefined); setError(undefined); setDone(undefined); };
  const pick = (ids: string[]) => { setParts(ids); setError(undefined); };

  /** Pays what is open on the bill with the card on file. The place stays, whatever becomes of the money. */
  const pay = async (place: Place): Promise<Done> => {
    const b = place.bill;
    if (!b || b.open_minor <= 0) return { place, money: b ? "paid" : "none" };
    try {
      return { place, money: (await each(`pay ${b.id}`, (key) => call<{ state: "paid" | "on_its_way" }>("/payments", { club_id: place.club_id, invoice_id: b.id, amount_minor: b.open_minor, card: null }, key))).state };
    } catch (e) {
      // Harbor said no, so nothing was taken. Any other failure, also of being asked too often, says nothing about the money.
      return e instanceof Failure && [404, 409, 422].includes(e.status) ? { place, money: "not_paid", told: e } : { place, money: "unsure" };
    }
  };
  /** One key for one yes, so pressing twice, or again after a lost answer, takes one place and pays once. */
  const take = async () => {
    if (!who) return;
    setBusy(true);
    setError(undefined);
    try {
      const body = { person_id: who.id, part_ids: [...parts].sort(), seen: wait ? null : (q?.seen ?? null), agreed: !wait && agreed === q?.seen, or_wait: wait };
      const place = await each(JSON.stringify(body), (key) => call<Place>(`/programs/${id}/places`, body, key));
      setDone(place.state === "waiting" ? { place, money: "none" } : await pay(place));
      setPicked(null);
    } catch (e) {
      setError(e);
      // Another price is another question.
      if (e instanceof Failure && e.kind === "price_changed") setAgreed(undefined);
    }
    await renew(client);
    setBusy(false);
  };
  const again = async () => { setBusy(true); setDone(await pay(done!.place)); await renew(client); setBusy(false); };

  if (!p && (asked.isPending || places.isPending)) return <div className="m-class"><h1 ref={top} tabIndex={-1}>{client.getQueriesData<Program[]>({ queryKey: ["my", "programs"] }).flatMap(([, all]) => all ?? []).find((x) => x.id === id)?.name ?? "Program"}</h1><Waits rows={5} /></div>;
  if (!p && !own.length) return asked.error instanceof Failure && asked.error.status === 404 ? <><h1 tabIndex={-1}>Program</h1><Nothing>This program is no longer listed. <Link className="link" to={all}>See all programs</Link></Nothing></> : <Failed error={asked.error} again={() => asked.refetch()} />;
  const name = p?.name ?? own[0]!.name, when = p && usual(p), sum = q && money(q.left_minor, q.currency), for_ = who && !alone ? ` for ${who.name}` : "";
  const state = done && own.find((x) => x.id === done.place.id) ? done : undefined, whose = state && people.find((x) => x.id === state.place.person_id), held = stays.some((r) => r.place?.state === "held");
  /** One reason for all of them is said once. */
  const same = new Set(cannot.map((r) => r.why)).size === 1 ? cannot[0]!.why : undefined;
  const pays = Boolean(q && !q.why_not && q.total_minor > 0);
  return (
    <div className="m-class">
      <h1 ref={top} tabIndex={-1}>{name}</h1>
      <Stays name={name} />
      <p className="m-lead">{p ? days(p.starts_on, p.ends_on, zone) : days(own[0]!.first_on, own[0]!.last_on, zone)}{when && <><br />{when}</>}</p>
      <div role="status">{state && whose && <p className="m-came"><Drawn name="tick" size={18} /><span>{came(state, alone ? "You have" : `${whose.name} has`, alone ? "You are" : `${whose.name} is`)}</span></p>}</div>
      {p && <dl className="m-dl">
        {!when && p.meets.map((m) => <Fact key={`${m.part_id}${m.weekdays}${m.at_time}`} name={p.parts.find((x) => x.id === m.part_id)?.name ?? "Time"}>{meets(m)}</Fact>)}
        {ages(p) && <Fact name="Ages">{ages(p)}</Fact>}
        <Fact name="Places">{p.state === "open" ? <span className={p.places_left < 4 ? "m-red" : undefined}>{p.places_left} left</span> : p.can_wait ? "Full, with a waitlist" : "Full"}</Fact>
        <Fact name="Price">{p.price_minor ? `${money(p.price_minor, p.currency)}${p.tax_added ? " plus tax" : ""}` : "Free"}</Fact>
      </dl>}
      {p?.about && <p className="m-note">{p.about}</p>}
      {stays.length > 0 && <><h2>{!held && stays.every((r) => r.place) ? "Waiting" : alone ? "Your place" : "Going"}</h2><ul>{stays.map((r) => <Has key={r.who.id} who={r.who} place={r.place} parts={p?.parts ?? []} now={state?.place.id === r.place?.id ? state?.money : undefined} onPay={setPaying} onLeave={setLeaving} />)}</ul>{held && <p className="m-note">To give up a place, please see the front desk.</p>}</>}
      {!alone && free.length > 0 && <><h2>{stays.length ? "Who else?" : "Who is it for?"}</h2><ul>{free.map((r) => <li key={r.who.id}><Pick name="who" on={r === going} onPick={() => choose(r.who.id)} title={r.who.name} text={r.place && kept(r.place)} /></li>)}</ul></>}
      {!alone && cannot.length > 0 && (same ? <p className="m-note">{everyone(cannot.map((r) => r.who.name))} can’t join. {same.replace(/^For /, "It is for ")}</p> : <><h3>Can’t join</h3><ul className="m-cannot">{cannot.map((r) => <li key={r.who.id}><b>{r.who.name}</b><span>{short(r.why)}</span></li>)}</ul></>)}
      {who && !waited && plain.length > 0 && <><h2>Which parts?</h2><ul>{plain.map((x) => shut(x) ? <Shut key={x.id} title={x.name} text={about(x, zone)} /> : <li key={x.id}><Pick many name={x.id} on={parts.includes(x.id)} onPick={() => pick(parts.includes(x.id) ? parts.filter((y) => y !== x.id) : [...parts, x.id])} title={x.name} text={said(about(x, zone), x.full && "Full") || undefined} /></li>)}</ul></>}
      {who && !waited && choices.map((c) => { const of = p!.parts.filter((x) => x.choice === c); return <div key={c} role="group" aria-label={c}><h3>{c}</h3><ul>{of.map((x) => shut(x) ? <Shut key={x.id} title={x.name} text={about(x, zone)} /> : <li key={x.id}><Pick name={c} on={parts.includes(x.id)} onPick={() => pick([...parts.filter((y) => !of.some((o) => o.id === y)), x.id])} title={x.name} text={said(about(x, zone), x.full && "Full") || undefined} /></li>)}</ul></div>; })}
      {who && ready && !wait && (quote.error ? <Failed error={quote.error} again={() => quote.refetch()} /> : !q ? <Waits rows={2} /> : pays && <>
        <h2>Before you pay</h2>
        <dl className="m-dl">
          <Fact name={name}>{money(q.amount_minor, q.currency)}</Fact>
          {q.tax_minor > 0 && <Fact name={q.tax_included ? "Includes tax" : "Tax"}>{money(q.tax_minor, q.currency)}</Fact>}
          {q.credit_minor > 0 && <Fact name="Your credit">{money(-q.credit_minor, q.currency)}</Fact>}
          <Fact name="To pay">{sum}</Fact>
        </dl>
        <p className="m-note">{q.given_up}</p>
        <Pick many name="agree" on={agreed === q.seen} onPick={() => { setAgreed(agreed === q.seen ? undefined : q.seen); setError(undefined); }} text={q.agreement} />
      </>)}
      <div className="m-foot">
        {error !== undefined && <Failed error={error} />}
        {state?.money === "not_paid" ? <><Failed error={state.told} /><Button kind="main" onClick={() => setPaying(state.place)}>Pay with another card</Button></>
          : state?.money === "unsure" ? <><Button kind="main" busy={busy} onClick={again}>Check the payment</Button><p>You are never charged twice for this.</p></>
            : q?.why_not ? <p>{q.why_not}</p>
              : who && wait && !p!.can_wait ? <p>The waitlist is full too. Please ask the front desk.</p>
                : who ? <><Button kind="main" busy={busy} disabled={!ready || (!wait && (!q || quote.isFetching || (pays && agreed !== q.seen)))} onClick={take}>{!ready ? "Choose at least one" : wait ? `Join the waitlist${for_}` : q && q.left_minor > 0 ? `Pay ${sum}${for_}` : `Take the place${for_}`}</Button>{wait ? <p>Nothing is charged while you wait.</p> : q && (q.total_minor === 0 ? <p>There is nothing to pay.</p> : ready && agreed !== q.seen && <p>Tick the box to agree first.</p>)}{waited && <button type="button" className="m-word" onClick={() => setLeaving(waited)}>Leave waitlist</button>}</>
                  : alone && cannot[0] ? <p>{cannot[0].why}</p> : p && !stays.length && !free.length && <p>Nobody of your family can join this program now.</p>}
      </div>
      {paying?.bill && <PaySheet bill={{ club_id: paying.club_id, currency: paying.bill.currency, amount_minor: paying.bill.open_minor, invoice_id: paying.bill.id }} onPaid={(money) => setDone({ place: paying, money })} onClose={() => setPaying(undefined)} />}
      {leaving && <Leave place={leaving} who={alone ? undefined : people.find((x) => x.id === leaving.person_id)?.name} onClose={() => setLeaving(undefined)} />}
    </div>
  );
}

/** First that the place is there, and then what Harbor knows of the money, and nothing more. */
function came({ place, money: what }: Done, has: string, is: string) {
  const sum = place.bill && money(place.bill.total_minor, place.bill.currency);
  if (place.state === "waiting") return `${is} ${inLine(place) || "on the waitlist"}.`;
  return said(`${has} a place.`).concat({ none: "", paid: ` ${sum} paid.`, on_its_way: " The payment is on its way. Don't pay again.", not_paid: " It is not paid yet.", unsure: " No answer came about the payment." }[what]);
}

const about = (x: Part, zone: string) => (x.starts_on && x.ends_on ? days(x.starts_on, x.ends_on, zone) : undefined);

/** A part that is full, without a box to choose it. */
const Shut = ({ title, text }: { title: string; text?: string }) => <li className="m-person"><span><b>{title}</b>{text && <small>{text}</small>}</span><small>Full</small></li>;

/** One line to choose: one of several, or several of them. Words without a title are read whole. */
const Pick = ({ name, many, on, onPick, title, text }: { name: string; many?: boolean; on: boolean; onPick: () => void; title?: string; text?: ReactNode }) => (
  <label className="m-person"><span>{title ? <><b>{title}</b>{text && <small>{text}</small>}</> : text}</span><input type={many ? "checkbox" : "radio"} name={name} checked={on} onChange={onPick} /><i className={many ? "m-box" : "m-box m-round"} aria-hidden="true">{many && <Drawn name="tick" size={16} />}</i></label>
);

/** Somebody with a place or on the waitlist, how it stands with the money, and the one thing to do about it. */
function Has({ who, place, parts, now, onPay, onLeave }: { who: Person; place?: Place; parts: Part[]; /** What was heard of a payment just now. */ now?: Done["money"]; onPay: (p: Place) => void; onLeave: (p: Place) => void }) {
  const b = place?.bill, waiting = place?.state === "waiting", open = Boolean(b && b.open_minor > 0), unknown = open && (now === "on_its_way" || now === "unsure");
  const text = waiting ? inLine(place!) : unknown ? (now === "unsure" ? "No answer about the payment yet" : "The payment is on its way") : b ? (open ? `${money(b.open_minor, b.currency)} to pay` : "Paid") : "Has a place";
  return (
    <li className="m-person">
      <span><b>{who.name}</b><small className={waiting ? "m-amber" : undefined}>{said(few(parts.filter((x) => place?.part_ids.includes(x.id)).map((x) => x.name)), text)}</small></span>
      {waiting ? <button type="button" className="m-word" aria-label={`Leave the waitlist, ${who.name}`} onClick={() => onLeave(place!)}>Leave</button>
        : b && (open && !unknown ? now !== "not_paid" && <button type="button" className="m-word" aria-label={`Pay ${money(b.open_minor, b.currency)} for ${who.name}`} onClick={() => onPay(place!)}>Pay</button> : <Link className="m-word" aria-label={`Bill for ${who.name}`} to={`/my/bills/${b.id}`}>Bill</Link>)}
    </li>
  );
}

function Leave({ place, who, onClose }: { place: Place; who?: string; onClose: () => void }) {
  const client = useQueryClient();
  const leave = useKept((_: void, key) => call(`/places/${place.id}`, undefined, key, "DELETE"), () => { void renew(client); say(`${who ?? "You"} left the waitlist.`); onClose(); }, () => void renew(client));
  return (
    <Sheet title="Leave waitlist?" onClose={onClose}>
      <p className="m-lead">{place.name}{who && ` for ${who}`}</p>
      <div className="m-foot">{leave.error && <Failed error={leave.error} />}<Button kind="main" busy={leave.isPending} onClick={() => leave.mutate()}>Leave waitlist</Button><p>Whoever joins again starts at the end of the line.</p><button type="button" className="m-word" onClick={onClose}>Stay on the waitlist</button></div>
    </Sheet>
  );
}
