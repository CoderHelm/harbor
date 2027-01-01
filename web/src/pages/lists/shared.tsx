import { type ReactNode, useMemo, useState } from "react";
import { useClock } from "../../club";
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
/** Amounts of two currencies are not compared: the rows of one stand together, and the head says which come first. */
export function whichFirst(all: { currency: string }[], here = all) {
  const used = new Map<string, number>(), its = new Set(here.map((c) => c.currency));
  for (const c of all) used.set(c.currency, (used.get(c.currency) ?? 0) + 1);
  const usual = [...used].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([c]) => c).filter((c) => its.has(c));
  return usual.length > 1 ? { up: `${usual.at(-1)} first`, down: `${usual[0]} first` } : undefined;
}
const amounts = ["owes", "open", "price", "billed", "lowest", "highest", "amount"];
/** Whoever has one club does not need its name in every row. */
export const useColumns = <T,>(all: Col<T>[]) => {
  const { all: known, clubs } = useScope(), one = clubs.length === 1, first = useMemo(() => whichFirst(known, clubs), [known, clubs.map((c) => c.id).join()]);
  return useMemo(() => (one ? all.filter((c) => c.key !== "club") : all).map((c) => (first && c.sort && amounts.includes(c.key) ? { ...c, first } : c)), [all, one, first]);
};
/** When a row was changed last, by the clock of its club or of the one chosen at the top. */
export const Changed = ({ at, club }: { at: string; club?: string }) => useClock().dayOrTime(at, club);
/** An amount is asked for in one currency: that of the clubs that are shown. */
export const useCurrency = () => useScope().clubs[0]?.currency ?? "USD";
export const first = { name: "Name", width: 230, sort: "name", cell: (r: Person) => r.name, also: (r: Person) => r.number };

/** Facts in a panel, each only where there is one. */
export const Facts = ({ rows }: { rows: [string, ReactNode][] }) => <dl className="sheet-facts">{rows.filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>;

/** How to reach them, and what they are here. */
export function Contact({ row: r, more = [] }: { row: Person; more?: [string, ReactNode][] }) {
  const facts: [string, ReactNode][] = [["Phone", r.phone && <a className="link" href={`tel:${r.phone}`}>{phone(r.phone)}</a>], ["Email", r.email && <a className="link" href={`mailto:${r.email}`}>{r.email}</a>], ["Membership", r.plan], ...more];
  return <Facts rows={facts} />;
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
