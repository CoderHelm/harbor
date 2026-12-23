import { type KeyboardEvent, type ReactNode, useEffect, useId, useRef, useState } from "react";
import { useToday } from "../club";
import { date, month, weekdayDate } from "../format";
import { IconButton } from "./button";
import { addDays, addMonths, readDate, weekdayOf } from "./dates";
import { Labelled } from "./field";
import { Pop } from "./pop";

type Limits = { min?: string; max?: string; /** Why a day cannot be chosen, or nothing when it can. */ why?: (day: string) => string | undefined };
const refuse = (day: string, { min, max, why }: Limits) => (min && day < min ? `The first day is ${date(min)}.` : max && day > max ? `The last day is ${date(max)}.` : why?.(day));

/**
 * A day, typed the way people say it, or picked from a calendar. In a form, `name` sends it as 2030-01-31.
 * `known` is for days people know by heart, such as a birth date: no calendar, and it lies in the past.
 */
export function DateField({ label, hint, error, optional, quiet, name, value, start, onChange, known, quick = [], from: given, ...limits }: Limits & {
  label: ReactNode; hint?: ReactNode; error?: string; optional?: boolean; /** In a row of filters the label is only said, and this stands in the empty field. */ quiet?: string; name?: string; value?: string | null; /** What it holds at first, in a form that keeps its own values. */ start?: string | null;
  onChange?: (day: string | null) => void; known?: boolean; quick?: { name: string; day: string }[]; /** Today at the club it is about, when that is another than the one chosen at the top. */ from?: string;
}) {
  const here = useToday(), from = given ?? here;
  const [own, setOwn] = useState<string | null>(start ?? null);
  const day = value === undefined ? own : value;
  const [text, setText] = useState(day ? date(day) : "");
  const [typed, setTyped] = useState(false);
  const [left, setLeft] = useState(false);
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLSpanElement>(null);
  useEffect(() => { if (!typed) setText(day ? date(day) : ""); }, [day, typed]);
  const set = (next: string | null) => { setOwn(next); if (next !== day) onChange?.(next); };
  const write = (t: string) => { setTyped(true); setText(t); const read = readDate(t, from, known); set(read && !refuse(read, limits) ? read : null); };
  const read = text.trim() ? readDate(text, from, known) : undefined;
  const wrong = !text.trim() || !typed || !left ? undefined : !read ? `Write a day, such as ${date("2030-01-03")}.` : refuse(read, limits);
  const choose = (next: string) => { setTyped(false); setLeft(false); setText(date(next)); set(next); };
  return (
    <Labelled label={label} optional={optional} quiet={quiet !== undefined} error={error ?? wrong} hint={typed && !left && read && !refuse(read, limits) ? weekdayDate(read) : hint ?? (known ? `Such as ${date("1990-01-03")}.` : undefined)}>
      {(its) => (
        <>
          <span className="date-field" ref={wrap}>
            <input
              {...its} placeholder={quiet} value={text} autoComplete="off" spellCheck={false} onChange={(e) => write(e.target.value)}
              onBlur={() => { setLeft(true); if (read && !refuse(read, limits)) { setTyped(false); setText(date(read)); } }}
              onFocus={() => setLeft(false)}
              onKeyDown={(e) => { if (e.key === "ArrowDown" && e.altKey && !known) { e.preventDefault(); setOpen(true); } }}
            />
            {!known && <IconButton icon="calendar" label="Open the calendar" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)} />}
            {name && <input type="hidden" name={name} value={day ?? (typed && text.trim() ? text.trim() : "")} />}
          </span>
          {quick.length > 0 && <span className="quick">{quick.map((q) => <button key={q.day} type="button" className="link" disabled={Boolean(refuse(q.day, limits))} onClick={() => choose(q.day)}>{q.name}</button>)}</span>}
          {open && <Calendar at={wrap} day={day ?? from} chosen={day} today={from} {...limits} onChoose={(d) => { choose(d); setOpen(false); wrap.current?.querySelector("input")?.focus(); }} onClose={() => { setOpen(false); wrap.current?.querySelector("button")?.focus(); }} onLeave={() => setOpen(false)} />}
        </>
      )}
    </Labelled>
  );
}

/** What day a week starts on where the reader is. 0 is Sunday. */
const firstDay = () => {
  const locale = new Intl.Locale(navigator.language) as Intl.Locale & { getWeekInfo?: () => { firstDay: number }; weekInfo?: { firstDay: number } };
  return ((locale.getWeekInfo?.() ?? locale.weekInfo)?.firstDay ?? 1) % 7;
};
const dayName = (n: number, width: "short" | "long") => new Intl.DateTimeFormat(undefined, { weekday: width, timeZone: "UTC" }).format(Date.UTC(1970, 0, 4 + n));

/** Arrows move a day or a week, Page Up and Page Down a month, Home and End to the ends of the week. */
function Calendar({ at, day, chosen, today: now, onChoose, onClose, onLeave, ...limits }: Limits & { at: React.RefObject<HTMLElement | null>; day: string; chosen: string | null; today: string; onChoose: (day: string) => void; onClose: () => void; onLeave: () => void }) {
  const [hand, setHand] = useState(day);
  const moved = useRef(true);
  const id = useId();
  const box = useRef<HTMLTableElement>(null);
  useEffect(() => { if (moved.current) box.current?.querySelector<HTMLElement>("[tabindex='0']")?.focus(); moved.current = false; }, [hand]);
  const first = `${hand.slice(0, 8)}01`, week = firstDay();
  const begin = addDays(first, -((weekdayOf(first) - week + 7) % 7));
  const go = (next: string) => { moved.current = true; setHand(next); };
  const press = (e: KeyboardEvent) => {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); return; }
    if (!box.current?.contains(e.target as Node)) return;
    const from = (weekdayOf(hand) - week + 7) % 7;
    const next = { ArrowLeft: addDays(hand, -1), ArrowRight: addDays(hand, 1), ArrowUp: addDays(hand, -7), ArrowDown: addDays(hand, 7), PageUp: addMonths(hand, -1), PageDown: addMonths(hand, 1), Home: addDays(hand, -from), End: addDays(hand, 6 - from) }[e.key];
    if (next) { e.preventDefault(); go(next); }
  };
  const reason = refuse(hand, limits);
  const days = Array.from({ length: 42 }, (_, n) => addDays(begin, n));
  const weeks = [0, 7, 14, 21, 28, 35].map((n) => days.slice(n, n + 7)).filter((w) => w.some((d) => d.slice(0, 7) === hand.slice(0, 7)));
  return (
    <Pop at={at} onClose={onLeave} role="dialog" aria-label="Choose a day" className="calendar" onKeyDown={press} onBlur={(e) => { if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) onLeave(); }}>
      <header><IconButton icon="back" label="The month before" onClick={() => setHand(addMonths(hand, -1))} /><h3 id={id} aria-live="polite">{month(hand, true)}</h3><IconButton icon="next" label="The month after" onClick={() => setHand(addMonths(hand, 1))} /></header>
      <table role="grid" aria-labelledby={id} ref={box}>
        <thead><tr>{[0, 1, 2, 3, 4, 5, 6].map((n) => <th key={n} scope="col" abbr={dayName((week + n) % 7, "long")}>{dayName((week + n) % 7, "short").slice(0, 2)}</th>)}</tr></thead>
        <tbody>
          {weeks.map((w) => (
            <tr key={w[0]}>
              {w.map((d) => {
                const no = refuse(d, limits);
                return d.slice(0, 7) !== hand.slice(0, 7) ? <td key={d} /> : (
                  <td key={d} aria-selected={d === chosen}>
                    <button type="button" tabIndex={d === hand ? 0 : -1} aria-disabled={no ? true : undefined} aria-current={d === now ? "date" : undefined} aria-label={[weekdayDate(d), no].filter(Boolean).join(". ")} title={no} onClick={() => { if (no) setHand(d); else onChoose(d); }}>{Number(d.slice(8))}</button>
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
      {reason && <p className="hint" role="status">{reason}</p>}
    </Pop>
  );
}
