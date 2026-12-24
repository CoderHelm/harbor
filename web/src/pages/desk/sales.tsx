import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { count, many, money } from "../../format";
import { useMay } from "../../session";
import { Area, Button, Dialog, Empty, Facts, Failed, LinkButton, List, Loading, Page, Problem, Search, Section, SidePanel, Sum, TextButton, Tick, toast, Views } from "../../ui";
import { ChooseClub } from "../choose-club";
import { useChange, useOneClub, usePoints, when } from "./common";
import { DrawerDialog, useDrawers } from "./drawer";
import { useMethods, useWay, WayFields } from "./pay";

type Head = Schemas["SaleHead"];
const kinds: Record<string, string> = { sale: "Sale", return: "Return", payment: "Payment" };

export function Sales() {
  const [query, setQuery] = useSearchParams();
  const { club } = useOneClub();
  const [text, setText] = useState("");
  const show = query.get("show") ?? "", open = query.get("sale") ?? undefined;
  const number = /^\d+$/.test(text.trim()) ? Number(text.trim()) : undefined;
  const sales = useQuery({ queryKey: ["sales", club?.id, number], enabled: Boolean(club), placeholderData: (b) => b, queryFn: () => ask(api.GET("/v1/desk/sales", { params: { query: { club_id: club!.id, number, limit: 100 } } })) });
  const go = (id?: string) => setQuery((q) => { if (id) q.set("sale", id); else q.delete("sale"); return q; }, { replace: true });
  return (
    <Page title="Desk sales" actions={<LinkButton kind="main" to="/desk">Open front desk</LinkButton>}>
      <Views label="Views" items={[{ to: "/sales", name: "Sales", on: !show }, { to: "/sales?show=drawers", name: "Cash drawers", on: show === "drawers" }, { to: "/sales?show=ways", name: "Ways to pay", on: show === "ways" }]} />
      {!club ? <ChooseClub>Sales and drawers belong to one club.</ChooseClub> : show === "drawers" ? <Drawers club={club} /> : show === "ways" ? <Ways club={club} /> : (
        <>
          <Search label="Find a receipt" hint="Receipt number" value={text} onChange={setText} />
          {sales.error ? <Failed error={sales.error} again={() => sales.refetch()} /> : !sales.data ? <Loading /> : !sales.data.length ? <Empty title={number ? "No such receipt" : "Nothing sold yet"} /> : (
            <List label="Sales" first="Receipt" rows={sales.data} id={(s) => s.id} name={(s) => count(s.number)} sub={(s) => s.kind !== "sale" && kinds[s.kind]} open={(s) => go(s.id)} current={open} columns={[
              { name: "When", cell: (s) => when(s.created_at, club.time_zone) }, { name: "Member", cell: (s) => s.person ?? <span className="quiet">Walk in</span> }, { name: "By", cell: (s) => s.by },
              { name: "Total", right: true, phone: true, cell: (s) => <>{money(s.total_minor, s.currency)}{s.kind === "return" && <small>Given back</small>}</> },
            ]} />
          )}
          {open && <SalePanel key={open} id={open} club={club} onOpen={go} onClose={() => go()} />}
        </>
      )}
    </Page>
  );
}

function Ways({ club }: { club: Schemas["Club"] }) {
  const ways = useMethods(club.id), sets = useMay("access.manage");
  const turn = useChange((m: Schemas["PayMethod"], key) => ask(api.PUT("/v1/desk/pay-methods", { headers: key, body: { club_id: club.id, methods: (ways.data ?? []).filter((w) => (w.code === m.code ? !m.switched_on : w.switched_on)).map((w) => w.code) } })), { fresh: ["pay-methods"] });
  if (ways.error) return <Failed error={ways.error} again={() => ways.refetch()} />;
  if (!ways.data) return <Loading />;
  return (
    <Section title={`At the desks of ${club.name}`}>
      {turn.error && <Failed error={turn.error} />}
      <ul className="lines">{ways.data.map((m) => <li key={m.code}><span><strong>{m.name}</strong><small>{!m.ready ? "Not set up yet" : m.switched_on ? "Switched on" : "Switched off"}</small></span>{sets && m.ready && <Button small busy={turn.busy} aria-label={`Switch ${m.switched_on ? "off" : "on"} ${m.name}`} onClick={() => turn.go(m)}>{m.switched_on ? "Switch off" : "Switch on"}</Button>}</li>)}</ul>
    </Section>
  );
}

function SalePanel({ id, club, onOpen, onClose }: { id: string; club: Schemas["Club"]; onOpen: (id: string) => void; onClose: () => void }) {
  const [returning, setReturning] = useState(false);
  const sale = useQuery({ queryKey: ["sales", "one", id], queryFn: () => ask(api.GET("/v1/desk/sales/{id}", { params: { path: { id } } })) });
  const s = sale.data, h: Head | undefined = s;
  const left = s?.lines.some((l) => l.returned < l.quantity);
  return (
    <SidePanel title={h ? `${kinds[h.kind]} ${h.number}` : "Receipt"} about={h && when(h.created_at, club.time_zone)} onClose={onClose} foot={h?.kind === "sale" && left && <Button onClick={() => setReturning(true)}>Return items</Button>}>
      {sale.error ? <Failed error={sale.error} again={() => sale.refetch()} /> : !s || !h ? <Loading rows={3} /> : (
        <>
          <Sum lines={[...s.lines.map((l): [React.ReactNode, string] => [<>{l.quantity > 1 && `${l.quantity} `}{l.name}{l.off_reason && <small>{money(l.off_minor, h.currency)} off. {l.off_reason}</small>}{l.returned > 0 && <small>{many(l.returned, "returned", "returned")}</small>}</>, money(l.unit_minor * l.quantity - l.off_minor, h.currency)]), ...([["Tax", false], ["Tax in the price", true]] as const).map(([name, within]) => [name, s.lines.reduce((sum, l) => sum + (l.tax_included === within ? l.tax_minor : 0), 0)] as const).filter(([, tax]) => tax > 0).map(([name, tax]): [string, string] => [name, money(tax, h.currency)])]} total={[h.kind === "return" ? "Given back" : "Total", money(h.total_minor, h.currency)]} />
          <Section title="Details"><Facts rows={[[h.kind === "return" ? "Given back as" : "Paid with", s.payments.map((p) => <span key={p.method + p.payer_id}>{p.name}{p.reference && ` ${p.reference}`}{p.payer && `, ${p.payer}`}</span>)], ["Member", h.person_id && <Link className="link" to={`/members/${h.person_id}`}>{h.person}</Link>], ["Reason", h.reason], ["By", h.by], ["Original sale", h.returns_id && <TextButton onClick={() => onOpen(h.returns_id!)}>Receipt {count(h.returns_number!)}</TextButton>]]} /></Section>
        </>
      )}
      {returning && s && <Return sale={s} club={club} onClose={() => setReturning(false)} />}
    </SidePanel>
  );
}

function Return({ sale, club, onClose }: { sale: Schemas["Sale"]; club: Schemas["Club"]; onClose: () => void }) {
  const { currency } = sale;
  const point = (usePoints(club.id).data ?? []).find((p) => p.kind === "desk");
  const [back, setBack] = useState<Record<string, number>>({});
  const [broken, setBroken] = useState(false);
  const [reason, setReason] = useState("");
  const [other, setOther] = useState(false);
  const its = useWay(club.id, sale.payments.filter((p) => p.payer_id).map((p) => ({ person_id: p.payer_id!, name: p.payer ?? "" })));
  // The part of a line that is left takes what rounding left over, so nothing is given back twice.
  const worth = (l: Schemas["SaleLine"]) => {
    const n = back[l.id] ?? 0, part = (of: number) => Math.floor((of * (l.returned + n)) / l.quantity) - Math.floor((of * l.returned) / l.quantity);
    return l.unit_minor * n - part(l.off_minor) + (l.tax_included ? 0 : part(l.tax_minor));
  };
  const total = sale.lines.reduce((sum, l) => sum + worth(l), 0);
  // The way it was paid, as far as that goes, first to last.
  let still = total;
  const same = sale.payments.map((p) => { const part = Math.min(still, p.left_minor); still -= part; return { p, part }; }).filter((x) => x.part > 0);
  const elsewhere = other || still > 0;
  const payments = !total ? [] : elsewhere ? its.payment(total) ?? [] : same.map(({ p, part }) => ({ method: p.method, amount_minor: part, reference: p.reference ?? undefined, payer_id: p.payer_id ?? undefined }));
  const give = useChange((_: null, key) => ask(api.POST("/v1/desk/sales/{id}/returns", { params: { path: { id: sale.id } }, headers: key, body: { point_id: point?.id, reason: reason.trim(), lines: Object.entries(back).filter(([, n]) => n > 0).map(([line_id, quantity]) => ({ line_id, quantity, to_shelf: !broken })), payments } })), {
    fresh: ["sales", "stock", "drawers", "person"], done: () => { toast(`${money(total, currency)} given back.`); onClose(); },
  });
  return (
    <Dialog title="Return items" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (total) give.go(null); }} noValidate>
        <ul className="lines">
          {sale.lines.filter((l) => l.returned < l.quantity).map((l) => (
            <li key={l.id}><span><strong>{l.name}</strong></span>
              <select aria-label={`How many of ${l.name}`} value={back[l.id] ?? 0} onChange={(e) => setBack({ ...back, [l.id]: Number(e.target.value) })}>{Array.from({ length: l.quantity - l.returned + 1 }, (_, n) => <option key={n} value={n}>{n || "None"}</option>)}</select>
            </li>
          ))}
        </ul>
        <Tick label="Damaged, so it does not go back in stock" checked={broken} onChange={(e) => setBroken(e.target.checked)} />
        <Area label="Reason" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={give.wrong("reason")} />
        {total > 0 && !elsewhere && <section className="effect"><h3>Given back the way it was paid</h3><ul className="lines">{same.map(({ p, part }) => <li key={p.method + p.payer_id}><span><strong>{p.name}</strong>{(p.reference || p.payer) && <small>{[p.reference, p.payer].filter(Boolean).join(", ")}</small>}</span>{money(part, currency)}</li>)}</ul><TextButton onClick={() => setOther(true)}>Refund another way</TextButton></section>}
        {total > 0 && elsewhere && <><WayFields its={its} club={club} due={total} back wrong={give.wrong} /><p className="hint">Only someone who may refund can give it back another way than it was paid.{!still && <> <TextButton onClick={() => setOther(false)}>The way it was paid</TextButton></>}</p></>}
        {give.error && !give.wrong("reason") && !give.wrong("reference") && <Failed error={give.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="blue" disabled={!total} busy={give.busy}>Give back {money(total, currency)}</Button></footer>
      </form>
    </Dialog>
  );
}

function Drawers({ club }: { club: Schemas["Club"] }) {
  const drawers = useDrawers(club.id);
  const desks = (usePoints(club.id).data ?? []).filter((p) => p.kind === "desk");
  const [at, setAt] = useState<{ id: string; name: string }>();
  if (drawers.error) return <Failed error={drawers.error} again={() => drawers.refetch()} />;
  if (!drawers.data) return <Loading />;
  const open = drawers.data.filter((d) => !d.closed_at), closed = drawers.data.filter((d) => d.closed_at);
  return (
    <>
      <Section title="Now">
        <ul className="lines">
          {desks.map((p) => { const d = open.find((o) => o.point_id === p.id); return <li key={p.id}><span><strong>{p.name}</strong><small>{d ? `Open since ${when(d.opened_at, club.time_zone)}` : "Closed"}</small></span><Button small onClick={() => setAt(p)}>{d ? "Count and close" : "Open"}</Button></li>; })}
        </ul>
      </Section>
      {closed.length > 0 && (
        <Section title="Counted">
          <List label="Counted drawers" first="Closed" rows={closed} id={(d) => d.id} name={(d) => when(d.closed_at!, club.time_zone)} sub={(d) => d.point} columns={[
            { name: "By", cell: (d) => d.closed_by }, { name: "Note", cell: (d) => d.note },
            { name: "Counted", right: true, phone: true, cell: (d) => { const off = (d.counted_minor ?? 0) - (d.expected_minor ?? 0); return <>{money(d.counted_minor ?? 0, d.currency)}<small>{off ? <Problem>{money(Math.abs(off), d.currency)} {off < 0 ? "short" : "over"}</Problem> : "Matches"}</small></>; } },
          ]} />
        </Section>
      )}
      {at && <DrawerDialog club={club} point={at} onClose={() => setAt(undefined)} />}
    </>
  );
}
