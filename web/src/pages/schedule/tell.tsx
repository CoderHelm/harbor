import { count } from "../../format";
import { Tick } from "../../ui";
import type { Instructor } from "./data";
import type { Session } from "./plan";

/** Who hears of a change, by name, who does not, and whether others are asked whose names only Harbor knows. */
export type Heard = { told: string[]; not: string[]; asked?: boolean };
/** Those of a class, or new on it, by whether Harbor can reach them. */
export function heardOf(who: { instructor_id: string; name?: string }[], coaches: Instructor[]): Heard {
  const all = [...new Map(who.map((x) => [x.instructor_id, { name: coaches.find((c) => c.id === x.instructor_id)?.name ?? x.name ?? "The coach", signs: Boolean(coaches.find((c) => c.id === x.instructor_id)?.staff_user_id) }])).values()];
  return { told: all.filter((x) => x.signs).map((x) => x.name), not: all.filter((x) => !x.signs).map((x) => x.name) };
}
/** Whether a change to a class is looked at before it is saved: people are in it, or a coach counts on it. */
export const counted = (s: Session) => s.state === "published" && (s.taken + s.waiting > 0 || s.staff.length > 0);
const list = new Intl.ListFormat(undefined, { type: "conjunction" });
const named = (names: string[]) => (names.length > 3 ? `${count(names.length)} coaches` : list.format(names));

/** Whether coaches are told, and who of them. Where no message can go out it says so, without a tick. */
export function TellCoaches({ heard: { told, not, asked }, checked, disabled, onChange }: { heard: Heard; checked: boolean; disabled?: boolean; onChange: (tell: boolean) => void }) {
  const one = told.length === 1, rest = not.length > 0 && `Harbor doesn't tell ${named(not)}. Tell them yourself.`;
  if (!told.length && !asked) return rest ? <p className="hint">{rest}</p> : null;
  const says = [
    told.length > 0 && `${named(told)} ${one ? "sees" : "see"} it under My day, and ${one ? "gets" : "get"} an email if your club sends email.`,
    asked && (told.length ? "Every coach who is asked gets an email too." : "Every coach who is asked gets an email if your club sends email."), rest,
  ].filter(Boolean).join(" ");
  return <Tick label={<span>Tell the {one && !asked ? "coach" : "coaches"}<small className="tick-more">{says}</small></span>} checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />;
}
