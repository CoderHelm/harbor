import { memo, type CSSProperties } from "react";
import { clock, clockOf, edges, endOf, type Session, startOf } from "../plan";

export type Kinds = Map<string, { name: string; color: number }>;

/** What is wrong with a class in words, worst first. */
export function wrongWith(s: Session): string | null {
  if (s.state === "cancelled") return "Cancelled";
  if (s.closed) return "Room closed";
  if (s.needs_coach && !s.staff.length) return "No coach";
  return s.staff.some((x) => x.cover_id || x.away) ? "Needs cover" : null;
}
export const people = (s: Session) => (s.state === "cancelled" ? "" : `${s.taken}/${s.capacity}${s.waiting ? `, ${s.waiting} waiting` : ""}`);
/** The same in as few signs as fit. Who waits says as well that it is full. */
export const shortly = (s: Session) => (s.state === "cancelled" ? "" : s.waiting ? `${s.waiting} waiting` : `${s.taken}/${s.capacity}`);
export const coachOf = (s: Session) => s.staff.map((x) => x.name).join(", ");

/** Where a line is short: 6:15a. Clocks of 24 hours stay as they are. */
export const brief = (local: string) => clockOf(local).replace(/\s([AP])M$/i, (_, x: string) => x.toLowerCase());
/** The long word where there is room for it, or else the short one. */
export const Word = ({ long, short }: { long: string; short: string }) => <><span className="cal-long">{long}</span><span className="cal-short">{short}</span></>;

/** Everything about a class, for somebody who hears the page. The name of its button is what can be seen, so that it can be said to press it. */
export function said(s: Session, kinds: Kinds) {
  return [
    s.name, `${clockOf(s.starts_local)} to ${clock(endOf(s) % 1440)}`, s.space ?? "No room", coachOf(s) || null, wrongWith(s), s.state === "planned" ? "Not published" : null,
    s.state === "cancelled" ? null : `${s.taken} of ${s.capacity} booked`, s.waiting ? `${s.waiting} waiting` : null, kinds.get(s.group_id)?.name,
    ...(s.space && s.state !== "cancelled" ? edges(s, "this class") : []).map((e) => e.says),
  ].filter(Boolean).join(", ");
}

type Props = { s: Session; kinds: Kinds; style: CSSProperties; /** How many lines of words fit. */ lines: number; width: number; /** What the column does not say already. */ tells: "room" | "coach"; past: boolean; open: boolean; stop: boolean; chosen: boolean; /** The column it stands in. */ of: string };

/** One class, as tall as it is long. It says as much as it has room for, and what is wrong comes before anything else. */
export const Block = memo(function Block({ s, kinds, style, lines, width, tells, past, open, stop, chosen, of }: Props) {
  const live = s.state !== "cancelled", wrong = live && !past ? wrongWith(s) : null, note = wrong ?? (s.state === "planned" ? "Not published" : null);
  const more = tells === "room" ? s.space ?? "No room" : coachOf(s), at = width < 150 ? brief(s.starts_local) : clockOf(s.starts_local);
  const number = live && <span className={s.taken >= s.capacity ? "cal-count full" : "cal-count"}>{width > 168 ? people(s) : shortly(s)}</span>;
  // Side by side where both fit, or else under one another.
  const beside = width > 112;
  const rows = [
    note && <span className="cal-line" key="note">{wrong ? <em>{wrong}</em> : <span>{note}</span>}</span>,
    <span className="cal-line" key="at"><span>{at}</span>{beside && number}</span>,
    !beside && number && <span className="cal-line" key="number">{number}</span>,
    more && <span className="cal-line" key="more"><span>{more}</span></span>,
  ].filter(Boolean).slice(0, lines - 1);
  return (
    <button
      type="button" data-id={s.id} data-of={of} aria-pressed={chosen || undefined} tabIndex={stop ? 0 : -1} aria-description={said(s, kinds)} aria-current={open || undefined} style={style}
      className={`cal-block kind-${kinds.get(s.group_id)?.color ?? 0} ${s.state}${past ? " past" : ""}${wrong ? " needs" : ""}`}
    >
      <span className="cal-line"><b>{s.name}</b>{lines === 1 && beside && (wrong ? <em>{wrong}</em> : number)}</span>
      {rows}
    </button>
  );
});

export const isPast = (s: Session, now: number) => endOf(s) <= now;
export const minuteOfDay = (s: Session) => startOf(s) % 1440;
