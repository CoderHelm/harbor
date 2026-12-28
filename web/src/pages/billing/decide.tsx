import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, once, sure, type Schemas } from "../../api";
import { count, date, dayOf, many, moment, money } from "../../format";
import { Area, Button, Choose, DateField, Dialog, Facts, Failed, List, Loading, Problem, Section, Tick, toast } from "../../ui";
import { PaymentPanel } from "./payment";
import { useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type PaymentFailure = Schemas["Failure"];
type PaidThere = Schemas["PaidThere"];
type Fits = Schemas["Fits"];
type GoneCards = Schemas["GoneCards"];
type Unseen = Schemas["Unseen"];

export const causeWord: Record<string, string> = {
  provider: "A problem at the provider", bank_away: "The bank could not be reached", no_money: "Not enough money", bank_said_no: "The bank said no", too_often: "Tried too often",
  needs_payer: "The bank wants the payer there", unknown: "A reason Harbor does not know", suspected_fraud: "Suspected fraud", expired: "Expired", wrong_details: "The number is not right",
  closed: "Closed, lost or stolen", disputed: "Disputed", no_permission: "The payer did not agree",
};
const kindWord: Record<string, string> = { refused: "The provider did not try it", declined: "Refused", returned: "The bank took it back", inquiry: "The bank asks about it", fraud_report: "Reported as fraud", incoming: "About to be taken back", dispute: "Disputed", news: "The provider said something Harbor could not act on" };
/** What happened. A payment that was not collected is told like a dispute, and nobody disputes it. */
const happened = (f: PaymentFailure) => f.code === "let_go" ? "Somebody let go of it" : f.missing_since ? "The money never reached the provider" : f.collects_until ? "The provider could not collect it" : kindWord[f.kind] ?? f.kind;
const kindOff = (f: PaymentFailure) => f.kind === "refused" && f.code === "kind_off";
const cause = (f: PaymentFailure) => kindOff(f) ? "The club's account at the provider does not take this kind of card or bank account. Ask for another one, or switch it on there." : f.code === "let_go" ? "Nobody found it at the provider" : f.kind === "news" ? "Look at it at the provider" : f.said ? `The provider said: ${f.said}` : causeWord[f.cause] ?? f.cause;
const paidWith: Record<string, string> = { card: "another card", bank: "another bank account", cash: "cash", check: "a check", wire: "a bank transfer" };
/** How the bill of a refused charge was settled another way. */
const settledBy = (f: PaymentFailure) => f.covered && (f.paid_at ? `Paid on ${date(dayOf(f.paid_at))}, ${money(f.paid_minor ?? 0, f.currency)} with ${paidWith[f.paid_how ?? ""] ?? "another payment"}` : "Nothing is owed for it any more");
const noDay = "Last day not reported by the provider";
const due = (f: PaymentFailure) => Boolean(f.collects_until) && new Date(f.collects_until!) <= new Date();
const unplaced: Record<string, string> = { not_ours: "Nobody here made it", several: "Fits more than one payer", other_club: "Belongs to another club", unknown: "Harbor does not know what this means", waiting: "Harbor never heard of this payment" };

/** Payments where Harbor does nothing more by itself, the soonest deadline first. */
export function ToDecide({ club }: { club?: string }) {
  const [open, setOpen] = useState<string>();
  const q = useQuery({ queryKey: ["billing", "failures", club], queryFn: () => ask(api.GET("/v1/billing/failures", { params: { query: { club_id: club || undefined, held: true, gone_cards: false } } })) });
  const gone = useQuery({ queryKey: ["billing", "gone-cards", club], queryFn: () => ask(api.GET("/v1/billing/gone-cards", { params: { query: { club_id: club || undefined } } })) });
  const strange = useQuery({ queryKey: ["billing", "notices", club], queryFn: () => ask(api.GET("/v1/billing/notices", { params: { query: { club_id: club || undefined } } })) });
  const there = useQuery({ queryKey: ["billing", "paid-there", club], queryFn: () => ask(api.GET("/v1/billing/paid-there", { params: { query: { club_id: club || undefined } } })) });
  const unseen = useQuery({ queryKey: ["billing", "unseen", club], queryFn: () => ask(api.GET("/v1/billing/unseen", { params: { query: { club_id: club || undefined } } })) });
  const [cards, setCards] = useState<GoneCards>(), [about, setAbout] = useState<PaidThere>(), [settling, setSettling] = useState<Unseen>();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data || (!gone.data && !gone.error)) return <Loading rows={8} />;
  return (
    <>
      {gone.error ? <Failed error={gone.error} again={() => gone.refetch()} /> : gone.data && gone.data.length > 0 && (
        <Section title="Cards the provider does not know any more">
          <List label="Cards the provider does not know any more" first="Club" rows={gone.data} id={(c) => c.club_id} name={(c) => c.club} open={setCards} current={cards?.club_id} columns={[
            { name: "Cards", right: true, phone: true, cell: (c) => count(c.cards) },
            { name: "Since", right: true, cell: (c) => date(dayOf(c.since)) },
            { name: "Not paid", right: true, cell: (c) => c.sums.map((s) => money(s.amount_minor, s.currency)).join(" and ") },
          ]} />
        </Section>
      )}
      {!q.data.length && gone.data?.length ? null : !q.data.length ? <p className="quiet">No payment waits for a decision.</p> : (
        <List label="Payments to decide on" first="Payer" rows={q.data} id={(f) => f.payment_id} name={(f) => f.payer ?? "Unknown"} sub={(f) => f.method} open={(f) => setOpen(f.payment_id)} current={open} columns={[
          { name: "What happened", cell: (f) => <>{happened(f)}<small>{settledBy(f) ? <>{settledBy(f)}. </> : null}{f.missing_since ? <Problem>It can still arrive</Problem> : due(f) ? <Problem>The time is over, ask the provider</Problem> : f.collects_until ? `It still can until ${date(dayOf(f.collects_until))}` : f.cause === "disputed" && f.kind === "dispute" ? null : cause(f)}</small></> },
          { name: "Answer by", cell: (f) => f.answer_by ? <Problem>{date(dayOf(f.answer_by))}</Problem> : f.to_answer && <Problem>{noDay}</Problem> },
          { name: "Since", right: true, cell: (f) => <>{date(dayOf(f.happened_at))}{f.waits_long && <small><Problem>Over a week</Problem></small>}</> },
          { name: "Amount", right: true, phone: true, cell: (f) => money(f.amount_minor, f.currency) },
        ]} />
      )}
      {unseen.error ? <Failed error={unseen.error} again={() => unseen.refetch()} /> : unseen.data && unseen.data.length > 0 && (
        <Section title="Harbor may not see what the old system charges">
          <List label="Harbor may not see what the old system charges" first="Club" rows={unseen.data} id={(u) => u.id} name={(u) => u.club} sub={(u) => [u.covers === "people" ? u.group ?? "The next people who move first" : "The whole club", u.size != null && (u.covers === "people" ? many(u.size, "person", "people") : many(u.size, "payer"))].filter(Boolean).join(", ")} open={setSettling} current={settling?.id} columns={[
            { name: "What to do", phone: true, wraps: true, cell: (u) => <Problem>{u.said}</Problem> },
            { name: "Taken on by", cell: (u) => <>{u.accepted_by}<small>{moment(u.created_at)}</small></> },
          ]} />
        </Section>
      )}
      {there.error ? <Failed error={there.error} again={() => there.refetch()} /> : there.data && there.data.length > 0 && (
        <Section title="Charged by the old system too">
          <p className="quiet">The old system charged these people although Harbor charges them now. Harbor charges them nothing by itself until you say what it was for, or it is given back.</p>
          <List label="Charged by the old system too" first="Payer" rows={there.data} id={(p) => p.id} name={(p) => p.payer || [...new Set(p.fits.map((f) => f.payer))].filter(Boolean).join(" or ") || "A company"} sub={(p) => p.fits.length ? `May be for ${[...p.fits.map((f) => f.club), ...(p.fits_elsewhere ? ["another club"] : [])].join(" or ")}` : p.payment_ref} open={setAbout} current={about?.id} columns={[
            { name: "Harbor", cell: (p) => p.harbor_payment_id ? <Problem>Charged {money(p.harbor_amount_minor ?? 0, p.currency)}</Problem> : p.fits.some((f) => f.harbor_payment_id) ? <Problem>Charged at one of them</Problem> : "Waits" },
            { name: "Taken", right: true, cell: (p) => date(dayOf(p.taken_at)) },
            { name: "Amount", right: true, phone: true, cell: (p) => money(p.amount_minor, p.currency) },
          ]} />
        </Section>
      )}
      {strange.error ? <Failed error={strange.error} again={() => strange.refetch()} /> : strange.data && strange.data.length > 0 && (
        <Section title="News from the provider that fits nobody">
          <p className="quiet">Harbor changed nothing because of these. Look the reference up at your payment provider.</p>
          <List label="News that fits nobody" first="Reference" rows={strange.data} id={(n) => `${n.provider_account_id}${n.notice_id}`} name={(n) => n.provider_ref ?? n.payer_ref ?? n.kind} sub={(n) => unplaced[n.why] ?? n.why} columns={[
            { name: "What", cell: (n) => n.kind }, { name: "Came", right: true, phone: true, cell: (n) => date(dayOf(n.received_at)) },
          ]} />
        </Section>
      )}
      {cards && <AskAll key={cards.club_id} cards={cards} onClose={() => setCards(undefined)} />}
      {settling && <Settled key={settling.id} unseen={settling} onClose={() => setSettling(undefined)} />}
      {about && <Whose key={about.id} paid={about} onClose={() => setAbout(undefined)} />}
      {open && <PaymentPanel key={open} id={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** The cards of one club that are gone, and one decision for all of them. */
function AskAll({ cards: c, onClose }: { cards: GoneCards; onClose: () => void }) {
  const [reason, setReason] = useState(""), [done, setDone] = useState(0), [open, setOpen] = useState<string>(), decides = useCan(c.club_id)("billing.refund");
  const q = useQuery({ queryKey: ["billing", "failures", "gone", c.club_id], queryFn: () => ask(api.GET("/v1/billing/failures", { params: { query: { club_id: c.club_id, gone_cards: true } } })) });
  const does = useDo(async (_: void, key) => {
    // Pressed again after a lost connection, the first step only repeats its answer.
    const step = (headers: typeof key) => sure(() => api.POST("/v1/clubs/{id}/billing/gone-cards", { params: { path: { id: c.club_id } }, headers, body: { reason, until: c.until } }));
    let it = await step(key), asked = it.asked;
    for (setDone(asked); it.left && it.asked; setDone(asked)) asked += (it = await step(once())).asked;
    return { asked, left: it.left };
  }, ({ asked, left }) => { toast(`${many(asked, "payer")} will be asked for another card.${left ? ` ${count(left)} could not be, and still wait.` : ""}`); onClose(); });
  if (open) return <PaymentPanel id={open} onClose={() => setOpen(undefined)} />;
  return (
    <Dialog title={`${many(c.cards, "card")} at ${c.club}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending && reason.trim()) does.mutate(); }}>
        <p>The provider said that it does not know these cards. Look there first: when the club's account or its key was changed, the cards can still be good.</p>
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : <List label="Whose cards" first="Payer" rows={q.data} id={(f) => f.payment_id} name={(f) => f.payer ?? "Unknown"} sub={(f) => f.method} open={(f) => setOpen(f.payment_id)} columns={[{ name: "Amount", right: true, phone: true, cell: (f) => money(f.amount_minor, f.currency) }]} />}
        {q.data && q.data.length < c.cards && <p className="quiet">{count(q.data.length)} of {count(c.cards)} are shown.</p>}
        {decides ? <>
          <p>If you ask for other cards, these bills count as debts from today, and the steps for debts begin. The cards that are gone are not used again.</p>
          <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
          {does.isPending && done > 0 && <p className="quiet" role="status">{count(done)} of {count(c.cards)} asked.</p>}
          <Wrong error={does.error} fields={["reason"]} />
        </> : <WhoCan to="ask for other cards" needs={["billing.refund"]} club={c.club_id} />}
        <footer><Button onClick={onClose}>{decides ? "Cancel" : "Close"}</Button>{decides && <Button type="submit" kind="main" busy={does.isPending} disabled={!reason.trim()}>Ask them all for another card</Button>}</footer>
      </form>
    </Dialog>
  );
}

/** The old system is off for good, so nobody has to compare any more. */
function Settled({ unseen: u, onClose }: { unseen: Unseen; onClose: () => void }) {
  const [reason, setReason] = useState(""), decides = useCan(u.club_id)("billing.refund");
  const does = useDo((_: void, key) => sure(() => api.POST("/v1/switch-exceptions/{id}/settle", { params: { path: { id: u.id } }, headers: key, body: { reason } })), () => { toast("Settled."); onClose(); });
  return (
    <Dialog title={`Is this settled at ${u.club}?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending && reason.trim()) does.mutate(); }}>
        <p>{u.said}</p>
        <Facts rows={[["Taken on by", `${u.accepted_by ?? "Unknown"}, ${moment(u.created_at)}`], ["Reason then", u.note]]} />
        {decides ? <>
          <Area label="How you know that the old system charges nobody any more" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
          <Wrong error={does.error} fields={["reason"]} />
        </> : <WhoCan to="settle this" needs={["billing.refund"]} club={u.club_id} />}
        <footer><Button onClick={onClose}>{decides ? "Cancel" : "Close"}</Button>{decides && <Button type="submit" kind="main" busy={does.isPending} disabled={!reason.trim()}>Settled</Button>}</footer>
      </form>
    </Dialog>
  );
}

/** One that fits several payers belongs to nobody until somebody says to whom. */
function Whose({ paid: p, onClose }: { paid: PaidThere; onClose: () => void }) {
  const [account, setAccount] = useState(""), [chosen, setChosen] = useState<Fits>();
  if (!p.fits.length && p.club_id && p.account_id) return <WhatFor paid={p} club={p.club_id} account={p.account_id} onClose={onClose} />;
  if (chosen) return <WhatFor paid={{ ...p, payer: chosen.payer, harbor_payment_id: chosen.harbor_payment_id }} club={chosen.club_id} account={chosen.account_id} onClose={onClose} />;
  return (
    <Dialog title={`Whose ${money(p.amount_minor, p.currency)} was it?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); setChosen(p.fits.find((f) => f.account_id === account)); }}>
        <p>The old system took it once, and it can be for any of these. Harbor charges none of them by itself until you say whose it was.</p>
        <Choose label="It was for" value={account} onChange={(e) => setAccount(e.target.value)}>
          <option value="">Choose</option>
          {p.fits.map((f) => <option key={f.account_id} value={f.account_id}>{f.club}, {f.payer ?? "a company"}</option>)}
        </Choose>
        {p.fits_elsewhere && <p className="quiet">It may also be for a club you do not see. If it is, leave it to somebody who sees both.</p>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={!account}>Go on</Button></footer>
      </form>
    </Dialog>
  );
}

/** What a payment was for that the old system took beside Harbor. */
function WhatFor({ paid: p, club, account, onClose }: { paid: PaidThere; club: string; account: string; onClose: () => void }) {
  const [dues, setDues] = useState(true), [chosen, setChosen] = useState<string>(), [from, setFrom] = useState(""), [to, setTo] = useState(""), [reason, setReason] = useState("");
  const found = useQuery({ queryKey: ["billing", "pays-with", club, p.payer], queryFn: () => ask(api.GET("/v1/clubs/{id}/moving/pays-with", { params: { path: { id: club }, query: { search: p.payer ?? undefined, limit: 200 } } })) });
  const theirs = found.data?.filter((m) => m.account_id === account) ?? [];
  const membership = chosen ?? theirs[0]?.membership_id ?? "";
  const does = useDo((_: void, key) => sure(() => api.POST("/v1/old-payments/{id}/what-for", { params: { path: { id: p.id } }, headers: key, body: { days: dues ? [{ membership_id: membership, from, to }] : [], account_id: p.fits.length ? account : undefined, reason } })), () => { toast("Saved."); onClose(); });
  const writes = useCan(club)("billing.write"), done = Boolean(reason.trim()) && (!dues || Boolean(membership && from && to));
  if (!writes) return <Dialog title={`What was ${money(p.amount_minor, p.currency)} for?`} onClose={onClose}><WhoCan to="say what this was for" needs={["billing.write"]} club={club} /><footer><Button onClick={onClose}>Close</Button></footer></Dialog>;
  return (
    <Dialog title={`What was ${money(p.amount_minor, p.currency)} for?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending && done) does.mutate(); }}>
        {p.harbor_payment_id && <p>Harbor charged {p.payer ?? "this payer"} as well. If both were for the same days, give one of the two back.</p>}
        <Tick label="It was for their membership" checked={dues} onChange={(e) => setDues(e.target.checked)} />
        {dues ? (
          <>
            {found.error ? <Failed error={found.error} again={() => found.refetch()} /> : found.data && !theirs.length ? <Problem>They have no membership that is still on.</Problem> : theirs.length > 1 && (
              <Choose label="Membership" value={membership} onChange={(e) => setChosen(e.target.value)}>{theirs.map((m) => <option key={m.membership_id} value={m.membership_id}>{m.plan}</option>)}</Choose>
            )}
            <DateField label="First day it paid for" value={from} onChange={(day) => setFrom(day ?? "")} known />
            <DateField label="Last day it paid for" value={to} onChange={(day) => setTo(day ?? "")} known hint="Harbor never bills these days." error={wrong(does.error, "to")} />
          </>
        ) : <p className="quiet">Harbor goes on charging them as usual.</p>}
        <Area label="How you know" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
        <Wrong error={does.error} fields={["reason", "to"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={does.isPending} disabled={!done}>Save</Button></footer>
      </form>
    </Dialog>
  );
}

type Action = "allow" | "collected" | "not_collected" | "again" | "ask_for_card";

/** Why a payment did not work, and what a person can decide about it. */
export function Decision({ payment }: { payment: string }) {
  const [asking, setAsking] = useState<Action>();
  const q = useQuery({ queryKey: ["billing", "failures", "of", payment], queryFn: () => ask(api.GET("/v1/billing/failures", { params: { query: { payment_id: payment } } })) });
  const f = q.data?.[0], can = useCan(f?.club_id ?? "");
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!f) return null;
  const decides = can("billing.refund");
  return (
    <div className="part">
      <h3>{f.held ? "Waits for a decision" : "What went wrong"}</h3>
      <Facts rows={[["What happened", happened(f)], ["Why", !f.collects_until && cause(f)], ["The bill", settledBy(f)], ["Answer by", f.answer_by ? <Problem>{moment(f.answer_by)}</Problem> : f.to_answer && <Problem>{noDay}</Problem>], ["Missing since", f.missing_since && moment(f.missing_since)], [due(f) ? "Could be collected until" : "Can still be collected until", !f.missing_since && f.collects_until && moment(f.collects_until)], ["What to tell them", f.to_say]]} />
      {f.held && f.kind === "refused" && <p className="quiet settles">The bank was never asked. {!kindOff(f) && "Usually the stored card is gone at the provider, and a new one settles it. "}{f.covered ? "The bill is settled. Harbor does not use this card by itself until you decide." : "Nothing is sent to the payer until you decide."}</p>}
      {f.held && decides && <p className="actions">{f.collects_until ? <><Button small onClick={() => setAsking("collected")}>It was collected</Button><Button small onClick={() => setAsking("not_collected")}>It was not collected</Button></> : f.kind === "refused" ? <><Button small onClick={() => setAsking("ask_for_card")}>Ask for another card</Button><Button small onClick={() => setAsking("again")}>{f.covered ? "Use this card again" : "Try again"}</Button></> : <Button small onClick={() => setAsking("allow")}>Allow charging again</Button>}</p>}
      {f.held && <WhoCan to="decide about this" needs={["billing.refund"]} club={f.club_id} />}
      {asking && <Decide failure={f} action={asking} onClose={() => setAsking(undefined)} />}
    </div>
  );
}

const titles: Record<Action, string> = { allow: "Allow charging again?", collected: "Was it collected?", not_collected: "Was it not collected?", again: "Try it again?", ask_for_card: "Ask for another card?" };

function Decide({ failure: f, action, onClose }: { failure: PaymentFailure; action: Action; onClose: () => void }) {
  const [reason, setReason] = useState(""), [final, setFinal] = useState(false), allow = action === "allow";
  const early = action === "not_collected" && !due(f), amount = money(f.amount_minor, f.currency);
  const does = useDo((_: void, key) => sure(() => api.POST("/v1/billing/failures/{id}", { params: { path: { id: f.payment_id } }, headers: key, body: { action, reason, provider_says_final: final } })), () => { toast("Saved."); onClose(); });
  return (
    <Dialog title={action === "again" && f.covered ? "Use this card again?" : titles[action]} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending) does.mutate(); }}>
        <p>{action === "again" && f.covered ? "Harbor charges this card by itself again from now on. Nothing is charged this moment." : action === "ask_for_card" && f.covered ? "This card is not used again. Its bill is settled, so no debt begins." : action === "again" ? `Harbor charges what is still open of ${amount} now, once.` : action === "ask_for_card" ? "The bill counts as a debt from today, and the steps for debts begin. This card is not used again." : allow ? (f.next === "stop" ? "The payer took back their permission or never gave it. Only go on after they agreed again, and write down how and when." : `Harbor charges ${f.code === "let_go" ? f.payer ?? "this payer" : "this way to pay"} by itself again from now on. Nothing is charged this moment.`) : action === "collected" ? `${amount} counts as paid, and nothing is owed for it. See the payment at the provider first.` : `${amount} is owed again. ${f.missing_since ? `The money can still arrive, and if it is charged again, ${f.payer ?? "the payer"} can pay twice. ` : ""}Harbor does not charge it before you allow charging again. Should the provider collect it later all the same, it counts once and you are told.`}</p>
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
        {early && <Tick label="The provider says that it will not try again" checked={final} onChange={(e) => setFinal(e.target.checked)} />}
        <Wrong error={does.error} fields={["reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={does.isPending} disabled={!reason.trim() || (early && !final)}>{action === "again" ? f.covered ? "Use it again" : "Try again" : action === "ask_for_card" ? "Ask for a card" : allow ? "Allow it" : action === "collected" ? "It was collected" : "It was not collected"}</Button></footer>
      </form>
    </Dialog>
  );
}
