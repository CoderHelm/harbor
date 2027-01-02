import { useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import api, { ask, read, type Schemas } from "../../api";
import { date, money } from "../../format";
import type { Find } from "../../lists";

export type Kind = Schemas["ContentKind"];
export type Field = Schemas["ContentField"];
export type Item = Schemas["Content"];
export type Row = Schemas["ContentRow"];
export type Version = Schemas["ContentVersion"];
export type Change = Schemas["ContentChange"];
export type Values = Record<string, unknown>;
export type Money = { amount_minor: number; currency: string };
export type Span = { text: string; bold?: boolean; italic?: boolean; link?: string };
export type Block =
  | { type: "text" | "heading" | "subheading" | "quote"; text: Span[] }
  | { type: "list" | "numbers"; items: Span[][] }
  | { type: "image"; image: string; caption?: string }
  | { type: "line" };

/** What the menu calls a kind, where the server's words are longer. */
const called: Record<string, Partial<Kind>> = {
  offer: { name: "Discount", plural: "Discounts" }, account_map: { name: "Tax and account code", plural: "Tax and account codes" }, message: { name: "Automatic message", plural: "Automatic messages" },
  requirement: { plural: "Signature rules" }, entitlement: { plural: "Includes" }, club_details: { name: "Club hours", plural: "Club hours" },
};
const inMenuWords = (kinds: Kind[]) => kinds.map((k) => ({ ...k, ...called[k.code] }));
export const useKinds = (on = true) => useQuery({ enabled: on, queryKey: ["content-kinds"], queryFn: () => ask(api.GET("/v1/content/kinds")), staleTime: Infinity, select: inMenuWords });
export const useItems = (kind: string | undefined, on = true) =>
  useQuery({ queryKey: ["content", "all", kind], queryFn: () => ask(api.GET("/v1/content", { params: { query: { kind, limit: 500 } } })), enabled: on, staleTime: 30_000 });

/** Finds records of some kinds for a picker, however many there are, also those that are not published yet. */
export const records = (...kinds: string[]): Find => ({
  key: ["find", "content", ...kinds],
  get: async ({ search, ids }) => {
    const its = await read<{ rows: { id: string; name: string; where: string }[]; next: string | null }>("/v1/content/page", { where: ids ? [`id:any:${ids.join(",")}`] : [`kind:any:${kinds.join(",")}`, "state:none:gone"], search: ids ? undefined : search, sort: "name", limit: 50 });
    return { rows: its.rows.map((r) => ({ id: r.id, name: r.name, detail: kinds.includes("plan") ? r.where : undefined })), more: its.next !== null };
  },
});

/** The kinds with a page of their own. The others share the page of their section. */
const own: Record<string, string> = { price: "/prices", offer: "/discounts", account_map: "/settings/tax-codes", message: "/kept", club_details: "/settings/club-hours" };
const pages: Record<string, string> = { sell: "/plans", rules: "/rules", paperwork: "/kept" };
/** Add a plan, Add an add-on, and Add what it lets you do. */
export const newOne = (kind: Kind) => {
  const name = kind.code === "account_map" ? "code" : kind.name.toLowerCase();
  return `Add ${/^what|s$/.test(name) ? "" : /^[aeiou]/.test(name) ? "an " : "a "}${name}`;
};
/** The page a kind is listed on. A new kind finds its place by its section. */
export const pageOf = (kind: Kind) => own[kind.code] ?? pages[kind.section] ?? "/plans";

/** Where a record is opened. */
export function useAddress(on = true) {
  const kinds = useKinds(on).data;
  return (kind: string, id: string, view = "") => {
    const k = kinds?.find((x) => x.code === kind);
    return `${k ? pageOf(k) : "/plans"}/${kind}/${id}${view && `/${view}`}`;
  };
}

/** Opens a page at its top, with its name read out, once it is there. */
export function useTop(there = true) {
  useEffect(() => {
    if (!there || window.location.hash) return;
    window.scrollTo(0, 0);
    document.querySelector<HTMLElement>("h1")?.focus({ preventScroll: true });
  }, [there]);
}

export const image = (id: string, width = 800) => `/v1/content/images/${id}/${width}`;
export const same = (a: unknown, b: unknown): boolean => order(a) === order(b);
/** Fields may come back in another order than they were sent, and texts without the space at their ends. */
const order = (v: unknown): string =>
  JSON.stringify(v ?? null, (_, x: unknown) => (typeof x === "string" ? x.trim() : x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => (a < b ? -1 : 1))) : x));

export const shown = (f: Field, values: Values) => {
  if (!f.show_when) return true;
  const v = values[f.show_when.field];
  return f.show_when.is.includes(typeof v === "boolean" ? (v ? "yes" : "no") : String(v ?? ""));
};

export const clubNames = (ids: string[], clubs: Schemas["Club"][] | undefined) => {
  if (!ids.length) return "All clubs";
  const names = ids.map((id) => short(clubs?.find((c) => c.id === id)?.name ?? "A closed club", clubs));
  return names.length > 2 ? `${names[0]} and ${names.length - 1} more` : names.join(" and ");
};
/** Clubs of one group often start with the same word. It says nothing in a list of them. */
export const short = (name: string, clubs: Schemas["Club"][] | undefined) => {
  const first = name.split(" ")[0] ?? "";
  return clubs && clubs.length > 1 && name !== first && clubs.every((c) => c.name.startsWith(`${first} `)) ? name.slice(first.length + 1) : name;
};

const drafts: Record<string, string> = { writing: "Draft", asked: "Waits for review", sent_back: "Sent back", approved: "Approved" };
export const draftWord = (status: string) => drafts[status] ?? status;

/** How a record stands, and what is on its way to it. */
export function standing(row: Pick<Row, "live" | "next_on" | "draft" | "not_applied">): [word: string, coming?: string] {
  const next = row.next_on ? `${row.live ? "Changes" : "Starts"} ${date(row.next_on)}` : undefined;
  if (row.draft) return row.live ? ["Live", row.draft === "writing" ? "Has a draft" : `Change ${draftWord(row.draft).toLowerCase()}`] : [next ?? draftWord(row.draft), next && draftWord(row.draft)];
  if (row.live) return ["Live", next];
  return [next ?? (row.not_applied ? "Not applied yet" : "Not offered any more")];
}

/** A name inside a sentence or a list of names. */
export const inside = (name: string) => name.slice(0, 1).toLowerCase() + name.slice(1);

/** What there is to say about a record, in one line. */
export const listed = (parts: string[]) => parts.filter(Boolean).map((p, n) => (n && p === "All clubs" ? "all clubs" : p)).join(", ");

export const price = (m: Money) => money(m.amount_minor, m.currency);
export const plain = (spans: Span[]) => spans.map((s) => s.text).join("");

/** The currency of the chosen clubs. Without any it is that of all clubs, and unknown where they have several. */
export const currencyOf = (clubs: { id: string; currency: string }[], chosen: unknown) => {
  const ids = Array.isArray(chosen) ? chosen : [], all = new Set((ids.length ? clubs.filter((c) => ids.includes(c.id)) : clubs).map((c) => c.currency));
  return all.size === 1 ? [...all][0] : undefined;
};

/** What to say at an amount that is in another currency than the clubs it is for. `path` is where it stands in the record. */
export function otherCurrency(clubs: { id: string; currency: string }[], values: Values, path: string) {
  const [first, n, inner] = path.split(".") as [string, string?, string?], lines = (values[first] ?? []) as Values[];
  const row = inner ? lines[Number(n)] : values, field = inner ?? first, sum = row?.[field] as Money | undefined;
  if (!sum || typeof sum !== "object" || !("amount_minor" in sum)) return undefined;
  const chosen = ((inner ? row!.clubs : values.clubs) as string[] | undefined) ?? [];
  if (inner && !chosen.length) return undefined;
  // A plan may write the same amount again for some of its clubs.
  const own = inner ? [] : ((values.at_clubs ?? []) as Values[]).filter((l) => l[field]).flatMap((l) => (l.clubs ?? []) as string[]);
  const others = new Set(clubs.filter((c) => (!chosen.length || chosen.includes(c.id)) && !own.includes(c.id)).map((c) => c.currency));
  if (![...others].some((c) => c !== sum.currency)) return undefined;
  if (others.size === 1) return `This amount is in ${sum.currency}, and the clubs chosen use ${[...others][0]}. Write the amount again.`;
  others.delete(sum.currency);
  const left = [...others].sort().join(" and ");
  return field === "joining_fee" && !inner ? `Some clubs use ${left}. Write their amount under Other terms at some clubs.` : `Some of the clubs use ${left}. Make one for each currency.`;
}

/** Lowest to highest, when a thing does not cost the same at every club. */
export function range(prices: Schemas["ContentAmountAt"][]) {
  const [first] = prices;
  if (!first) return "";
  const same = prices.filter((p) => p.currency === first.currency).map((p) => p.amount_minor);
  const low = Math.min(...same), high = Math.max(...same);
  return low === high ? money(low, first.currency) : `${money(low, first.currency)} to ${money(high, first.currency)}`;
}

/** The words of two texts, marked as kept, added or taken out. */
export function words(before: string, after: string): ["same" | "in" | "out", string][] {
  const a = before.split(/(\s+)/), b = after.split(/(\s+)/);
  if (a.length * b.length > 4_000_000) return [["out", before], ["in", after]];
  const best = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) best[i]![j] = a[i] === b[j] ? best[i + 1]![j + 1]! + 1 : Math.max(best[i + 1]![j]!, best[i]![j + 1]!);
  const out: ["same" | "in" | "out", string][] = [];
  const put = (how: "same" | "in" | "out", word: string) => {
    const last = out.at(-1);
    if (last?.[0] === how) last[1] += word;
    else out.push([how, word]);
  };
  let i = 0, j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) { put("same", a[i++]!); j++; }
    else if (j >= b.length || (i < a.length && best[i + 1]![j]! >= best[i]![j + 1]!)) put("out", a[i++]!);
    else put("in", b[j++]!);
  }
  return out;
}
