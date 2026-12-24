import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, sure, type Schemas } from "../../api";
import { useClub, useToday } from "../../club";
import { date, dayOf, many, money } from "../../format";
import { Area, Button, DateField, Dialog, Facts, Failed, Field, List, Loading, Menu, MoneyField, Page, Problem, SidePanel, toast, Views } from "../../ui";
import { useSession } from "../../session";
import { ToDecide } from "./decide";
import { TakePayment } from "./payment";
import { NothingHere, sums, useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Debt = Schemas["Debt"];
const next: Record<string, string> = { retry: "Try again", message: "Send a message", block: "Block at the door", person: "Call" };
const views: [string, string][] = [["", "Everyone"], ["person", "To call"], ["decide", "To decide"], ["promised", "Promised"], ["declined", "Refused"], ["no_method", "No way to pay"], ["blocked", "Blocked"], ["write_off", "Write offs"]];

const whose = (q: Schemas["DebtPage"]) => [(q.people || !q.companies) && many(q.people, "person", "people"), q.companies > 0 && many(q.companies, "company", "companies")].filter(Boolean).join(" and ");

/** Who owes, the ones a person has to deal with first. */
export function Owed() {
  const { id: club, club: at } = useClub();
  const [params] = useSearchParams();
  const [search, setSearch] = useState(""), [sort, setSort] = useState("first"), [limit, setLimit] = useState(50), [open, setOpen] = useState<string>();
  const filter = params.get("filter") ?? "";
  const q = useQuery({
    queryKey: ["billing", "debts", club, filter, sort, search.trim(), limit], placeholderData: keepPreviousData, enabled: filter !== "decide",
    queryFn: () => ask(api.GET("/v1/billing/debts", { params: { query: { club_id: club || undefined, filter: filter || undefined, sort, search: search.trim() || undefined, limit } } })),
  });
  if (filter === "decide") return <Page title="Owed"><Views label="Owed" items={views.map(([key, name]) => ({ to: key ? `?filter=${key}` : ".", name, on: filter === key }))} /><ToDecide club={club} /></Page>;
  const debts = q.data?.debts ?? [], one = debts.find((d) => d.account_id === open);
  return (
    <Page title="Owed" about={q.data && `${whose(q.data)}${q.data.total.length ? `, ${sums(q.data.total)}` : ""}${at ? ` at ${at.name}` : ""}.`}>
      <Views label="Owed" items={views.map(([key, name]) => ({ to: key ? `?filter=${key}` : ".", name, on: filter === key }))} />
      <div className="search">
        <input type="search" aria-label="Find a payer" placeholder="Find a payer" value={search} onChange={(e) => setSearch(e.target.value)} />
        <select aria-label="Order" value={sort} onChange={(e) => setSort(e.target.value)}><option value="first">Most pressing first</option><option value="amount">Largest first</option><option value="oldest">Oldest first</option><option value="name">By name</option></select>
      </div>
      {q.data && <Behind list={q.data} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !debts.length ? (filter || search ? <NothingHere /> : <p className="quiet">Nobody owes anything.</p>) : (
        <List label="Owed" first="Payer" rows={debts} id={(d) => d.account_id} name={(d) => d.payer ?? "Unknown"} sub={(d) => (club ? d.opened_on && `Since ${date(d.opened_on)}` : d.club)} open={(d) => setOpen(d.account_id)} current={open} old={q.isPlaceholderData}
          more={q.data.count > debts.length && limit < 200 ? { busy: q.isFetching, load: () => setLimit(200) } : undefined} columns={[
            { name: "What happened", cell: (d) => <>{happened(d)}{d.promised_on ? <small>Promised for {date(d.promised_on)}</small> : d.promises_broken > 0 && <small>{many(d.promises_broken, "promise")} not kept</small>}</> },
            { name: "Next", cell: (d) => { const [then, on] = after(d); return <>{then}{on && <small>{on}</small>}</>; } },
            { name: "Late", right: true, cell: (d) => late(d) },
            { name: "Owes", right: true, phone: true, cell: (d) => <>{money(d.open_minor, d.currency)}{part(d) && <small>{money(d.due_minor, d.currency)} due now</small>}</> },
          ]} />
      )}
      {one && <OneDebt key={one.account_id} debt={one} onClose={() => setOpen(undefined)} />}
    </Page>
  );
}

/** Says so while the clubs are worked out again after a change of their rules. */
function Behind({ list: q }: { list: Schemas["DebtPage"] }) {
  if (q.clubs_up_to_date === q.clubs) return null;
  return <p className="quiet" role="status">{q.new_rules && "New rules are being applied. "}{q.clubs === 1 ? "Who needs a call is up to date again in a few minutes." : `This list is up to date for ${q.clubs_up_to_date} of ${q.clubs} clubs.`}</p>;
}

/** What somebody at the club has to do next, when it is not Harbor. */
const asksFor = (d: Debt) => (d.ask_for_card ? "Ask for a card" : d.needs_person ? "Call" : undefined);
/** What comes next and when. Where Harbor collects nothing yet, the reason, with a day only when there is one. */
function after(d: Debt): [string, string?] {
  const ask = asksFor(d), on = d.next_on ? date(d.next_on) : undefined;
  if (ask) return [ask, d.cannot_charge ?? undefined];
  if (d.waits === "payment") return ["Wait for the payment"];
  if (d.waits === "run") return ["In a billing run that is not finished"];
  if (d.waits === "not_ours") return ["Not charged by Harbor"];
  if (d.waits === "not_due") return [`${d.by_invoice ? "Pays by invoice, due" : "Due"} ${on}`];
  if (d.waits) return ["Collecting starts", on ?? "With the next daily check"];
  return d.next_action ? [next[d.next_action] ?? d.next_action, on] : ["Nothing planned"];
}
const late = (d: Debt) => (d.days == null ? null : d.days ? many(d.days, "day") : "Since today");
/** Whether only a part of it is due. */
const part = (d: Debt) => d.due_minor > 0 && d.due_minor < d.open_minor;
const happened = (d: Debt) => (d.in_flight ? "A payment is on its way" : d.waits === "not_due" ? "Not due yet" : d.last_state === "declined" ? (d.last_text ?? "The bank said no") : d.last_state === "returned" ? <>The payment was taken back{d.last_text && <small>{d.last_text}</small>}</> : d.by_invoice ? "Not paid yet" : !d.method ? "No way to pay is chosen" : d.method_expired ? "The card has expired" : "Not paid yet");

type Off = { id: string; amount_minor: number; reason: string; by?: string | null; by_id?: string | null };

function OneDebt({ debt: d, onClose }: { debt: Debt; onClose: () => void }) {
  const [asking, setAsking] = useState<"pay" | "promise" | "off">(), writes = useCan(d.club_id)("billing.write");
  const account = useQuery({ queryKey: ["billing", "account", d.account_id], queryFn: () => ask(api.GET("/v1/billing/accounts/{id}", { params: { path: { id: d.account_id } } })) });
  const charge = useDo((_: void, key) => ask(api.POST("/v1/billing/debts/{id}/charge", { params: { path: { id: d.id! } }, headers: key })), () => toast("Charged again."));
  const drop = useDo((_: void, key) => ask(api.POST("/v1/billing/debts/{id}/promise", { params: { path: { id: d.id! } }, headers: key, body: { on: null, amount_minor: null, note: null } })), () => toast("The promise is taken away."));
  const [then, on] = after(d);
  const off = d.write_off as Off | null | undefined;
  return (
    <SidePanel title={d.payer ?? "Unknown"} about={`Owes ${money(d.open_minor, d.currency)}`} to={d.person_id ? `/members/${d.person_id}/payments` : undefined} onClose={onClose} foot={!writes ? <WhoCan to="take a payment or note a promise" needs={["billing.write"]} club={d.club_id} /> :
      <>
        {d.id && <Menu words="More" items={[
          ...(d.method && !d.in_flight ? [{ name: `Charge ${d.method} again`, do: () => charge.mutate() }] : []),
          d.promised_on ? { name: "Take the promise away", do: () => drop.mutate() } : { name: "Promise to pay", do: () => setAsking("promise") },
          ...(off ? [] : [{ name: "Write it off", do: () => setAsking("off") }]),
        ]} />}
        <Button kind="blue" disabled={!account.data || d.in_flight} onClick={() => setAsking("pay")}>Take payment</Button>
      </>
    }>
      {off && <Decide debt={d} off={off} />}
      <Wrong error={charge.error ?? drop.error} />
      <Facts rows={[
        ["What happened", <>{happened(d)}{d.last_at && <small>{date(dayOf(d.last_at))}</small>}</>], ["Due now", d.due_minor !== d.open_minor && money(d.due_minor, d.currency)], ["Tried", d.id && (d.tries ? many(d.tries, "time") : "Never")], ["Since", d.opened_on && `${date(d.opened_on)}, ${d.days ? many(d.days, "day") : "today"}`], ["Pays with", d.by_invoice ? "Invoice" : d.method ?? <Problem>Nothing stored</Problem>],
        ["Promised", d.promised_on && <>{date(d.promised_on)}{d.promised_minor ? `, ${money(d.promised_minor, d.currency)}` : ""}{d.promise_note && <small>{d.promise_note}</small>}</>], ["Not kept", d.promises_broken > 0 && many(d.promises_broken, "promise")],
        ["Next", <>{then}{on && <small>{on}</small>}</>], ["Blocked", d.blocked_since && `Since ${date(d.blocked_since)}`], ["Club", d.club],
      ]} />
      {asking === "pay" && account.data && <TakePayment account={account.data} amount={d.due_minor || d.open_minor} onClose={() => setAsking(undefined)} />}
      {asking === "promise" && <PayBy debt={d} onClose={() => setAsking(undefined)} />}
      {asking === "off" && <WriteOff debt={d} onClose={() => setAsking(undefined)} />}
    </SidePanel>
  );
}

function Decide({ debt: d, off }: { debt: Debt; off: Off }) {
  const decides = useCan(d.club_id)("billing.refund"), mine = useSession().data?.id === off.by_id;
  const decide = useDo((approve: boolean, key) => sure(() => api.POST("/v1/billing/write-offs/{id}", { params: { path: { id: off.id } }, headers: key, body: { approve } })), () => toast("Decided."));
  return (
    <section className="now"><div><h2>Write off {money(off.amount_minor, d.currency)}?</h2><p>{off.reason}{off.by && ` Asked for by ${off.by}.`}</p>{mine ? <p className="quiet">You asked for this, so somebody else has to decide.</p> : <WhoCan to="decide this" needs={["billing.refund"]} club={d.club_id} />}<Wrong error={decide.error} />
      {decides && !mine && <div className="actions part"><Button small busy={decide.isPending} onClick={() => decide.mutate(true)}>Approve</Button><Button small busy={decide.isPending} onClick={() => decide.mutate(false)}>Refuse</Button></div>}</div>
    </section>
  );
}

function PayBy({ debt: d, onClose }: { debt: Debt; onClose: () => void }) {
  const today = useToday(d.club_id);
  const [on, setOn] = useState<string | null>(null), [minor, setMinor] = useState<number | null>(d.due_minor), [note, setNote] = useState("");
  const save = useDo((_: void, key) => ask(api.POST("/v1/billing/debts/{id}/promise", { params: { path: { id: d.id! } }, headers: key, body: { on, amount_minor: minor, note: note.trim() || null } })), () => { toast("Promise saved."); onClose(); });
  return (
    <Dialog title="Promise to pay" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending && on) save.mutate(); }}>
        <div className="two"><DateField label="By" from={today} value={on} onChange={setOn} error={wrong(save.error, "on")} hint="Nothing else happens until then." /><MoneyField label="Amount" currency={d.currency} value={minor} onChange={setMinor} error={wrong(save.error, "amount_minor")} /></div>
        <Field label="Note" optional value={note} onChange={(e) => setNote(e.target.value)} />
        <Wrong error={save.error} fields={["on", "amount_minor"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!on}>Save promise</Button></footer>
      </form>
    </Dialog>
  );
}

function WriteOff({ debt: d, onClose }: { debt: Debt; onClose: () => void }) {
  const [minor, setMinor] = useState<number | null>(d.due_minor), [reason, setReason] = useState("");
  const send = useDo((_: void, key) => ask(api.POST("/v1/billing/debts/{id}/write-off", { params: { path: { id: d.id! } }, headers: key, body: { amount_minor: minor, reason } })), () => { toast("Asked. Somebody else has to approve it."); onClose(); });
  return (
    <Dialog title="Write off a debt" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!send.isPending) send.mutate(); }}>
        <p>The club gives this money up. Somebody else has to approve it.</p>
        <MoneyField label="Amount" currency={d.currency} value={minor} onChange={setMinor} error={wrong(send.error, "amount_minor")} />
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(send.error, "reason")} />
        <Wrong error={send.error} fields={["amount_minor", "reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={send.isPending}>Ask for approval</Button></footer>
      </form>
    </Dialog>
  );
}
