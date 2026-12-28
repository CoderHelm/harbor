import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { Link } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { useClub } from "../../club";
import { count, every, many, money } from "../../format";
import { useKept } from "../../kept";
import { useMay } from "../../session";
import { Button, Empty, Failed, Finish, LinkButton, List, Loading, MoneyField, Page, Section, TextButton, toast } from "../../ui";
import { draftWord, useKinds } from "./data";
import { New, Sure } from "./dialogs";
import { act, sent } from "./saving";

type Price = Schemas["NewMemberPrice"];
type Without = Schemas["NoPriceYet"];
const key = ["content", "new-members"];
const saving = ["new-member-price"];

/** How far the prices for new members are. Nothing for somebody who may not see prices. `since` asks again for each import. */
export function useNewMemberPrices(club?: string, since?: string, on = true) {
  const reads = useMay("content.read");
  return useQuery({ queryKey: [...key, "step", club, since], enabled: reads && on, retry: false, queryFn: () => ask(api.GET("/v1/prices-for-new-members/step", { params: { query: { club_id: club } } })) }).data;
}

function from(p: Price) {
  const s = p.source;
  if (!s) return "";
  const what = s.amount_minor === p.amount_minor ? "this" : money(s.amount_minor, p.currency);
  if (s.of === 1) return `The only member pays ${what}.`;
  return s.from === "newest" ? `${count(s.members)} of the last ${count(s.of)} to join pay ${what}.` : `${count(s.members)} of ${count(s.of)} members ${s.members === 1 ? "pays" : "pay"} ${what}.`;
}

function others(p: Price) {
  if (!p.pay_else) return p.members === 1 ? "" : "Nobody pays anything else.";
  const named = p.others.slice(0, 3);
  const rest = p.pay_else - named.reduce((n, o) => n + o.members, 0);
  const said = named.map((o) => {
    const by = o.amount_minor - p.amount_minor;
    return `${count(o.members)} ${o.members === 1 ? "pays" : "pay"} ${money(o.amount_minor, o.currency)}${o.currency === p.currency ? ` (${money(Math.abs(by), o.currency)} ${by < 0 ? "less" : "more"})` : ""}`;
  });
  return `${said.join(", ")}${rest > 0 ? `, and ${count(rest)} something else again` : ""}.`;
}

/** A price that saves itself when the field is left. */
function Amount({ price: p }: { price: Price }) {
  const client = useQueryClient();
  const [minor, setMinor] = useState<number | null>(p.amount_minor);
  useEffect(() => setMinor(p.amount_minor), [p.amount_minor, p.version]);
  const save = useMutation({
    mutationKey: saving,
    mutationFn: (amount_minor: number) => ask(api.PATCH("/v1/content/{id}/draft", { params: { path: { id: p.id }, header: { "If-Match": `"${p.version}"` } }, body: { values: sent({ amount: { amount_minor, currency: p.currency } }) } })),
    onSettled: () => client.invalidateQueries({ queryKey: ["content"] }),
  });
  const wrong = save.error instanceof Failure && save.error.status === 412 ? "Somebody else changed this one first. This is their price now." : save.error?.message;
  if (!p.may_change) return <>{money(p.amount_minor, p.currency)}<small>{every[p.billing_cadence]}</small></>;
  return (
    <MoneyField
      quiet label={`Price of ${p.plan} at ${p.club}`} currency={p.currency} value={minor} onChange={setMinor} error={minor === null ? "Type a price, or leave the plan out." : wrong}
      onBlur={() => { if (minor !== null && minor !== p.amount_minor) save.mutate(minor); }} onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }}
    />
  );
}

/** The prices a move left to look at: what somebody who joins from now on would pay for each plan at each club. */
export function NewMembers() {
  const client = useQueryClient();
  const { id: club } = useClub();
  const writes = useMay("content.write");
  const kind = useKinds().data?.find((k) => k.code === "price");
  const [sure, setSure] = useState(false);
  const [write, setWrite] = useState<Without>();
  const busy = useIsMutating({ mutationKey: saving }) > 0;
  const q = useQuery({ queryKey: [...key, club], queryFn: () => ask(api.GET("/v1/prices-for-new-members", { params: { query: { club_id: club || undefined } } })) });
  const fresh = () => client.invalidateQueries({ queryKey: ["content"] });
  const prices = q.data?.prices ?? [];
  const mine = prices.filter((p) => !p.not_publish);
  const toAsk = prices.filter((p) => p.not_publish && p.may_change && p.status === "writing");
  const asking = useMutation({
    mutationFn: async () => { for (const p of toAsk) await act.ask(p.id, p.version, "A price for new members after the move."); },
    onSuccess: () => toast(`${many(toAsk.length, "price")} ${toAsk.length === 1 ? "waits" : "wait"} for somebody else under Approvals.`),
    onSettled: fresh,
  });
  const drop = useMutation({ mutationFn: (p: Price) => act.drop(p.id, p.version), onSuccess: (_, p) => toast(`${p.plan} at ${p.club} has no price, so nobody can join on it.`), onSettled: fresh });
  const publish = useKept((_: void, key) => ask(api.POST("/v1/prices-for-new-members/publish", { headers: key, body: { prices: mine.map((p) => ({ id: p.id, version: p.version })) } })));
  const title = "Prices for new members";
  const about = "What somebody who joins now would pay. Members who came along keep the price they pay, whatever you publish here.";
  if (q.error) return <Page title={title}><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title={title} about={about}><Loading rows={6} /></Page>;
  const { step, no_draft, no_members } = q.data;
  const problem = asking.error ?? drop.error;
  return (
    <Page title={title} about={about}>
      {problem && <Failed error={problem} />}
      {prices.length > 0 ? (
        <Section title={`${count(step.published)} of ${count(step.total)} published`}>
          <List
            label="Prices to look at" first="Plan" rows={prices} id={(p) => p.id} name={(p) => <>{p.plan}, {p.club}</>} sub={(p) => <>{from(p)} {others(p)}</>}
            columns={[
              { name: "Price", phone: true, cell: (p) => <Amount key={p.id} price={p} /> },
              { name: "Status", cell: (p) => <>{p.changed_by ? `Changed by ${p.changed_by}` : "From the import"}<small>{p.status === "writing" ? p.not_publish ?? "You can publish it" : p.not_publish ?? draftWord(p.status)}</small></> },
              { name: "Leave out", quiet: true, right: true, cell: (p) => p.may_change && <TextButton aria-label={`Leave out ${p.plan} at ${p.club}`} disabled={drop.isPending || busy} onClick={() => drop.mutate(p)}>Leave out</TextButton> },
            ]}
          />
        </Section>
      ) : no_draft.length ? null : step.total ? <Empty title="Every plan with members has a price" action={<LinkButton to="/prices">See the prices</LinkButton>}>New members can join on all of them.</Empty>
        : <Empty title="No plan has members yet" action={<LinkButton to="/move">Move data</LinkButton>}>Bring your members in first. Harbor then writes a price for each plan from what they pay.</Empty>}
      {no_draft.length > 0 && (
        <Section title="Without a price">
          <List
            label="Plans without a price" first="Plan" rows={no_draft} id={(n) => n.plan_id + n.club_id} name={(n) => <>{n.plan}, {n.club}</>} sub={(n) => n.why}
            columns={[
              { name: "Members", right: true, cell: (n) => count(n.members) },
              { name: "Write a price", quiet: true, right: true, phone: true, cell: (n) => writes && kind && <TextButton aria-label={`Write a price for ${n.plan} at ${n.club}`} onClick={() => setWrite(n)}>Write a price</TextButton> },
            ]}
          />
        </Section>
      )}
      {no_members.length > 0 && <Section title="Plans nobody is on"><p>There was no number to take for {new Intl.ListFormat(undefined, { type: "conjunction" }).format(no_members)}. If you sell {no_members.length === 1 ? "it" : "them"}, add a price under <Link className="link" to="/prices">Prices</Link>.</p></Section>}
      {prices.length > 0 && (mine.length > 0 || toAsk.length > 0) && (
        <Finish actions={<>
          {toAsk.length > 0 && <Button busy={asking.isPending} disabled={busy} onClick={() => asking.mutate()}>Ask somebody to approve {many(toAsk.length, "price")}</Button>}
          {mine.length > 0 && <Button kind="blue" disabled={busy} onClick={() => setSure(true)}>Publish {many(mine.length, "price")}</Button>}
        </>}>
          {toAsk.length > 0 && mine.length > 0 ? "A price you changed needs somebody else to approve it. You can publish the others now." : toAsk.length > 0 ? "Somebody else has to approve these." : "Nobody can join at a price until it is published."}
        </Finish>
      )}
      {sure && (
        <Sure title={`Publish ${many(mine.length, "price")}`} button="Publish" onClose={() => setSure(false)} run={async () => {
          try {
            await publish.mutateAsync();
            toast(`${many(mine.length, "price")} published.`);
          } finally { await fresh(); }
        }}>
          You approve {mine.length === 1 ? "it" : "them"}, and new members can join at {mine.length === 1 ? "it" : "them"} from now. Members who are here already keep the price they pay.
        </Sure>
      )}
      {write && kind && <New kind={kind} start={{ product: write.plan_id, clubs: [write.club_id] }} onClose={() => setWrite(undefined)} />}
    </Page>
  );
}
