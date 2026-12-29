import { type ReactNode, useState } from "react";
import { Navigate, useParams, useSearchParams } from "react-router";
import { ago, count, date, every, local, money } from "../../format";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { Button, type Col, Empty, Failed, type FilterField, LinkButton, ListPage, Loading, Menu, Page, Panel, type View } from "../../ui";
import { draftWord, type Kind, newOne, pageOf, useAddress, useKinds } from "../content/data";
import { New } from "../content/dialogs";
import { Changed, club, options, useColumns, useCurrency } from "./shared";

/** One record of what a club sells, asks for or says. */
type Its = {
  id: string; kind: string; name: string; summary: string[]; where: string; state: "live" | "later" | "draft" | "gone"; draft: string | null;
  amount_minor: number | null; currency: string | null; every: string | null; starts_on: string | null; ends_on: string | null;
  members: number | null; billed_minor: number | null; changes_on: string | null; next_minor: number | null; changed_at: string; changed_by: string | null;
};
const states: Record<string, string> = { live: "Live", later: "Starts later", draft: "Draft", gone: "Not offered any more" };
const status = (r: Its) => (r.state === "draft" ? draftWord(r.draft ?? "writing") : r.draft ? `${states[r.state]}, ${r.draft === "writing" ? "has a draft" : `change ${draftWord(r.draft).toLowerCase()}`}` : states[r.state]);
const price = (r: Its) => (r.amount_minor === null || !r.currency ? null : `${money(r.amount_minor, r.currency)}${r.every && r.every !== "once" ? ` ${every[r.every] ?? ""}` : ""}`);
const next = (r: Its) => r.changes_on && `${r.next_minor === null || !r.currency ? "" : `${money(r.next_minor, r.currency)} from `}${date(r.changes_on)}`;

const where: Col<Its> = { key: "club", name: "Clubs", width: 185, sort: "club", cell: (r) => r.where, phone: "below" };
const cost: Col<Its> = { key: "price", name: "Price", width: 165, right: true, sort: "price", cell: price, phone: "right" };
const changing: Col<Its> = { key: "changes_on", name: "Next price", width: 220, sort: "changes_on", cell: next };
const said: Col<Its> = { key: "summary", name: "In short", width: 230, cell: (r) => r.summary.map(local).join(", ") };
const ends: Col<Its>[] = [
  { key: "state", name: "Status", width: 230, sort: "state", cell: (r) => <span className={r.state === "gone" || (r.state === "live" && !r.draft) ? "quiet" : "stands"}>{status(r)}</span>, phone: "below", small: (r) => (r.state === "live" && !r.draft ? null : <b>{status(r)}</b>) },
  { key: "changed_at", name: "Last change", width: 130, sort: "changed_at", cell: (r) => <Changed at={r.changed_at} /> },
  { key: "changed_by", name: "Changed by", width: 150, off: true, cell: (r) => r.changed_by },
];

/** A column can belong to one kind. */
type Told = Col<Its> & { only?: string };
type Asks = { page: string; title: string; noun: [string, string]; /** What the first column holds. */ first?: string; /** The kind the page opens on. Its other kinds follow, and all of them come last. */ opens?: string; ahead?: { name: string; to: string }[]; /** The button, where the word for one is not enough. */ add?: string; columns: Told[]; /** Views beside those of its kinds. */ views?: View[]; /** The kinds of the first view. All of them when it is left out. */ usual?: (k: Kind) => boolean; empty?: string };

/** What the rows of one kind are called: 400 plans, 30 cancellation rules. */
const called = (k: Kind, noun: [string, string]): [string, string] => { const one = k.name.toLowerCase(); return /^what|[ys]$/.test(one) ? noun : [one, `${one}s`]; };

/** The records of every kind that belongs on a page. An address from before a kind moved leads to where it is now. */
function Records(its: Asks) {
  const { kind: code } = useParams(), kinds = useKinds();
  if (kinds.error) return <Page title={its.title}><Failed error={kinds.error} again={() => kinds.refetch()} /></Page>;
  if (!kinds.data) return <Page title={its.title}><Loading rows={12} /></Page>;
  // Everything of the only kind of a page.
  if (code === "all") return <Rows {...its} here={kinds.data.filter((k) => pageOf(k) === its.page)} />;
  const here = kinds.data.filter((k) => pageOf(k) === its.page), kind = kinds.data.find((k) => k.code === code);
  if (code && !kind) return <Page title="Not found"><Empty title="There is nothing at this address" /></Page>;
  if (kind) return <Navigate to={here.length > 1 && here.includes(kind) ? `${its.page}?view=${kind.code}` : pageOf(kind)} replace />;
  return <Rows {...its} here={here} />;
}

function Rows({ page, title, noun, first = "Name", add: button = `New ${noun[0]}`, columns, views = [], usual = () => true, opens, ahead, empty, here }: Asks & { here: Kind[] }) {
  const [params] = useSearchParams(), address = useAddress(), scope = useScope(), writes = useMay("content.write"), currency = useCurrency();
  const [adding, setAdding] = useState<Kind>();
  const several = here.length > 1, seen = params.get("view"), kind = several ? here.find((k) => k.code === seen) ?? here.find((k) => k.code === opens && seen !== "all") : here[0];
  const words = new Map(here.map((k) => [k.code, k.name]));
  // The type says little where the page has said what it is in short.
  const mine = columns.filter((c) => !c.only || c.only === kind?.code), before = mine[0]?.key === "summary" ? 1 : 0;
  const all: Col<Its>[] = useColumns(several && !kind ? [...mine.slice(0, before), { key: "kind", name: "Type", width: 150, sort: "kind", cell: (r) => words.get(r.kind) }, ...mine.slice(before)] : mine);
  const each = several ? here.map((k, n) => ({ id: k.code, name: k.plural, later: n > 2 })) : [], every_: View = { id: "all", name: "All" };
  const line: View[] = opens ? [...each, ...views, every_] : [every_, ...each, ...views];
  // What is over is only shown to somebody who asks for it.
  const asked = [...params.getAll("where"), ...(views.find((v) => v.id === seen)?.where ?? [])].some((w) => w.startsWith("state:"));
  const always = [`kind:any:${(kind ? [kind] : here.filter(usual)).map((k) => k.code).join(",")}`, ...(asked ? [] : ["state:none:gone"])];
  const priced = columns.some((c) => c.key === "price");
  const fields: FilterField[] = [club, { key: "state", name: "Status", kind: "choice", options: options(states) }, { key: "draft", name: "Draft", kind: "choice", options: ["writing", "asked", "sent_back", "approved"].map((value) => ({ value, name: draftWord(value) })) }, ...(priced ? [{ key: "price", name: `Price, in ${currency}`, kind: "money" as const, currency, say: (m: number) => money(m, currency) }] : [])];
  const add = !writes || (kind ? [kind] : here).every((k) => k.ended) ? null : kind ? <Button kind="main" onClick={() => setAdding(kind)}>{newOne(kind)}</Button> : <Menu label={button} look="button main" words={button} items={here.map((k) => ({ name: k.name, do: () => setAdding(k) }))} />;
  const facts = (r: Its): [string, ReactNode][] => [["Price", price(r)], ["Next price", next(r)], ["Clubs", r.where], ["Status", status(r)], ["Members", r.members ? count(r.members) : null], ["Billed a month", r.billed_minor && r.currency ? money(r.billed_minor, r.currency) : null], ["In short", r.summary.map(local).join(", ")], ["Last change", `${ago(r.changed_at)}${r.changed_by ? `, ${r.changed_by}` : ""}`]];
  const only = scope.clubs.length === 1 ? scope.clubs[0]!.id : undefined;
  return (
    <>
      <ListPage<Its>
        key={page} list="content" title={title} noun={several && kind ? called(kind, noun) : noun} hint={first} sort="name,club" ahead={ahead} always={always} kinds={here.map((k) => k.code)} views={line} fields={fields} actions={add} first={{ name: first, width: 250, sort: "name", cell: (r) => r.name || `Unnamed ${words.get(r.kind)?.toLowerCase() ?? ""}` }}
        columns={all} to={(r) => address(r.kind, r.id)} empty={{ title: `No ${noun[1]} yet`, children: empty ?? kind?.about, action: add }}
        panel={(r, close) => <Panel key={r.id} title={r.name} about={words.get(r.kind)} to={address(r.kind, r.id)} follows onClose={close} foot={<LinkButton to={address(r.kind, r.id)}>{writes && !here.find((k) => k.code === r.kind)?.ended ? "Edit" : "Open"}</LinkButton>}><dl className="sheet-facts">{facts(r).filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl></Panel>}
      />
      {adding && <New kind={adding} start={only && adding.fields.some((f) => f.name === "clubs" && f.required) ? { clubs: [only] } : undefined} onClose={() => setAdding(undefined)} />}
    </>
  );
}

const later: View = { id: "later", name: "Starts later", where: ["state:any:later"] }, drafts: View = { id: "drafts", name: "Has a draft", where: ["draft:any:writing,asked,sent_back,approved"] };
const members: Told[] = [
  { key: "members", only: "plan", name: "Members", width: 105, right: true, sort: "members", cell: (r) => (r.members ? count(r.members) : null) },
  { key: "billed", only: "plan", name: "Billed a month", width: 150, right: true, sort: "billed", cell: (r) => (r.billed_minor && r.currency ? money(r.billed_minor, r.currency) : null) },
];
export const Sell = () => <Records page="/plans" title="Products" noun={["product", "products"]} opens="plan" usual={(k) => k.sold} columns={[cost, where, ...members, { ...changing, off: true }, { ...said, off: true }, ...ends]} empty="Memberships, session packs, services, fees and what the shop sells." />;
export const AllPrices = () => <Records page="/prices" title="Prices" noun={["price", "prices"]} first="Product" ahead={[{ name: "By product", to: "/prices" }]} views={[later, drafts]} columns={[
  cost, where, { key: "starts_on", name: "From", width: 120, sort: "starts_on", cell: (r) => r.starts_on && date(r.starts_on) }, { key: "ends_on", name: "Until", width: 120, sort: "ends_on", cell: (r) => r.ends_on && date(r.ends_on) }, { ...changing, off: true }, ...ends,
]} />;
export const Discounts = () => <Records page="/discounts" title="Discounts" noun={["discount", "discounts"]} views={[later, drafts]} columns={[said, where, ...ends]} />;
export const TaxCodes = () => <Records page="/settings/tax-codes" title="Tax and account codes" noun={["code", "codes"]} columns={[said, ...ends]} />;
export const Rules = () => <Records page="/rules" title="Policies" noun={["policy", "policies"]} columns={[{ ...said, width: 290 }, where, ...ends]} empty="What a freeze, a cancellation, a booking and an unpaid balance follow." />;
/** Papers and messages have pages of their own. What was written here before can be read, and nobody changes it. */
export const Kept = () => <Records page="/kept" title="Kept to read" noun={["record", "records"]} columns={[where, ...ends, { ...said, off: true }]} empty="Papers are written under Signatures, and messages under Messages." />;
