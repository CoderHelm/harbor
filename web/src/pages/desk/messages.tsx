import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useParams, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { count, moment } from "../../format";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, List, Loading, Page, PersonField, Problem, Section, SidePanel, type Someone, TextButton, Tick, toast, Views } from "../../ui";
import { eventWords, Sure, useChange, useEvents, useOneClub } from "./common";
import { useTemplates } from "./documents";

type Message = Schemas["MessageRow"];
const states: Record<string, string> = { waiting: "Waiting", sending: "On its way", sent: "Sent", failed: "Did not arrive", not_sent: "Not sent", unsure: "May not have arrived" };
const stateOf = (m: Message) => (["failed", "unsure"].includes(m.state) ? <Problem>{states[m.state]}</Problem> : states[m.state] ?? m.state);

export const useMessages = (filter: { state?: string; person_id?: string }) => useInfiniteQuery({
  queryKey: ["messages", filter], initialPageParam: undefined as string | undefined,
  queryFn: ({ pageParam }) => ask(api.GET("/v1/messages", { params: { query: { ...filter, after: pageParam } } })),
  getNextPageParam: (last) => last.next ?? undefined, placeholderData: (before) => before,
});

export function MessageList({ query, person }: { query: ReturnType<typeof useMessages>; person?: boolean }) {
  const [open, setOpen] = useState<string>();
  const rows = query.data?.pages.flatMap((p) => p.messages) ?? [], m = rows.find((x) => x.id === open);
  if (query.error) return <Failed error={query.error} again={() => query.refetch()} />;
  if (!query.data) return <Loading />;
  if (!rows.length) return <Empty title="Nothing sent yet" />;
  return (
    <>
      <List label="Messages" first="Subject" rows={rows} old={query.isPlaceholderData} id={(x) => x.id} name={(x) => x.subject} sub={(x) => (x.test ? "Test" : x.event_type ? eventWords(x.event_type) : "Written by staff")} open={(x) => setOpen(x.id)} current={open} columns={[
        ...(person ? [] : [{ name: "To", cell: (x: Message) => <>{x.person ?? x.address}{x.about && x.about !== x.person && <small>About {x.about}</small>}</> }]),
        { name: "When", cell: (x) => moment(x.sent_at ?? x.created_at) }, { name: "Status", phone: true, cell: (x) => <>{stateOf(x)}{x.state === "waiting" && new Date(x.due_at).getTime() > Date.now() + 60_000 && <small>Goes {moment(x.due_at)}</small>}</> },
      ]} more={query.hasNextPage ? { busy: query.isFetchingNextPage, load: () => query.fetchNextPage() } : undefined} />
      {m && (
        <SidePanel title={m.subject} about={moment(m.sent_at ?? m.created_at)} onClose={() => setOpen(undefined)}>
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
  const trouble = query.get("show") === "trouble";
  return (
    <Page title="Messages" actions={view === "rules" && <Button kind="main" onClick={() => setAdding(true)}>Send something new</Button>}>
      <Views label="Messages" items={[{ to: "/messages", name: "Sent", on: !view && !trouble }, { to: "/messages?show=trouble", name: "Did not arrive", on: !view && trouble }, { to: "/messages/rules", name: "What is sent" }, { to: "/messages/setup", name: "Quiet hours and sending" }]} />
      {!view ? <Log key={String(trouble)} state={trouble ? "failed" : undefined} /> : view === "rules" ? <Triggers /> : view === "setup" ? <><Quiet /><Adapters /></> : <Empty title="There is nothing at this address" />}
      {adding && <NewTrigger onClose={() => setAdding(false)} />}
    </Page>
  );
}
const Log = ({ state }: { state?: string }) => <MessageList query={useMessages({ state })} />;

const useAdapters = () => useQuery({ queryKey: ["adapters"], queryFn: () => ask(api.GET("/v1/message-adapters")) });

function Triggers() {
  const all = useQuery({ queryKey: ["triggers"], queryFn: () => ask(api.GET("/v1/message-triggers")) });
  const [ending, setEnding] = useState<Schemas["Trigger"]>();
  const [seeing, setSeeing] = useState<Schemas["Trigger"]>();
  const end = useChange((id: string, key) => ask(api.POST("/v1/message-triggers/{id}/end", { params: { path: { id } }, headers: key })), { fresh: ["triggers"], done: () => { setEnding(undefined); toast("It is no longer sent."); } });
  if (all.error) return <Failed error={all.error} again={() => all.refetch()} />;
  if (!all.data) return <Loading />;
  if (!all.data.length) return <Empty title="Nothing is sent by itself">Choose what happens, and which text goes out when it does.</Empty>;
  return (
    <>
      <List label="What is sent" first="When" rows={all.data} id={(t) => t.id} name={(t) => eventWords(t.event_type)} sub={(t) => (t.purpose === "news" ? "Only to those who said yes to news" : t.any_hour ? "At any hour" : undefined)} columns={[
        { name: "Text", cell: (t) => <Link className="link" to={`/documents/texts/${t.template_id}`}>{t.template}</Link> }, { name: "With", cell: (t) => t.adapter },
        { name: "Last 30 days", right: true, phone: true, cell: (t) => <>{count(t.sent_30_days)}{t.failed_30_days > 0 && <small><Problem>{count(t.failed_30_days)} did not arrive</Problem></small>}</> },
        { name: "Do", quiet: true, right: true, cell: (t) => <span className="pair"><Button small onClick={() => setSeeing(t)}>Try it</Button><Button small onClick={() => setEnding(t)}>Stop</Button></span> },
      ]} />
      {seeing && <Try trigger={seeing} onClose={() => setSeeing(undefined)} />}
      {ending && <Sure title={`Stop sending ${ending.template}?`} does="Stop sending" busy={end.busy} onDo={() => end.go(ending.id)} onClose={() => setEnding(undefined)}><p>What is waiting is not sent either.</p>{end.error && <Failed error={end.error} />}</Sure>}
    </>
  );
}

function NewTrigger({ onClose }: { onClose: () => void }) {
  const texts = useTemplates().data?.filter((t) => t.live && t.kind === "message") ?? [], ways = useAdapters().data?.filter((a) => a.switched_on) ?? [], events = useEvents().data ?? [];
  const add = useChange((form: FormData, key) => { const get = (n: string) => String(form.get(n) ?? ""); return ask(api.POST("/v1/message-triggers", { headers: key, body: { event_type: get("event_type"), template_id: get("template_id"), adapter_id: get("adapter_id"), purpose: get("purpose"), any_hour: form.has("any_hour") } })); }, { fresh: ["triggers"], done: () => { toast("It is sent from now on."); onClose(); } });
  if (!texts.length || !ways.length) return <Dialog title="Send something new" onClose={onClose}><p>{texts.length ? "Add a way to send first, under Quiet hours and sending." : "Write and publish a text of the kind Message first, under Members, Documents."}</p></Dialog>;
  return (
    <Dialog title="Send something new" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
        <Choose key={events.length} label="When" name="event_type" defaultValue="membership.started">{events.map((e) => <option key={e} value={e}>{eventWords(e)}</option>)}</Choose>
        <Choose label="Text" name="template_id">{texts.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}</Choose>
        <Choose label="Send with" name="adapter_id">{ways.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</Choose>
        <Choose label="To" name="purpose"><option value="service">Everyone it is about, unless they said no</option><option value="news">Only those who said yes to news</option></Choose>
        <Tick label="Also during quiet hours" name="any_hour" />
        {add.error && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Start sending</Button></footer>
      </form>
    </Dialog>
  );
}

/** How a message reads for one real person, and a copy to yourself. */
function Try({ trigger: t, onClose }: { trigger: Schemas["Trigger"]; onClose: () => void }) {
  const [person, setPerson] = useState<Someone | null>(null);
  const [address, setAddress] = useState("");
  const channel = useAdapters().data?.find((a) => a.id === t.adapter_id)?.channel ?? "email";
  const asked = { template_id: t.template_id, person_id: person?.id ?? "", channel, purpose: t.purpose };
  const see = useQuery({ queryKey: ["messages", "preview", asked], enabled: Boolean(person), queryFn: () => ask(api.POST("/v1/messages/preview", { body: asked })) });
  const send = useChange((_: null, key) => ask(api.POST("/v1/messages/test", { headers: key, body: { ...asked, adapter_id: t.adapter_id, address: address.trim() } })), { fresh: ["messages"], done: () => toast(`On its way to ${address.trim()}.`) });
  const p = see.data;
  return (
    <Dialog title={t.template} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (person) send.go(null); }} noValidate>
        <PersonField label="As this person gets it" value={person} onChange={setPerson} />
        {see.error && <Failed error={see.error} />}
        {p && (
          <>
            <section className="effect"><h3>{p.subject}</h3><p className="said">{p.body}</p></section>
            <p className="quiet">{p.would_send ? `Goes to ${p.reader}${p.address ? ` at ${p.address}` : ""}.` : `Not sent: ${p.why_not}`}</p>
            <Field label="Send a copy to yourself" type="email" value={address} onChange={(e) => setAddress(e.target.value)} error={send.wrong("address")} autoComplete="email" />
          </>
        )}
        {send.error && !send.wrong("address") && <Failed error={send.error} />}
        <footer><Button onClick={onClose}>Close</Button><Button type="submit" kind="main" disabled={!p || !address.trim()} busy={send.busy}>Send a copy</Button></footer>
      </form>
    </Dialog>
  );
}

function Quiet() {
  const { club } = useOneClub();
  const rules = useQuery({ queryKey: ["message-rules", club?.id], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/message-rules", { params: { query: { club_id: club!.id } } })) });
  const [editing, setEditing] = useState(false);
  const save = useChange((body: Schemas["QuietHours"], key) => ask(api.PUT("/v1/message-rules", { headers: key, body })), { fresh: ["message-rules"], done: () => setEditing(false) });
  const r = rules.data, short = (t: string) => t.slice(0, 5);
  return (
    <Section title="Quiet hours" aside={r && <TextButton onClick={() => setEditing(true)}>Change</TextButton>}>
      {!club ? <p className="quiet">Choose a club at the top.</p> : rules.error ? <Failed error={rules.error} again={() => rules.refetch()} /> : !r ? <Loading rows={1} /> : <Facts rows={[[club.name, r.quiet_from === r.quiet_until ? "None" : `${short(r.quiet_from)} to ${short(r.quiet_until)}. Messages wait until they are over.`]]} />}
      {editing && r && (
        <Dialog title="Quiet hours" onClose={() => setEditing(false)}>
          <form onSubmit={(e) => { e.preventDefault(); const form = new FormData(e.currentTarget), at = (n: string) => `${String(form.get(n)).slice(0, 5)}:00`; save.go({ ...r, quiet_from: at("from"), quiet_until: at("until") }); }} noValidate>
            <div className="two"><Field label="From" type="time" name="from" defaultValue={short(r.quiet_from)} /><Field label="Until" type="time" name="until" defaultValue={short(r.quiet_until)} /></div>
            <p className="hint">The same time twice means none.</p>
            {save.error && <Failed error={save.error} />}
            <footer><Button onClick={() => setEditing(false)}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

const ways: Record<string, string> = { ses: "Amazon SES", webhook: "Your own program", outbox: "Files on this machine" };

function Adapters() {
  const all = useAdapters();
  const [adding, setAdding] = useState(false);
  const [secret, setSecret] = useState<Schemas["MadeAdapter"]>();
  const turn = useChange((a: Schemas["Adapter"], key) => ask(api.PUT("/v1/message-adapters/{id}", { params: { path: { id: a.id }, header: { "If-Match": `"${a.version}"` } }, headers: key, body: { switched_on: !a.switched_on } })), { fresh: ["adapters", "messages"] });
  const [asking, setAsking] = useState<Schemas["Adapter"]>();
  const links = useChange((a: Schemas["Adapter"], key) => ask(api.PUT("/v1/message-adapters/{id}/links", { params: { path: { id: a.id }, header: { "If-Match": `"${a.version}"` } }, headers: key, body: { approved: !a.links_by } })), { fresh: ["adapters", "messages"], done: () => setAsking(undefined) });
  return (
    <Section title="Ways to send" aside={<TextButton onClick={() => setAdding(true)}>Add one</TextButton>}>
      {turn.error && <Failed error={turn.error} />}
      {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !all.data ? <Loading rows={2} /> : (
        <ul className="lines">{all.data.map((a) => <li key={a.id}><span><strong>{a.name}</strong><small>{[ways[a.kind], a.from ?? a.url, !a.switched_on && "Switched off"].filter(Boolean).join(", ")}</small>{a.channel === "email" && <small>{a.links_by ? `May carry links to sign, allowed by ${a.links_by}` : a.kind === "webhook" ? "Never carries links to sign" : "May not carry links to sign yet"}</small>}</span>{a.kind === "ses" && <Button small onClick={() => setAsking(a)}>{a.links_by ? "Stop links" : "Allow links"}</Button>}<Button small busy={turn.busy} onClick={() => turn.go(a)}>{a.switched_on ? "Switch off" : "Switch on"}</Button></li>)}</ul>
      )}
      {asking && (
        <Sure title={asking.links_by ? `Send no more links with ${asking.name}?` : `Send links to sign with ${asking.name}?`} does={asking.links_by ? "Stop links" : "Allow links"} busy={links.busy} onDo={() => links.go(asking)} onClose={() => setAsking(undefined)}>
          <p>{asking.links_by ? "Links that are waiting do not go." : "Whoever opens such a link signs as the person it was sent to. Allow it only when you know who can read this mail on the way."} Everybody who runs Harbor is told.</p>
          {links.error && <Failed error={links.error} />}
        </Sure>
      )}
      {adding && <NewAdapter onClose={() => setAdding(false)} onMade={(m) => { setAdding(false); if (m.adapter.kind === "webhook") setSecret(m); }} />}
      {secret && <SecretDialog secret={secret.secret ?? undefined} onClose={() => setSecret(undefined)} />}
    </Section>
  );
}

export function SecretDialog({ secret, onClose, children }: { secret?: string; onClose: () => void; children?: React.ReactNode }) {
  return (
    !secret ? <Dialog title="The secret was shown once" onClose={onClose}><p>Harbor does not show it again. Make a new one if you lost it.</p><footer><Button kind="main" onClick={onClose}>Done</Button></footer></Dialog> :
    <Dialog title="Keep this secret now" onClose={onClose}>
      <p>It proves that a call comes from Harbor. It is shown once.</p>{children}
      <p><code className="command">{secret}</code></p>
      <footer><Button onClick={() => navigator.clipboard.writeText(secret).then(() => toast("Copied."))}>Copy</Button><Button kind="main" onClick={onClose}>Done</Button></footer>
    </Dialog>
  );
}

function NewAdapter({ onClose, onMade }: { onClose: () => void; onMade: (made: Schemas["MadeAdapter"]) => void }) {
  const [kind, setKind] = useState("ses");
  const add = useChange((form: FormData, key) => { const get = (n: string) => String(form.get(n) ?? "").trim() || undefined; return ask(api.POST("/v1/message-adapters", { headers: key, body: { name: get("name") ?? "", kind, channel: kind === "ses" ? "email" : get("channel") ?? "sms", from: get("from"), url: get("url") } })); }, { fresh: ["adapters"], done: onMade });
  return (
    <Dialog title="Add a way to send" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
        <Choose label="Through" value={kind} onChange={(e) => setKind(e.target.value)}><option value="ses">Amazon SES, for email</option><option value="webhook">Your own program, for text messages or email</option></Choose>
        <Field label="Name" name="name" error={add.wrong("name")} autoComplete="off" />
        {kind === "ses" ? <Field label="From" name="from" hint="An address that Amazon SES has checked, such as Tidewater <hello@example.com>" error={add.wrong("from")} autoComplete="off" />
          : <><Choose label="Sends" name="channel"><option value="sms">Text messages</option><option value="email">Email</option></Choose><Field label="Address" name="url" type="url" hint="Starts with https://" error={add.wrong("url")} autoComplete="off" /></>}
        {add.error && !["name", "from", "url"].some(add.wrong) && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add</Button></footer>
      </form>
    </Dialog>
  );
}
