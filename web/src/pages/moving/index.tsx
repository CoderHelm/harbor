import { useState } from "react";
import { useParams } from "react-router";
import { Failure } from "../../api";
import { date } from "../../format";
import { Empty, Failed, LinkButton, Loading, Page, Views } from "../../ui";
import { After } from "./after";
import { Apps } from "./apps";
import { Ask } from "./ask";
import { Billing } from "./billing";
import { Classes } from "./classes";
import { Database } from "./database";
import { Files } from "./files";
import { MoveForm } from "./list";
import { Look } from "./look";
import { Steps } from "./steps";
import { Switch } from "./switch";
import { TurnView } from "./turn";
import { type Move, stateWords, useMove } from "./use";
import "./moving.css";

/** Where the move stands, in one line. Nothing when there is nothing to say. */
function about(m: Move) {
  if (m.state === "preparing" && m.switch_on) return `Moves to Harbor on ${date(m.switch_on)}. Your current system runs it until then.`;
  if (m.state === "switched") return "Run by Harbor. The move is still open.";
  return stateWords[m.state] && `${stateWords[m.state]}.`;
}

/** One club on its way to Harbor. */
export function MoveOf() {
  const { id = "", "*": rest = "" } = useParams();
  const [editing, setEditing] = useState(false);
  const q = useMove(id);
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such move" action={<LinkButton to="/move">Go to Move data</LinkButton>} /></Page>;
  if (!q.data) return <Page title="Move">{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={8} />}</Page>;
  const m = q.data, to = `/move/club/${id}`, [view = "", inner, one] = rest.split("/");
  const page = {
    "": <Steps move={m} onEdit={() => setEditing(true)} />, ask: <Ask move={m} />, files: inner === "app" && m.source ? <Apps move={m} source={m.source} code={one} /> : inner === "database" && m.source ? <Database move={m} source={m.source} /> : <Files move={m} />, look: <Look move={m} />, billing: <Billing move={m} />, classes: <Classes move={m} />,
    switch: inner ? <TurnView move={m} turn={inner} /> : <Switch move={m} />, after: <After move={m} />,
  }[view];
  return (
    <Page title={m.name} about={about(m)}>
      <Views label="Move" items={[
        { to, name: "Steps", end: true }, { to: `${to}/ask`, name: "Ask" }, { to: `${to}/files`, name: "Files" }, { to: `${to}/look`, name: "Look" }, { to: `${to}/billing`, name: "Billing" },
        { to: `${to}/classes`, name: "Classes" }, { to: `${to}/switch`, name: "Switch" }, { to: `${to}/after`, name: "After" },
      ]} />
      {page ?? <Empty title="There is nothing at this address" />}
      {editing && <MoveForm move={m} onClose={() => setEditing(false)} />}
    </Page>
  );
}
