import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { many, money } from "../../format";
import { find } from "../../lists";
import { useScope } from "../../scope";
import { useMay, useSession } from "../../session";
import { Area, Button, type Col, Dialog, Facts, Failed, type FilterField, LinkButton, List, ListPage, Loading, Page, Panel, Problem, Section, Sum, TextButton, Tick, toast, type View, ViewLine } from "../../ui";
import { ChooseClub } from "../choose-club";
import { club, options, useColumns, useCurrency } from "../lists/shared";
import { pointsOf, useChange, useOneClub, usePoints, useTimed, useWhen, when } from "./common";
import { DrawerDialog, useDrawers } from "./drawer";
import { LastSales } from "./last-sales";
import { useMethods, useWay, WayFields } from "./pay";
import { sendReturn } from "./unanswered";

type Head = Schemas["SaleHead"];
type Row = Schemas["ListedSale"];
type Club = Schemas["Club"];
type Drawer = Schemas["Drawer"];
const kinds: Record<string, string> = { sale: "Sale", return: "Return", payment: "Payment" };
const ways: Record<string, string> = { card_terminal: "Card", cash: "Cash", on_account: "On account", credit: "Account credit", gift_card: "Gift card", check: "Check", wire: "Wire" };

const what = (s: Row) => (s.kind === "payment" ? "Toward the balance" : `${s.items.join(", ")}${s.lines > s.items.length ? ` and ${s.lines - s.items.length} more` : ""}`);
const all = (at: ReturnType<typeof useWhen>): Col<Row>[] => [
  { key: "created_at", name: "When", width: 170, sort: "created_at", cell: (s) => at(s.created_at, s.time_zone), phone: "below" },
  { key: "kind", name: "Kind", width: 110, cell: (s) => <span className={s.kind === "sale" ? "quiet" : "stands"}>{kinds[s.kind]}</span>, phone: "below" },
  { key: "person", name: "Member", width: 190, cell: (s) => (s.person_id ? <Link className="who" to={`/members/${s.person_id}`}>{s.person}</Link> : null), phone: "below", small: (s) => s.person },
  { key: "items", name: "Items", width: 260, cell: what },
  { key: "method", name: "Paid with", width: 160, cell: (s) => s.methods.join(", ") },
  { key: "club", name: "Club", width: 190, cell: (s) => s.club },
  { key: "by", name: "By", width: 150, cell: (s) => s.by },
  { key: "amount", name: "Amount", width: 120, right: true, sort: "amount", cell: (s) => money(s.amount_minor, s.currency), phone: "right" },
  { key: "reason", name: "Reason", width: 200, off: true, cell: (s) => s.reason },
];
const views: View[] = [{ id: "all", name: "All" }, { id: "returns", name: "Returns", where: ["kind:any:return"], without: ["kind"], order: ["created_at", "person", "items", "reason"] }, { id: "payments", name: "Payments", where: ["kind:any:payment"], without: ["kind", "items"] }];
const drawersTab = { name: "Cash drawers", to: "/sales?show=drawers" }, differsTab = { name: "Did not add up", to: "/sales?show=differs" }, waysTab = { name: "Ways to pay", to: "/sales?show=ways" };
const without = (what: Record<string, string>, key: string) => Object.fromEntries(Object.entries(what).filter(([k]) => k !== key));

/** What was sold, given back and paid at the desks. */
export function Sales() {
  const [query] = useSearchParams(), { club: one } = useOneClub(), { all: clubs } = useScope(), columns = useColumns(useTimed(all)), currency = useCurrency(), sees = useMay("staff.manage");
  // What members pay toward their balance is the billing of the club. The desk finds it with each member.
  const bills = useMay("billing.read"), sells = useMay("desk.use"), sets = useMay("access.manage"), tabs = bills ? views : views.filter((v) => v.id !== "payments"), besides = [drawersTab, ...(bills ? [differsTab] : []), ...(sets ? [waysTab] : [])];
  const asked = query.get("show"), show = asked && besides.some((b) => b.to.endsWith(`=${asked}`)) ? asked : null;
  if (show) return (
    <Page title="Sales" views={<ViewLine views={[...tabs.map((v, n) => ({ key: v.id, name: v.name, to: n ? `/sales?view=${v.id}` : "/sales", on: false })), ...besides.map((b) => ({ key: b.to, ...b, on: b.to.endsWith(`=${show}`) }))]} />}>
      <div className="under-tabs">{show === "differs" ? <Differs club={one} /> : !one ? <ChooseClub>{show === "drawers" ? "Each drawer belongs to one club." : "Each club decides how its desks take money."}</ChooseClub> : show === "drawers" ? <Drawers club={one} sells={sells} all={bills} /> : <Ways club={one} />}</div>
    </Page>
  );
  const fields: FilterField[] = [
    { key: "created_at", name: "Day", kind: "day" }, { key: "kind", name: "Kind", kind: "choice", options: options(bills ? kinds : without(kinds, "payment")) }, { key: "method", name: "Paid with", kind: "choice", options: options(ways) },
    { key: "amount", name: `Amount, in ${currency}`, kind: "money", currency, say: (m) => money(m, currency) }, ...(sees ? [{ key: "by_id", name: "By", kind: "pick" as const, find: find("staff") }] : []), club,
  ];
  return (
    <>
    <ListPage<Row>
      list="desk/sales" title="Sales" noun={["receipt", "receipts"]} hint="Receipt number, member or item" sort="-created_at" first={{ name: "Receipt", width: 120, sort: "number", cell: (s) => String(s.number) }} columns={columns} views={tabs} fields={fields} besides={besides}
      to={(s) => `/sales?open=${s.id}`} actions={sells && <LinkButton kind="main" to="/desk">Open front desk</LinkButton>} empty={{ title: "Nothing sold yet", children: bills ? "Every sale, return and payment at a desk is listed here." : "Every sale and return at a desk is listed here." }}
      panel={(s, close) => { const at = clubs.find((c) => c.id === s.club_id); return at && <SalePanel key={s.id} id={s.id} club={at} onClose={close} />; }}
    />
    {sells && <div className="last-sales"><LastSales clubs={clubs} /></div>}
    </>
  );
}

function Ways({ club }: { club: Club }) {
  const ways = useMethods(club.id);
  const turn = useChange((m: Schemas["PayMethod"], key) => ask(api.PUT("/v1/desk/pay-methods", { headers: key, body: { club_id: club.id, methods: (ways.data ?? []).filter((w) => (w.code === m.code ? !m.switched_on : w.switched_on)).map((w) => w.code) } })), { fresh: ["pay-methods"] });
  if (ways.error) return <Failed error={ways.error} again={() => ways.refetch()} />;
  if (!ways.data) return <Loading />;
  return (
    <Section title={`At the desks of ${club.name}`}>
      {turn.error && <Failed error={turn.error} />}
      <ul className="lines">{ways.data.map((m) => <li key={m.code}><span><strong>{m.name}</strong><small>{m.switched_on ? "Switched on" : "Switched off"}</small></span><Button small busy={turn.busy} aria-label={`Switch ${m.switched_on ? "off" : "on"} ${m.name}`} onClick={() => turn.go(m)}>{m.switched_on ? "Switch off" : "Switch on"}</Button></li>)}</ul>
    </Section>
  );
}

function SalePanel({ id, club, onClose }: { id: string; club: Club; onClose: () => void }) {
  const [returning, setReturning] = useState(false), at = useWhen(), sells = useMay("desk.use");
  const sale = useQuery({ queryKey: ["sales", "one", id], queryFn: () => ask(api.GET("/v1/desk/sales/{id}", { params: { path: { id } } })) });
  const s = sale.data, h: Head | undefined = s;
  const left = s?.lines.some((l) => l.returned < l.quantity);
  return (
    <Panel title={h ? `${kinds[h.kind]} ${h.number}` : "Receipt"} about={h && at(h.created_at, club.time_zone)} follows onClose={onClose} foot={sells && h?.kind === "sale" && left && <Button onClick={() => setReturning(true)}>Return items</Button>}>
      {sale.error ? <Failed error={sale.error} again={() => sale.refetch()} /> : !s || !h ? <Loading rows={3} /> : (
        <>
          <Sum lines={[...s.lines.map((l): [React.ReactNode, string] => [<>{l.quantity > 1 && `${l.quantity} `}{l.name}{l.list_minor != null && <small>Member price, usually {money(l.list_minor, h.currency)}</small>}{l.off_reason && <small>{money(l.off_minor, h.currency)} off. {l.off_reason}</small>}{l.returned > 0 && <small>{many(l.returned, "returned", "returned")}</small>}</>, money(l.unit_minor * l.quantity - l.off_minor, h.currency)]), ...(h.tax_minor ? [["Tax", money(h.tax_minor, h.currency)] as [string, string]] : [])]} total={[h.kind === "return" ? "Given back" : "Total", money(h.total_minor, h.currency)]} />
          <Section title="Details"><Facts rows={[[h.kind === "return" ? "Given back as" : "Paid with", s.payments.map((p) => <span key={p.method + p.payer_id}>{p.name}{p.reference && ` ${p.reference}`}{p.payer && `, ${p.payer}`}</span>)], ["Member", h.person_id && <Link className="link" to={`/members/${h.person_id}`}>{h.person}</Link>], ["Reason", h.reason], ["By", h.by], ["Original sale", h.returns_id && <Link className="link" to={`/sales?own=1&search=${h.returns_number}&open=${h.returns_id}`}>Receipt {(h.returns_number!)}</Link>]]} /></Section>
        </>
      )}
      {returning && s && <Return sale={s} club={club} onClose={() => setReturning(false)} />}
    </Panel>
  );
}

function Return({ sale, club, onClose }: { sale: Schemas["Sale"]; club: Club; onClose: () => void }) {
  const { currency } = sale;
  usePoints(club.id);
  const client = useQueryClient(), by = useSession().data?.id ?? "";
  const [back, setBack] = useState<Record<string, number>>({});
  const [broken, setBroken] = useState(false);
  const [reason, setReason] = useState("");
  const [other, setOther] = useState(false);
  const its = useWay(club.id, sale.payments.filter((p) => p.payer_id).map((p) => ({ person_id: p.payer_id!, name: p.payer ?? "" })));
  // The part of a line that is left takes what rounding left over, so nothing is given back twice.
  const worth = (l: Schemas["SaleLine"]) => {
    const n = back[l.id] ?? 0, part = (of: number) => Math.floor((of * (l.returned + n)) / l.quantity) - Math.floor((of * l.returned) / l.quantity);
    return l.unit_minor * n - part(l.off_minor) + part(l.tax_minor);
  };
  const total = sale.lines.reduce((sum, l) => sum + worth(l), 0);
  // The way it was paid, as far as that goes, first to last.
  let still = total;
  const same = sale.payments.map((p) => { const part = Math.min(still, p.left_minor); still -= part; return { p, part }; }).filter((x) => x.part > 0);
  const elsewhere = other || still > 0;
  const payments = !total ? [] : elsewhere ? its.payment(total) ?? [] : same.map(({ p, part }) => ({ method: p.method, amount_minor: part, reference: p.reference ?? undefined, payer_id: p.payer_id ?? undefined }));
  const give = useChange(async (_: null, key) => sendReturn({ key, by, club: club.id, total, change: 0, of: sale.id, receipt: sale.number, back: { point_id: (await client.ensureQueryData(pointsOf(club.id)).catch(() => undefined))?.find((p) => p.kind === "desk")?.id, reason: reason.trim(), lines: Object.entries(back).filter(([, n]) => n > 0).map(([line_id, quantity]) => ({ line_id, quantity, to_shelf: !broken })), payments } }), {
    fresh: ["sales", "list", "stock", "drawers", "person"], done: (made) => { if (made) toast(`${money(total, currency)} given back.`); onClose(); },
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
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={!total} busy={give.busy}>Give back {money(total, currency)}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Drawers that did not hold what they should have, over every club in sight. */
function Differs({ club }: { club?: Club }) {
  const at = useWhen();
  const drawers = useQuery({ queryKey: ["drawers", club?.id, "differs"], queryFn: () => ask(api.GET("/v1/desk/drawers", { params: { query: { club_id: club?.id, differs: true } } })) });
  if (drawers.error) return <Failed error={drawers.error} again={() => drawers.refetch()} />;
  if (!drawers.data) return <Loading />;
  if (!drawers.data.length) return <p className="quiet">Every drawer that was counted held what it should have.</p>;
  return (
    <List label="Drawers that did not add up" first="Closed" rows={drawers.data} id={(d) => d.id} name={(d) => at(d.closed_at!, d.time_zone)} columns={[
      ...(club ? [] : [{ name: "Club", cell: (d: Drawer) => d.club }]), { name: "Drawer", cell: (d) => d.point }, { name: "Opened by", cell: (d) => d.opened_by }, { name: "Counted by", cell: (d) => d.closed_by }, { name: "Reason", cell: (d) => d.note },
      { name: "Expected", right: true, cell: (d) => money(d.expected_minor ?? 0, d.currency) }, { name: "Counted", right: true, cell: (d) => money(d.counted_minor ?? 0, d.currency) },
      { name: "Difference", right: true, phone: true, cell: (d) => { const off = (d.counted_minor ?? 0) - (d.expected_minor ?? 0); return <Problem>{money(Math.abs(off), d.currency)} {off < 0 ? "short" : "over"}</Problem>; } },
    ]} />
  );
}

function Drawers({ club, sells, all }: { club: Club; /** Whether they work at a desk. */ sells: boolean; /** Whether they see the drawers of everybody. */ all: boolean }) {
  const drawers = useDrawers(club.id);
  const desks = (usePoints(sells ? club.id : undefined).data ?? []).filter((p) => p.kind === "desk");
  const [at, setAt] = useState<{ id: string; name: string }>();
  if (drawers.error) return <Failed error={drawers.error} again={() => drawers.refetch()} />;
  if (!drawers.data) return <Loading />;
  const open = drawers.data.filter((d) => !d.closed_at), closed = drawers.data.filter((d) => d.closed_at);
  const since = (d: Schemas["Drawer"]) => `Open since ${when(d.opened_at, club.time_zone)}${all && d.opened_by ? `, ${d.opened_by}` : ""}`;
  return (
    <>
      <Section title="Now">
        <ul className="lines">
          {sells
            ? desks.map((p) => { const d = open.find((o) => o.point_id === p.id); return <li key={p.id}><span><strong>{p.name}</strong>{d ? <small>{since(d)}</small> : all && <small>Closed</small>}</span><Button small onClick={() => setAt(p)}>{d ? "Count and close" : "Open"}</Button></li>; })
            : open.map((d) => <li key={d.id}><span><strong>{d.point}</strong><small>{since(d)}</small></span></li>)}
        </ul>
        {!sells && !open.length && <p className="quiet">No drawer is open.</p>}
      </Section>
      {closed.length > 0 && (
        <Section title={all ? "Counted" : "Your earlier drawers"}>
          <List label="Counted drawers" first="Closed" rows={closed} id={(d) => d.id} name={(d) => when(d.closed_at!, club.time_zone)} sub={(d) => d.point} columns={[
            ...(all ? [{ name: "By", cell: (d: Drawer) => d.closed_by }] : []), { name: "Note", cell: (d) => d.note },
            { name: "Counted", right: true, phone: true, cell: (d) => { const off = (d.counted_minor ?? 0) - (d.expected_minor ?? 0); return <>{money(d.counted_minor ?? 0, d.currency)}<small>{off ? <Problem>{money(Math.abs(off), d.currency)} {off < 0 ? "short" : "over"}</Problem> : "Matches"}</small></>; } },
          ]} />
        </Section>
      )}
      {at && <DrawerDialog club={club} point={at} onClose={() => setAt(undefined)} />}
    </>
  );
}
