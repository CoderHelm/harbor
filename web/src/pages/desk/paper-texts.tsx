import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useDay } from "../../club";
import { count, date } from "../../format";
import { useEverywhere, useSession } from "../../session";
import { Area, Button, DateField, Dialog, Failed, Now, Section, TextButton, toast } from "../../ui";
import { Sure, useChange } from "./common";
import { Words } from "./words";

type Template = Schemas["Template"];
type Version = Schemas["Version"];

export const liveOf = (t: Template) => t.versions.find((v) => v.state === "live");
export const draftOf = (t: Template) => t.versions.find((v) => v.state === "draft");
const waitingOf = (t: Template) => t.versions.filter((v) => v.state === "waits").at(-1);
type Day = (moment: string) => string;
const began = (v: Version, day: Day) => date(v.starts_on ?? day(v.published_at!));

/** Which version people sign now, and which one comes. */
export function standsNow(t: Template, day: Day) {
  const live = liveOf(t), next = waitingOf(t);
  return [live ? `Version ${live.number} is in use since ${began(live, day)}.` : "Not in use yet.", next && `Version ${next.number} starts on ${date(next.starts_on!)}.`].filter(Boolean).join(" ");
}

/** Somebody asked, and nobody answered since. */
export function waits({ second_person, review: r }: Template) {
  return Boolean(second_person && r?.asked_at && !(r.answered_at && new Date(r.answered_at) > new Date(r.asked_at)));
}
export const approved = (t: Template) => !t.second_person || Boolean(t.review?.approved && t.review.same_text);

/** Whoever wrote a draft asks, and someone else reads it and answers. */
export function Review({ template: t, draft }: { template: Template; draft: Version }) {
  const day = useDay("");
  const me = useSession().data?.id;
  const [sending, setSending] = useState(false);
  const fresh = ["templates"], r = t.review, wrote = Boolean(r?.writers.includes(me));
  const params = { path: { id: t.id }, header: { "If-Match": `"${draft.version}"` } };
  const answer = useChange((body: Schemas["ApprovalAnswer"], key) => ask(api.POST("/v1/document-templates/{id}/answer", { params, headers: key, body })), { fresh, done: (_, a) => { setSending(false); toast(a.approved ? "Approved." : "Sent back."); } });
  if (!t.second_person || !r) return null;
  if (r.approved && r.same_text) return <Now title={`${r.answered_by} approved this text`}><p>It can be published as it is. Any change needs a new approval.</p></Now>;
  if (!waits(t)) return r.approved === false ? <Now title={`${r.answered_by} sent this back`}><p>{r.answer_note}</p></Now> : null;
  return (
    <Now title={wrote ? "Someone else has to approve this" : `${r.asked_by} asks you to approve this`} action={!wrote && <><Button onClick={() => { answer.clear(); setSending(true); }}>Send back</Button><Button kind="main" busy={answer.busy} onClick={() => answer.go({ approved: true })}>Approve</Button></>}>
      <p>{r.asked_note ?? (wrote ? `${r.asked_by} asked on ${date(day(r.asked_at!))}.` : "It can be published once you approve it.")}</p>
      {answer.error && !sending && <Failed error={answer.error} />}
      {sending && (
        <Dialog title="Send it back" onClose={() => setSending(false)}>
          <form onSubmit={(e) => { e.preventDefault(); answer.go({ approved: false, note: String(new FormData(e.currentTarget).get("note") ?? "").trim() }); }} noValidate>
            <Area label="What should change" name="note" rows={4} error={answer.wrong("note")} />
            {answer.error && !answer.wrong("note") && <Failed error={answer.error} />}
            <footer><Button onClick={() => setSending(false)}>Cancel</Button><Button type="submit" kind="main" busy={answer.busy}>Send back</Button></footer>
          </form>
        </Dialog>
      )}
    </Now>
  );
}

export function AskApproval({ template: t, draft, onClose }: { template: Template; draft: Version; onClose: () => void }) {
  const go = useChange((form: FormData, key) => ask(api.POST("/v1/document-templates/{id}/ask", { params: { path: { id: t.id }, header: { "If-Match": `"${draft.version}"` } }, headers: key, body: { note: String(form.get("note") ?? "").trim() || undefined } })), { fresh: ["templates"], done: () => { toast("Sent for approval."); onClose(); } });
  return (
    <Dialog title="Ask for approval" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); go.go(new FormData(e.currentTarget)); }} noValidate>
        <p>Anyone else who can edit papers can open this page and approve it or send it back.</p>
        <Area label="Note for them" name="note" optional rows={3} error={go.wrong("note")} />
        {go.error && !go.wrong("note") && <Failed error={go.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={go.busy}>Ask</Button></footer>
      </form>
    </Dialog>
  );
}

export function Publish({ template: t, draft, signs, onClose }: { template: Template; draft: Version; signs: boolean; onClose: () => void }) {
  const [day, setDay] = useState<string | null>(null);
  const effect = useQuery({ queryKey: ["templates", t.id, "effect"], gcTime: 0, queryFn: () => ask(api.GET("/v1/document-templates/{id}/publish", { params: { path: { id: t.id } } })) });
  const publish = useChange((_: null, key) => ask(api.POST("/v1/document-templates/{id}/publish", { params: { path: { id: t.id }, header: { "If-Match": `"${draft.version}"` } }, headers: key, body: { starts_on: day } })), { fresh: ["templates", "unsigned"], done: () => { toast(day ? `Version ${draft.number} starts on ${date(day)}.` : `Version ${draft.number} is in use.`); onClose(); } });
  const again = effect.data?.sign_again ?? 0;
  return (
    <Dialog title={`Publish version ${draft.number}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (effect.data) publish.go(null); }}>
        <p>{signs ? "Everyone who signs from then on will see this text." : "Every letter from then on will use this text."} It cannot be changed afterwards, only replaced by a new version.</p>
        <DateField label="Start date" optional value={day} onChange={(d) => { setDay(d); publish.clear(); }} hint="Leave empty to start now. Any other date starts at midnight at each club." error={publish.wrong("starts_on")} />
        {effect.error ? <Failed error={effect.error} /> : again > 0 && <p><strong>{again === 1 ? "1 person has" : `${count(again)} people have`} to sign again at the next visit.</strong></p>}
        {publish.error && !publish.wrong("starts_on") && <Failed error={publish.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={!effect.data} busy={publish.busy}>Publish</Button></footer>
      </form>
    </Dialog>
  );
}

/** Every version there was. An earlier one can be read, and a new draft can begin with its words. */
export function Versions({ template: t, onStart, loses }: { template: Template; onStart?: (v: Version) => void; loses?: boolean }) {
  const day = useDay("");
  const [reading, setReading] = useState<Version>();
  const [off, setOff] = useState<Version>();
  const stop = useChange((number: number, key) => ask(api.POST("/v1/document-templates/{id}/call-off", { params: { path: { id: t.id } }, headers: key, body: { number } })), { fresh: ["templates", "unsigned"], done: () => { setOff(undefined); toast("Cancelled."); } });
  const all = t.versions.filter((v) => v.state !== "draft");
  const says = (v: Version) => [
    v.state === "live" ? `In use since ${began(v, day)}` : v.state === "waits" ? `Starts on ${date(v.starts_on!)}` : v.state === "called_off" ? "Cancelled before it started" : `In use from ${began(v, day)}`,
    `published ${v.published_by ? `by ${v.published_by} ` : ""}on ${date(day(v.published_at!))}`,
  ].join(", ");
  return (
    <Section title="Published versions">
      {!all.length ? <p className="quiet">None yet.</p> : (
        <ul className="lines">{all.map((v) => <li key={v.id}><span><strong>Version {v.number}</strong><small>{says(v)}</small></span><span className="pair">{onStart && v.state === "waits" && <Button small onClick={() => { stop.clear(); setOff(v); }}>Cancel version</Button>}<Button small aria-label={`Read version ${v.number}`} onClick={() => setReading(v)}>Read</Button></span></li>)}</ul>
      )}
      {reading && (
        <Dialog title={`Version ${reading.number}`} wide onClose={() => setReading(undefined)}>
          <p className="quiet">{says(reading)}.</p>
          <section className="reads" aria-label="Preview"><h3>{reading.title}</h3><Words text={reading.body} heading="h4" /></section>
          {onStart && loses && <p className="quiet">Starting a draft from this version replaces the draft you have.</p>}
          <footer>{onStart && <Button onClick={() => { onStart(reading); setReading(undefined); }}>Start a draft from this version</Button>}<Button kind="main" onClick={() => setReading(undefined)}>Close</Button></footer>
        </Dialog>
      )}
      {off && <Sure title={`Cancel version ${off.number}?`} does="Cancel version" keep="Keep it" busy={stop.busy} onDo={() => stop.go(off.number)} onClose={() => setOff(undefined)}><p>It will not start on {date(off.starts_on!)}. The version stays in this list.</p>{stop.error && <Failed error={stop.error} />}</Sure>}
    </Section>
  );
}

/** Whether a paper takes two people. */
export function SecondPerson() {
  const rule = useQuery({ queryKey: ["paper-approval"], queryFn: () => ask(api.GET("/v1/document-approval")) });
  const [asking, setAsking] = useState(false);
  const sets = [useEverywhere("documents.write"), useEverywhere("settings.manage")].every(Boolean);
  const change = useChange((second_person: boolean, key) => ask(api.PUT("/v1/document-approval", { headers: key, body: { second_person, version: rule.data!.version } })), { fresh: ["paper-approval", "templates"], done: (r) => { setAsking(false); toast(r.second_person ? "Every text now needs a second person's approval." : "Texts no longer need a second person's approval."); } });
  const r = rule.data;
  return (
    <Section title="Before a text is published" aside={r && sets && <TextButton onClick={() => { change.clear(); setAsking(true); }}>Change</TextButton>}>
      {rule.error ? <Failed error={rule.error} again={() => rule.refetch()} /> : <p className="quiet">{!r ? "\u00a0" : r.second_person ? "A second person has to approve it." : "Anyone who can edit texts can publish them without approval."}</p>}
      {asking && r && (
        <Sure title={r.second_person ? "Let one person publish without approval?" : "Require a second person?"} does={r.second_person ? "Let one person publish" : "Require a second person"} busy={change.busy} onDo={() => change.go(!r.second_person)} onClose={() => setAsking(false)}>
          <p>{r.second_person ? "Texts can then be published without anyone else approving them. This is recorded in the activity log." : "Every text has to be approved by someone who did not edit it before it can be published."}</p>
          {change.error && <Failed error={change.error} />}
        </Sure>
      )}
    </Section>
  );
}
