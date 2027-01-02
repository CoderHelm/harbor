import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useReducer, useRef } from "react";
import { Failure, read, unknown } from "./api";

export type Money = { currency: string; amount_minor: number };
export type Total = { count: number; exact: boolean };
/** One page of any list, as the server gives it. */
export type Answer<T> = { rows: T[]; next: string | null; prev?: string | null; total: Total | null; sums?: Record<string, Money[]> | null; /** They take longer than the rows, and are asked for by themselves. */ sums_later?: boolean };
type Mark = { position: number; value: string; after: string | null };
type Marks = { exact: boolean; marks: Mark[] };
/** What is asked of a list. All of it stands in the address of the page as well. */
export type Question = { scope?: string; search?: string; where?: string[]; sort?: string };

export const PAGE = 100;
type Block<T> = { at: number; rows: T[]; next: string | null; prev: string | null };
type Kept<T> = { blocks: Block<T>[]; total: Total; sums?: Record<string, Money[]> | null; /** Why there are no sums. */ adding?: "wait" | "many" | "failed"; marks?: Mark[] };

/** Asks a list for a part. Every list has both, so a server that does not know them, or takes the word for an id, is still the one of before an update. It is asked again until the new one answers. */
const askList = <T>(name: string, what: "page" | "marks", ask: Parameters<typeof read>[1]) => read<T>(`/v1/${name}/${what}`, ask).catch((e: unknown) => {
  throw unknown(e) || (e instanceof Failure && (e.status === 404 || (e.status === 400 && !e.kind))) ? new Failure("Harbor is being updated. Try again in a minute.", 404, null, "older", 3) : e;
});

/** Blocks that touch become one, so a row is always at one place. */
function join<T>(blocks: Block<T>[], more: Block<T>): Block<T>[] {
  const out: Block<T>[] = [];
  for (const b of [...blocks, more].sort((a, z) => a.at - z.at)) {
    const last = out.at(-1), end = last ? last.at + last.rows.length : -1;
    if (last && b.at <= end) {
      const over = end - b.at;
      if (over < b.rows.length) { last.rows = [...last.rows, ...b.rows.slice(over)]; last.next = b.next; }
    } else out.push({ ...b });
  }
  return out;
}

/**
 * A list of any length. It holds only what was looked at, and knows the place of each row in the whole.
 * While a new question is on its way the old rows stay, and `busy` says so.
 */
export function useList<T extends { id: string }>(name: string, question: Question, on = true) {
  const client = useQueryClient();
  const key = JSON.stringify([name, question.scope, question.search, question.where, question.sort]);
  const params = useMemo(() => { const [, scope, search, where, sort] = JSON.parse(key) as [string, string?, string?, string[]?, string?]; return { scope: scope ?? undefined, search: search ?? undefined, where: where ?? undefined, sort: sort ?? undefined }; }, [key]);
  const kept = useRef(new Map<string, Kept<T>>()).current;
  const asked = useRef(new Set<string>()).current;
  const failed = useRef<{ key: string; error: unknown } | undefined>(undefined);
  const shown = useRef(key), now = useRef(key), adds = useRef({});
  const [, draw] = useReducer((n: number) => n + 1, 0);
  now.current = key;

  const get = useCallback(async (id: string, extra: Record<string, string>, put: (a: Answer<T>, was?: Kept<T>) => Kept<T> | undefined) => {
    const ask = `${key} ${id}`;
    if (asked.has(ask)) return;
    asked.add(ask);
    try {
      const a = await client.fetchQuery({ queryKey: ["list", name, params, id], queryFn: () => askList<Answer<T>>(name, "page", { ...params, ...extra, limit: PAGE }), staleTime: 15_000 });
      const next = put(a, kept.get(key));
      if (next) kept.set(key, next);
      if (failed.current?.key === key) failed.current = undefined;
    } catch (error) {
      failed.current = { key, error };
    } finally {
      asked.delete(ask);
      if (now.current === key) draw();
    }
  }, [asked, client, key, kept, name, params]);

  const marks = useCallback(() => client.fetchQuery({ queryKey: ["list", name, params, "marks"], queryFn: () => askList<Marks>(name, "marks", params), staleTime: 60_000 }).then((m) => m.marks), [client, name, params]);
  const top = (a: Answer<T>): Kept<T> => ({ blocks: [{ at: 0, rows: a.rows, next: a.next, prev: null }], total: a.total ?? { count: a.rows.length, exact: a.next === null }, sums: a.sums, adding: a.sums_later && !a.sums ? "wait" : undefined });
  const add = useCallback(() => {
    // Of two at once only the later one counts. The earlier one may be from before a payment.
    const mine = adds.current = {}, queryKey = ["list", name, params, "sums"];
    const put = (more: Partial<Kept<T>>) => {
      const was = kept.get(key);
      if (adds.current !== mine || !was) return;
      kept.set(key, { ...was, ...more });
      if (now.current === key) draw();
    };
    void client.cancelQueries({ queryKey })
      .then(() => client.fetchQuery({ queryKey, queryFn: () => askList<Answer<T>>(name, "page", { ...params, only: "sums" }), staleTime: 15_000 }))
      .then((a) => put({ sums: a.sums, adding: a.sums ? undefined : "many", ...(a.total && { total: a.total }) }), () => put({ sums: undefined, adding: "failed" }));
  }, [client, key, kept, name, params]);
  const start = useCallback(() => get("first", {}, (a, was) => {
    const fresh = top(a);
    if (a.sums_later) add();
    // Rows further down stay only while the first page is the one they were read with.
    const same = was && (was.total.count === fresh.total.count || !was.total.exact || !fresh.total.exact) && was.blocks[0]?.rows[0]?.id === a.rows[0]?.id;
    return same ? { ...was, blocks: was.blocks.map((b, i) => (i ? b : { ...b, rows: [...a.rows, ...b.rows.slice(a.rows.length)] })), total: was.total.exact && !fresh.total.exact ? was.total : fresh.total, sums: fresh.sums, adding: fresh.adding } : fresh;
  }), [add, get]);

  const before = client.getQueryData<Answer<T>>(["list", name, params, "first"]);
  if (before && !kept.has(key)) kept.set(key, top(before));
  useEffect(() => { if (on) void start(); }, [start, on]);
  // Something was changed elsewhere, such as a payment taken in the panel. The first page comes again, and the rest when it is looked at.
  useEffect(() => client.getQueryCache().subscribe((e) => {
    if (!on || e.type !== "updated" || e.action.type !== "invalidate" || JSON.stringify(e.query.queryKey) !== JSON.stringify(["list", name, params, "first"])) return;
    for (const k of kept.keys()) if (k !== key) kept.delete(k);
    void get("first", {}, (a) => { if (a.sums_later) add(); return top(a); });
  }), [add, client, get, kept, key, name, on, params]);

  if (kept.has(key)) shown.current = key;
  const list = kept.get(shown.current);

  /** Marks the part between two marks once more, so that a jump lands within a page of its row. */
  const within = useCallback(async (mark: Mark, next?: Mark) => {
    const m = await askList<Marks>(name, "marks", { ...params, after: mark.after ?? undefined, until: next?.after ?? undefined });
    const fine = m.marks.map((x, i) => ({ ...x, after: i ? x.after : mark.after, position: mark.position + x.position })), was = kept.get(key);
    if (was?.marks) kept.set(key, { ...was, marks: [...was.marks.filter((x) => x.after !== mark.after), ...fine].sort((x, y) => x.position - y.position) });
    return fine;
  }, [kept, key, name, params]);

  /** Brings the rows from `from` to `to`. */
  const need = useCallback((from: number, to: number) => {
    const its = kept.get(key);
    if (!its) return;
    const end = Math.min(to, its.total.count - 1);
    let first = Math.max(0, from);
    for (const b of its.blocks) if (first >= b.at && first < b.at + b.rows.length) first = b.at + b.rows.length;
    if (first > end) return;
    const add = (at: (a: Answer<T>) => number, prev: string | null) => (a: Answer<T>, was?: Kept<T>) =>
      was && { ...was, blocks: join(was.blocks, { at: at(a), rows: a.rows, next: a.next, prev: a.prev ?? prev }), total: a.next === null ? { ...was.total, count: at(a) + a.rows.length } : was.total };
    const above = its.blocks.find((b) => b.at + b.rows.length === first);
    if (above?.next) return void get(`after ${above.next}`, { after: above.next }, add(() => first, above.next));
    const below = its.blocks.find((b) => b.at > first && b.at <= end + 1);
    if (below?.prev) return void get(`before ${below.prev}`, { before: below.prev }, add((a) => Math.max(0, below.at - a.rows.length), null));
    if (!its.marks) return void marks().then((m) => { const was = kept.get(key); if (was) kept.set(key, { ...was, marks: m }); if (now.current === key) draw(); }, () => undefined);
    const mark = its.marks.findLast((m) => m.position <= first);
    // In a long list the marks lie far apart. Then the part between two of them is marked once more.
    const next = its.marks[its.marks.indexOf(mark!) + 1], far = (next?.position ?? its.total.count) - (mark?.position ?? 0) > PAGE;
    const part = `part ${key} ${mark?.after} ${next?.after}`;
    if (mark && far && !asked.has(part)) {
      asked.add(part);
      // When it fails the part stays noted, and the rows come from the mark before.
      return void within(mark, next).catch(() => undefined).finally(() => { if (now.current === key) draw(); });
    }
    if (mark?.after) void get(`after ${mark.after}`, { after: mark.after }, add(() => mark.position, mark.after));
  }, [asked, get, kept, key, marks, within]);

  return {
    row: (n: number): T | undefined => { const b = list?.blocks.find((x) => n >= x.at && n < x.at + x.rows.length); return b?.rows[n - b.at]; },
    need, total: list?.total, sums: list?.sums, adding: list?.adding, add,
    /** The marks of the list, for the scroll bar: a jump lands on one of them. */
    markAt: (n: number) => list?.marks?.findLast((m) => m.position <= n)?.position,
    /** The place where a letter, a day or an amount begins. */
    placeOf: async (value: string) => {
      const all = kept.get(key)?.marks ?? await marks(), was = kept.get(key), down = params.sort?.startsWith("-") ? -1 : 1;
      if (was && !was.marks) kept.set(key, { ...was, marks: all });
      const before = (in_: Mark[]) => { const past = in_.findIndex((m, i) => i > 0 && m.value.localeCompare(value, undefined, { sensitivity: "base", numeric: true }) * down >= 0); return past < 0 ? in_.length - 1 : past - 1; };
      const n = before(all), next = all[n + 1], fine = (next?.position ?? was?.total.count ?? 0) - (all[n]?.position ?? 0) > PAGE ? await within(all[n]!, next).catch(() => [all[n]!]) : [all[n]!];
      const mark = fine[before(fine)] ?? all[n]!;
      const ask = (extra: Record<string, string | undefined>, limit: number) => askList<Answer<T>>(name, "page", { ...params, ...extra, limit });
      const [first, page] = await Promise.all([ask({ starts: value }, 1), ask({ after: mark.after ?? undefined }, 200)]);
      return mark.position + Math.max(0, page.rows.findIndex((r) => r.id === first.rows[0]?.id));
    },
    /** Which question the rows in sight answer. */ answers: shown.current, ready: list !== undefined,
    busy: on && shown.current !== key && failed.current?.key !== key,
    error: failed.current?.key === key ? failed.current.error : undefined,
    again: () => { failed.current = undefined; draw(); void start(); },
    loaded: () => list?.blocks.flatMap((b) => b.rows) ?? [],
  };
}
type Whole<T extends { id: string }> = ReturnType<typeof useList<T>>;
/** What a table shows. Rows the page has already come with their sums or have none, so nothing is added up later. */
export type List<T extends { id: string }> = Omit<Whole<T>, "adding" | "add"> & Partial<Pick<Whole<T>, "adding" | "add">>;

/** One found by a picker. `number` and `detail` tell two with one name apart. */
export type Found = { id: string; name: string; number?: string | null; detail?: string | null; /** Such as "Free". */ state?: string | null; /** Why it is no good choice. */ problem?: string | null; group?: string | null; /** It can be chosen, and the server wants to know why. */ asks_reason?: boolean; /** False when the server would refuse it. */ can?: boolean };
export type Finding = { rows: Found[]; more?: boolean };
export type Find = { key: unknown[]; get: (q: { search: string; ids?: string[] }) => Promise<Finding> };

/** Finds things of one kind on the server, for a picker. `about` is what the choice is for, such as the club and the hour of a class. */
export const find = (what: string, about: Record<string, string | number | undefined> = {}): Find => ({
  key: ["find", what, about],
  get: ({ search, ids }) => read<Finding>(`/v1/find/${what}`, ids ? { ids: ids.join(",") } : { ...about, search, limit: 30 }),
});
/** The same from what the page has already. */
export const among = (key: string, rows: Found[]): Find => ({
  key: ["among", key, rows.length],
  get: async ({ search, ids }) => {
    if (ids) return { rows: rows.filter((r) => ids.includes(r.id)) };
    const words = search.toLowerCase().split(/\s+/).filter(Boolean);
    const all = rows.filter((r) => words.every((w) => `${r.name} ${r.number ?? ""} ${r.detail ?? ""}`.toLowerCase().includes(w)));
    return { rows: all.slice(0, 50), more: all.length > 50 };
  },
});
