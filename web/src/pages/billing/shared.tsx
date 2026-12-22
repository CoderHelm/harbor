import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import api, { ask, Failure, once, type Schemas } from "../../api";
import { useClub } from "../../club";
import { money } from "../../format";
import { Button, Dialog, Empty, Failed, List, Loading, Page } from "../../ui";
import "../billing.css";

export type Sum = Schemas["Sum"];
type Key = ReturnType<typeof once>;

/**
 * Does something that moves money. The key stays the same until Harbor has answered, so pressing
 * again after a lost connection never does it twice.
 */
export function useDo<A, R>(act: (what: A, key: Key) => Promise<R>, done?: (result: R) => void) {
  const client = useQueryClient();
  const [key, setKey] = useState(once);
  return useMutation({
    mutationFn: (what: A) => act(what, key),
    onSuccess: async (result) => {
      setKey(once());
      await Promise.all(["billing", "person", "people", "audit"].map((k) => client.invalidateQueries({ queryKey: [k] })));
      done?.(result);
    },
    onError: (e) => { if (e instanceof Failure && e.status >= 400 && e.status < 500) setKey(once()); },
  });
}

/** What is wrong with one field, and whatever is wrong with the whole. */
export const wrong = (error: unknown, field: string) => (error instanceof Failure && error.field === field ? error.message : undefined);
export const Wrong = ({ error, fields = [] }: { error: unknown; fields?: string[] }) => (error && !(error instanceof Failure && error.field && fields.includes(error.field)) ? <Failed error={error} /> : null);

/** Billing is done one club at a time, since each has its own numbers, taxes and bank. */
export function OneClub({ title, children }: { title: string; children: (club: Schemas["Club"]) => ReactNode }) {
  const { clubs, club, choose } = useClub();
  const only = club ?? (clubs.length === 1 ? clubs[0] : undefined);
  if (only) return children(only);
  return (
    <Page title={title}>
      {!clubs.length ? <Loading rows={3} /> : <List label="Clubs" rows={clubs} id={(c) => c.id} name={(c) => c.name} open={(c) => choose(c.id)} columns={[{ name: "Currency", right: true, phone: true, cell: (c) => c.currency }]} first="Choose a club" />}
    </Page>
  );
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
export const NothingHere = () => <Empty title="Nothing matches">Try other words, or look at all of them.</Empty>;
