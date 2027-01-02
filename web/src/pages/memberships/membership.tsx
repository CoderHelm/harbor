import { type ComponentType, type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { sure } from "../../api";
import { useClub } from "../../club";
import { date, local, many, money } from "../../format";
import { useMay } from "../../session";
import { type Action, Button, Facts, Failed, List, Loading, Menu, Problem, Section, TextButton } from "../../ui";
import { AddExtra, AddPerson, ChangePayer, ChangePlan, ChangePrice, CompanyPays, CompanyStops, End, EndExtra, extras, FreeDays, Freeze, GiveTo, LastDay, MoveClub, RemovePerson, Unfreeze } from "./changes";
import { covered, type Entry, type Held, holds, price, nameOf, rightToUndo, useHeld } from "./data";
import { useSave } from "./saving";
import { useTakeBack } from "./take-back";
import { NextPayment, notKnown } from "./effect";
import { useCan } from "../billing/shared";
import "./memberships.css";

type Doing = ComponentType<{ held: Held; onClose: () => void }>;

/** A freeze of their own that somebody may end is the first thing to do on their page. */
export function EndFreeze({ person }: { person: string }) {
  const [asking, setAsking] = useState(false);
  const m = useHeld(person).data?.find((x) => x.state === "frozen" && covered(x).some((p) => p.person_id === person)), can = useCan(m?.club_id ?? "");
  if (!m || !can("memberships.sell")) return null;
  return <><Button kind="main" onClick={() => setAsking(true)}>End the freeze</Button>{asking && <Unfreeze held={m} onClose={() => setAsking(false)} />}</>;
}

/** The memberships of one person, with everything that can be done to them. */
export function Memberships({ person, ending }: { person: string; /** The button at the top ends their freeze. */ ending?: boolean }) {
  const q = useHeld(person);
  if (q.error) return <Section title="Membership"><Failed error={q.error} again={() => q.refetch()} /></Section>;
  if (!q.data) return <Section title="Membership"><Loading rows={5} /></Section>;
  const now = q.data.filter((m) => m.state !== "ended"), over = q.data.filter((m) => m.state === "ended");
  return (
    <>
      {now.map((m) => <Membership key={m.id} held={m} person={person} ending={ending && m === now.find((x) => x.state === "frozen" && covered(x).some((p) => p.person_id === person))} />)}
      {!now.length && <Section title="Membership"><p className="quiet">No membership now.</p></Section>}
      {over.length > 0 && (
        <Section title="Earlier memberships">
          <List label="Earlier memberships" first="Plan" rows={over} id={(m) => m.id} name={(m) => m.plan} sub={(m) => m.club} columns={[
            { name: "When", phone: true, cell: (m) => (m.void ? "Called off" : `${date(m.starts_on)}${m.outlook.ends_on ? ` to ${date(m.outlook.ends_on)}` : ""}`) },
            { name: "Price", right: true, cell: (m) => price(m.price_minor, m.currency, m.cadence) },
          ]} />
        </Section>
      )}
    </>
  );
}

function Membership({ held: m, person, ending }: { held: Held; person: string; ending?: boolean }) {
  const [doing, setDoing] = useState<{ it: Doing }>();
  const clubs = useClub().clubs, can = useCan(m.club_id), freezes = can("memberships.sell"), changes = can("memberships.write");
  const go = (it: Doing) => () => setDoing({ it });
  const people = covered(m), share = m.shares.find((s) => holds(s, m.today));
  const more = ([
    { name: "Change the last day", group: "Membership", do: go(LastDay) },
    { name: "Add an extra", do: go(AddExtra) },
    extras(m).length > 0 && { name: "End an extra", do: go(EndExtra) },
    clubs.length > 1 && { name: "Move to another club", do: go(MoveClub) },
    { name: "Change the price", group: "Price", do: go(ChangePrice) },
    { name: "Add free days", do: go(FreeDays) },
    { name: "Change who pays", group: "Payer", do: go(ChangePayer) },
    share ? { name: "End the company's part", do: go(CompanyStops) } : { name: "A company pays a part", do: go(CompanyPays) },
    can("billing.write") && { name: "Share the bill", to: `/billing/share/${m.id}` },
    { name: "Transfer membership", group: "People", do: go(GiveTo) },
    people.length < m.covers && { name: "Add a person", do: go(AddPerson) },
    people.length > 1 && { name: "Remove a person", do: go(RemovePerson) },
  ] as (Action | false)[]).filter((a) => a !== false);
  return (
    <Section title="Membership" acts={(freezes || changes) && (
      <>
        {freezes && !ending && (m.state === "frozen" ? <Button small onClick={go(Unfreeze)}>End the freeze</Button> : <Button small onClick={go(Freeze)}>Freeze</Button>)}
        {changes && <Button small onClick={go(ChangePlan)}>Change plan</Button>}
        {changes && <Button small onClick={go(End)}>End</Button>}
        {changes && <Menu words="More" label="More changes to this membership" look="button plain small" items={more} />}
      </>
    )}>
      {m.not_updated_since && <NotUpdated held={m} since={m.not_updated_since} may={changes} />}
      <Facts wide rows={rows(m, person, can("accounts.read"))} />
      {doing && <doing.it held={m} onClose={() => setDoing(undefined)} />}
    </Section>
  );
}

/** Harbor tries again every day by itself, and here at once. */
function NotUpdated({ held: m, since, may }: { held: Held; since: string; may: boolean }) {
  const again = useSave((key) => sure(() => api.POST("/v1/memberships/{id}/catch-up", { params: { path: { id: m.id } }, headers: key })), undefined, () => "The membership is up to date.");
  return (
    <div className="not-updated">
      <p><Problem>Harbor couldn't update this membership on {date(since)}.</Problem> Lists may show an old price or status, and it isn't billed until this is fixed. Harbor tries again every day.</p>
      {again.error && <Failed error={again.error} />}
      {may && <p><Button small busy={again.isPending} onClick={() => again.mutate()}>Try again</Button></p>}
    </div>
  );
}

function rows(m: Held, person: string, bills: boolean): [string, ReactNode][] {
  const people = covered(m), share = m.shares.find((s) => holds(s, m.today)), freeze = m.freezes.find((f) => holds(f, m.today));
  const now = m.prices.findLast((p) => p.for_a_while && holds(p, m.today)) ?? m.prices.findLast((p) => !p.for_a_while && holds(p, m.today));
  const why = now && !["list_price", "imported"].includes(now.code) && now.reason;
  const link = (id: string, name: string): ReactNode => (id === person ? name : <Link key={id} className="link" to={`/members/${id}`}>{name}</Link>);
  const commitment = m.outlook.commitment_ends_on;
  return [
    ["Plan", <>{m.plan}, {price(m.price_minor, m.currency, m.cadence)}{why && <small>{why}{now.to ? `, until ${date(now.to)}` : ""}{now.approved_by ? `, approved by ${now.approved_by}` : ""}</small>}</>],
    ["Status", m.state === "pending" ? `Starts on ${date(m.starts_on)}` : freeze
      ? <>Frozen {freeze.to ? `until ${date(freeze.to)}` : `since ${date(freeze.from)}, with no last day`}<small>{[freeze.name, freeze.fee_minor > 0 ? `${money(freeze.fee_minor, m.currency)} a month` : "No fee", freeze.note !== freeze.name && freeze.note].filter(Boolean).join(", ")}</small></>
      : `Active since ${date(m.starts_on)}`],
    ["People", people.length ? people.flatMap((p, n) => (n === 0 ? [link(p.person_id, p.name)] : [n === people.length - 1 ? " and " : ", ", link(p.person_id, p.name)])) : <Problem>Nobody</Problem>],
    ["Extras", extras(m).length > 0 && extras(m).map((a) => <div key={a.id}>{a.name}, {price(a.price_minor, m.currency, a.cadence)}{(a.from > m.today || a.to) && <small>{a.from > m.today ? `From ${date(a.from)}` : `Until ${date(a.to!)}`}</small>}</div>)],
    ["Next payment", m.outlook.next_payment ? <NextPayment of={m.outlook.next_payment} currency={m.currency} plan={m.plan} company={share?.company} /> : m.outlook.no_last_day ? notKnown : "None"],
    ["Paid by", (bills || m.payer_id !== person) && <>{link(m.payer_id, m.payer)}{bills && <small><Link className="link" to={`/billing/share/${m.id}`}>Who pays how much</Link></small>}</>],
    ["Company", share && `${share.company} pays ${share.basis_points / 100}%${share.to ? ` until ${date(share.to)}` : ""}`],
    ["Commitment", <>{commitment && commitment >= m.today ? `Until ${date(commitment)}` : "No commitment"}<small>{m.notice_days ? `Notice: ${many(m.notice_days, "day")}` : "No notice"}</small></>],
    ["Last day", m.outlook.ends_on && date(m.outlook.ends_on)],
    ["Club", m.club],
    ["Planned", m.ahead.length > 0 && <ul className="planned">{m.ahead.map((e) => <Planned key={e.id + e.kind} entry={e} />)}</ul>],
  ];
}

/** One thing that is still to come, and the way to stop it. */
function Planned({ entry: e }: { entry: Entry }) {
  const [takeBack, sure] = useTakeBack(), undoes = useMay(rightToUndo(e.kind));
  return (
    <li>
      <div>{date(e.on)}: {nameOf(e)}<small>{local(e.text)}</small>{e.why_not && <small>Will not happen. {local(e.why_not)}</small>}</div>
      {undoes && e.can_undo && <TextButton aria-label={`Undo ${nameOf(e)} on ${date(e.on)}`} onClick={() => takeBack(e)}>Undo</TextButton>}
      {sure}
    </li>
  );
}
