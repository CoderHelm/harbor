import { useState } from "react";
import { useParams } from "react-router";
import { Failure } from "../../api";
import { date } from "../../format";
import { Empty, Failed, LinkButton, Loading, Page, Problem, Views } from "../../ui";
import { After } from "./after";
import { Ask } from "./ask";
import { Billing } from "./billing";
import { Classes } from "./classes";
import { Files } from "./files";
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
  const q = useMove(id);
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such move" action={<LinkButton to="/move">Go to Move data</LinkButton>} /></Page>;
  if (!q.data) return <Page title="Move">{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={8} />}</Page>;
  // What was read last stays, and nobody is told that it is how things stand now.
  const lost = q.isError || q.failureCount > 1;
  const m = q.data, to = `/move/club/${id}`, [view = "", inner] = rest.split("/");
  const page = {
    "": <Steps move={m} onEdit={() => setEditing(true)} />, ask: <Ask move={m} />, files: <Files move={m} />, look: <Look move={m} />, billing: <Billing move={m} />, classes: <Classes move={m} />,
    switch: inner ? <TurnView move={m} turn={inner} lost={lost} /> : <Switch move={m} lost={lost} />, after: <After move={m} />,
  }[view];
  return (
    <Page title={m.name} about={m.state === "preparing" ? `Moves to Harbor on ${date(m.switch_on)}. Your current system runs it until then.` : m.state === "switched" ? "Run by Harbor. The move is still open." : `${stateWords[m.state] ?? m.state}.`}>
      <Views label="Move" items={[
        { to, name: "Steps", end: true }, { to: `${to}/ask`, name: "Ask" }, { to: `${to}/files`, name: "Files" }, { to: `${to}/look`, name: "Look" }, { to: `${to}/billing`, name: "Billing" },
        { to: `${to}/classes`, name: "Classes" }, { to: `${to}/switch`, name: "Switch" }, { to: `${to}/after`, name: "After" },
      ]} />
      {lost && <p role="status"><Problem>Harbor cannot read how this move stands right now. What is here may be old. Harbor keeps trying.</Problem></p>}
      {page ?? <Empty title="There is nothing at this address" />}
      {editing && <MoveForm move={m} onClose={() => setEditing(false)} />}
    </Page>
  );
}
