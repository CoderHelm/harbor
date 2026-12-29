import type { Schemas } from "../../api";
import { date, many, money } from "../../format";
import { Button, Icon, TextButton } from "../../ui";
import { clockThere, Face } from "./common";
import { shortWhy } from "./why";

type Kin = Schemas["AtHome"];
type Card = Schemas["DeskCard"];
/** Who can be ticked: whoever can come in, and whoever only needs a photo. Whoever came in today opens their own card to come in again. */
export const canCome = (k: Pick<Kin, "inside" | "allowed" | "reason">) => !k.inside && (k.allowed || k.reason === "photo");

/** Two of one family can share a first name or a day of birth, so the age alone does not tell them apart. */
function alike(all: { person_id: string; name: string; born?: string | null }[]) {
  const first = (name: string) => name.split(" ")[0]!.toLowerCase(), twice = (of: (p: (typeof all)[number]) => string | undefined) => all.filter((p) => of(p) && all.some((o) => o !== p && of(o) === of(p)));
  return new Set([...twice((p) => first(p.name)), ...twice((p) => p.born ? `${p.born} ${p.name.split(" ").at(-1)}` : undefined)].map((p) => p.person_id));
}

/** The name of a paper is said when it fits beside the face. */
const SHORT = 24;

/** What there is to know about them. A guest at the counter can read it, so a restriction is only for a manager. */
function state(k: Kin, zone: string, /** Said once above all of them. */ billed: boolean) {
  if (k.inside && k.in_at) return `Checked in ${clockThere(k.in_at, zone)}`;
  if (k.allowed) return undefined;
  if (k.reason === "owes" && billed) return "Waits for the payment";
  if (k.reason === "no_membership") return k.child ? "No membership" : "Not a member";
  if (k.reason === "unsigned") return `${k.unsigned && k.unsigned.length <= SHORT ? k.unsigned : "Form"} not signed`;
  return k.reason === "blocked" || k.reason === "closed" ? "Ask a manager" : shortWhy(k.reason);
}

/** Whoever belongs to the family of the person at the desk. Staff tick who is there, and each of them gets an answer of their own. */
export function Family({ card, me, here, onHere, zone, currency, busy, onOpen, onCheckIn, onPhotos }: { card: Card; /** The person at the desk, while they are not checked in and can be. They come in together with whoever is ticked. */ me?: Kin; /** Who is ticked. */ here: string[]; onHere: (ids: string[]) => void; zone: string; currency: string; busy?: boolean; onOpen: (id: string) => void; onCheckIn: (ids: string[], /** Without a photo, for today. */ skip: string[]) => void; onPhotos: (people: Kin[]) => void }) {
  const all = card.household, twins = alike([{ person_id: card.person_id, name: `${card.first_name} ${card.last_name}`, born: card.born }, ...all]);
  const others = all.filter((k) => here.includes(k.person_id) && canCome(k)), ticked = me && others.length ? [me, ...others] : others, faceless = ticked.filter((k) => k.reason === "photo");
  // One bill can stop several of them. It is said once, and one payment clears it for all.
  const stopped = all.filter((k) => k.reason === "owes" && !k.allowed), debt = card.payers.find((p) => p.overdue_minor > 0 && !p.hold), billed = stopped.length > 0 && Boolean(debt), said = billed && debt!.person_id !== card.person_id;
  // A photo of a child is for a parent to decide, so somebody grown up has to be there.
  const grown = !card.child || ticked.some((k) => !k.child) || all.some((k) => k.inside && !k.child);
  const tick = (id: string) => onHere(here.includes(id) ? here.filter((x) => x !== id) : [...here, id]);
  const enter = (skip: Kin[]) => { onCheckIn(ticked.map((k) => k.person_id), skip.map((k) => k.person_id)); onHere([]); };
  return (
    <section className="desk-family" aria-label="Family">
      <h2>Family</h2>
      {said && <p className="family-bill">Payment overdue on {debt!.name}’s account, {money(debt!.overdue_minor, currency)}. One payment settles it for everyone.</p>}
      <ul>
        {all.map((k) => (
          <li key={k.person_id} className={here.includes(k.person_id) ? "kin here" : "kin"}>
            <button type="button" onClick={() => onOpen(k.person_id)}>
              <Face id={k.person_id} name={k.name} photo={k.photo} />
              <span><strong>{k.name.split(" ")[0]}</strong>{twins.has(k.person_id) && k.born ? <small>Born {date(k.born)}</small> : k.child && k.age != null && <small>{k.age} years old</small>}{state(k, zone, billed) && <small>{state(k, zone, billed)}</small>}</span>
            </button>
            {k.inside ? <span className="kin-in"><Icon name="check" size={18} /></span> : canCome(k) && <label title={`${k.name.split(" ")[0]} is here`}><input type="checkbox" checked={here.includes(k.person_id)} onChange={() => tick(k.person_id)} aria-label={`${k.name.split(" ")[0]} is here`} /></label>}
          </li>
        ))}
      </ul>
      {ticked.length > 0 && (
        <footer className="desk-acts">
          {faceless.length > 0 && grown ? <><Button kind="main" busy={busy} onClick={() => onPhotos(ticked)}>{faceless.length === 1 ? `Take a photo of ${faceless[0]!.name.split(" ")[0]}` : `Take ${faceless.length} photos`}</Button><Button busy={busy} onClick={() => enter(faceless)}>Skip photos for today</Button></>
            : <Button kind="main" busy={busy} onClick={() => enter(faceless)}>Check in {ticked.length === 1 ? ticked[0]!.name.split(" ")[0] : ticked.length}</Button>}
          <span>{faceless.length > 0 && !grown ? "Ask a parent for a photo next time." : faceless.length > 0 ? `${many(ticked.length, "person", "people")} will be checked in.` : ""}</span>
        </footer>
      )}
    </section>
  );
}

/** Said after the card of one was used by another. */
export const Instead = ({ was, onBoth, busy }: { was: string; onBoth: () => void; busy?: boolean }) => (
  <p className="desk-with" role="status">{was}’s check-in was taken back. <TextButton disabled={busy} onClick={onBoth}>{was} is here too</TextButton></p>
);
