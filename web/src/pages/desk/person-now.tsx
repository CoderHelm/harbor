import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { date, many, month } from "../../format";
import { useMay } from "../../session";
import { Area, Button, Dialog, Failed, Field, PersonField, Problem, type Someone, TextButton, Tick } from "../../ui";
import { Say } from "../adult";
import { inWords } from "../schedule/data";
import { clockThere, dayThere, Face, todayThere, useChange } from "./common";
import { DeskPayment } from "./pay";

type Answer = Schemas["ScanAnswer"];
type Card = Schemas["DeskCard"];
type Club = Schemas["Club"];
/** What somebody at the desk can put right is a question. Everything else is a stop, for a manager or another day. */
/** There is no plan at all, or none any more. */
const none = (reason: string) => ["no_membership", "ended"].includes(reason);
const isQuestion = (reason: string) => ["unsigned", "owes", "outside_hours"].includes(reason);

/** The person at the desk: may they come in, why, and what to do about it. */
export function PersonNow({ answer, club, point, onRead, onSell, onDone, onClear }: { answer: Answer; club: Club; point?: string; onRead: (id: string) => void; onSell: (person: Someone) => void; onDone: (answer: Answer) => void; onClear: () => void }) {
  return answer.guest ? <GuestNow guest={answer.guest} {...{ answer, club, point, onDone, onClear }} /> : answer.card ? <MemberNow card={answer.card} {...{ answer, club, point, onRead, onSell, onDone }} /> : null;
}

function MemberNow({ card, answer, club, point, onRead, onSell, onDone }: { card: Card; answer: Answer; club: Club; point?: string; onRead: (id: string) => void; onSell: (person: Someone) => void; onDone: (answer: Answer) => void }) {
  const name = `${card.first_name} ${card.last_name}`, { allowed, reason, words, plan } = card.decision;
  const entry = answer.entry, inside = Boolean(entry?.let_in);
  const [asking, setAsking] = useState<"in" | "out">();
  const main = useRef<HTMLDivElement>(null);
  const write = useChange((body: { let_in: boolean; note?: string }, key) => ask(api.POST("/v1/desk/entries", { headers: key, body: { club_id: club.id, point_id: point, person_id: card.person_id, ...body } })), {
    done: (made) => { setAsking(undefined); onDone({ ...answer, entry: made, again: false }); },
  });
  // Found by name and may come in: Enter is all that is left to press.
  useEffect(() => { if (allowed && !entry) main.current?.querySelector("button")?.focus(); }, [allowed, entry, card.person_id]);
  const [word, look] = inside && !allowed ? ["Let in", ""] : allowed ? ["Come in", "yes"] : isQuestion(reason) ? ["Ask first", ""] : ["Please wait", "no"];
  const at = (moment: string) => clockThere(moment, club.time_zone), stop = !allowed && !isQuestion(reason);
  const said = inside && allowed ? (answer.again ? `Already checked in at ${at(entry!.happened_at)}` : `Checked in at ${at(entry!.happened_at)}`) : inside ? entry!.note : allowed && words === plan ? "" : inWords(words);
  return (
    <article aria-label={name}>
      <div className="desk-person">
        <Face id={card.person_id} name={name} photo={card.photo} large />
        <div>
          <h2 className="desk-name">{name}</h2>
          <p className="desk-about">{[card.goes_by && `Goes by ${card.goes_by}`, plan ?? (none(reason) && "No membership"), card.age != null && card.age < 18 && `${card.age} years old`, card.home_club !== club.name && card.home_club].filter(Boolean).join(", ")}</p>
          <p className={`desk-word ${look}`}>{word}</p>
          {said && <p className="desk-why">{said}</p>}
          <div className="actions" ref={main}>
            {allowed && !entry && <Button kind="main" busy={write.busy} onClick={() => write.go({ let_in: true })}>Check in</Button>}
            {!allowed && !inside && <>{reason !== "blocked" && <Button kind={stop ? undefined : "main"} onClick={() => setAsking("in")}>Let in anyway</Button>}{!entry && <Button kind={stop ? "main" : undefined} onClick={() => setAsking("out")}>Turn away</Button>}</>}
            <Button onClick={() => onSell({ id: card.person_id, name })}>Sell</Button>
            <Link className="link" to={`/members/${card.person_id}`}>Open member</Link>
          </div>
          {write.error && !asking && <Failed error={write.error} />}
        </div>
      </div>
      <Todos card={card} club={club} point={point} onRead={onRead} />
      {card.household.length > 0 && (
        <section className="section"><header><h2>Household</h2></header>
          <ul className="lines">
            {card.household.map((h) => (
              <li key={h.person_id}>
                <Face id={h.person_id} name={h.name} photo={h.photo} />
                <span><strong>{h.name}</strong><small>{h.inside ? "Came in today" : h.allowed ? "May come in" : isQuestion(h.reason) ? "Ask first" : none(h.reason) ? "No membership" : <Problem>Please wait</Problem>}{h.age != null && h.age < 18 && `, ${h.age} years old`}</small></span>
                <Button small onClick={() => onRead(h.person_id)}>Show</Button>
              </li>
            ))}
          </ul>
        </section>
      )}
      <p className="quiet desk-last">{[card.last_in ? `Last here ${dayThere(card.last_in, club.time_zone) === todayThere(club.time_zone) ? "today" : date(dayThere(card.last_in, club.time_zone))}` : "First visit", many(card.visits_this_month, "visit") + " this month", card.guests_left > 0 && `${many(card.guests_left, "guest")} left`, card.joined_on && `Member since ${month(card.joined_on, true)}`].filter(Boolean).join(", ")}</p>
      {asking && (
        <Reason title={asking === "in" ? `Let ${card.first_name} in` : `Turn ${card.first_name} away`} does={asking === "in" ? "Let in" : "Turn away"} busy={write.busy} error={write.error} onClose={() => { setAsking(undefined); write.clear(); }} onDo={(note) => write.go({ let_in: asking === "in", note })}>
          {asking === "in" && <p>{inWords(words)}</p>}
        </Reason>
      )}
    </article>
  );
}

function Reason({ title, does, busy, error, onDo, onClose, children }: { title: string; does: string; busy: boolean; error: unknown; onDo: (note: string) => void; onClose: () => void; children?: ReactNode }) {
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); onDo(String(new FormData(e.currentTarget).get("note") ?? "").trim()); };
  return (
    <Dialog title={title} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {children}
        <Area label="Reason" name="note" rows={2} hint="Stays in the entry log with your name." />
        {Boolean(error) && <Failed error={error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={busy}>{does}</Button></footer>
      </form>
    </Dialog>
  );
}

/** What to do while the person is here, each with the button that does it. */
function Todos({ card, club, point, onRead }: { card: Card; club: Club; point?: string; onRead: (id: string) => void }) {
  const [paying, setPaying] = useState<string>();
  const again = () => onRead(card.person_id);
  const done = useChange((id: string, key) => ask(api.POST("/v1/desk/notes/{id}/done", { params: { path: { id } }, headers: key })), { done: again });
  const [sent, setSent] = useState<string>();
  const writes = useMay("documents.write");
  const sign = useChange((body: { at_desk: boolean; send: boolean }, key) => ask(api.POST("/v1/people/{id}/sign-links", { params: { path: { id: card.person_id } }, headers: key, body: { ...body, address: window.location.origin, club_id: club.id } })), {
    done: (link, asked) => { if (asked.at_desk && link.url) window.location.assign(link.url); else if (link.sent) setSent(link.signer); },
  });
  const unknown = Boolean(sign.wrong("adult"));
  const papers = card.todos.filter((t) => t.code === "sign"), others = card.todos.filter((t) => t.code !== "sign" && t.code !== "birthday"), birthday = card.todos.find((t) => t.code === "birthday");
  if (!card.todos.length) return null;
  const payer = card.payers.find((p) => p.person_id === paying);
  return (
    <section className="section desk-todos" aria-label="To do">
      <ul className="lines">
        {papers.length > 0 && (
          <li>
            <span><strong>{papers.map((p) => p.text).join(" ")}</strong>{sign.error && !unknown ? <small className="problem">{sign.error.message}</small> : sent && <small>Sent to {sent}.</small>}</span>
            {writes && <Button small busy={sign.busy} onClick={() => sign.go({ at_desk: false, send: true })}>Send by email</Button>}
            {writes && <Button small busy={sign.busy} onClick={() => sign.go({ at_desk: true, send: false })}>Sign here</Button>}
          </li>
        )}
        {others.map((t) => (
          <li key={t.code + (t.about_id ?? "")}>
            <span><strong>{inWords(t.text)}</strong></span>
            {t.code === "note" && <Button small busy={done.busy} onClick={() => done.go(t.about_id!)}>Done</Button>}
            {t.code === "owes" && <Button small onClick={() => setPaying(t.about_id!)}>Take payment</Button>}
          </li>
        ))}
        {birthday && <li><span><strong>{birthday.text}</strong></span></li>}
      </ul>
      {done.error && <Failed error={done.error} />}
      {unknown && <Say person={{ id: card.person_id, first_name: card.first_name, adult: false }} onClose={sign.clear} />}
      {payer && <DeskPayment club={club} point={point} payer={payer} onClose={() => setPaying(undefined)} onPaid={() => { setPaying(undefined); again(); }} />}
    </section>
  );
}

function GuestNow({ guest: g, answer, club, point, onDone, onClear }: { guest: Schemas["Guest"]; answer: Answer; club: Club; point?: string; onDone: (answer: Answer) => void; onClear: () => void }) {
  const main = useRef<HTMLDivElement>(null);
  const inside = answer.entry?.let_in, over = g.cancelled_at ?? (g.used_at && !answer.entry);
  const letIn = useChange((_: null, key) => ask(api.POST("/v1/desk/entries", { headers: key, body: { club_id: club.id, point_id: point, guest_pass_id: g.id, let_in: true } })), { done: (entry) => onDone({ ...answer, entry }) });
  const cancel = useChange((_: null, key) => ask(api.POST("/v1/desk/guests/{id}/cancel", { params: { path: { id: g.id } }, headers: key })), { fresh: ["guests"], done: onClear });
  useEffect(() => { main.current?.querySelector("button")?.focus(); }, [g.id]);
  return (
    <article className="desk-person" aria-label={g.name}>
      <Face id={g.id} name={g.name} large />
      <div>
        <h2 className="desk-name">{g.name}</h2>
        <p className="desk-about">{g.host ? `Guest of ${g.host}` : "Guest"}</p>
        <p className={`desk-word ${over ? "no" : "yes"}`}>{over ? "Please wait" : "Come in"}</p>
        <p className="desk-why">{inside ? `Checked in at ${clockThere(answer.entry!.happened_at, club.time_zone)}` : g.cancelled_at ? "This pass was cancelled." : g.used_at ? `This pass was used at ${clockThere(g.used_at, club.time_zone)}.` : answer.words}</p>
        {!inside && !over && <div className="actions" ref={main}><Button kind="main" busy={letIn.busy} onClick={() => letIn.go(null)}>Check in</Button><TextButton onClick={() => cancel.go(null)}>Cancel the pass</TextButton></div>}
        {(letIn.error ?? cancel.error) && <Failed error={letIn.error ?? cancel.error} />}
      </div>
    </article>
  );
}

export function GuestDialog({ club, host: first, onClose, onDone }: { club: Club; host: Someone | null; onClose: () => void; onDone: (guest: Schemas["Guest"]) => void }) {
  const [host, setHost] = useState(first);
  const [extra, setExtra] = useState(false);
  const make = useChange((form: FormData, key) => {
    const get = (n: string) => String(form.get(n) ?? "").trim() || undefined;
    return ask(api.POST("/v1/desk/guests", { headers: key, body: { club_id: club.id, host_person_id: host?.id, name: get("name") ?? "", contact: get("contact"), extra_reason: get("extra_reason") } }));
  }, { fresh: ["guests"], done: onDone });
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); make.go(new FormData(e.currentTarget)); };
  const placed = ["name", "extra_reason"].some(make.wrong);
  return (
    <Dialog title="Add a guest" onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <Field label="Name" name="name" error={make.wrong("name")} autoComplete="off" />
        <PersonField label="Guest of" optional value={host} onChange={setHost} />
        <Field label="Email or phone" optional name="contact" autoComplete="off" />
        {(extra || !host || make.wrong("extra_reason")) ? <Field label="Reason for an extra guest" name="extra_reason" error={make.wrong("extra_reason")} hint="Needed without a member, or when the member has no guests left this month." autoComplete="off" /> : <Tick label="This is an extra guest" checked={extra} onChange={(e) => setExtra(e.target.checked)} />}
        {make.error && !placed && <Failed error={make.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={make.busy}>Add guest</Button></footer>
      </form>
    </Dialog>
  );
}
