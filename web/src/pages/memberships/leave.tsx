import { useState } from "react";
import api, { type Schemas, sure } from "../../api";
import { age } from "../../format";
import { Tick } from "../../ui";
import { list, seen } from "./data";
import { Ask, useSave } from "./saving";

type Home = Schemas["Home"];
type HomePerson = Schemas["HomePerson"];
export type Tie = Schemas["PersonTie"];

/** The rights over children among those who live together, held by whoever moves out or over them. */
export function rightsLeft(home: Home, person: string, ties: Tie[]) {
  const child = (id: string) => home.people.some((x) => x.person_id === id && (x.role === "child" || (x.birth_date != null && age(x.birth_date) < 18)));
  return ties.filter((t) => t.rights.length > 0 && (t.holds ? child(t.person_id) : child(person) && home.people.some((x) => x.person_id === t.person_id)));
}

/** Says what they are, and asks whether they end. */
export function EndRights({ name, ties, end, onChange }: { name: string; ties: Tie[]; end: boolean; onChange: (end: boolean) => void }) {
  const names = (all: Tie[]) => list.format([...new Set(all.map((t) => t.name))]);
  const [over, under] = [ties.filter((t) => t.holds), ties.filter((t) => !t.holds)];
  const said = [over.length && `${name} may act for ${names(over)}`, under.length && `${names(under)} may act for ${name}`].filter(Boolean).join(", and ");
  return (
    <>
      <p>{said}. That stays when somebody moves out, unless you end it here.</p>
      <Tick label="End these rights too" checked={end} onChange={(e) => onChange(e.target.checked)} />
    </>
  );
}

/** Taking somebody out who holds rights over the people they lived with, or the other way round. Moving out ends none of them by itself. */
export function Leave({ home, place: p, ties, onClose }: { home: Home; place: HomePerson; ties: Tie[]; onClose: () => void }) {
  const [end, setEnd] = useState(true);
  const save = useSave((key) => sure(() => api.POST("/v1/household-people/{id}/leave", { params: seen(p.id, p.version), headers: key, body: { end_ties: end ? ties.map((t) => t.id) : [] } })), onClose, () => `${p.name} left ${home.name}.`);
  return (
    <Ask title={`Take ${p.name} out of ${home.name}?`} button="Take out" save={save} onClose={onClose}>
      <EndRights name={p.name} ties={ties} end={end} onChange={setEnd} />
    </Ask>
  );
}
