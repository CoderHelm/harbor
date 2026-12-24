import { useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask } from "../../api";
import { useClub } from "../../club";
import { date, dayOf, money } from "../../format";
import { Failed, List, Loading, Page, Search, Views } from "../../ui";
import { PaymentPanel } from "./payment";
import { how, NothingHere, standing } from "./shared";

const views: [string, string][] = [["", "All"], ["paid", "Paid"], ["declined", "Refused"], ["open", "Without an answer"], ["look", "To look at"]];

/** A provider's reference is long and says nothing here. It is beside the payment. */
const byHand = new Set(["cash", "check", "wire"]);

type Row = Parameters<typeof standing>[0] & { amount_minor: number; taken_minor?: number | null; refunded_minor: number; look?: string | null };
const status = (p: Row) => p.state === "paid" && !p.not_taken && p.refunded_minor > 0 && p.refunded_minor >= (p.taken_minor ?? p.amount_minor) ? "Refunded" : standing(p);
/** What a phone says under the name, where there is no room for the column. A payment that is simply paid says nothing. */
const onPhone = (p: Row) => { const says = status(p); return says !== "Paid" ? says : p.look ? "To check" : undefined; };

export function Payments() {
  const { id: club, clubs } = useClub(), all = !club && clubs.length > 1;
  const [params, setParams] = useSearchParams();
  const [search, setSearch] = useState("");
  const state = params.get("state") ?? "", open = params.get("open") ?? undefined;
  const show = (id?: string) => setParams((p) => { if (id) p.set("open", id); else p.delete("open"); p.delete("refund"); return p; }, { replace: true, preventScrollReset: true });
  const q = useInfiniteQuery({
    queryKey: ["billing", "payments", club, state, search.trim()], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/payments", { params: { query: { club_id: club || undefined, state: state || undefined, search: search.trim() || undefined, after: pageParam, limit: 50 } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const rows = q.data?.pages.flatMap((p) => p.payments) ?? [];
  return (
    <Page title="Payments">
      <Views label="Payments" items={views.map(([key, name]) => ({ to: key ? `?state=${key}` : ".", name, on: state === key }))} />
      <Search label="Find a payment" hint="Name, reference or check number" value={search} onChange={setSearch} />
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? (state || search ? <NothingHere /> : <p className="quiet">None yet.</p>) : (
        <List label="Payments" first="Payer" rows={rows} id={(p) => p.id} name={(p) => p.payer ?? "Unknown"} sub={(p) => all && clubs.find((c) => c.id === p.club_id)?.name} short={(p) => onPhone(p)} open={(p) => show(p.id)} current={open} more={q.hasNextPage ? { busy: q.isFetchingNextPage, load: () => q.fetchNextPage() } : undefined} columns={[
          { name: "Date", cell: (p) => date(dayOf(p.created_at)) },
          { name: "Paid with", cell: (p) => <>{p.label ?? how[p.how]}{byHand.has(p.how) && p.reference && <small>{p.reference}</small>}</> },
          { name: "Status", cell: (p) => <>{status(p)}{(p.look ?? p.decline_text) && <small>{p.look ?? p.decline_text}</small>}</> },
          { name: "Amount", right: true, phone: true, cell: (p) => <>{money(p.taken_minor ?? p.amount_minor, p.currency)}{p.refunded_minor > 0 && <small>{money(p.refunded_minor, p.currency)} refunded</small>}<small className="only-small">{date(dayOf(p.created_at))}</small></> },
        ]} />
      )}
      {open && <PaymentPanel key={open} id={open} refund={Number(params.get("refund")) || undefined} onClose={() => show()} />}
    </Page>
  );
}
