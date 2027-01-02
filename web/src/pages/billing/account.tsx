import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, sure, type Schemas } from "../../api";
import { useClock, useZone } from "../../club";
import { date, dayIn, local, money } from "../../format";
import { useGoAfter } from "../../kept";
import { Area, Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Menu, MoneyField, Now, Page, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { PaymentPanel, TakePayment } from "./payment";
import { howMuch } from "./share";
import { Beside, type Besides, type Can, comesBeside, how, Sure, useAccounts, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Account = Schemas["BillingAccount"];
const kinds: Record<string, string> = {
  opening: "Brought over", invoice: "Invoice", payment: "Payment", refund: "Refund", credit_note: "Credit note", credit: "Credit given", credit_given: "Credit given", correction: "Correction", credit_used: "Credit used", overpaid: "Kept as credit", gift_card: "Gift card", write_off: "Written off", dispute: "Disputed payment",
};

/** The money of one person: what they owe at each club, how they pay, and everything that happened. */
export function MemberPayments({ person }: { person: string }) {
  const q = useAccounts(person);
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={6} />;
  if (!q.data.length) return <Empty title="Pays for nothing">Somebody else pays for this member, or there is no membership.</Empty>;
  return q.data.map((a) => <One key={a.id} account={a} many={q.data.length > 1} />);
}

/** What is still owed for: the charges that payments have not reached, the oldest last. */
function unpaid(a: Account) {
  let left = a.owes_minor;
  const out: Schemas["AccountEntry"][] = [];
  for (const e of a.entries) if (left > 0 && e.amount_minor > 0) { out.push(e); left -= e.amount_minor; }
  return out;
}

/** The button that takes what is owed. `instead` stands there for whoever may not take payments at that club. */
export function TakeOwed({ person, account, main, instead }: { person: string; account: string; main?: boolean; instead?: ReactNode }) {
  const [paying, setPaying] = useState(false);
  const q = useAccounts(person);
  const a = q.data?.find((x) => x.id === account), can = useCan(a?.club_id ?? "");
  if (q.error || (a && !can("billing.write"))) return instead;
  return <><Button kind={main ? "main" : "blue"} disabled={!a} onClick={() => setPaying(true)}>Take payment</Button>{paying && a && <TakePayment account={a} onClose={() => setPaying(false)} />}</>;
}

/** The box on a member's page: how much, what for and since when. The first of them is taken with the button at the top of the page. */
export function Owes({ person, account: b, many: several, label, first, children }: { person: string; account: Schemas["Account"]; many: boolean; label: string; first?: boolean; children?: ReactNode }) {
  const q = useAccounts(person);
  const a = q.data?.find((x) => x.id === b.id);
  const charges = a ? unpaid(a) : [], oldest = charges.at(-1);
  // The ledger has the day something was written down. Since when it is owed only the debt knows, and of an amount brought over from another system nobody does.
  const from = a?.debt?.opened_on, one = charges.length === 1;
  const what = oldest && [one ? named(oldest) : `${charges.length} charges, the first ${lower(named(oldest))}`, from ? `owed since ${date(from)}.` : `${oldest.kind === "opening" ? "on" : "of"} ${date(oldest.on)}.`].join(from ? ", " : " ");
  return (
      <Now label={label} problem title={`Owes ${money(b.owes_minor, b.currency)}${several ? ` at ${b.club}` : ""}`} action={!first && <TakeOwed person={person} account={b.id} />}>
        {q.isPending ? <p><span className="soon" aria-hidden="true" /></p> : (what || a?.debt) && <p>{[what, a?.debt && happening(a, a.debt)].filter(Boolean).join(" ")}</p>}
        {children}
      </Now>
  );
}

const lower = (text: string) => text[0]!.toLowerCase() + text.slice(1);
const named = (e: Schemas["AccountEntry"]) => `${kinds[e.kind] ?? e.memo ?? e.kind}${e.label ? ` ${e.kind === "payment" ? `by ${how[e.label]?.toLowerCase() ?? e.label}` : e.label}` : ""}`;
/** Why the last try failed. A way to pay that is gone is named, since the words of a bank do not say which account is closed. */
const wentWrong = (a: Account, d: NonNullable<Account["debt"]>) => {
  const bank = (a.methods.find((m) => m.is_default) ?? a.methods[0])?.kind === "bank";
  return d.cause === "closed" ? (bank ? "The bank account is closed." : "The card can no longer be used.") : d.last_text?.replace(/[^.!?]$/, "$&.");
};
/** Where the collecting of a debt stands. Empty when nothing was tried and nothing is planned. */
const happening = (a: Account, d: NonNullable<Account["debt"]>) => [d.in_flight ? "A payment is on its way." : wentWrong(a, d), !d.in_flight && d.ask_for_card && (a.methods.some((m) => m.kind === "bank") ? "Ask for another card or account." : "Ask for another card."), d.promised_on ? `Promised for ${date(d.promised_on)}.` : d.next_action === "retry" && d.next_on && `The next try is on ${date(d.next_on)}.`].filter(Boolean).join(" ");

function One({ account: a, many }: { account: Account; many: boolean }) {
  const [asking, setAsking] = useState<"pay" | "store" | "credit" | "card" | "agreed" | "link">(), [open, setOpen] = useState<string>(), [removing, setRemoving] = useState<Schemas["Method"]>(), [waiving, setWaiving] = useState<Schemas["BookingFee"]>();
  const c = a.currency, close = () => setAsking(undefined), can = useCan(a.club_id), writes = can("billing.write");
  const change = useDo((x: { id: string; action: string; instead?: string | null; everywhere?: boolean }, key) => ask(api.POST("/v1/billing/methods/{id}", { params: { path: { id: x.id } }, headers: key, body: { action: x.action, instead: x.instead, everywhere: x.everywhere } })), () => { setRemoving(undefined); toast("Saved."); });
  const goes = (e: Schemas["AccountEntry"]) => (e.source_id && ["invoice", "credit_note", "correction"].includes(e.kind) ? `/invoices/${e.source_id}` : undefined);
  const named = (e: Schemas["AccountEntry"]) => `${kinds[e.kind] ?? e.memo ?? e.kind}${e.label ? ` ${e.kind === "payment" ? `by ${how[e.label]?.toLowerCase() ?? e.label}` : e.label}` : ""}`;
  const actions = writes && <><Menu words="More" label="More about this balance" items={[...(a.owes_minor > 0 && a.provider ? [{ name: "Make a link to pay", do: () => setAsking("link") }] : []), { name: "Give credit", do: () => setAsking("credit") }, { name: "Use a gift card", do: () => setAsking("card") }]} /><Button kind={a.owes_minor > 0 ? "blue" : "plain"} onClick={() => setAsking("pay")}>Take payment</Button></>;
  return (
    <>
      <Now label="Balance" problem={a.owes_minor > 0} title={a.owes_minor > 0 ? `Owes ${money(a.owes_minor, c)}` : a.credit_minor > 0 ? `${money(a.credit_minor, c)} in credit` : "Nothing due"} action={actions}>
        {many && <p>{a.club}</p>}
        {a.debt && <p>{a.debt.in_flight ? "A payment is on its way." : wentWrong(a, a.debt) ?? `Since ${date(a.debt.opened_on!)}.`}{a.debt.promised_on ? ` Promised for ${date(a.debt.promised_on)}.` : a.debt.next_action === "retry" && a.debt.next_on ? ` The next try is on ${date(a.debt.next_on)}.` : ""}</p>}
        {a.debt?.to_say && !a.debt.in_flight && <p>What to tell them: {a.debt.to_say}</p>}
        {a.blocked_since && <p>Asked about this at the door since {date(a.blocked_since)}.</p>}
        <WhoCan to="take a payment, give credit or change a card" needs={["billing.write"]} club={a.club_id} />
      </Now>
      <Section title="Pays with" aside={writes && a.provider && <TextButton onClick={() => setAsking("store")}>Add a way to pay</TextButton>}>
        {a.way_to_pay === "none_chosen" && <p><Problem>No way to pay is chosen</Problem>, so bills are not charged.{writes && " Press Use first at one of these."}</p>}
        {a.collect === "invoice" && <p>Is sent an invoice{a.terms_days ? `, to pay within ${a.terms_days} days` : ""}.</p>}
        {!a.methods.length ? <p className="quiet">Nothing stored.</p> : <Facts rows={a.methods.map((m) => [m.is_default ? "Used first" : "Also stored", (
          <span className="method"><span>{m.label ?? how[m.kind]}{m.new_details ? <small><Problem>The bank has new details for it. Ask the payer to add it again</Problem></small> : m.finished && !m.expired && <small><Problem>{finishedWords[m.finished] ?? "Not charged any more"}</Problem></small>}{m.expires_on && <small>{m.expired ? <Problem>Expired {date(m.expires_on)}</Problem> : `Expires ${date(m.expires_on)}`}</small>}</span>
            {writes && <span className="links">{!m.is_default && !m.expired && !m.finished && <TextButton onClick={() => change.mutate({ id: m.id, action: "use" })}>Use first</TextButton>}<TextButton aria-label={`Remove ${m.label ?? how[m.kind]}`} onClick={() => setRemoving(m)}>Remove</TextButton></span>}</span>
        )])} />}
        {!removing && <Wrong error={change.error} />}
        {a.methods.length > 0 && <p className="part"><TextButton onClick={() => setAsking("agreed")}>What the payer agreed to</TextButton></p>}
      </Section>
      {a.splits.length > 0 && <Section title="Shared bills"><Facts rows={a.splits.map((s) => [s.plan, <>{howMuch(s, c)}, {s.account_id === a.id ? `of the membership of ${s.member ?? "somebody"}` : `paid by ${s.payer}`}{(s.note || s.ends_on) && <small>{[s.note, s.ends_on && `Until ${date(s.ends_on)}`].filter(Boolean).join(". ")}</small>}<small><Link className="link" to={`/billing/share/${s.membership_id}`}>Who pays how much</Link></small></>])} /></Section>}
      {a.booking_fees.length > 0 && (
        <Section title="Late cancels and no shows">
          {a.booking_fees.some((f) => f.reason === "not_billed") && <p className="quiet">Fees that are not billed yet come with the next bill.</p>}
          {!a.booking_fees.some((f) => settles(can, f.reason)) && <WhoCan to="let a fee go" needs={["bookings.write"]} club={a.club_id} />}
          <Facts rows={a.booking_fees.map((f) => [date(f.on), (
            <span key={f.booking_id} className="method"><span>{money(f.amount_minor, c)}<small>{f.what}, {f.missed ? "did not come" : "cancelled late"}{a.person_id !== f.person_id && `, ${f.person}`}</small>{f.waits ? <>{feeWords[f.reason]}<small>{local(f.waits)}</small></> : f.reason !== "not_billed" && <small><Problem>{feeWords[f.reason]}</Problem></small>}</span>
              {settles(can, f.reason) && !f.waits && <span className="links"><TextButton onClick={() => setWaiving(f)}>{f.reason === "give_back" ? "Give it back" : f.reason === "not_billed" ? "Let it go" : "Settle it"}</TextButton></span>}</span>
          )])} />
        </Section>
      )}
      <Section title="History">
        {!a.entries.length ? <p className="quiet">Nothing yet.</p> : (
          <div className="listed"><List label="History" first="What" rows={a.entries} id={(e) => `${e.kind}${e.source_id}${e.owes_after_minor}${e.amount_minor}`} name={(e) => { const to = goes(e); return to ? <Link to={to} className="opens">{named(e)}</Link> : e.kind === "payment" && e.source_id ? <button type="button" className="opens" onClick={() => setOpen(e.source_id!)}>{named(e)}</button> : named(e); }} sub={(e) => date(e.on)} columns={[
            { name: "Amount", right: true, phone: true, cell: (e) => <>{e.amount_minor ? money(e.amount_minor, c) : null}{e.credit_minor ? <small>{money(e.credit_minor, c)} credit</small> : null}</> },
            { name: "Owes after", right: true, cell: (e) => money(e.owes_after_minor, c) },
          ]} /></div>
        )}
      </Section>
      {asking === "pay" && <TakePayment account={a} onClose={close} />}
      {asking === "store" && <Store account={a} onClose={close} />}
      {asking === "link" && <PayLink account={a} onClose={close} />}
      {asking === "agreed" && <Agreed account={a} onClose={close} />}
      {asking === "credit" && <Credit account={a} onClose={close} />}
      {asking === "card" && <GiftCard account={a} onClose={close} />}
      {removing && <Remove key={removing.id} method={removing} others={a.methods.filter((m) => m.id !== removing.id && !m.expired)} busy={change.isPending} error={change.error} onYes={(instead, everywhere) => change.mutate({ id: removing.id, action: "remove", instead, everywhere })} onClose={() => setRemoving(undefined)} />}
      {waiving && <SettleFee fee={waiving} club={a.club_id} currency={c} onClose={() => setWaiving(undefined)} />}
      {open && <PaymentPanel key={open} id={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** Why a way to pay is not charged any more. */
const finishedWords: Record<string, string> = {
  closed: "Closed at the bank. Ask for another one", wrong_details: "The number is not right. Ask for another one", expired: "Expired. Ask for the new one",
  no_permission: "The payer took the permission back. They have to agree again", disputed: "The payer disputes a payment", too_often: "Tried too often. Ask for another one",
};

/** Why a fee is listed. */
export const feeWords: Record<string, string> = {
  not_billed: "Not billed", before_harbor: "From before Harbor charged here", went_back: "The payer went back to the other system before it was billed",
  theirs: "Another system charges this payer", credit_waits: "An import could not bring a credit of this payer", give_back: "Not owed any more, still on the bill",
};

/** Whether somebody may do anything about a fee, which depends on whether it was billed. */
export const settles = (can: Can, reason?: string) => (reason === "not_billed" ? can("bookings.write") : reason === "give_back" ? can("bookings.write") && can("billing.write") : can("billing.write") || can("bookings.write"));

/** What somebody does about a fee: bill it, let it go, or give it back. */
export function SettleFee({ fee: f, club, currency, onClose }: { fee: Schemas["BookingFee"]; club: string; currency: string; onClose: () => void }) {
  const can = useCan(club);
  const [letGo, setLetGo] = useState(false), [sure, setSure] = useState(false);
  const bill = useDo((_: void, key) => ask(api.POST("/v1/bookings/{id}/bill-fee", { params: { path: { id: f.booking_id } }, headers: key, body: { not_charged_elsewhere: sure } })), () => { toast("Billed."); onClose(); });
  if (!settles(can, f.reason)) return <Dialog title={`A fee of ${money(f.amount_minor, currency)}`} onClose={onClose}><WhoCan to="give it back" needs={["bookings.write", "billing.write"]} club={club} /><footer><Button onClick={onClose}>Close</Button></footer></Dialog>;
  if (letGo || f.reason === "not_billed" || f.reason === "give_back" || !can("billing.write")) return <WaiveFee fee={f} currency={currency} onClose={onClose} />;
  return (
    <Dialog title={`A fee of ${money(f.amount_minor, currency)}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!bill.isPending) bill.mutate(); }}>
        <p>{f.person}, {f.what} on {date(f.on)}. {feeWords[f.reason]}, so Harbor does not bill it by itself.</p>
        <Tick label="The other system has not charged it and will not" checked={sure} onChange={(e) => setSure(e.target.checked)} />
        <Wrong error={bill.error} />
        <footer>{can("bookings.write") ? <Button onClick={() => setLetGo(true)}>Let it go</Button> : <Button onClick={onClose}>Cancel</Button>}<Button type="submit" kind="main" busy={bill.isPending} disabled={!sure}>Bill it</Button></footer>
      </form>
    </Dialog>
  );
}

/** Lets a fee go. One that was billed is taken off that bill. */
function WaiveFee({ fee: f, currency, onClose }: { fee: Schemas["BookingFee"]; currency: string; onClose: () => void }) {
  const [reason, setReason] = useState(""), billed = f.reason === "give_back";
  const waive = useDo((_: void, key) => sure(() => api.POST("/v1/bookings/{id}/waive-fee", { params: { path: { id: f.booking_id } }, headers: key, body: { reason } })), () => { toast(billed ? "Given back." : "The fee is let go."); onClose(); });
  if (f.waits) return <Dialog title={`${money(f.amount_minor, currency)} cannot be given back yet`} onClose={onClose}><p>{f.person}, {f.what} on {date(f.on)}.</p><p>{local(f.waits)}</p><p>The fee stays in this list until somebody gives it back.</p><footer><Button onClick={onClose}>Close</Button></footer></Dialog>;
  return (
    <Dialog title={billed ? `Give back ${money(f.amount_minor, currency)}?` : `Let the fee of ${money(f.amount_minor, currency)} go?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!waive.isPending) waive.mutate(); }}>
        <p>{f.person}, {f.what} on {date(f.on)}. {billed ? "It is taken off the bill with a credit note. What was paid is kept as credit." : "It will not be billed."}</p>
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(waive.error, "reason")} />
        <Wrong error={waive.error} fields={["reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={waive.isPending} disabled={!reason.trim()}>{billed ? "Give it back" : "Let it go"}</Button></footer>
      </form>
    </Dialog>
  );
}

function Remove({ method: m, others, busy, error, onYes, onClose }: { method: Schemas["Method"]; others: Schemas["Method"][]; busy: boolean; error: unknown; onYes: (instead: string | null, everywhere: boolean) => void; onClose: () => void }) {
  const [instead, setInstead] = useState(others[0]?.id ?? ""), [everywhere, setEverywhere] = useState(false);
  const choose = m.is_default && others.length > 0;
  return (
    <Sure title={`Remove ${m.label ?? how[m.kind]}?`} button="Remove" busy={busy} error={error} onYes={() => onYes(choose && instead ? instead : null, everywhere)} onClose={onClose}>
      {choose && <Choose label="Use from now on" value={instead} onChange={(e) => setInstead(e.target.value)}>{others.map((o) => <option key={o.id} value={o.id}>{o.label ?? how[o.kind]}</option>)}<option value="">None</option></Choose>}
      <p>{!m.is_default ? "It is not charged any more." : choose && instead ? "The next bill is charged to it." : "The next bill cannot be charged until a way to pay is chosen."}</p>
      {m.also_elsewhere && <><p>It is also stored at another club, and stays in use there.</p><Tick label="Remove it at the other clubs too, where I may change it" checked={everywhere} onChange={(e) => setEverywhere(e.target.checked)} /></>}
    </Sure>
  );
}

/** A link with which the payer pays what is due by themselves. */
function PayLink({ account: a, onClose }: { account: Account; onClose: () => void }) {
  const [kind, setKind] = useState("card"), zone = useZone(a.club_id);
  const make = useDo((_: void, key) => ask(api.POST("/v1/billing/accounts/{id}/pay-link", { params: { path: { id: a.id } }, headers: key, body: { kind } })));
  const l = make.data;
  const copy = () => navigator.clipboard.writeText(l!.url).then(() => toast("Copied."), () => toast("Copy it by hand."));
  return (
    <Dialog title="Make a link to pay" onClose={onClose}>
      {!l ? (
        <form noValidate onSubmit={(e) => { e.preventDefault(); if (!make.isPending) make.mutate(); }}>
          <p>They pay what is due on the day they open it, on the page of the payment provider. While that page is open, nothing else is charged. A link made before stops working.</p>
          <Choose label="Pay with" value={kind} onChange={(e) => setKind(e.target.value)}><option value="card">A card</option><option value="bank">A bank account</option></Choose>
          <Wrong error={make.error} />
          <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={make.isPending}>Make the link</Button></footer>
        </form>
      ) : (
        <>
          <p>{money(l.amount_minor, l.currency)} is due now. The link is shown this once and works {zone ? `until ${date(dayIn(l.expires_at, zone))}` : "for 30 days"}.</p>
          <p className="links-made"><code>{l.url}</code></p>
          <footer><Button onClick={onClose}>Close</Button><Button kind="main" onClick={copy}>Copy the link</Button></footer>
        </>
      )}
    </Dialog>
  );
}

/** The card is typed into the provider's own page, so its number never comes to Harbor. */
function Store({ account: a, onClose }: { account: Account; onClose: () => void }) {
  const [kind, setKind] = useState("card"), [agreed, setAgreed] = useState(false), [id, setId] = useState<string>();
  const words = useQuery({ queryKey: ["billing", "agreements", a.id], queryFn: () => ask(api.GET("/v1/billing/accounts/{id}/agreements", { params: { path: { id: a.id } } })) });
  const text = kind === "bank" ? words.data?.bank : words.data?.card;
  const start = useDo((_: void, key) => ask(api.POST("/v1/billing/accounts/{id}/methods", { params: { path: { id: a.id } }, headers: key, body: { kind, agreed: text!.version } })), (s) => setId(s.id));
  const q = useQuery({ queryKey: ["billing", "setup", id], enabled: Boolean(id), queryFn: () => ask(api.GET("/v1/billing/setups/{id}", { params: { path: { id: id! } } })), refetchInterval: (it) => (["failed", "done"].includes(it.state.data?.state ?? "") ? false : 1500) });
  const s = q.data;
  return (
    <Dialog title="Add a way to pay" onClose={onClose}>
      {!id ? (
        <form noValidate onSubmit={(e) => { e.preventDefault(); if (!start.isPending && text && agreed) start.mutate(); }}>
          <Choose label="What" value={kind} onChange={(e) => { setKind(e.target.value); setAgreed(false); }}><option value="card">A card</option><option value="bank">A bank account</option></Choose>
          <p className="quiet">The number is typed into the page of the payment provider. Harbor never sees it.</p>
          {a.methods.some((m) => m.also_elsewhere) && <p>The new one is used at {a.club}. Other clubs go on with what is stored there.</p>}
          {words.error ? <Wrong error={words.error} /> : <p>{text?.text}</p>}
          <Tick label="The payer has read this and agrees" checked={agreed} onChange={(e) => setAgreed(e.target.checked)} />
          <Wrong error={start.error} />
          <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={start.isPending} disabled={!agreed || !text}>Go on</Button></footer>
        </form>
      ) : (
        <>
          <p role="status">{q.error ? "Something went wrong. Try again." : s?.state === "done" ? "Stored, and used from now on." : s?.state === "failed" ? s.failure ?? "The provider could not open its page." : s?.url ? "The page is ready." : "Asking the provider for its page..."}</p>
          <footer className="part"><Button onClick={onClose}>Close</Button>{s?.state === "ready" && s.url && <a className="button main" href={s.url} target="_blank" rel="noreferrer">Open the page</a>}</footer>
        </>
      )}
    </Dialog>
  );
}

/** The proof a bank asks for when somebody says that they never agreed. */
function Agreed({ account: a, onClose }: { account: Account; onClose: () => void }) {
  const at = useClock();
  const q = useQuery({ queryKey: ["billing", "agreements", a.id], queryFn: () => ask(api.GET("/v1/billing/accounts/{id}/agreements", { params: { path: { id: a.id } } })) });
  const from: Record<string, string> = { link: "On the page of a link", desk: "At the desk", brought: "In the system from before" };
  return (
    <Dialog title="What the payer agreed to" onClose={onClose} wide>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : !q.data.agreements.length ? <p>Nothing is on record. Ask the payer to add their way to pay again, and it is kept.</p> : q.data.agreements.map((g, n) => (
        <Section key={n} title={g.label ?? how[g.kind] ?? g.kind}>
          <Facts rows={[["When", g.agreed_at ? at.moment(g.agreed_at, a.club_id) : date(g.agreed_on)], ["Where", from[g.how] ?? g.how], ["Recorded by", g.how === "desk" ? g.recorded_by : null], ["Address", g.came_from], ["Browser", g.browser]]} />
          <p>{g.words ?? "The words are with the system from before."}</p>
        </Section>
      ))}
      <footer><Button onClick={onClose}>Close</Button><Button onClick={() => window.print()} disabled={!q.data?.agreements.length}>Print</Button></footer>
    </Dialog>
  );
}

/** `for` is the membership it is about, where that is known already. */
export function Credit({ account: a, for: known, onClose }: { account: Account; for?: string; onClose: () => void }) {
  const [minor, setMinor] = useState<number | null>(null), [reason, setReason] = useState(""), [about, setAbout] = useState(known ?? "");
  const held = useQuery({ queryKey: ["memberships", a.person_id], enabled: Boolean(a.person_id), queryFn: () => ask(api.GET("/v1/people/{id}/memberships", { params: { path: { id: a.person_id! } } })) });
  const part = (s: Schemas["SplitRow"]) => ({ id: s.membership_id, name: s.member ? `${s.plan} for ${s.member}` : s.plan, ended: "" });
  const all = [
    ...(held.data?.filter((m) => m.club_id === a.club_id).map((m) => ({ id: m.id, name: m.plan, ended: "" })) ?? []),
    ...a.splits.filter((s) => s.account_id === a.id).map(part),
    ...a.ended_splits.map((s) => ({ ...part(s), ended: `, ended ${date(s.ends_on!)}` })),
  ];
  const theirs = all.filter((m, n) => all.findIndex((x) => x.id === m.id) === n);
  const give = useDo((_: void, key) => sure(() => api.POST("/v1/billing/accounts/{id}/credit", { params: { path: { id: a.id } }, headers: key, body: { amount_minor: minor ?? 0, reason, membership_id: theirs.some((m) => m.id === about) ? about : null, something_else: about === "else" } })), () => { toast("Credit given."); onClose(); });
  return (
    <Dialog title="Give credit" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!give.isPending && minor) give.mutate(); }}>
        <MoneyField label="Amount" currency={a.currency} value={minor} onChange={setMinor} error={wrong(give.error, "amount_minor")} hint={a.owes_minor > 0 ? `Goes first to the ${money(a.owes_minor, a.currency)} that is owed.` : "Taken off the next bill."} />
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(give.error, "reason")} />
        <Choose label="What it is for" value={about} onChange={(e) => setAbout(e.target.value)} error={wrong(give.error, "membership_id")}>
          <option value="">Choose</option>{theirs.map((m) => <option key={m.id} value={m.id}>{m.name}{m.ended}</option>)}<option value="else">Something else</option>
        </Choose>
        {about && about !== "else" && <p className="quiet">When Harbor corrects days of it that were billed, this is taken into account, so nobody gets the money twice.</p>}
        <Wrong error={give.error} fields={["amount_minor", "reason", "membership_id"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={give.isPending} disabled={!minor || !about}>Give {minor ? money(minor, a.currency) : "credit"}</Button></footer>
      </form>
    </Dialog>
  );
}

function GiftCard({ account: a, onClose }: { account: Account; onClose: () => void }) {
  const owed = a.still_owed_minor;
  const [code, setCode] = useState(""), [chosen, setChosen] = useState(owed > 0 ? "owed" : "");
  const [besides, setBesides] = useState<Besides>();
  const whole = chosen === "whole", sum = (minor: number) => money(minor, a.currency);
  const use = useDo((more: Besides, key) => sure(() => api.POST("/v1/billing/accounts/{id}/gift-card", { params: { path: { id: a.id } }, headers: key, body: { code, amount_minor: null, more_than_owed: whole, ...more } })), (done) => { toast(`${sum(done.used_minor)} used. ${done.left_minor > 0 ? `${sum(done.left_minor)} is still` : "Nothing is left"} on the card.`); onClose(); });
  if (comesBeside(use.error) || besides) return <Beside error={use.error} busy={use.isPending} button="Use it all the same" onClose={onClose} onGo={(what) => { setBesides(what); use.mutate(what); }} />;
  const ready = Boolean(code.trim()) && (whole || (chosen === "owed" && owed > 0));
  return (
    <Dialog title="Use a gift card" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!use.isPending && ready) use.mutate({}); }}>
        <Field label="Code on the card" value={code} onChange={(e) => setCode(e.target.value)} autoComplete="off" spellCheck={false} error={wrong(use.error, "code")} />
        <fieldset className="choices">
          <legend>How much to use</legend>
          {owed > 0 && <label className="tick"><input type="radio" name="much" checked={chosen === "owed"} onChange={() => setChosen("owed")} /><span>What is owed now, {sum(owed)}<small>The rest stays on the card.</small></span></label>}
          <label className="tick"><input type="radio" name="much" checked={whole} onChange={() => setChosen("whole")} /><span>The whole card<small>{owed > 0 ? "What is more than they owe becomes credit." : "Nothing is owed now, so all of it becomes credit."}</small></span></label>
        </fieldset>
        <Wrong error={use.error} fields={["code"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={use.isPending} disabled={!ready}>Use it</Button></footer>
      </form>
    </Dialog>
  );
}

const useSetup = (id: string) => useQuery({ queryKey: ["billing", "setup", id], queryFn: () => ask(api.GET("/v1/billing/setups/{id}", { params: { path: { id } } })), refetchInterval: (it) => (["done", "failed"].includes(it.state.data?.state ?? "") || it.state.error ? false : 1500) });

/** Where the provider sends somebody back to. */
export function Stored() {
  const { id = "" } = useParams();
  const q = useSetup(id), s = q.data;
  const title = s?.state === "done" ? "Stored" : s?.state === "failed" ? "Not stored" : "Waiting for the provider";
  if (q.error) return <Page title="Way to pay"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  return <Page title={title} about={s?.state === "done" ? "This way to pay is used from now on. You can close this page." : s?.state === "failed" ? s.failure ?? "Nothing was stored." : "This takes a moment."}><LinkButton to="/members">Go to members</LinkButton></Page>;
}

/** The page of the pretend provider. It asks how the card should behave, never for a number. */
export function PretendPage() {
  const { id = "" } = useParams();
  const go = useGoAfter(), q = useSetup(id);
  const store = useDo((behaves: string, key) => ask(api.POST("/v1/billing/setups/{id}/pretend", { params: { path: { id } }, headers: key, body: { behaves } })), () => go(`/billing/stored/${id}`, "The card is stored."));
  if (q.error) return <Page title="Pretend provider"><Failed error={q.error instanceof Failure ? q.error : new Error()} /></Page>;
  const cards: [string, string, ReactNode][] = [["good", "A good card", "Every charge is paid"], ["declined", "A card without money", "Every charge is refused, and may work later"], ["stolen", "A stolen card", "Refused, and never tried again"], ["timeout", "A slow bank", "It is charged, and the answer gets lost"]];
  return (
    <Page title="Pretend provider" about="Choose how the card behaves. No real card is stored and no money moves.">
      <Wrong error={store.error} />
      <List label="Cards" rows={cards} id={(r) => r[0]} name={(r) => r[1]} open={(r) => { if (!store.isPending) store.mutate(r[0]); }} columns={[{ name: "What happens", phone: true, cell: (r) => r[2] }]} />
    </Page>
  );
}

/** The pretend provider's page for paying. */
export function PretendToPay() {
  const { id = "" } = useParams();
  const pay = useDo((paid: boolean, key) => ask(api.POST("/v1/payments/{id}/pretend", { params: { path: { id } }, headers: key, body: { paid } })));
  const answers: [boolean, string, string][] = [[true, "Pay", "The bank says yes"], [false, "Try a card without money", "The bank says no, and another card can be tried"]];
  return (
    <Page title="Pretend provider" about="Choose how it goes. No money moves.">
      <Wrong error={pay.error} />
      {pay.data?.state === "paid" ? <p role="status">Paid. <Link to="/pay">Back to the link</Link></p> : <List label="Answers" rows={answers} id={(r) => r[1]} name={(r) => r[1]} open={(r) => { if (!pay.isPending) pay.mutate(r[0]); }} columns={[{ name: "What happens", phone: true, cell: (r) => r[2] }]} />}
      {pay.data && pay.data.state !== "paid" && <p role="status">The bank said no. Choose again.</p>}
    </Page>
  );
}
