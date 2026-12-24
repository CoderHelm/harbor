import { lanes } from "../plan";

export type Span = { from: number; to: number };
export type Put<T> = { item: T; lane: number; of: number; /** The strip stands beside it. */ tight?: boolean };
/** What begins in an hour and had no room beside the others. */
export type Rest<T> = Span & { items: T[] };

/** Puts what is on at one time side by side, and no more than can be read. What is left over is counted by the hour, in a narrow strip at the end. */
export function sideBySide<T>(items: T[], span: (x: T) => Span, most: number): { put: Put<T>[]; rest: Rest<T>[] } {
  const found = lanes(items, (x) => span(x).from, (x) => span(x).to), put: Put<T>[] = [], rest: Rest<T>[] = [];
  for (const [item, { lane, of }] of found) {
    if (of <= most) { put.push({ item, lane, of }); continue; }
    if (lane < most) { put.push({ item, lane, of: most, tight: true }); continue; }
    const hour = Math.floor(span(item).from / 60) * 60, same = rest.find((r) => r.from === hour);
    if (same) same.items.push(item); else rest.push({ from: hour, to: hour + 60, items: [item] });
  }
  return { put, rest };
}

/** The first and the last of a row of equal parts that can be seen, with a few to spare so that a fast hand never sees a gap. */
export function inSight(at: number, room: number, each: number, all: number, spare = 3): [number, number] {
  return [Math.max(0, Math.floor(at / each) - spare), Math.min(all, Math.ceil((at + room) / each) + spare)];
}

export function grouped<T, K>(items: T[], by: (x: T) => K): Map<K, T[]> {
  const out = new Map<K, T[]>();
  for (const x of items) { const k = by(x), its = out.get(k); if (its) its.push(x); else out.set(k, [x]); }
  return out;
}
