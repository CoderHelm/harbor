import { type ReactNode, useMemo, useState } from "react";
import { count, phone } from "../../format";
import { find } from "../../lists";
import { useScope } from "../../scope";
import { type Chosen, type Col, type FilterField, Group, Many, PickerField } from "../../ui";

/** One person in a list. */
export type Person = {
  id: string; name: string; number: string | null; status: string; plan: string | null; club: string | null; phone: string | null; email: string | null; /** Null for whoever does not see the billing of the club. */ owes_minor: number | null; currency: string | null;
  joined: string | null; age: number | null; needs: string | null; company: string | null;
};

export const options = (words: Record<string, string>) => Object.entries(words).map(([value, name]) => ({ value, name }));
export const club: FilterField = { key: "club_id", name: "Club", kind: "pick", find: find("clubs") }, plan: FilterField = { key: "plan_id", name: "Product", kind: "pick", find: find("plans") };
/** Whoever has one club does not need its name in every row. */
export const useColumns = <T,>(all: Col<T>[]) => { const one = useScope().clubs.length === 1; return useMemo(() => (one ? all.filter((c) => c.key !== "club") : all), [all, one]); };
/** An amount is asked for in one currency: that of the clubs that are shown. */
export const useCurrency = () => useScope().clubs[0]?.currency ?? "USD";
export const first = { name: "Name", width: 230, sort: "name", cell: (r: Person) => r.name, also: (r: Person) => r.number };

/** How to reach them, and what they are here. */
export function Contact({ row: r, more = [] }: { row: Person; more?: [string, ReactNode][] }) {
  const facts: [string, ReactNode][] = [["Phone", r.phone && <a className="link" href={`tel:${r.phone}`}>{phone(r.phone)}</a>], ["Email", r.email && <a className="link" href={`mailto:${r.email}`}>{r.email}</a>], ["Membership", r.plan], ...more];
  return <dl className="sheet-facts">{facts.filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>;
}

/** A message to many. A reminder has its text already, with what each of them owes. */
export function Write<T extends Person>({ what, list, reminder, onClose }: { what: Chosen<T>; list: string; reminder?: boolean; onClose: () => void }) {
  const [text, setText] = useState(reminder ? "tmpl-reminder" : "");
  return (
    <Many title={reminder ? "Send a reminder" : "Send a message"} list={list} action={reminder ? "unpaid.remind" : "people.message"} set={{ text_id: text }} what={what} noun={["person", "people"]} ready={text !== ""} button={(n) => (n ? `Send to ${count(n)}` : "Send")} onClose={onClose}>
      <Group><PickerField label="Text" empty="Choose a text" find={find("messages")} value={text ? [text] : []} onChange={([id = ""]) => setText(id)} /></Group>
    </Many>
  );
}
