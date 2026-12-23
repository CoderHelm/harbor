import { useQuery } from "@tanstack/react-query";
import { type ComponentType, type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { ask } from "../../api";
import { useClub } from "../../club";
import { date, local, many, moment, money } from "../../format";
import { useMay, useSession } from "../../session";
import { type Action, Facts, Failed, List, Loading, Menu, Problem, Section, TextButton } from "../../ui";
import { AddExtra, AddPerson, ChangePayer, ChangePlan, ChangePrice, CompanyPays, CompanyStops, End, EndExtra, extras, FreeDays, Freeze, GiveTo, LastDay, MoveClub, RemovePerson, Unfreeze } from "./changes";
import { covered, type Entry, type Held, holds, price, useHeld, useTakeBack } from "./data";
import { NextPayment } from "./effect";
import { useCan } from "../billing/shared";
import "./memberships.css";

type Doing = ComponentType<{ held: Held; onClose: () => void }>;

/** The memberships of one person, with everything that can be done to them. */
export function Memberships({ person }: { person: string }) {
  const q = useHeld(person), sells = useMay("memberships.write");
  if (q.error) return <Section title="Membership"><Failed error={q.error} again={() => q.refetch()} /></Section>;
  if (!q.data) return <Section title="Membership"><Loading rows={5} /></Section>;
  const now = q.data.filter((m) => m.state !== "ended"), over = q.data.filter((m) => m.state === "ended");
  return (
    <>
      {now.map((m) => <Membership key={m.id} held={m} person={person} />)}
      {!now.length && <Section title="Membership" aside={sells && <Link to={`/members/join?person=${person}`}>Sell a membership</Link>}><p className="quiet">None now.</p></Section>}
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

function Membership({ held: m, person }: { held: Held; person: string }) {
  const [doing, setDoing] = useState<{ it: Doing }>();
  const clubs = useClub().clubs, writes = useSession().data?.permissions["memberships.write"];
  // Null is every club, and no entry at all is none.
  const mine = writes === null || writes?.includes(m.club_id), can = useCan(m.club_id);
  const go = (it: Doing) => () => setDoing({ it });
  const people = covered(m), share = m.shares.find((s) => holds(s, m.today));
  const more = ([
    { name: "Change the price", do: go(ChangePrice) },
    { name: "Give free days", do: go(FreeDays) },
    { name: "Change the last day", do: go(LastDay) },
    { name: "Add an extra", line: true, do: go(AddExtra) },
    extras(m).length > 0 && { name: "End an extra", do: go(EndExtra) },
    people.length < m.covers && { name: "Add a person", line: true, do: go(AddPerson) },
    people.length > 1 && { name: "Remove a person", do: go(RemovePerson) },
    { name: "Give to another person", do: go(GiveTo) },
    { name: "Change who pays", line: true, do: go(ChangePayer) },
    share ? { name: "End the company's part", do: go(CompanyStops) } : { name: "A company pays a part", do: go(CompanyPays) },
    can("billing.write") && { name: "Share the bill", to: `/billing/share/${m.id}` },
    clubs.length > 1 && { name: "Move to another club", line: true, do: go(MoveClub) },
  ] as (Action | false)[]).filter((a) => a !== false);
  return (
    <Section title="Membership" aside={mine && (
      <>
        {m.state === "frozen" ? <TextButton onClick={go(Unfreeze)}>End the freeze</TextButton> : <TextButton onClick={go(Freeze)}>Freeze</TextButton>}
        <TextButton onClick={go(ChangePlan)}>Change plan</TextButton>
        <TextButton onClick={go(End)}>End</TextButton>
        <Menu words="More" label="More changes to this membership" look="link" items={more} />
      </>
    )}>
      <Facts rows={rows(m, person, can("billing.read"))} />
      <Agreed to={m.id} />
      {doing && <doing.it held={m} onClose={() => setDoing(undefined)} />}
    </Section>
  );
}

/** What the member read and agreed to when they bought it online. Nothing for one that was sold at the desk. */
function Agreed({ to: id }: { to: string }) {
  const { data: a, error, refetch } = useQuery({ queryKey: ["agreed", id], queryFn: () => ask(api.GET("/v1/memberships/{id}/agreement", { params: { path: { id } } })) });
  if (error) return <Failed error={error} again={() => refetch()} />;
  if (!a?.words) return null;
  return <Facts rows={[
    ["Agreed online", <>{a.words}<small>{a.agreed_at && moment(a.agreed_at)}. Version {a.words_version}</small></>],
    ["Agreed from", (a.came_from || a.browser) && <>{a.came_from ?? "Address not known"}{a.browser && <small>{a.browser}</small>}</>],
  ]} />;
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
    ["Covers", people.length ? people.flatMap((p, n) => (n === 0 ? [link(p.person_id, p.name)] : [n === people.length - 1 ? " and " : ", ", link(p.person_id, p.name)])) : <Problem>Nobody</Problem>],
    ["Extras", extras(m).length > 0 && extras(m).map((a) => <div key={a.id}>{a.name}, {price(a.price_minor, m.currency, a.cadence)}{(a.from > m.today || a.to) && <small>{a.from > m.today ? `From ${date(a.from)}` : `Until ${date(a.to!)}`}</small>}</div>)],
    ["Next payment", m.outlook.next_payment ? <NextPayment of={m.outlook.next_payment} currency={m.currency} /> : "None"],
    ["Paid by", (bills || m.payer_id !== person) && <>{link(m.payer_id, m.payer)}{bills && <small><Link className="link" to={`/billing/share/${m.id}`}>Who pays how much</Link></small>}</>],
    ["Company", share && `${share.company} pays ${share.basis_points / 100}%${share.to ? ` until ${date(share.to)}` : ""}`],
    ["Commitment", `${commitment && commitment >= m.today ? `Until ${date(commitment)}.` : "None."} ${m.notice_days ? `${many(m.notice_days, "day")} notice to leave.` : "No notice to leave."}`],
    ["Last day", m.outlook.ends_on && date(m.outlook.ends_on)],
    ["Club", m.club],
    ["Planned", m.ahead.length > 0 && <ul className="planned">{m.ahead.map((e) => <Planned key={e.id + e.kind} entry={e} />)}</ul>],
  ];
}

/** One thing that is still to come, and the way to stop it. */
function Planned({ entry: e }: { entry: Entry }) {
  const takeBack = useTakeBack(), writes = useMay("memberships.write");
  return (
    <li>
      <div>{date(e.on)}: {e.title}<small>{local(e.text)}</small>{e.why_not && <small>Will not happen. {local(e.why_not)}</small>}</div>
      {writes && e.can_undo && <TextButton aria-label={`Undo ${e.title} on ${date(e.on)}`} onClick={() => takeBack(e)}>Undo</TextButton>}
    </li>
  );
}
