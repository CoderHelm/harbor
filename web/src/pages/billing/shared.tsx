import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { ReactNode } from "react";
import api, { ask, Failure, type Key, type Schemas } from "../../api";
import { choose, useClub } from "../../club";
import { local, money } from "../../format";
import { useKept } from "../../kept";
import { useSession } from "../../session";
import { Button, type Column, Dialog, Empty, Failed, List, Loading, Page, Problem } from "../../ui";
import { right } from "../settings/rights";
import "../billing.css";

export type Sum = Schemas["Sum"];

/**
 * Does something that moves money. The key stays the same until Harbor has answered, so pressing
 * again after a lost connection never does it twice.
 */
export function useDo<A, R>(act: (what: A, key: Key) => Promise<R>, done?: (result: R) => void) {
  const client = useQueryClient();
  return useKept(act, async (result: R) => {
    await Promise.all(["billing", "person", "people", "audit"].map((k) => client.invalidateQueries({ queryKey: [k] })));
    done?.(result);
  });
}

/** What whoever is signed in may do at one club. Null asks for every club. The server checks everything again. */
export function useCan(club: string | null) {
  const held = useSession().data?.permissions;
  return (permission: string) => { const at = held?.[permission]; return at === null || Boolean(club && at?.includes(club)); };
}
export type Can = ReturnType<typeof useCan>;

/** Says who may do something, where somebody would look for the button. Nothing for whoever has the button. */
export function WhoCan({ to, needs, club }: { to: string; needs: string[]; club: string | null }) {
  const known = useSession().data !== undefined, can = useCan(club);
  if (!known || needs.every(can)) return null;
  return <p className="quiet">To {to}, ask somebody whose role has {needs.map((n) => `"${right(n)}"`).join(" and ")}{club === null && " at every club"}.</p>;
}

/** What is wrong with one field, and whatever is wrong with the whole. */
export const wrong = (error: unknown, field: string) => (error instanceof Failure && error.field === field ? local(error.message) : undefined);
export const Wrong = ({ error, fields = [] }: { error: unknown; fields?: string[] }) => (error && !(error instanceof Failure && error.field && fields.includes(error.field)) ? <Failed error={error} /> : null);

export type ClubLine = Schemas["ClubBilling"];

/** Billing is done one club at a time, since each has its own numbers, taxes and bank. With all clubs chosen it opens with a line about each. */
export function OneClub({ title, every, children }: { title: string; every: (clubs: ClubLine[]) => { about: string; columns: Column<ClubLine>[]; short?: (club: ClubLine) => ReactNode }; children: (club: Schemas["Club"]) => ReactNode }) {
  const { clubs, club } = useClub();
  const only = club ?? (clubs.length === 1 ? clubs[0] : undefined);
  const q = useQuery({ queryKey: ["billing", "clubs"], enabled: clubs.length > 1 && !only, queryFn: () => ask(api.GET("/v1/billing/clubs")) });
  if (only) return children(only);
  if (q.error) return <Page title={title}><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title={title}><Loading rows={5} /></Page>;
  const { about, columns, short } = every(q.data);
  return <Page title={title} about={about}><List label="Clubs" first="Club" rows={q.data} id={(c) => c.club_id} name={(c) => c.club} open={(c) => choose(c.club_id)} columns={columns} short={short} /></Page>;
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

/** A change with its sign, so that a list of them reads as a sum. */
export const signed = (minor: number, currency: string) => (minor > 0 ? `+${money(minor, currency)}` : money(minor, currency));
export const sums = (all: Sum[]) => all.map((s) => money(s.amount_minor, s.currency)).join(" and ");

export const how: Record<string, string> = { card: "Card", bank: "Bank account", cash: "Cash", check: "Check", wire: "Wire", invoice: "Sent an invoice", none: "No way to pay" };
export const paymentWord: Record<string, string> = { sent: "Being charged", unknown: "No answer yet", pending: "On its way", paid: "Paid", declined: "Refused", missed: "Never charged" };
/** How a payment stands. One that was not taken after all is not paid, whatever it was before. */
export const standing = (p: { state: string; not_taken: boolean }) => p.not_taken || ["declined", "unknown"].includes(p.state) ? <Problem>{p.not_taken ? "Not taken" : paymentWord[p.state]}</Problem> : paymentWord[p.state] ?? p.state;
export const NothingHere = () => <Empty title="Nothing matches">Try other words, or look at all of them.</Empty>;
