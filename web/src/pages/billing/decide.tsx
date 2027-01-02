import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, sure, type Schemas } from "../../api";
import { date, dayOf, many, moment, money } from "../../format";
import { Area, Button, Choose, DateField, Dialog, Facts, Failed, List, Loading, Problem, Section, Tick, toast } from "../../ui";
import { PaymentPanel } from "./payment";
import { Unread, useCan, useDo, useUnread, WhoCan, wrong, Wrong } from "./shared";

type PaymentFailure = Schemas["Failure"];
type PaidThere = Schemas["PaidThere"];
type Fits = Schemas["Fits"];
type Unseen = Schemas["Unseen"];
type Unplaced = Schemas["UnplacedNotice"];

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
/** The same, when it says more than what happened does. */
const why = (f: PaymentFailure) => cause(f) !== happened(f) && !(f.cause === "disputed" && !f.said && ["dispute", "inquiry", "fraud_report", "incoming"].includes(f.kind)) && cause(f);
const noDay = "Last day not reported by the provider";
/** The provider should have said by now how the dispute ended. */
const silent = (f: PaymentFailure) => {
  const day = date(dayOf(f.no_end_since!)), begins = { ended: `The time to answer ended on ${day} and`, answered: `Answered on ${day}, and` }[f.no_end!] ?? `Open since ${day}, and`;
  return `${begins} the provider has not said how it ended.`;
};
const due = (f: PaymentFailure) => Boolean(f.collects_until) && new Date(f.collects_until!) <= new Date();
const unplaced: Record<string, string> = { not_ours: "Nobody here made it", several: "Fits more than one payer", other_club: "Belongs to another club", unknown: "Harbor does not know what this means", which_card: "A member stored a card, and the provider did not say which of theirs it is. Ask them to store it again", waiting: "Harbor never heard of this payment", dropped: "Harbor could not read or save this for 30 days, and stopped trying" };

/** Payments where Harbor does nothing more by itself, the soonest deadline first. */
export function ToDecide({ club }: { club?: string }) {
  const [open, setOpen] = useState<string>();
  const q = useQuery({ queryKey: ["billing", "failures", club], queryFn: () => ask(api.GET("/v1/billing/failures", { params: { query: { club_id: club || undefined, held: true } } })) });
  const strange = useQuery({ queryKey: ["billing", "notices", club], queryFn: () => ask(api.GET("/v1/billing/notices", { params: { query: { club_id: club || undefined } } })) });
  const there = useQuery({ queryKey: ["billing", "paid-there", club], queryFn: () => ask(api.GET("/v1/billing/paid-there", { params: { query: { club_id: club || undefined } } })) });
  const unseen = useQuery({ queryKey: ["billing", "unseen", club], queryFn: () => ask(api.GET("/v1/billing/unseen", { params: { query: { club_id: club || undefined } } })) });
  const [about, setAbout] = useState<PaidThere>(), [settling, setSettling] = useState<Unseen>(), [report, setReport] = useState<Unplaced>();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  return (
    <>
      {!q.data.length ? <p className="quiet">No payment waits for a decision.</p> : (
        <List label="Payments to decide on" first="Payer" rows={q.data} id={(f) => f.payment_id} name={(f) => f.payer ?? "Unknown"} sub={(f) => f.method} short={(f) => f.no_end ? <Problem>{silent(f)}</Problem> : <>{happened(f)}{f.answer_by ? <>, <Problem>answer by {date(dayOf(f.answer_by))}</Problem></> : f.to_answer && <>. <Problem>{noDay}</Problem></>}</>} open={(f) => setOpen(f.payment_id)} current={open} columns={[
          { name: "What happened", wraps: true, cell: (f) => <>{happened(f)}<small>{f.no_end ? <Problem>{silent(f)}</Problem> : f.missing_since ? <Problem>It can still arrive</Problem> : due(f) ? <Problem>The time is over, ask the provider</Problem> : f.collects_until ? `It still can until ${date(dayOf(f.collects_until))}` : why(f)}</small></> },
          { name: "Answer by", cell: (f) => f.no_end ? null : f.answer_by ? <Problem>{date(dayOf(f.answer_by))}</Problem> : f.to_answer && <Problem>{noDay}</Problem> },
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
          <List label="News that fits nobody" first="Reference" rows={strange.data} id={(n) => `${n.provider_account_id}${n.notice_id}`} name={(n) => n.provider_ref ?? n.payer_ref ?? n.kind} sub={(n) => n.why === "report_elsewhere" ? `A report${n.account ? ` for the account ${n.account}` : ""} is at an address that isn't the provider's. Harbor didn't load it` : unplaced[n.why] ?? n.why} columns={[
            { name: "What", cell: (n) => n.kind }, { name: "Came", right: true, phone: true, cell: (n) => date(dayOf(n.received_at)) },
            ...(strange.data.some((n) => n.why === "report_elsewhere") ? [{ name: "", right: true, phone: true, cell: (n: Unplaced) => n.why === "report_elsewhere" && <Button small onClick={() => setReport(n)}>Decide</Button> }] : []),
          ]} />
        </Section>
      )}
      {report && <Report key={report.notice_id} report={report} onClose={() => setReport(undefined)} />}
      {settling && <Settled key={settling.id} unseen={settling} onClose={() => setSettling(undefined)} />}
      {about && <Whose key={about.id} paid={about} onClose={() => setAbout(undefined)} />}
      {open && <PaymentPanel key={open} id={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** A report that Harbor did not load stays in the list until it was read or somebody closes it. */
function Report({ report: n, onClose }: { report: Unplaced; onClose: () => void }) {
  const [reason, setReason] = useState(""), writes = useCan(n.club_id)("billing.write"), client = useQueryClient();
  const does = useDo((action: "read_again" | "close", key) => sure(() => api.POST("/v1/billing/notices", { headers: key, body: { provider_account_id: n.provider_account_id, notice_id: n.notice_id, action, reason: action === "close" ? reason : null } })), (made) => {
    toast(made.state === "closed" ? "Closed." : "Harbor reads the report now.");
    // On AWS the provider is asked a moment later.
    setTimeout(() => void client.invalidateQueries({ queryKey: ["billing"] }), 5_000);
    onClose();
  });
  return (
    <Dialog title="A report that was not read" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending && reason.trim()) does.mutate("close"); }}>
        <p>The provider says that a report{n.account ? ` for the account ${n.account}` : ""} is ready. It is at an address that isn’t the provider’s, so Harbor didn’t load it, and a payout may be missing in Harbor.</p>
        <p>Compare the account in Billing setup with the one at the provider. Correct it first, and then read the report again.</p>
        {writes ? <>
          <p><Button busy={does.isPending} onClick={() => does.mutate("read_again")}>Read it again</Button></p>
          <Area label="Or close it, and say how it was settled" rows={2} value={reason} maxLength={500} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
          <Wrong error={does.error} fields={["reason"]} />
        </> : <WhoCan to="decide about this" needs={["billing.write"]} club={n.club_id} />}
        <footer><Button onClick={onClose}>{writes ? "Cancel" : "Close"}</Button>{writes && <Button type="submit" kind="main" busy={does.isPending} disabled={!reason.trim()}>Close the report</Button>}</footer>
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

type Action = "allow" | "collected" | "not_collected" | "again" | "ask_for_card" | "won" | "lost";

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
      {f.no_end && <Problem>{silent(f)} Look there and say how it ended.</Problem>}
      <Facts rows={[["What happened", happened(f)], ["Why", !f.collects_until && why(f)], ["Answer by", f.no_end ? null : f.answer_by ? <Problem>{moment(f.answer_by)}</Problem> : f.to_answer && <Problem>{noDay}</Problem>], ["Missing since", f.missing_since && moment(f.missing_since)], [due(f) ? "Could be collected until" : "Can still be collected until", !f.missing_since && f.collects_until && moment(f.collects_until)], ["What to tell them", f.to_say]]} />
      {f.held && f.kind === "refused" && <p className="quiet settles">The bank was never asked. {!kindOff(f) && "Usually the stored card is gone at the provider, and a new one settles it. "}Nothing is sent to the payer until you decide.</p>}
      {f.held && decides && <p className="actions">{f.no_end ? <><Button small onClick={() => setAsking("won")}>The club won</Button><Button small onClick={() => setAsking("lost")}>The club lost</Button></> : f.collects_until ? <><Button small onClick={() => setAsking("collected")}>It was collected</Button><Button small onClick={() => setAsking("not_collected")}>It was not collected</Button></> : f.kind === "refused" ? <><Button small onClick={() => setAsking("ask_for_card")}>Ask for another card</Button><Button small onClick={() => setAsking("again")}>Try again</Button></> : <Button small onClick={() => setAsking("allow")}>Allow charging again</Button>}</p>}
      {f.held && <WhoCan to="decide about this" needs={["billing.refund"]} club={f.club_id} />}
      {asking && <Decide failure={f} action={asking} onClose={() => setAsking(undefined)} />}
    </div>
  );
}

const titles: Record<Action, string> = { allow: "Allow charging again?", collected: "Was it collected?", not_collected: "Was it not collected?", again: "Try it again?", ask_for_card: "Ask for another card?", won: "Did the club win the dispute?", lost: "Did the club lose the dispute?" };
const presses: Record<Action, string> = { allow: "Allow it", collected: "It was collected", not_collected: "It was not collected", again: "Try again", ask_for_card: "Ask for a card", won: "The club won", lost: "The club lost" };

function Decide({ failure: f, action, onClose }: { failure: PaymentFailure; action: Action; onClose: () => void }) {
  const client = useQueryClient(), [reason, setReason] = useState(""), [final, setFinal] = useState(false), allow = action === "allow";
  const early = action === "not_collected" && !due(f), amount = money(f.amount_minor, f.currency);
  const does = useDo((despite_unread: boolean, key) => sure(() => api.POST("/v1/billing/failures/{id}", { params: { path: { id: f.payment_id } }, headers: key, body: { action, reason, provider_says_final: final, despite_unread } })), () => { toast("Saved."); onClose(); }, () => void client.invalidateQueries({ queryKey: ["billing"] }));
  const notRead = useUnread(does.error);
  return (
    <Dialog title={titles[action]} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending) does.mutate(Boolean(notRead)); }}>
        <p>{action === "again" ? `Harbor charges what is still open of ${amount} now, once.` : action === "ask_for_card" ? "The bill counts as a debt from today, and the steps for debts begin. This card is not used again." : allow ? (f.next === "stop" ? "The payer took back their permission or never gave it. Only go on after they agreed again, and write down how and when." : `Harbor charges ${f.code === "let_go" ? f.payer ?? "this payer" : "this way to pay"} by itself again from now on. Nothing is charged this moment.`) : action === "won" ? `${amount} stays paid, and Harbor charges by itself again. If the provider later says it was lost, Harbor goes by that and tells you.` : action === "lost" ? `${amount} is owed again. Harbor does not charge it before you allow charging again. If the provider later says it was won, Harbor goes by that and tells you.` : action === "collected" ? `${amount} counts as paid, and nothing is owed for it. See the payment at the provider first.` : `${amount} is owed again. ${f.missing_since ? `The money can still arrive, and if it is charged again, ${f.payer ?? "the payer"} can pay twice. ` : ""}Harbor does not charge it before you allow charging again. Should the provider collect it later all the same, it counts once and you are told.`}</p>
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
        {early && <Tick label="The provider says that it will not try again" checked={final} onChange={(e) => setFinal(e.target.checked)} />}
        <Unread said={notRead} />
        <Wrong error={does.error} fields={["reason", "despite_unread"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={does.isPending} disabled={!reason.trim() || (early && !final)}>{presses[action]}</Button></footer>
      </form>
    </Dialog>
  );
}
