import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { HOSTED } from "../../hosting";
import { useEverywhere } from "../../session";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, List, Loading, Page, Problem, Section, SidePanel, TextButton, toast, Views } from "../../ui";
import { Sure, useChange, when } from "./common";
import { Kinds, NewKind, useKinds } from "./message-kinds";
import { ClubSending, LeftAlone, Pages, SenderDialog } from "./message-setup";
import { MessageEditor } from "./message-text";
import { OldPrices } from "./old-prices";
import { SendingDomains } from "./sending-domain";

type Message = Schemas["MessageRow"];
const states: Record<string, string> = { waiting: "Waiting", sending: "On its way", sent: "Sent", failed: "Not delivered", not_sent: "Not sent", unsure: "May not have been delivered", came_back: "Bounced", kept: "Held until morning", gathered: "Sent in a summary", would_send: "Would be sent" };
const trouble = ["came_back", "failed", "unsure", "not_sent"];
const stateOf = (m: Message) => (trouble.includes(m.state) ? <Problem>{states[m.state]}</Problem> : states[m.state] ?? m.state);

export const useMessages = (filter: { state?: string; person_id?: string }) => useInfiniteQuery({
  queryKey: ["messages", filter], initialPageParam: undefined as string | undefined,
  queryFn: ({ pageParam }) => ask(api.GET("/v1/messages", { params: { query: { ...filter, after: pageParam } } })),
  getNextPageParam: (last) => last.next ?? undefined, placeholderData: (before) => before,
});

export function MessageList({ query, person }: { query: ReturnType<typeof useMessages>; person?: boolean }) {
  const [open, setOpen] = useState<string>();
  const names = new Map(useKinds().data?.map((k) => [k.kind, k.name]));
  const rows = query.data?.pages.flatMap((p) => p.messages) ?? [], m = rows.find((x) => x.id === open);
  if (query.error) return <Failed error={query.error} again={() => query.refetch()} />;
  if (!query.data) return <Loading />;
  if (!rows.length) return <Empty title="Nothing sent yet" />;
  return (
    <>
      <List label="Messages" first="Subject" rows={rows} old={query.isPlaceholderData} id={(x) => x.id} name={(x) => x.subject} sub={(x) => (x.test ? "Test" : names.get(x.kind) ?? (x.kind === "way_changed" ? "To Harbor administrators" : undefined))} open={(x) => setOpen(x.id)} current={open} columns={[
        ...(person ? [] : [{ name: "To", cell: (x: Message) => <>{x.person ?? x.address}{x.about && x.about !== x.person && <small>About {x.about}</small>}</> }]),
        { name: "When", cell: (x) => when(x.sent_at ?? x.created_at, x.time_zone ?? undefined) }, { name: "Status", phone: true, cell: (x) => <>{stateOf(x)}{trouble.includes(x.state) && x.why && <small>{x.why}</small>}{x.state === "waiting" && new Date(x.due_at).getTime() > Date.now() + 60_000 && <small>{`Goes ${when(x.due_at, x.time_zone ?? undefined)}`.replaceAll(" ", "\u00a0")}</small>}{x.state === "would_send" && new Date(x.due_at).getTime() > Date.now() + 60_000 && <small>{`Goes ${when(x.due_at, x.time_zone ?? undefined)}`.replaceAll(" ", "\u00a0")}</small>}</> },
      ]} more={query.hasNextPage ? { busy: query.isFetchingNextPage, load: () => query.fetchNextPage() } : undefined} />
      {m && (
        <SidePanel title={m.subject} about={when(m.sent_at ?? m.created_at, m.time_zone ?? undefined)} onClose={() => setOpen(undefined)}>
          <Facts rows={[["Status", stateOf(m)], ["Why", m.why], ["To", m.person_id ? <><Link className="link" to={`/members/${m.person_id}`}>{m.person}</Link><small>{m.address}</small></> : m.address], ["About", m.about !== m.person && m.about], ["Sent with", m.adapter]]} />
          <Section title="Text"><p className="said">{m.body}</p></Section>
        </SidePanel>
      )}
    </>
  );
}

export function Messages() {
  const { "*": view = "" } = useParams();
  const [query] = useSearchParams();
  const [adding, setAdding] = useState(false);
  const everywhere = useEverywhere("messages.send");
  const [part, kind] = view.split("/");
  if (part === "texts" && kind) return <MessageEditor key={kind} kind={kind} />;
  const show = trouble.find((t) => t === query.get("show"));
  return (
    <Page title="Messages" actions={view === "texts" && everywhere && <Button kind="main" onClick={() => setAdding(true)}>Add a message</Button>}>
      <Views label="Messages" items={[{ to: "/messages", name: "Sent", on: !view && !show }, { to: "/messages?show=came_back", name: "Not delivered", on: !view && Boolean(show) }, { to: "/messages/texts", name: "What is sent" }, { to: "/messages/setup", name: "Setup" }]} />
      {!view ? <Log key={show ?? "all"} state={show} /> : view === "texts" ? <Kinds /> : view === "setup" ? <><Adapters /><ClubSending /><Pages /><LeftAlone /></> : <Empty title="There is nothing at this address" />}
      {adding && <NewKind onClose={() => setAdding(false)} />}
    </Page>
  );
}
function Log({ state }: { state?: string }) {
  const go = useNavigate(), query = useMessages({ state });
  return (
    <>
      {state && <div className="search"><select aria-label="What happened" value={state} onChange={(e) => go(`/messages?show=${e.target.value}`, { replace: true })}><option value="came_back">Bounced</option><option value="failed">Could not be sent</option><option value="unsure">May not have been delivered</option><option value="not_sent">Not sent</option></select></div>}
      {!state && <OldPrices />}
      <MessageList query={query} />
    </>
  );
}

const useAdapters = () => useQuery({ queryKey: ["adapters"], queryFn: () => ask(api.GET("/v1/message-adapters")) });

const ways: Record<string, string> = { ses: HOSTED ? "Email from Harbor" : "Amazon SES", webhook: "Your own program", outbox: "Files on this machine" };

/** The club's domain, and the ways out that use it. */
function Adapters() {
  const all = useAdapters();
  const [adding, setAdding] = useState<{ domain?: string }>();
  const [secret, setSecret] = useState<Schemas["MadeAdapter"]>();
  const sets = useEverywhere("settings.manage");
  const turn = useChange((a: Schemas["Adapter"], key) => ask(api.PUT("/v1/message-adapters/{id}", { params: { path: { id: a.id }, header: { "If-Match": `"${a.version}"` } }, headers: key, body: { switched_on: !a.switched_on } })), { fresh: ["adapters", "messages"] });
  const [asking, setAsking] = useState<Schemas["Adapter"]>();
  const [checking, setChecking] = useState<Schemas["Adapter"]>();
  const links = useChange((a: Schemas["Adapter"], key) => ask(api.PUT("/v1/message-adapters/{id}/links", { params: { path: { id: a.id }, header: { "If-Match": `"${a.version}"` } }, headers: key, body: { approved: !a.links_by } })), { fresh: ["adapters", "messages"], done: () => setAsking(undefined) });
  return (<>
    {!HOSTED && <SendingDomains senders={all.data} onAdd={(domain) => setAdding({ domain })} />}
    <Section title="Ways to send" aside={sets && <TextButton onClick={() => setAdding({})}>Add one</TextButton>}>
      {turn.error && <Failed error={turn.error} />}
      {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !all.data ? <Loading rows={2} /> : (
        <ul className="lines">{all.data.map((a) => <li key={a.id}><span><strong>{a.name}</strong><small>{[ways[a.kind], a.from ?? a.url, !a.switched_on && "Turned off"].filter(Boolean).join(", ")}</small>{a.channel === "email" && <small>{a.links_by ? `Can send signing links, allowed by ${a.links_by}` : a.kind === "webhook" ? "Never sends signing links" : "Cannot send signing links yet"}</small>}</span>{a.kind === "ses" && !HOSTED && <Button small onClick={() => setChecking(a)}>Check</Button>}{sets && a.kind === "ses" && <Button small onClick={() => setAsking(a)}>{a.links_by ? "Stop links" : "Allow links"}</Button>}{sets && <Button small busy={turn.busy} onClick={() => turn.go(a)}>{a.switched_on ? "Turn off" : "Turn on"}</Button>}</li>)}</ul>
      )}
      {asking && (
        <Sure title={asking.links_by ? `Stop sending signing links with ${asking.name}?` : `Send signing links with ${asking.name}?`} does={asking.links_by ? "Stop links" : "Allow links"} busy={links.busy} onDo={() => links.go(asking)} onClose={() => setAsking(undefined)}>
          <p>{asking.links_by ? "Links that are waiting will not be sent." : "Anyone who opens the link can sign as the person it was sent to. Only allow this if you know who else can read the email."} Every Harbor administrator is notified.</p>
          {links.error && <Failed error={links.error} />}
        </Sure>
      )}
      {checking && <SenderDialog adapter={checking} onClose={() => setChecking(undefined)} />}
      {adding && <NewAdapter domain={adding.domain} onClose={() => setAdding(undefined)} onMade={(m) => { setAdding(undefined); if (m.adapter.kind === "webhook") setSecret(m); }} />}
      {secret && <SecretDialog secret={secret.secret ?? undefined} onClose={() => setSecret(undefined)} />}
    </Section>
  </>);
}

export function SecretDialog({ secret, onClose, children }: { secret?: string; onClose: () => void; children?: React.ReactNode }) {
  return (
    !secret ? <Dialog title="The secret was shown once" onClose={onClose}><p>Harbor will not show it again. Create a new one if you lost it.</p><footer><Button kind="main" onClick={onClose}>Done</Button></footer></Dialog> :
    <Dialog title="Save this secret now" onClose={onClose}>
      <p>Your program uses it to check that a call really comes from Harbor. It is shown only once.</p>{children}
      <p><code className="command">{secret}</code></p>
      <footer><Button onClick={() => navigator.clipboard.writeText(secret).then(() => toast("Copied."))}>Copy</Button><Button kind="main" onClick={onClose}>Done</Button></footer>
    </Dialog>
  );
}

function NewAdapter({ domain, onClose, onMade }: { domain?: string; onClose: () => void; onMade: (made: Schemas["MadeAdapter"]) => void }) {
  const [kind, setKind] = useState("ses");
  const add = useChange((form: FormData, key) => { const get = (n: string) => String(form.get(n) ?? "").trim() || undefined; return ask(api.POST("/v1/message-adapters", { headers: key, body: { name: get("name") ?? "", kind, channel: kind === "ses" ? "email" : get("channel") ?? "sms", from: get("from"), url: get("url") } })); }, { fresh: ["adapters"], done: onMade });
  return (
    <Dialog title="Add a way to send" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
        <Choose label="Through" value={kind} onChange={(e) => setKind(e.target.value)}><option value="ses">{HOSTED ? "Harbor, for email" : "Amazon SES, for email"}</option><option value="webhook">Your own program, for text messages or email</option></Choose>
        <Field label="Name" name="name" defaultValue={domain && "Email"} error={add.wrong("name")} autoComplete="off" />
        {kind === "ses" ? <Field label={HOSTED ? "Club and address for replies" : "From"} name="from" hint={HOSTED ? "Members see the name and reply to the address, such as Tidewater <hello@example.com>" : "The club's name and an address at its domain, such as Tidewater <hello@example.com>"} defaultValue={domain && `hello@${domain}`} error={add.wrong("from")} autoComplete="off" />
          : <><Choose label="Sends" name="channel"><option value="sms">Text messages</option><option value="email">Email</option></Choose><Field label="Address" name="url" type="url" hint="Starts with https://" error={add.wrong("url")} autoComplete="off" /></>}
        {add.error && !["name", "from", "url"].some(add.wrong) && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add</Button></footer>
      </form>
    </Dialog>
  );
}
