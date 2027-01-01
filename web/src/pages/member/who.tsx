import { useChildren, useMe } from "./data";

/** With `why` they can't be chosen, and that is why. The server says so again when it is tried. */
export type Person = { id: string; name: string; born?: string | null; why?: string };

/** The member, and the children they hold this right for. */
export function usePeople(right: "book_for" | "pay_for" | "sign_for"): Person[] {
  const me = useMe().data, children = useChildren().data ?? [];
  return [...(me ? [{ id: me.id, name: me.preferred_name || me.first_name, born: me.birth_date }] : []), ...children.filter((c) => c.rights.includes(right)).map((c) => ({ id: c.id, name: c.first_name, born: c.birth_date }))];
}

/** Who something is for. */
export function Who({ legend, people, value, onChange }: { legend: string; people: Person[]; value?: string; onChange: (id: string) => void }) {
  return (
    <fieldset className="m-who"><legend>{legend}</legend>
      {people.map((p) => <label key={p.id}><input type="radio" name="who" disabled={Boolean(p.why)} checked={value === p.id} onChange={() => onChange(p.id)} /><span>{p.name}{p.why && <small>{p.why}</small>}</span></label>)}
    </fieldset>
  );
}
