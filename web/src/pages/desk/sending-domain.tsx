import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useEverywhere } from "../../session";
import { Button, Dialog, Failed, Field, Loading, Problem, Section, TextButton, toast } from "../../ui";
import { Copy } from "../settings/parts";
import { Sure, useChange, when } from "./common";

type Domain = Schemas["SendingDomain"];
const seen: Record<string, string> = { there: "Found", missing: "Not found yet", twice: "The domain is in the name twice", unknown: "Could not be looked up" };
const states: Record<string, string> = { asking: "Setting it up", waiting: "Waiting for the records", verified: "Verified", stopped: "Not verified", unknown: "Not set up" };

/** The domains Harbor set up, asked again while AWS is at work on one. */
export const useSendingDomains = () => useQuery({
  queryKey: ["sending-domains"], enabled: useEverywhere("settings.manage"), queryFn: () => ask(api.GET("/v1/sending-domains")),
  refetchInterval: (q) => (q.state.data?.domains.some((d) => d.busy) ? 2500 : q.state.data?.domains.some((d) => d.state === "waiting") ? 60_000 : false),
});

/** What the domain of the club needs so that email can come from it, and how far that is. */
export function SendingDomains({ senders, onAdd }: { senders?: Schemas["Adapter"][]; onAdd: (domain: string) => void }) {
  const sets = useEverywhere("settings.manage"), [adding, setAdding] = useState(false);
  const all = useSendingDomains();
  const close = () => setAdding(false);
  if (!sets || all.data?.can === false) return null;
  return (
    <Section title="Your domain" aside={Boolean(all.data?.domains.length) && <TextButton onClick={() => setAdding(true)}>Add a domain</TextButton>}>
      {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !all.data ? <Loading rows={2} /> : !all.data.domains.length ? (
        <><p>Email to members comes from your club's own domain, through Amazon SES. Harbor sets the domain up there and shows the records it needs.</p><Button kind="main" onClick={() => setAdding(true)}>Add your domain</Button></>
      ) : all.data.domains.map((d) => <One key={d.id} domain={d} sender={senders?.find((a) => a.kind === "ses" && a.switched_on && isAt(a.from, d.domain))} known={Boolean(senders)} onAdd={() => onAdd(d.domain)} />)}
      {adding && <Add onClose={close} />}
    </Section>
  );
}

/** Whether a sender is at a domain, or at a name under it. */
export const isAt = (from: string | null | undefined, domain: string) => { const its = from?.split("@").pop()?.replace(">", "").trim().toLowerCase(); return its === domain || Boolean(its?.endsWith(`.${domain}`)); };

function Add({ onClose }: { onClose: () => void }) {
  const add = useChange((domain: string, key) => ask(api.POST("/v1/sending-domains", { headers: key, body: { domain } })), { fresh: ["sending-domains"], done: onClose });
  return (
    <Dialog title="Add your domain" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(String(new FormData(e.currentTarget).get("domain") ?? "")); }} noValidate>
        <Field label="Domain" name="domain" hint="The part after the @ in the club's email, such as tidewater.com" error={add.wrong("domain")} autoComplete="off" autoCapitalize="none" spellCheck={false} />
        {add.error && !add.wrong("domain") && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add</Button></footer>
      </form>
    </Dialog>
  );
}

function One({ domain: d, sender, known, onAdd }: { domain: Domain; sender?: Schemas["Adapter"]; known: boolean; onAdd: () => void }) {
  const [sure, setSure] = useState(false);
  const path = { path: { id: d.id } }, done = d.state === "verified";
  const setup = useQuery({ queryKey: ["message-setup"], queryFn: () => ask(api.GET("/v1/message-setup")) });
  const check = useChange((_: null, key) => ask(api.POST("/v1/sending-domains/{id}/check", { params: path, headers: key })), { fresh: ["sending-domains"] });
  const records = useChange((_: null, key) => ask(api.POST("/v1/sending-domains/{id}/records", { params: path, headers: key })), { fresh: ["sending-domains"], done: () => { setSure(false); toast("Harbor is adding the records."); } });
  const test = useChange((language: string, key) => ask(api.POST("/v1/message-kinds/{kind}/test", { params: { path: { kind: "welcome" } }, headers: key, body: { language, dark: false } })), { fresh: ["messages"], done: (t) => toast(`Test sent to ${t.address}.`) });
  const open = d.records.filter((r) => r.seen !== "there");
  return (
    <div className="sending-domain">
      <h3>{d.domain}</h3>
      <p role="status">{["stopped", "unknown"].includes(d.state) ? <Problem>{states[d.state]}</Problem> : states[d.state] ?? d.state}{d.checked_at && <span className="quiet"> Checked {when(d.checked_at)}.</span>}</p>
      {d.problem && <Problem>{d.problem}</Problem>}
      {d.state === "waiting" && <p>{d.zone ? `Harbor can add these records to the Route 53 zone ${d.zone}. Or add them yourself.` : "Add these records where your domain is managed. Each has the type CNAME."} Amazon SES usually finds them within minutes, and looks for three days.</p>}
      {d.state === "stopped" && <p>Amazon SES looked for the records for three days and stopped. Add them, and then start the check again under Identities in the <a className="link" href={console_(d, "identities")} target="_blank" rel="noreferrer">Amazon SES console</a>.</p>}
      {!done && d.records.length > 0 && (
        <ol className="records">{d.records.map((r, n) => (
          <li key={r.name}>
            {r.seen && <p><strong>Record {n + 1}</strong>: {r.seen === "there" ? seen.there : <Problem>{seen[r.seen] ?? r.seen}</Problem>}</p>}
            {r.seen === "twice" && <p>Your provider adds the domain by itself. Enter only {r.name.slice(0, -d.domain.length - 1)} as the name.</p>}
            <div className="two"><Copy label={`Name ${n + 1}`} text={r.name} /><Copy label={`Value ${n + 1}`} text={r.value} /></div>
          </li>
        ))}</ol>
      )}
      {d.account && done && <Account domain={d} />}
      {(check.error || test.error) && <Failed error={(check.error ?? test.error)!} />}
      <p className="doings">
        {!done && d.zone && open.length > 0 && <Button kind="main" busy={d.busy} onClick={() => setSure(true)}>Add the records</Button>}
        {done && known && !sender && <Button kind="main" onClick={onAdd}>Add a sender</Button>}
        {done && sender && setup.data && <Button busy={test.busy} onClick={() => test.go(setup.data.language)}>Send me a test</Button>}
        <Button busy={check.busy || d.busy} onClick={() => check.go(null)}>Check again</Button>
      </p>
      {sure && (
        <Sure title={`Add ${open.length === 1 ? "this record" : `these ${open.length} records`} to ${d.zone}?`} does="Add the records" busy={records.busy} onDo={() => records.go(null)} onClose={() => setSure(false)}>
          <p>They go into the Route 53 zone {d.zone} as CNAME records. A record that is there already stays as it is.</p>
          <ul className="names">{open.map((r) => <li key={r.name}><code>{r.name}</code></li>)}</ul>
          {records.error && <Failed error={records.error} />}
        </Sure>
      )}
    </div>
  );
}

const console_ = (d: Domain, page: string) => { const region = d.account?.region ?? "us-east-1"; return `https://${region}.console.aws.amazon.com/ses/home?region=${region}#/${page}`; };

/** Whether AWS lets the account write to anybody. Asking for it is for the person who answers for the account. */
function Account({ domain: d }: { domain: Domain }) {
  const a = d.account!;
  if (!a.sending) return <p><Problem>AWS has stopped email from this account.</Problem> An administrator of the AWS account can see why in the <a className="link" href={console_(d, "reputation")} target="_blank" rel="noreferrer">Amazon SES console</a>.</p>;
  if (a.everyone) return <p>Harbor can write to anyone, up to {a.a_day.toLocaleString("en-US")} emails a day.</p>;
  if (a.review === "PENDING") return <p><Problem>AWS is looking at your request to write to anyone.</Problem> Until it answers, email reaches only addresses that are verified in Amazon SES.</p>;
  return (
    <p><Problem>Email reaches only addresses that are verified in Amazon SES.</Problem> {a.review === "DENIED" && "AWS turned down the last request. The answer is in the AWS Support Center. "}To write to anyone, an administrator of the AWS account asks for production access in the <a className="link" href={console_(d, "account")} target="_blank" rel="noreferrer">Amazon SES console</a>. <a className="link" href="https://docs.aws.amazon.com/ses/latest/dg/request-production-access.html" target="_blank" rel="noreferrer">What AWS asks</a></p>
  );
}
