import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { date, every, local, many, money } from "../../format";
import { Choose, DateField, Facts, Failed, Loading, PersonField, type Someone, Sum, TextButton } from "../../ui";
import { type Block, type Field, image, type Item, type Kind, same, type Values } from "./data";
import { Rich } from "./rich";
import { sent } from "./saving";

type Seen = Schemas["ContentPreview"];
type Sold = Schemas["ContentSold"];
type Look = { seen: Seen; values: Values; kind: Kind };

/** The same thing a moment after it stopped changing. */
function useSettled<T>(value: T, wait = 350): T {
  const [now, setNow] = useState(value);
  useEffect(() => { if (same(now, value)) return; const t = setTimeout(() => setNow(value), wait); return () => clearTimeout(t); }, [now, value, wait]);
  return now;
}

/** What somebody would see, pay and be allowed, with this published. Nothing here is live. */
export function Preview({ item, kind, values, typed }: { item: Item; kind: Kind; values: Values; typed: Values }) {
  const { clubs, id: working } = useClub();
  const [club, setClub] = useState("");
  const [person, setPerson] = useState<Someone | null>(null);
  const [on, setOn] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(false);
  const own = (values.clubs as string[] | undefined) ?? [];
  // Without a choice, the club somebody works in, or the first one this is for.
  const at = club || (working && (!own.length || own.includes(working)) ? working : own[0] ?? clubs[0]?.id ?? "");
  const said = useSettled(typed);
  const code = typeof values.code === "string" && kind.code === "offer" ? values.code : undefined;
  const q = useQuery({
    queryKey: ["content", "preview", item.id, item.draft?.version, at, person?.id, on, code, said], enabled: Boolean(at), placeholderData: keepPreviousData, staleTime: 5_000,
    queryFn: () => ask(api.POST("/v1/content/{id}/preview", { params: { path: { id: item.id } }, body: { club_id: at, person_id: person?.id, on: on ?? undefined, code, values: sent(said) } })),
  });
  const seen = q.data;
  const name = clubs.find((c) => c.id === at)?.name;
  return (
    <div className="preview">
      <p className="through">
        {name ? <>At {name}, {on ? date(on) : "today"}, for {person?.name ?? (kind.code === "offer" ? "somebody who gets it" : "somebody new")}. </> : null}
        <TextButton aria-expanded={choosing} onClick={() => setChoosing(!choosing)}>{choosing ? "Done" : "Change"}</TextButton>
      </p>
      {choosing && (
        <div className="through-form">
          <Choose label="Club" value={at} onChange={(e) => setClub(e.target.value)}>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
          <DateField label="Day" value={on} optional onChange={setOn} hint="Empty is today." />
          <PersonField label="Seen by" optional value={person} onChange={setPerson} hint={kind.code === "offer" ? "Empty is somebody who gets it." : "Empty is somebody new."} />
        </div>
      )}
      {q.error && !seen ? <Failed error={q.error} again={() => q.refetch()} /> : !seen ? <Loading rows={3} /> : (
        <>
          {q.error && <p className="wrong" role="status">{q.error.message}</p>}
          {!seen.here && <p className="not-here">{item.draft?.retires ? "Once published, this is no longer offered." : `This is not for ${name}.`}</p>}
          {seen.here && person && kind.code === "offer" && seen.sold?.then && !seen.sold.then.lines.some((l) => l.item_id === item.id) && <p className="not-here">{person.name} does not get this.</p>}
          <Shown seen={seen} values={{ ...seen.values, ...values }} kind={kind} />
        </>
      )}
    </div>
  );
}

const plainKinds = new Set(["price", "offer", "entitlement", "freeze_policy", "cancel_policy", "booking_policy"]);

function Shown(look: Look) {
  const { seen, kind, values } = look;
  const text = (f: string) => (typeof values[f] === "string" ? (values[f] as string) : undefined);
  if (kind.sold) return <><Offered look={look} /><Costs sold={seen.sold} /><Included sold={seen.sold} /></>;
  if (plainKinds.has(kind.code)) {
    const s = seen.sold;
    return <>
      {s && kind.code !== "entitlement" && ["price", "offer"].includes(kind.code) && <div className="site"><Card title={s.title} text={s.values.description as string | undefined} image={s.values.image as string | undefined} price={<Amount sold={s} />} /></div>}
      <Costs sold={s} />
      {!["price", "offer"].includes(kind.code) && <><h3>{s ? `What it says on ${s.title}` : seen.title || kind.name}</h3><Told facts={seen.facts} /></>}
    </>;
  }
  if (kind.code === "message") return <Message look={look} />;
  if (kind.code === "form") return <Form look={look} />;
  if (kind.code === "club_details") return <ClubPage look={look} />;
  const body = kind.fields.find((f) => f.type === "rich");
  if (body) {
    const blocks = values[body.name] as Block[] | undefined;
    const fill = body.fill?.length ? (t: string) => filled(t, seen.fill, body) : undefined;
    return (
      <div className={kind.public ? "site" : "site paper"}>
        {text("image") && <img className="top-image" src={image(text("image")!, 1600)} alt="" />}
        <div className="article">
          <h2>{text(kind.title_from) || <span className="quiet">Title</span>}</h2>
          {kind.public && text("summary") && <p className="opening">{text("summary")}</p>}
          {blocks?.length ? <Rich blocks={blocks} fill={fill} /> : <p className="quiet">Nothing written yet.</p>}
          {kind.code === "document" && <p className="signature"><span>{seen.fill.signer_name ?? "Signature"}</span><span>{date(seen.on)}</span></p>}
        </div>
      </div>
    );
  }
  return <Told facts={seen.facts} />;
}

const Told = ({ facts }: { facts: Schemas["ContentFact"][] }) => facts.length ? <Facts rows={facts.map((f) => [f.label, local(f.value)])} /> : <p className="quiet">Nothing filled in yet.</p>;

/** Words in braces as they turn out for this person, or by their name when nobody was chosen. */
function filled(text: string, fill: Record<string, string>, field: Field): ReactNode {
  return text.split(/(\{\w+\})/).map((part, n) => {
    const word = /^\{(\w+)\}$/.exec(part)?.[1];
    if (!word) return part;
    const known = fill[word];
    return known ? <b key={n} className="put-in">{local(known)}</b> : <b key={n} className="put-in quiet">{field.fill?.find((f) => f.value === word)?.label ?? word}</b>;
  });
}

function Amount({ sold }: { sold: Sold }) {
  const p = sold.then, cadence = every[String(sold.values.billing_cadence ?? "")];
  return p ? <><b>{money(p.amount_minor, p.currency)}</b>{cadence && ` ${cadence}`}</> : <span className="problem">No price here</span>;
}

function Card({ title, text, image: picture, price, children }: { title: ReactNode; text?: string; image?: string; price?: ReactNode; children?: ReactNode }) {
  return (
    <>
      {picture && <img className="top-image" src={image(picture, 1600)} alt="" />}
      <div className="article">
        <h2>{title}</h2>
        {text && <p className="opening">{text}</p>}
        {price && <p className="cost">{price}</p>}
        {children}
      </div>
    </>
  );
}

function Offered({ look: { seen, values, kind } }: { look: Look }) {
  const story = values.story as Block[] | undefined;
  const sold = seen.sold && { ...seen.sold, values: { ...seen.sold.values, ...values } as Sold["values"] };
  const terms = [
    typeof values.commitment_months === "number" && values.commitment_months > 0 ? `${many(values.commitment_months, "month")} commitment` : kind.code === "plan" && "No commitment",
    typeof values.people_covered === "number" && values.people_covered > 1 && `Up to ${values.people_covered} people`,
    typeof values.sessions === "number" && many(values.sessions, "session"),
    typeof values.minutes === "number" && many(values.minutes, "minute"),
  ].filter(Boolean);
  return (
    <div className="site">
      <Card title={String(values.name ?? "") || <span className="quiet">Name</span>} text={values.description as string | undefined} image={values.image as string | undefined} price={sold && <Amount sold={sold} />}>
        {terms.length > 0 && <p className="quiet">{terms.join(", ")}</p>}
        {kind.code === "plan" && values.join_online === true && sold?.then && <p><span className="button blue">Join</span></p>}
        {story && <Rich blocks={story} />}
      </Card>
    </div>
  );
}

/** Only when there is something to work out: a price rule, or a price that is not what it was. */
function Costs({ sold }: { sold?: Sold | null }) {
  const p = sold?.then;
  if (!sold || !p) return null;
  const changed = sold.now && sold.now.amount_minor !== p.amount_minor;
  if (p.lines.length < 2 && !changed) return null;
  const once = p.lines.find((l) => l.first_months);
  return (
    <section>
      <h3>What they pay</h3>
      <Sum lines={p.lines.map((l) => [l.first_months ? `${l.what}, first ${many(l.first_months, "month")}` : l.what, money(l.amount_minor, p.currency)])} total={[once ? "At first" : "To pay", money(p.amount_minor, p.currency)]} />
      {changed && <p className="quiet">As things stand they pay {money(sold.now!.amount_minor, sold.now!.currency)}.</p>}
    </section>
  );
}

function Included({ sold }: { sold?: Sold | null }) {
  if (!sold) return null;
  return (
    <>
      {sold.allows.length > 0 && <section><h3>What it allows</h3><ul className="allowed">{sold.allows.map((a) => <li key={a.id}>{a.title}</li>)}</ul></section>}
      {sold.rules.map((r) => <section key={r.id}><h3>{r.title}</h3><Told facts={r.facts} /></section>)}
    </>
  );
}

function Message({ look: { seen, values, kind } }: { look: Look }) {
  const subject = kind.fields.find((f) => f.name === "subject")!, body = kind.fields.find((f) => f.name === "body")!;
  return (
    <div className="site mail">
      <p className="quiet">{seen.fill.club_name}<br />To {seen.fill.member_name ?? "a member"}</p>
      <h2>{values.subject ? filled(String(values.subject), seen.fill, subject) : <span className="quiet">Subject</span>}</h2>
      <div className="article"><Rich blocks={values.body as Block[] | undefined} fill={(t) => filled(t, seen.fill, body)} /></div>
    </div>
  );
}

function Form({ look: { values } }: { look: Look }) {
  const questions = (values.questions as Values[] | undefined) ?? [];
  return (
    <div className="site paper">
      <div className="article">
        <h2>{String(values.name ?? "")}</h2>
        {values.intro ? <p className="opening">{String(values.intro)}</p> : null}
        <ol className="questions">
          {questions.map((q, n) => (
            <li key={n}>
              <b>{String(q.question ?? "Question")}</b>{q.must !== true && <span className="quiet"> optional</span>}
              {q.answer === "yes_no" || q.answer === "one_of" ? <span className="answers">{(q.answer === "yes_no" ? ["Yes", "No"] : (q.choices as string[] | undefined) ?? []).map((c) => <span key={c}><i aria-hidden="true" />{c}</span>)}</span> : <span className={q.answer === "long" ? "to-write tall" : "to-write"} aria-hidden="true" />}
            </li>
          ))}
        </ol>
      </div>
    </div>
  );
}

const week = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const dayName = (d: string) => new Intl.DateTimeFormat(undefined, { weekday: "short", timeZone: "UTC" }).format(Date.UTC(1970, 0, 5 + week.indexOf(d)));
const hour = (t: unknown) => (typeof t === "string" && t ? new Intl.DateTimeFormat(undefined, { timeStyle: "short", timeZone: "UTC" }).format(new Date(`1970-01-01T${t}:00Z`)) : "");
/** Monday to Friday reads better than five names. */
function days(all: string[]) {
  const at = all.map((d) => week.indexOf(d)).sort((a, b) => a - b);
  const row = at.length > 2 && at.every((d, n) => n === 0 || d === at[n - 1]! + 1);
  return row ? `${dayName(week[at[0]!]!)} to ${dayName(week[at.at(-1)!]!)}` : at.map((d) => dayName(week[d]!)).join(", ");
}

function ClubPage({ look: { seen, values } }: { look: Look }) {
  const hours = (values.hours as Values[] | undefined) ?? [], other = ((values.other_days as Values[] | undefined) ?? []).filter((o) => !o.on || String(o.on) >= seen.on);
  return (
    <div className="site">
      <Card title={String(values.name ?? "")} image={values.image as string | undefined}>
        {values.address ? <p className="address">{String(values.address)}</p> : null}
        <p className="quiet">{[values.phone, values.email].filter(Boolean).join(", ")}</p>
        {hours.length > 0 && <><h3>Opening hours</h3><Facts rows={hours.map((h) => [[days((h.days as string[] | undefined) ?? []), h.area].filter(Boolean).join(", "), `${hour(h.opens)} to ${hour(h.closes)}`])} /></>}
        {other.length > 0 && <><h3>Days that differ</h3><Facts rows={other.map((o) => [o.on ? date(String(o.on)) : "Day", <>{o.closed ? "Closed" : `${hour(o.opens)} to ${hour(o.closes)}`}{o.why ? <small>{String(o.why)}</small> : null}</>])} /></>}
        <Rich blocks={values.about as Block[] | undefined} />
      </Card>
    </div>
  );
}
