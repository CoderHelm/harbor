import { useRef, useState } from "react";
import { Icon, IconButton } from "../../ui";
import { Calendar } from "../../ui/date-field";
import { addDays } from "../../ui/dates";
import { dayOfWeek } from "./numbers";

/** One day, with the one before and the one after beside it. A day that still goes on is only chosen by hand. */
export function DayPicker({ day, today, usual, onChange }: { day: string; /** No day after it can be looked at. */ today: string; /** The day that is shown without choosing one. */ usual: string; onChange: (day: string | undefined) => void }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const go = (d: string) => onChange(d === usual ? undefined : d);
  const word = day === today ? "Today" : day === addDays(today, -1) ? "Yesterday" : undefined;
  const close = () => { setOpen(false); button.current?.focus(); };
  return (
    <div className="day-picker" role="group" aria-label="Day">
      {word && <span className="quiet">{word}</span>}
      <IconButton icon="back" label="Day before" onClick={() => go(addDays(day, -1))} />
      <button type="button" ref={button} className="button plain" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>{dayOfWeek(day, today)}<Icon name="calendar" size={16} /></button>
      <IconButton icon="next" label="Next day" disabled={addDays(day, 1) >= today} onClick={() => go(addDays(day, 1))} />
      {open && <Calendar at={button} day={day} chosen={day} today={today} max={today} onChoose={(d) => { go(d); close(); }} onClose={close} onLeave={() => setOpen(false)} />}
    </div>
  );
}
