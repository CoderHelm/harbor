import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { Failure, type Schemas } from "../../api";
import { useClub } from "../../club";
import { date, money } from "../../format";
import { Button, Choose, Dialog, Failed, Field, Loading, MoneyField, PersonField, Problem, type Someone, Sum, Tick } from "../../ui";
import { TakePayment } from "../billing/payment";
import { useCan, useSettings } from "../billing/shared";
import { DeskPayment } from "../desk/pay";
import { SignBefore } from "../desk/sign-before";
import { ask, fresh, loose, match, useChange, wrong } from "./data";

type Offering = Schemas["Offering"];
type Detail = Schemas["OfferingDetail"];
type Enrolment = Schemas["Enrolment"];
type Sold = Schemas["SoldPlace"];

/** What a program costs, in a word or two. */
export const priceOf = (o: Offering) => (o.money !== "here" || !o.price ? "Paid outside Harbor" : o.price.amount_minor === 0 ? "Free" : money(o.price.amount_minor, o.price.currency));

/** What the next person pays. Whoever has a place already keeps the bill they have. */
export function PriceForm({ o, added, onClose }: { o: Offering; /** It was added just now, so nobody has said yet how it is paid. */ added?: boolean; onClose: () => void }) {
  const { clubs } = useClub(), club = clubs.find((c) => c.id === o.club_id), settings = useSettings(o.club_id);
  const [form, setForm] = useState({ money: added ? "here" : o.money, minor: o.price?.amount_minor ?? null, tax: o.price?.tax_category ?? "" });
  const here = form.money === "here", taxes = settings.data?.tax_categories ?? [];
  const save = useChange((_: void, key) => ask(api.PUT("/v1/programs/{id}/price", { params: { path: { id: o.id }, header: match(o.version) }, headers: key, body: here ? { money: "here", amount_minor: form.minor, tax_category: form.tax || null, ledger_code: o.price?.ledger_code } : { money: "outside" } })), () => { onClose(); return "Price saved."; });
  return (
    <Dialog title={`Price of ${o.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "amount_minor", "tax_category") && <Failed error={save.error} />}
        <Choose label="Payment" value={form.money} onChange={(e) => setForm({ ...form, money: e.target.value })}><option value="here">Harbor makes a bill</option><option value="outside">Paid outside Harbor</option></Choose>
        {here && club && <MoneyField label="Price" currency={club.currency} value={form.minor} onChange={(minor) => setForm({ ...form, minor })} error={wrong(save.error, "amount_minor")} hint="For the whole program. Enter 0 when it is free." />}
        {here && taxes.length > 1 && <Choose label="Tax" value={form.tax} error={wrong(save.error, "tax_category")} onChange={(e) => setForm({ ...form, tax: e.target.value })}><option value="">As usual</option>{taxes.map((t) => <option key={t.code} value={t.code}>{t.name}</option>)}</Choose>}
        {o.taken > 0 && <p>This is for people who enroll from now on. Bills that were made already do not change.</p>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={here && form.minor === null}>Save price</Button></footer>
      </form>
    </Dialog>
  );
}

/** The bill of a place, and what is still to be paid of it. */
export function Bill({ place }: { place?: Sold | null }): ReactNode {
  if (!place) return <span className="quiet">No bill</span>;
  if (place.how === "free") return <span className="quiet">Free</span>;
  if (!place.invoice_id) return <span className="quiet">Paid outside Harbor</span>;
  return <><Link className="link" to={`/invoices/${place.invoice_id}`}>{money(place.total_minor, place.currency)}</Link><small>{place.open_minor <= 0 ? "Paid" : <Problem>{place.open_minor < place.total_minor ? `${money(place.open_minor, place.currency)} not paid` : "Not paid"}</Problem>}</small></>;
}

/** What ending a place does to its bill. Whoever does not see bills is told as well. */
export function BillStays({ place, only }: { place?: Sold | null; /** The program has a price, but this role does not see its bills. */ only?: boolean }) {
  if (!place?.invoice_id) return only ? <p>If there is a bill, it stays as it is, and nothing more on it is charged automatically.</p> : null;
  return <p>The <Link className="link" to={`/invoices/${place.invoice_id}`}>bill for {money(place.total_minor, place.currency)}</Link> stays as it is, and nothing more on it is charged automatically. Open the bill to keep it or to take an amount off.</p>;
}

/** Takes the payment for the bill of a new place: with the rights of the billing, or with those of the desk. */
function PayNow({ place, club, onClose }: { place: Sold; club: Schemas["Club"]; onClose: () => void }) {
  const client = useQueryClient(), bills = useCan(club.id)("billing.write"), paid = () => { fresh(client); onClose(); };
  const account = useQuery({ queryKey: ["billing", "account", place.account_id], enabled: bills, queryFn: () => ask(api.GET("/v1/billing/accounts/{id}", { params: { path: { id: place.account_id! } } })) });
  const card = useQuery({ queryKey: ["person", "at-desk", place.payer_id, club.id], enabled: !bills, queryFn: () => ask(api.GET("/v1/desk/people/{id}", { params: { path: { id: place.payer_id! }, query: { club_id: club.id } } })) });
  const payer = card.data?.payers.find((p) => p.person_id === place.payer_id), error = account.error ?? card.error;
  const bill = { id: place.invoice_id!, number: place.invoice!, open_minor: place.open_minor };
  if (account.data) return <TakePayment account={account.data} invoice={bill} amount={place.open_minor} onClose={onClose} />;
  if (payer) return <DeskPayment club={club} atDesk={() => Promise.resolve(undefined)} payer={payer} bill={bill} onClose={paid} onPaid={paid} />;
  return (
    <Dialog title="Take payment" onClose={onClose}>
      {error ? <Failed error={error} again={() => { void account.refetch(); void card.refetch(); }} /> : card.data ? <p>The bill is made. Take the payment at the front desk.</p> : <Loading rows={3} />}
      <footer><Button data-first onClick={onClose}>Close</Button></footer>
    </Dialog>
  );
}

/** Gives somebody a place. In a program with a price it shows what it costs, who pays and what they agree to, and makes the bill. */
export function EnrolForm({ o, waiting, onClose }: { o: Detail; /** Somebody on the waitlist who gets a place now. */ waiting?: Enrolment; onClose: () => void }) {
  const client = useQueryClient(), { clubs } = useClub(), club = clubs.find((c) => c.id === o.club_id), can = useCan(o.club_id);
  const [who, setWho] = useState<Someone | null>(waiting ? { id: waiting.person_id, name: `${waiting.first_name} ${waiting.last_name}` } : null);
  const [parts, setParts] = useState<string[]>(waiting?.part_ids ?? []);
  const [reason, setReason] = useState("");
  const [wait, setWait] = useState(false);
  const pick = (ids: string[]) => { setParts(ids); save.reset(); };
  const [payer, setPayer] = useState<string>();
  const [agreed, setAgreed] = useState<string>();
  const [outside, setOutside] = useState(false);
  const [made, setMade] = useState<Enrolment>();
  const priced = o.money === "here" && Boolean(o.price);
  const quote = useQuery({
    queryKey: ["schedule", "price-for", o.id, o.version, who?.id, payer], enabled: priced && Boolean(who), staleTime: 0,
    queryFn: () => ask(api.GET("/v1/programs/{id}/quote", { params: { path: { id: o.id }, query: { person_id: who!.id, payer_id: payer } } })),
  });
  const q = quote.data;
  const save = useChange(({ body }: { pays: boolean; body: Schemas["NewEnrolment"] }, key) => ask(api.POST("/v1/programs/{id}/enrolments", { params: { path: { id: o.id } }, headers: key, body })), (e, { pays }) => {
    void client.invalidateQueries({ queryKey: ["billing"] });
    if (pays && e.place?.open_minor) setMade(e); else onClose();
    return e.state === "waiting" ? `${e.first_name} is on the waitlist.` : `${e.first_name} is enrolled.`;
  });
  if (made?.place && club) return <PayNow place={made.place} club={club} onClose={onClose} />;
  const choices = [...new Set(o.parts.map((p) => p.choice).filter((c): c is string => Boolean(c)))];
  const changed = save.error instanceof Failure && save.error.kind === "price_changed";
  // Whoever waits already is not put on the waitlist again.
  const full = !waiting && (o.taken >= o.capacity || o.parts.some((p) => parts.includes(p.id) && p.capacity != null && p.taken >= p.capacity) || (save.error instanceof Failure && save.error.kind === "full"));
  const refused = wrong(save.error, "person_id"), sells = priced && !(full && wait);
  const first = o.parts.filter((p) => parts.includes(p.id) && p.starts_on).map((p) => p.starts_on!).sort()[0] ?? o.season.starts_on;
  // What the payer agreed to is these words. Other words, such as a new amount, have to be agreed to again.
  const agrees = !q?.agreement || agreed === q.agreement;
  const ready = Boolean(who) && (!sells || (outside ? reason.trim() !== "" : Boolean(q) && !quote.isFetching && !q?.why_not && agrees));
  const send = (pays: boolean) => { if (!save.isPending && ready) save.mutate({ pays, body: { person_id: who!.id, part_ids: parts, or_wait: full && wait, reason: reason || null, ...(sells && (outside ? { outside } : { payer_id: q!.payer_id, seen: q!.seen, agreed: agrees })) } }); };
  const owes = sells && !outside && (q?.left_minor ?? 0) > 0, takes = owes && (can("billing.write") || can("desk.use"));
  return (
    <Dialog title={`Enroll in ${o.name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!owes) send(false); }} noValidate>
        {loose(save.error, "person_id", "part_ids", "reason", "agreed") && <Failed error={save.error} again={changed ? () => { save.reset(); void quote.refetch(); } : undefined} />}
        {waiting ? <p><strong>{who!.name}</strong> is on the waitlist.</p> : <PersonField label="Person" value={who} error={refused} onChange={(p) => { setWho(p); setPayer(undefined); setAgreed(undefined); save.reset(); }} />}
        {waiting && refused && <Problem>{refused}</Problem>}
        {refused && (save.error as Failure).kind === "sign_first" && <SignBefore person={who!.id} club={o.club_id} before={{ activity_id: o.activity_id, day: first }} />}
        {o.parts.some((p) => !p.choice) && <fieldset className="which"><legend>Which parts</legend>{o.parts.filter((p) => !p.choice).map((p) => <label className="tick" key={p.id}><input type="checkbox" checked={parts.includes(p.id)} onChange={(e) => pick(e.target.checked ? [...parts, p.id] : parts.filter((x) => x !== p.id))} />{p.name}{p.capacity != null && p.taken >= p.capacity && <span className="problem">Full</span>}</label>)}</fieldset>}
        {choices.map((c) => <Choose key={c} label={c} value={parts.find((x) => o.parts.some((p) => p.id === x && p.choice === c)) ?? ""} onChange={(e) => pick([...parts.filter((x) => !o.parts.some((p) => p.id === x && p.choice === c)), ...(e.target.value ? [e.target.value] : [])])}><option value="">Choose one</option>{o.parts.filter((p) => p.choice === c).map((p) => <option key={p.id} value={p.id}>{p.name}{p.capacity != null && p.taken >= p.capacity ? ", full" : ""}</option>)}</Choose>)}
        {wrong(save.error, "part_ids") && <p className="wrong">{wrong(save.error, "part_ids")}</p>}
        {sells && who && !full && (
          <>
            {!outside && (quote.error ? <Failed error={quote.error} again={() => quote.refetch()} /> : !q ? <Loading rows={3} /> : <Price q={q} payer={payer} onPayer={(id) => { setPayer(id); setAgreed(undefined); }} />)}
            {!outside && q?.agreement && !q.why_not && <><Tick label={q.agreement} checked={agrees} onChange={(e) => setAgreed(e.target.checked ? q.agreement! : undefined)} />{wrong(save.error, "agreed") && <p className="wrong">{wrong(save.error, "agreed")}</p>}</>}
            {can("billing.write") && <Tick label="Paid outside Harbor" checked={outside} onChange={(e) => { setOutside(e.target.checked); save.reset(); }} />}
          </>
        )}
        {(refused || reason || (sells && outside)) && <Field label={sells && outside ? "How it is paid" : "Let them in anyway because"} value={reason} error={wrong(save.error, "reason")} onChange={(e) => setReason(e.target.value)} />}
        {full && o.waitlist_size > 0 && !waiting && <Tick label="Add to the waitlist when it is full" checked={wait} onChange={(e) => setWait(e.target.checked)} />}
        <footer>
          <Button onClick={onClose}>Cancel</Button>
          {owes ? <><Button type={takes ? "button" : "submit"} kind={takes ? undefined : "main"} busy={save.isPending} disabled={!ready} onClick={() => send(false)}>Enroll, pay later</Button>{takes && <Button kind="blue" busy={save.isPending} disabled={!ready} onClick={() => send(true)}>Enroll and take payment</Button>}</>
            : <Button type="submit" kind="main" busy={save.isPending} disabled={!ready}>Enroll</Button>}
        </footer>
      </form>
    </Dialog>
  );
}

/** Who pays, and what the bill comes to. */
function Price({ q, payer, onPayer }: { q: Schemas["PlaceQuote"]; payer?: string; onPayer: (id: string) => void }) {
  if (q.total_minor === 0) return <p>Free.</p>;
  const c = q.currency;
  return (
    <>
      <Choose label="Who pays" value={payer ?? q.payer_id} onChange={(e) => onPayer(e.target.value)}>{q.payers.map((p) => <option key={p.person_id} value={p.person_id}>{p.name}</option>)}</Choose>
      {q.why_not ? <p className="problem">{q.why_not}</p> : (
        <Sum lines={[["Price", money(q.amount_minor, c)], ...(q.tax_minor > 0 ? [[q.tax_included ? "Tax in the price" : "Tax", money(q.tax_minor, c)] as [string, string]] : []), ...(q.credit_minor > 0 ? [["Account credit", money(-q.credit_minor, c)] as [string, string]] : [])]} total={[`To pay by ${date(q.due_on)}`, money(q.left_minor, c)]} />
      )}
    </>
  );
}
