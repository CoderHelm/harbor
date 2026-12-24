import { useState } from "react";
import { useParams } from "react-router";
import { Failure } from "../../api";
import { date } from "../../format";
import { Empty, Failed, LinkButton, Loading, Page, Views } from "../../ui";
import { Place } from "./actions";
import { After } from "./after";
import { Ask } from "./ask";
import { Billing } from "./billing";
import { Classes } from "./classes";
import { Database } from "./database";
import { Files } from "./files";
import { InFront } from "./front";
import { MoveForm } from "./list";
import { Look } from "./look";
import { Steps } from "./steps";
import { Switch } from "./switch";
import { TurnView } from "./turn";
import { stateWords, useMove } from "./use";
import "./moving.css";

/** One club on its way to Harbor. */
export function MoveOf() {
  const { id = "", "*": rest = "" } = useParams();
  const [editing, setEditing] = useState(false);
  const [place, setPlace] = useState<HTMLElement | null>(null);
  const q = useMove(id);
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such move" action={<LinkButton to="/move">Go to Move data</LinkButton>} /></Page>;
  if (!q.data) return <Page title="Move">{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={8} />}</Page>;
  const m = q.data, to = `/move/club/${id}`, [view = "", inner] = rest.split("/");
  const page = {
    "": <Steps move={m} onEdit={() => setEditing(true)} />, ask: <Ask move={m} />, files: inner === "database" && m.source ? <Database move={m} source={m.source} /> : <Files move={m} />, look: <Look move={m} />, billing: <Billing move={m} />, classes: <Classes move={m} />, front: <InFront move={m} />,
    switch: inner ? <TurnView move={m} turn={inner} /> : <Switch move={m} />, after: <After move={m} />,
  }[view];
  return (
    <Page title={m.name} about={m.state === "preparing" ? `Moves to Harbor on ${date(m.switch_on)}. Your current system runs it until then.` : m.state === "switched" ? "Run by Harbor. The move is still open." : `${stateWords[m.state] ?? m.state}.`} actions={<div className="acts" ref={setPlace} />}>
      <Views label="Move" items={[
        { to, name: "Steps", end: true }, { to: `${to}/ask`, name: "Data request" }, { to: `${to}/files`, name: "Your data" }, { to: `${to}/look`, name: "Compare" }, { to: `${to}/billing`, name: "Billing" },
        { to: `${to}/classes`, name: "Classes" }, { to: `${to}/front`, name: "Connection" }, { to: `${to}/switch`, name: "Switch" }, { to: `${to}/after`, name: "After the switch" },
      ]} />
      <Place value={place}>{page ?? <Empty title="There is nothing at this address" />}</Place>
      {editing && <MoveForm move={m} onClose={() => setEditing(false)} />}
    </Page>
  );
}
