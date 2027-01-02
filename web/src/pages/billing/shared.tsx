import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Navigate, useLocation } from "react-router";
import api, { ask, Failure, type Key, type Schemas } from "../../api";
import { useClub } from "../../club";
import { ago, local, many, money } from "../../format";
import { useKept } from "../../kept";
import { useClubAsked } from "../../scope";
import { useSession } from "../../session";
import { Area, Button, type Col, Dialog, Empty, Failed, ListPage, Problem, toast, type View } from "../../ui";
import { right } from "../settings/rights";
import "../billing.css";

export type Sum = Schemas["Sum"];

/**
 * Does something that moves money. The key stays the same until Harbor has answered, so pressing
 * again after a lost connection never does it twice.
 */
export function useDo<A, R>(act: (what: A, key: Key) => Promise<R>, done?: (result: R) => void, failed?: (e: Error) => void) {
  const client = useQueryClient();
  return useKept(act, async (result: R) => {
    await Promise.all(["billing", "person", "people", "list", "audit"].map((k) => client.invalidateQueries({ queryKey: [k] })));
    done?.(result);
  }, failed);
}

/** Whether something was asked for so lately that the provider's answer can still come while somebody looks. */
export const lately = (at?: string | null) => Boolean(at) && Date.now() - Date.parse(at!) < 180_000;
/** Accounts are read again while a payment that was just asked for has no answer. */
export const followed = (all: (Schemas["BillingAccount"] | undefined)[]) => (all.some((a) => a?.debt?.in_flight && lately(a.debt.last_at)) ? 3000 : false);

/** What one person or one company has to pay, at each club. */
export const useAccounts = (id: string, company = false) => useQuery({
  queryKey: ["billing", "accounts", company ? { company: id } : { person: id }], queryFn: () => ask(api.GET("/v1/billing/accounts", { params: { query: company ? { company_id: id } : { person_id: id } } })),
  refetchInterval: (it) => followed(it.state.data ?? []),
});

/** What whoever is signed in may do at one club. Null asks for every club. The server checks everything again. */
export function useCan(club: string | null) {
  const held = useSession().data?.permissions;
  return (permission: string) => { const at = held?.[permission]; return at === null || Boolean(club && at?.includes(club)); };
}
export type Can = ReturnType<typeof useCan>;

/** The words of the roles page for some rights. */
export const rightsOf = (needs: string[]) => needs.map((n) => `"${right(n)}"`).join(" and ");

/** Says who may do something, where somebody would look for the button. Nothing for whoever has the button, or whose work is not the billing. */
export function WhoCan({ to, needs, club }: { to: string; needs: string[]; club: string | null }) {
  const known = useSession().data !== undefined, can = useCan(club);
  if (!known || needs.every(can) || (needs.some((n) => n.startsWith("billing.")) && !can("billing.read"))) return null;
  return <p className="quiet">To {to}, ask somebody whose role has {rightsOf(needs)}{club === null && " at every club"}.</p>;
}

/** What is wrong with one field, and whatever is wrong with the whole. */
export const wrong = (error: unknown, field: string) => (error instanceof Failure && error.field === field ? local(error.message) : undefined);
export const Wrong = ({ error, fields = [] }: { error: unknown; fields?: string[] }) => (error && !(error instanceof Failure && error.field && fields.includes(error.field)) ? <Failed error={error} /> : null);

export type ClubLine = Schemas["ClubBillingRow"];
type Every = { columns: Col<ClubLine>[]; views: View[]; sort: string; actions?: ReactNode };

/** Billing is done one club at a time, since each has its own numbers, taxes and bank. With all clubs chosen it opens with a line about each. */
export function OneClub({ title, every, children }: { title: string; every: Every; children: (club: Schemas["Club"]) => ReactNode }) {
  const { clubs, club } = useClub(), only = club ?? (clubs.length === 1 ? clubs[0] : undefined);
  const { pathname } = useLocation(), asked = useClubAsked();
  if (asked) return <Navigate to={pathname} replace />;
  if (only) return children(only);
  return <ListPage<ClubLine> list="billing/clubs" title={title} noun={["club", "clubs"]} hint="Name of a club" first={{ name: "Club", width: 260, sort: "name", cell: (c) => c.name }} fields={[]} about={["name", ...every.columns.flatMap((c) => c.sort ?? [])]} to={(c) => `${pathname}?club=${c.id}`} empty={{ title: "No clubs yet" }} {...every} />;
}

export const useSettings = (club: string) => useQuery({ queryKey: ["billing", "settings", club], queryFn: () => ask(api.GET("/v1/clubs/{id}/billing", { params: { path: { id: club } } })), enabled: Boolean(club) });

/** Asks once more before something that cannot be undone. */
export function Sure({ title, children, button, busy, error, blue, onYes, onClose }: { title: string; children: ReactNode; button: string; busy: boolean; error: unknown; blue?: boolean; onYes: () => void; onClose: () => void }) {
  return (
    <Dialog title={title} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!busy) onYes(); }}>
        {children}
        <Wrong error={error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind={blue ? "blue" : "main"} busy={busy}>{button}</Button></footer>
      </form>
    </Dialog>
  );
}

/** What Harbor said about notices it can't read. It stays once it was said, and the next press goes past them. */
export function useUnread(error: unknown) {
  const [said, setSaid] = useState<string>(), now = wrong(error, "despite_unread");
  if (now && now !== said) setSaid(now);
  return now ?? said;
}
export function Unread({ said }: { said?: string }) {
  const ids = said?.match(/[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}/g) ?? [];
  const copy = (id: string) => navigator.clipboard.writeText(id).then(() => toast("Copied."), () => toast("Copy it by hand."));
  return said ? (
    <>
      <p className="problem" role="alert">{said}</p>
      <p className="quiet">{ids.length > 1 ? "If none of them was paid there" : "If it was not paid there"}, press the same button again.</p>
      {ids.map((id) => <p key={id}><Button small onClick={() => copy(id)}>{ids.length > 1 ? `Copy the reference ending in ${id.slice(-4)}` : "Copy the reference"}</Button></p>)}
    </>
  ) : null;
}

/** What whoever takes other money says about a payment that can still come. */
export type Besides = { even_if_open?: boolean; open_reason?: string };
const beside: Record<string, { title: string; twice: string }> = {
  no_final_answer: { title: "An earlier payment has no answer yet", twice: "If it was paid after all, they have paid twice and it has to be given back." },
  page_open: { title: "A payment on a page can still come", twice: "If it comes as well, they have paid twice and it has to be given back." },
  with_bank: { title: "The bank already has this", twice: "If the bank pays the debit as well, they pay twice and it has to be given back." },
};
/** Whether other money was refused because of a payment that can still come. */
export const comesBeside = (error: unknown) => error instanceof Failure && Boolean(error.kind && beside[error.kind]);

/** Says what taking other money can mean while a payment can still come, and lets somebody go on. */
export function Beside({ error, button, busy, onGo, onClose }: { error: unknown; button: string; busy: boolean; onGo: (what: Besides) => void; onClose: () => void }) {
  const [first] = useState(error), [reason, setReason] = useState("");
  const kind = error instanceof Failure && error.kind && beside[error.kind] ? error : first as Failure;
  const about = beside[kind.kind!]!, asks = kind.kind !== "no_final_answer";
  return (
    <Dialog title={about.title} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!busy && (!asks || reason.trim())) onGo(asks ? { even_if_open: true, open_reason: reason.trim() } : { even_if_open: true }); }}>
        <p role="alert">{local(kind.message)}</p>
        <p>{about.twice}</p>
        {asks && <Area label="Why you take it all the same" rows={2} value={reason} maxLength={500} onChange={(e) => setReason(e.target.value)} error={wrong(error, "open_reason")} />}
        {!comesBeside(error) && <Wrong error={error} fields={["open_reason"]} />}
        <footer><Button data-first onClick={onClose}>Close</Button><Button type="submit" busy={busy} disabled={asks && !reason.trim()}>{button}</Button></footer>
      </form>
    </Dialog>
  );
}

/** A change with its sign, so that a list of them reads as a sum. */
export const signed = (minor: number, currency: string) => (minor > 0 ? `+${money(minor, currency)}` : money(minor, currency));

export const how: Record<string, string> = { card: "Card", bank: "Bank account", cash: "Cash", check: "Check", wire: "Wire", invoice: "Sent an invoice", none: "No way to pay", credit: "Account credit" };
/** Whom a run leaves out, and what they would have been billed. */
export const leftOut = (r: { not_billed_minor: number; not_billed_payers: number; currency: string }) => `${many(r.not_billed_payers, "payer")}, ${money(r.not_billed_minor, r.currency)}`;
/** Whether cards and bank accounts are charged something else than what is billed. */
export const less = (x: { charged_minor?: number | null; total_minor: number }) => x.charged_minor !== null && x.charged_minor !== undefined && x.charged_minor !== x.total_minor;
export const paymentWord: Record<string, string> = { sent: "Being charged", unknown: "No answer yet", pending: "On its way", paid: "Paid", declined: "Declined", missed: "Never charged", refunded: "Refunded", partly_refunded: "Partly refunded", disputed: "Disputed", taken_back: "Taken back", not_collected: "Not collected yet" };
/** When a provider last sent word, and what is wrong when it did not. */
export function lastNotice(p: Schemas["ProviderAccount"]) {
  if (p.provider === "demo") return null;
  if (p.silent) return <Problem>{p.last_notice_at ? `The last one came ${ago(p.last_notice_at)}` : "None yet"}, although Harbor took payments. Look at the provider whether it sends them to the address below.</Problem>;
  return p.last_notice_at ? ago(p.last_notice_at) : <Problem>None yet</Problem>;
}

export const lookedWord = (provider: string) => (provider === "adyen" ? "Last dispute report" : "Harbor last looked itself");

/** What Harbor read by itself in the provider's own list or report. */
export const looked = (p: Schemas["ProviderAccount"]) => (p.looked_at || p.look_failed || p.provider === "adyen") && (
  <>
    {(p.looked_at || p.provider === "adyen") && <div>{p.looked_at ? ago(p.looked_at) : "None yet"}</div>}
    {p.look_failed && <Problem>Not everything could be read the last time. {p.look_failed}</Problem>}
    {p.found > 0 && <div>{many(p.found, "notice")} found in 30 days that never arrived</div>}
    {p.left_out > 0 && <div className="quiet">{many(p.left_out, "notice")} so far about payments Harbor did not take. Nothing follows from them.</div>}
  </>
);

export const NothingHere = () => <Empty title="Nothing matches">Try other words, or look at all of them.</Empty>;

/** A price far above what it was, in the same words wherever somebody is asked about it. */
export const priceWords = (p: Schemas["RaisedPrice"], currency: string) =>
  `${p.kind === "corrected" ? `Billed later for days before, ${p.name}` : p.name} ${p.was_minor ? `from ${money(p.was_minor, currency)} to` : "costs"} ${money(p.price_minor, currency)}`;
