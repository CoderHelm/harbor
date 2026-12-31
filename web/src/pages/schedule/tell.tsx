import { count } from "../../format";
import { Tick } from "../../ui";

/** Who hears of a change, by name, who does not, and whether others are asked whose names only Harbor knows. */
export type Heard = { told: string[]; not: string[]; asked?: boolean };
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
