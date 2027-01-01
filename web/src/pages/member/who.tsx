import type { ReactNode } from "react";
import { type Relative, useChildren, useFamily, useMe } from "./data";
import { Drawn, Face } from "./parts";

export type Person = Relative & { born?: string | null };

/** The member, and the children they hold this right for. */
export function usePeople(right: "book_for" | "pay_for" | "sign_for"): Person[] {
  const { people } = useFamily(), me = useMe().data, children = useChildren().data ?? [];
  return people.flatMap((p) => {
    if (p.you) return [{ ...p, born: me?.birth_date }];
    const child = children.find((c) => c.id === p.id);
    return child?.rights.includes(right) ? [{ ...p, born: child.birth_date }] : [];
  });
}

/** Somebody who can be chosen, among several. With `why` they can't be, and that is why. */
export function Chosen({ who, text, why, end, on, onChange }: { who: Person; text?: ReactNode; why?: ReactNode; end?: ReactNode; on: boolean; onChange: (on: boolean) => void }) {
  const inner = <><Face who={who} /><span className="m-what"><b>{who.name}</b>{(why || text) && <small>{why || text}</small>}</span></>;
  return why || end ? <li className="m-not">{inner}{end}</li>
    : <li><label>{inner}<input type="checkbox" checked={on} onChange={(e) => onChange(e.target.checked)} /><i aria-hidden="true"><Drawn name="tick" size={16} /></i></label></li>;
}
