import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useDay } from "../../club";
import { date } from "../../format";
import { useEverywhere, useMay } from "../../session";
import { Area, Button, Dialog, Facts, Failed, Field, Loading, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { ChooseClub } from "../choose-club";
import { Sure, useChange, useOneClub, when } from "./common";
import { sayTime } from "../schedule/plan";
import { Language } from "./message-text";

/** What a club decides before it writes to anyone, in the order it is needed. */
export function ClubSending() {
  const { club } = useOneClub(), day = useDay(club?.id);
  const rule = useQuery({ queryKey: ["message-rules", club?.id], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/message-rules", { params: { query: { club_id: club!.id } } })) });
  const [open, setOpen] = useState<"edit" | "begin" | "stop">();
  // For an address that is new here, Harbor asks whether somebody reads it.
  const [replies, setReplies] = useState<string>();
  const close = () => { setOpen(undefined); setReplies(undefined); save.clear(); }, sets = useMay("settings.manage");
  const save = useChange((body: Schemas["MessageRule"], key) => ask(api.PUT("/v1/message-rules", { headers: key, body })), { fresh: ["message-rules", "messages"], done: () => { close(); toast("Saved."); } });
  const fresh = (now?: string | null) => Boolean(replies?.trim()) && replies!.trim().toLowerCase() !== now;
  const r = rule.data, short = (t: string) => t.slice(0, 5);
  if (!club) return <ChooseClub>Each club chooses when it starts sending messages, and at what hours.</ChooseClub>;
  if (rule.error) return <Section title="Sending"><Failed error={rule.error} again={() => rule.refetch()} /></Section>;
  if (!r) return <Section title="Sending"><Loading rows={5} /></Section>;
  return (
    <Section title={club.name} aside={sets && <TextButton onClick={() => setOpen("edit")}>Change</TextButton>}>
      <Facts rows={[
        ["Messages to members", r.sends_from ? <>Sent since {date(day(r.sends_from))} {sets && <TextButton onClick={() => setOpen("stop")}>Stop</TextButton>}</> : <>Nothing is sent yet {sets && <Button small onClick={() => setOpen("begin")}>Start</Button>}</>],
        ["Address in the footer", r.postal ?? "Not added yet"], ["Address for replies", r.replies ?? (r.sends_from ? <Problem>Not added yet. Replies may go to a mailbox that nobody reads.</Problem> : "Not added yet")], ["Phone", r.phone],
        ["Quiet hours", r.quiet_from === r.quiet_until ? "None" : `${sayTime(short(r.quiet_from))} to ${sayTime(short(r.quiet_until))}`],
        ["Daily limit", `${r.most_a_day} per person. The rest are combined into one message the next morning.`],
        ["Notice before a price change", `${r.price_days} days`],
      ]} />
      {open === "edit" && (
        <Dialog title={`Messages from ${club.name}`} onClose={close}>
          <form onSubmit={(e) => { e.preventDefault(); const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim(), at = (n: string) => `${get(n).slice(0, 5)}:00`; save.go({ ...r, postal: get("postal") || undefined, phone: get("phone") || undefined, replies: get("replies") || undefined, replies_read: form.has("read") || undefined, language: get("language") || undefined, quiet_from: at("from"), quiet_until: at("until"), most_a_day: Number(get("most")), price_days: Number(get("price_days")) }); }} noValidate>
            <Area label="Address" name="postal" rows={2} hint="Shown at the bottom of every message" defaultValue={r.postal ?? ""} error={save.wrong("postal")} />
            <Field label="Address for replies" name="replies" type="email" value={replies ?? r.replies ?? ""} onChange={(e) => setReplies(e.target.value)} hint="Members’ replies to an email go here" error={save.wrong("replies")} />
            {fresh(r.replies) && (
              <div>
                <Tick label="Someone at the club reads this mailbox" name="read" aria-describedby="unread" onChange={save.clear} />
                <p className="wrong" id="unread" role="alert">{save.wrong("replies_read")}</p>
              </div>
            )}
            <Field label="Phone" name="phone" type="tel" optional defaultValue={r.phone ?? ""} />
            <Language label="Language" name="language" empty="Same as all clubs" value={r.language ?? ""} />
            <div className="two"><Field label="Quiet from" type="time" name="from" defaultValue={short(r.quiet_from)} /><Field label="Quiet until" type="time" name="until" defaultValue={short(r.quiet_until)} hint="Use the same time twice for no quiet hours" /></div>
            <div className="two"><Field label="Daily limit" type="number" name="most" min={1} max={50} defaultValue={r.most_a_day} error={save.wrong("most_a_day")} /><Field label="Days of notice before a price change" type="number" name="price_days" min={1} max={365} defaultValue={r.price_days} error={save.wrong("price_days")} /></div>
            {save.error && !["postal", "replies", "replies_read", "most_a_day", "price_days"].some(save.wrong) && <Failed error={save.error} />}
            <footer><Button onClick={close}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
      {open === "begin" && <Sure title={`Start sending messages to the members of ${club.name}?`} does="Start" busy={save.busy} onDo={() => save.go({ ...r, sends_from: new Date().toISOString() })} onClose={close}><p>Every message that is turned on will be sent from now on. Nothing is sent for anything that has already happened. If another system still sends messages to these members, turn it off first.</p>{save.error && <Failed error={save.error} />}</Sure>}
      {open === "stop" && <Sure title={`Stop sending messages to the members of ${club.name}?`} does="Stop" busy={save.busy} onDo={() => save.go({ ...r, sends_from: undefined })} onClose={close}><p>Messages that are waiting will not be sent either.</p>{save.error && <Failed error={save.error} />}</Sure>}
    </Section>
  );
}

const pages: [string, string][] = [["account", "The member's account"], ["book", "Classes and bookings"], ["pay", "Paying a balance"], ["card", "Adding a payment method"], ["website", "The club's website"]];
export function Pages() {
  const setup = useQuery({ queryKey: ["message-setup"], queryFn: () => ask(api.GET("/v1/message-setup")) });
  const [editing, setEditing] = useState(false);
  const sets = useEverywhere("settings.manage");
  const save = useChange((body: Schemas["MessageSetup"], key) => ask(api.PUT("/v1/message-setup", { headers: key, body })), { fresh: ["message-setup", "message-text"], done: () => { setEditing(false); toast("Saved."); } });
  const s = setup.data;
  return (
    <Section title="Where buttons lead" aside={s && sets && <TextButton onClick={() => setEditing(true)}>Change</TextButton>}>
      {setup.error ? <Failed error={setup.error} again={() => setup.refetch()} /> : !s ? <Loading rows={4} /> : <Facts rows={[["Harbor's own address", s.address ?? "Not set, so signing links cannot be sent"], ...pages.map(([k, n]): [string, string] => [n, s.links[k] ?? "Left out of messages"])]} />}
      {editing && s && (
        <Dialog title="Where buttons lead" onClose={() => setEditing(false)}>
          <form onSubmit={(e) => { e.preventDefault(); const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim(); save.go({ address: get("address") || undefined, language: get("language"), links: Object.fromEntries(pages.map(([k]) => [k, get(k)]).filter(([, v]) => v)), version: s.version }); }} noValidate>
            <Field label="Harbor's own address" name="address" type="url" hint="The address members use to open Harbor" defaultValue={s.address ?? window.location.origin} error={save.wrong("address")} />
            {pages.map(([k, n]) => <Field key={k} label={n} name={k} type="url" optional defaultValue={s.links[k] ?? ""} error={save.wrong(k)} />)}
            <Language label="Language of every club" name="language" value={s.language} />
            {save.error && !["address", ...pages.map(([k]) => k)].some(save.wrong) && <Failed error={save.error} />}
            <footer><Button onClick={() => setEditing(false)}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

const whys: Record<string, string> = { came_back: "A message bounced", complained: "They marked a message as spam", asked: "They texted STOP" };
export function LeftAlone() {
  const day = useDay();
  const all = useQuery({ queryKey: ["message-stops"], queryFn: () => ask(api.GET("/v1/message-stops")) });
  const [lifting, setLifting] = useState<Schemas["AddressStop"]>();
  const lift = useChange((how: string, key) => ask(api.POST("/v1/message-stops/{id}/lift", { params: { path: { id: lifting!.id } }, headers: key, body: { how } })), { fresh: ["message-stops"], done: () => { setLifting(undefined); toast("Messages to this address are on again."); } });
  if (all.error) return <Section title="Blocked addresses"><Failed error={all.error} again={() => all.refetch()} /></Section>;
  if (!all.data?.length) return null;
  return (
    <Section title="Blocked addresses">
      <ul className="lines">{all.data.map((s) => <li key={s.id}><span><strong>{s.address}</strong><small>{[s.person, `${whys[s.why] ?? s.why} on ${date(day(s.created_at))}`].filter(Boolean).join(". ")}</small>{s.said && <small>{s.said}</small>}</span>{s.why !== "asked" && <Button small onClick={() => setLifting(s)}>Unblock</Button>}</li>)}</ul>
      {lifting && (
        <Dialog title={`Unblock ${lifting.address}?`} onClose={() => setLifting(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); lift.go(String(new FormData(e.currentTarget).get("how") ?? "")); }} noValidate>
            <Field label="How do you know this address works?" name="how" hint="Kept in the activity log" error={lift.wrong("how")} autoComplete="off" />
            {lift.error && !lift.wrong("how") && <Failed error={lift.error} />}
            <footer><Button onClick={() => setLifting(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={lift.busy}>Unblock</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

const states: Record<string, string> = { good: "Good", weak: "Weak", missing: "Missing", unknown: "Unknown" };
/** Whether mailboxes can tell that mail from this sender is really from the club. */
export function SenderDialog({ adapter: a, onClose }: { adapter: Schemas["Adapter"]; onClose: () => void }) {
  const seen = useQuery({ queryKey: ["sender-check", a.id], retry: false, queryFn: () => ask(api.GET("/v1/message-adapters/{id}/check", { params: { path: { id: a.id } } })), refetchInterval: (q) => (q.state.data && !q.state.data.read_at ? 1500 : false) });
  const look = useChange((key_name: string | undefined, key) => ask(api.POST("/v1/message-adapters/{id}/check", { params: { path: { id: a.id } }, headers: key, body: { key_name } })), { fresh: ["sender-check"] });
  const c = seen.data, waiting = look.busy || Boolean(c && !c.read_at);
  return (
    <Dialog title={`Is mail from ${a.name} trusted?`} onClose={onClose}>
      <p>Email services check these three records on the domain of {a.from} to decide whether to trust your email.</p>
      {c?.found && <ul className="lines">{c.found.map((r) => <li key={r.name}><span><strong>{r.name}: {r.state === "good" ? states.good : <Problem>{states[r.state] ?? r.state}</Problem>}</strong><small>{r.says}</small></span></li>)}</ul>}
      {c?.read_at && <p className="quiet">Read {when(c.read_at)}.</p>}
      <form onSubmit={(e) => { e.preventDefault(); look.go(String(new FormData(e.currentTarget).get("key") ?? "").trim() || undefined); }} noValidate>
        <Field label="Name of the key" name="key" optional hint="The part before ._domainkey in the records your sender gave you" error={look.wrong("key_name")} autoComplete="off" />
        {look.error && !look.wrong("key_name") && <Failed error={look.error} />}
        <footer><Button onClick={onClose}>Close</Button><Button type="submit" kind="main" busy={waiting}>{c ? "Check again" : "Check"}</Button></footer>
      </form>
    </Dialog>
  );
}
