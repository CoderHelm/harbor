import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { Tick } from "../../ui";
import { list, seen } from "./data";
import { Ask, useSave } from "./saving";

type Home = Schemas["Home"];
type HomePerson = Schemas["HomePerson"];
export type Tie = Schemas["PersonTie"];

/** Taking somebody out who holds rights over the people they lived with, or the other way round. Moving out ends none of them by itself. */
export function Leave({ home, place: p, ties, onClose }: { home: Home; place: HomePerson; ties: Tie[]; onClose: () => void }) {
  const [end, setEnd] = useState(true);
  const save = useSave((key) => ask(api.POST("/v1/household-people/{id}/leave", { params: seen(p.id, p.version), headers: key, body: { end_ties: end ? ties.map((t) => t.id) : [] } })), onClose, () => `${p.name} left ${home.name}.`);
  const names = (all: Tie[]) => list.format([...new Set(all.map((t) => t.name))]);
  const [over, under] = [ties.filter((t) => t.holds), ties.filter((t) => !t.holds)];
  const said = [over.length && `${p.name} may act for ${names(over)}`, under.length && `${names(under)} may act for ${p.name}`].filter(Boolean).join(", and ");
  return (
    <Ask title={`Take ${p.name} out of ${home.name}?`} button="Take out" save={save} onClose={onClose}>
      <p>{said}. That stays when somebody moves out, unless you end it here.</p>
      <Tick label="End these rights too" checked={end} onChange={(e) => setEnd(e.target.checked)} />
    </Ask>
  );
}
