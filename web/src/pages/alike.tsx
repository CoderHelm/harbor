import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { list, useSettled } from "./memberships/data";

export type Typed = Schemas["AlikeAsk"];
const same: Record<string, string> = { email: "email", phone: "phone", name: "name and birth date" };

/** Up to three people who may be the one that is being added. It is in nobody's way when it cannot answer. */
export function Alike({ typed, onPick }: { typed: Typed; /** Takes the person who is here in place of a new one. */ onPick?: (person: { id: string; name: string }) => void }) {
  const looked = useSettled(JSON.stringify(typed), 500);
  const what = JSON.parse(looked) as Typed;
  const enough = Boolean(what.email || what.phone || (what.first_name && what.last_name && what.birth_date));
  const people = useQuery({ queryKey: ["alike", looked], queryFn: () => ask(api.POST("/v1/people/alike", { body: what })), enabled: enough, retry: false, gcTime: 0 }).data?.people ?? [];
  if (!enough || !people.length) return null;
  return (
    <section className="alike" aria-live="polite">
      <h3>Already here?</h3>
      <ul>
        {people.map((p) => (
          <li key={p.id}>
            {onPick ? <button type="button" className="link" onClick={() => onPick(p)}>{p.name}</button> : <Link className="link" to={`/members/${p.id}`}>{p.name}</Link>}
            <small>{[p.birth_year && `Born ${p.birth_year}`, p.home_club, p.plan].filter(Boolean).join(", ")}</small>
            <small>Same {list.format(p.matched_by.map((m) => same[m] ?? m))}</small>
          </li>
        ))}
      </ul>
    </section>
  );
}
