import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { useParams } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { ago, count, many, moment } from "../../format";
import { useGoAfter, useOpen, useSearch } from "../../kept";
import { Button, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Page, Problem, Section, SidePanel, TextButton, Tick, toast, Views } from "../../ui";
import { eventWords, Sure, useChange, useEvents, when } from "./common";
import { SecretDialog } from "./messages";

type Endpoint = Schemas["Endpoint"];
type Delivery = Schemas["WebhookDelivery"];
const states: Record<string, string> = { waiting: "Waiting", sending: "On its way", delivered: "Delivered", failed: "Failed", dropped: "Not sent" };
const stateOf = (d: Delivery) => (d.state === "failed" ? <Problem>{states.failed}</Problem> : d.state === "waiting" && d.tries > 0 ? <Problem>Trying again</Problem> : states[d.state] ?? d.state);
const eventsOf = (e: Endpoint) => (e.events.length === 0 ? "Everything" : e.events.length < 3 ? e.events.map(eventWords).join(", ") : many(e.events.length, "event"));

export function Webhooks() {
  const all = useQuery({ queryKey: ["webhooks"], queryFn: () => ask(api.GET("/v1/webhooks")) });
  const [adding, setAdding] = useState(false);
  return (
    <Page title="Webhooks" about="Let your other software know when something happens." actions={<Button kind="main" onClick={() => setAdding(true)}>Add an address</Button>}>
      {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !all.data ? <Loading /> : !all.data.length ? <Empty title="No addresses yet">Harbor sends the events you choose to each address, signs every request, and retries until it gets an answer.</Empty> : (
        <List label="Webhooks" rows={all.data} id={(e) => e.id} name={(e) => e.name} sub={(e) => e.url} to={(e) => `/webhooks/${e.id}`} columns={[
          { name: "Events", cell: eventsOf }, { name: "Last delivered", cell: (e) => (e.last_delivered_at ? ago(e.last_delivered_at) : <span className="quiet">Never</span>) },
          { name: "Last 7 days", right: true, phone: true, cell: (e) => (e.switched_off_at ? "Turned off" : <>{count(e.delivered_7_days)} delivered{e.failed_7_days > 0 && <small><Problem>{count(e.failed_7_days)} failed</Problem></small>}</>) },
        ]} />
      )}
      {adding && <EndpointDialog onClose={() => setAdding(false)} />}
    </Page>
  );
}

function EndpointDialog({ endpoint: e, onClose }: { endpoint?: Endpoint; onClose: () => void }) {
  const go = useGoAfter();
  const events = useEvents().data ?? [];
  const [all, setAll] = useState(!e || e.events.length === 0);
  const [made, setMade] = useState<Schemas["WithSecret"]>();
  const add = useChange((body: Schemas["EndpointFields"], key) => ask(api.POST("/v1/webhooks", { headers: key, body })), { fresh: ["webhooks"], done: setMade });
  const change = useChange((body: Schemas["EndpointFields"], key) => ask(api.PUT("/v1/webhooks/{id}", { params: { path: { id: e!.id }, header: { "If-Match": `"${e!.version}"` } }, headers: key, body })), { fresh: ["webhooks"], done: () => { toast("Changes saved."); onClose(); } });
  const save = e ? change : add;
  const submit = (ev: FormEvent<HTMLFormElement>) => {
    ev.preventDefault();
    const form = new FormData(ev.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim();
    save.go({ name: get("name"), url: get("url"), events: all ? [] : form.getAll("events").map(String), on: e ? form.has("on") : true });
  };
  if (made) return <SecretDialog secret={made.secret ?? undefined} onClose={() => go(`/webhooks/${made.endpoint.id}`)}><p>The program at {made.endpoint.url} needs it to check the signature.</p></SecretDialog>;
  return (
    <Dialog title={e ? `Edit ${e.name}` : "Add an address"} wide onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <Field label="Name" name="name" defaultValue={e?.name} hint="Such as Accounting" error={save.wrong("name")} autoComplete="off" />
        <Field label="Address" name="url" type="url" defaultValue={e?.url} hint="Starts with https://" error={save.wrong("url")} autoComplete="off" />
        <div><Tick label="Send every event" checked={all} onChange={(x) => setAll(x.target.checked)} />{!all && <fieldset className="event-list"><legend className="hidden">Events</legend>{events.map((t) => <Tick key={t} name="events" value={t} defaultChecked={e?.events.includes(t)} label={<>{eventWords(t)} <code className="quiet">{t}</code></>} />)}</fieldset>}{save.wrong("events") && <p className="wrong">{save.wrong("events")}</p>}</div>
        {e && <Tick label="Turned on" name="on" defaultChecked={!e.switched_off_at} />}
        {save.error && !["name", "url", "events"].some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>{e ? "Save changes" : "Add address"}</Button></footer>
      </form>
    </Dialog>
  );
}

export function Webhook() {
  const { id = "" } = useParams();
  const [query, setQuery] = useSearch();
  const [open, setOpen] = useState<"edit" | "secret">();
  const [secret, setSecret] = useState<Schemas["WithSecret"]>();
  const show = query.get("show") ?? "", one = query.get("delivery") ?? undefined;
  const q = useQuery({ queryKey: ["webhooks", id], queryFn: () => ask(api.GET("/v1/webhooks/{id}", { params: { path: { id } } })) });
  const sent = useInfiniteQuery({
    queryKey: ["webhooks", id, "deliveries", show], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/webhooks/{id}/deliveries", { params: { path: { id }, query: { state: show || undefined, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined, placeholderData: (before) => before,
    // Something on its way is soon over, so it is looked at again.
    refetchInterval: (s) => (s.state.data?.pages[0]?.deliveries.some((d) => ["waiting", "sending"].includes(d.state)) ? 3_000 : false),
  });
  const test = useChange((_: null, key) => ask(api.POST("/v1/webhooks/{id}/test", { params: { path: { id } }, headers: key })), { fresh: ["webhooks"], done: (d) => go(d.id) });
  const rotate = useChange((version: number, key) => ask(api.POST("/v1/webhooks/{id}/secret", { params: { path: { id }, header: { "If-Match": `"${version}"` } }, headers: key })), { fresh: ["webhooks"], done: (made) => { setOpen(undefined); setSecret(made); } });
  const go = (d?: string) => setQuery((s) => { if (d) s.set("delivery", d); else s.delete("delivery"); return s; }, { replace: true });
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="This address does not exist" action={<LinkButton to="/webhooks">Go to webhooks</LinkButton>} /></Page>;
  if (q.error) return <Page title="Webhook"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Webhook"><Loading /></Page>;
  const e = q.data, rows = sent.data?.pages.flatMap((p) => p.deliveries) ?? [];
  const at = (s: string) => `/webhooks/${id}${s ? `?show=${s}` : ""}`;
  return (
    <Page title={e.name} about={e.url} actions={<><Button onClick={() => setOpen("edit")}>Edit</Button><Button kind="main" busy={test.busy} disabled={Boolean(e.switched_off_at)} onClick={() => test.go(null)}>Send a test</Button></>}>
      {test.error && <Failed error={test.error} />}
      <Section title="Settings" aside={<TextButton onClick={() => setOpen("secret")}>Change the secret</TextButton>}>
        <Facts rows={[["Status", e.switched_off_at ? `Turned off since ${moment(e.switched_off_at)}` : "On"], ["Events", e.events.length ? e.events.map((t) => <span key={t} className="line">{eventWords(t)}</span>) : "Everything"], ["Secret", e.old_secret_until && `The old one works until ${moment(e.old_secret_until)}`]]} />
      </Section>
      <Section title="Deliveries">
        <Views label="Deliveries" items={[{ to: at(""), name: "All", on: !show }, { to: at("failed"), name: "Failed", on: show === "failed" }, { to: at("waiting"), name: "Waiting", waits: { count: e.waiting, words: "waiting" }, on: show === "waiting" }]} />
        {sent.error ? <Failed error={sent.error} again={() => sent.refetch()} /> : !sent.data ? <Loading /> : !rows.length ? <Empty title={show ? "None" : "Nothing sent yet"} /> : (
          <List label="Deliveries" first="Event" rows={rows} old={sent.isPlaceholderData} id={(d) => d.id} name={(d) => (d.event_type === "webhook.test" ? "Test" : eventWords(d.event_type))} sub={(d) => d.event_type} open={(d) => go(d.id)} current={one} columns={[
            { name: "When", cell: (d) => when(d.created_at) }, { name: "Tries", right: true, cell: (d) => d.tries }, { name: "Status", phone: true, wraps: true, cell: (d) => <>{stateOf(d)}{d.last_problem && d.state !== "delivered" && <small>{d.last_problem}</small>}</> },
          ]} more={sent.hasNextPage ? { busy: sent.isFetchingNextPage, load: () => sent.fetchNextPage() } : undefined} />
        )}
      </Section>
      {one && <DeliveryPanel key={one} id={one} off={Boolean(e.switched_off_at)} onAgain={go} onClose={() => go()} />}
      {open === "edit" && <EndpointDialog endpoint={e} onClose={() => setOpen(undefined)} />}
      {open === "secret" && <Sure title="Change the secret?" does="Change it" busy={rotate.busy} onDo={() => rotate.go(e.version)} onClose={() => setOpen(undefined)}><p>Both secrets work for 24 hours, so nothing is missed while you update your other software.</p>{rotate.error && <Failed error={rotate.error} />}</Sure>}
      {secret && <SecretDialog secret={secret.secret ?? undefined} onClose={() => setSecret(undefined)} />}
    </Page>
  );
}

function DeliveryPanel({ id, off, onAgain, onClose }: { id: string; off: boolean; onAgain: (id: string) => void; onClose: () => void }) {
  const open = useOpen();
  const q = useQuery({ queryKey: ["webhooks", "delivery", id], refetchInterval: (s) => (["waiting", "sending"].includes(s.state.data?.delivery.state ?? "") ? 2_000 : false), queryFn: () => ask(api.GET("/v1/webhook-deliveries/{id}", { params: { path: { id } } })) });
  const again = useChange((_: null, key) => ask(api.POST("/v1/webhook-deliveries/{id}/resend", { params: { path: { id } }, headers: key })), { fresh: ["webhooks"], done: (d) => { toast("Sent again."); if (open()) onAgain(d.id); } });
  const d = q.data;
  const body = (text: string) => { try { return JSON.stringify(JSON.parse(text), null, 2); } catch { return text; } };
  return (
    <SidePanel title={d ? (d.delivery.event_type === "webhook.test" ? "Test" : eventWords(d.delivery.event_type)) : "Delivery"} about={d && when(d.delivery.created_at)} onClose={onClose} foot={<Button disabled={!d || off} busy={again.busy} onClick={() => again.go(null)}>Send again</Button>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !d ? <Loading rows={3} /> : (
        <>
          <Facts rows={[["Status", stateOf(d.delivery)], ["Next try", d.delivery.state === "waiting" && d.delivery.tries > 0 && when(d.delivery.due_at)], ["Event id", <code key="id">{d.delivery.event_id}</code>]]} />
          {again.error && <Failed error={again.error} />}
          <Section title="Tries">{d.attempts.length ? <ul className="lines">{d.attempts.map((t) => <li key={t.number}><span><strong>{t.problem ?? `Answered ${t.status}`}</strong><small>{when(t.tried_at)}, after {count(t.took_ms)} ms</small></span></li>)}</ul> : <p className="quiet">On its way.</p>}</Section>
          <Section title="What was sent"><pre className="body" tabIndex={0}>{body(d.body)}</pre></Section>
        </>
      )}
    </SidePanel>
  );
}
