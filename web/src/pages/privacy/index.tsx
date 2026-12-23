import { useState } from "react";
import { useParams, useSearchParams } from "react-router";
import { useMay } from "../../session";
import { Button, Empty, Page, Views } from "../../ui";
import "../desk.css";
import { About } from "./about";
import { Breaches } from "./breaches";
import { Periods } from "./periods";
import { NewRequest, Requests } from "./requests";
import { Wordings } from "./wordings";

/** Requests about personal data, how long it is kept, and what the club has to be able to show. */
export function Privacy() {
  const { "*": view = "" } = useParams();
  const [query] = useSearchParams();
  const [adding, setAdding] = useState(false);
  const logs = useMay("audit.read");
  const closed = query.get("show") === "answered";
  const at = "/settings/privacy";
  return (
    <Page title="Privacy" about="Help with data protection rules such as the GDPR. Your club stays responsible for following them." actions={!view && <Button kind="main" onClick={() => setAdding(true)}>Add a request</Button>}>
      <Views label="Privacy" items={[{ to: at, name: "Requests", on: !view && !closed }, { to: `${at}?show=answered`, name: "Answered", on: !view && closed }, { to: `${at}/keeping`, name: "Retention" }, { to: `${at}/consent`, name: "Consent" }, ...(logs ? [{ to: `${at}/breaches`, name: "Data breaches" }] : []), { to: `${at}/club`, name: "Your club" }]} />
      {!view ? <Requests key={String(closed)} closed={closed} /> : view === "keeping" ? <Periods /> : view === "consent" ? <Wordings /> : view === "breaches" ? <Breaches /> : view === "club" ? <About /> : <Empty title="There is nothing at this address" />}
      {adding && <NewRequest onClose={() => setAdding(false)} />}
    </Page>
  );
}
