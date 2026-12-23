import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import api, { ask, Failure, sure, type Schemas } from "../../api";
import { useToday } from "../../club";
import { count, date, dayOf } from "../../format";
import { useEverywhere, useMay, useSession } from "../../session";
import { Button, Choose, DateField, Dialog, Failed, Field, LinkButton, List, Loading, Now, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { Sure, useChange } from "../desk/common";
import "../desk.css";
import { NewRequest } from "./requests";
import { type Ask, goesOn, kinds, states } from "./words";

type Person = { id: string; first_name: string; last_name: string };
type Erasing = Schemas["Erasing"];
const fresh = ["person-privacy", "privacy-requests", "person", "consents"];
const at = (p: Person) => ({ params: { path: { id: p.id } } });

/** What one person asked about their data, what they agreed to, their copy, and erasing them. */
export function MemberPrivacy({ person: p }: { person: Person }) {
  const q = useQuery({ queryKey: ["person-privacy", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/privacy", at(p))) });
  const manages = useEverywhere("settings.manage"), writes = useMay("people.write"), everywhere = useEverywhere("people.write");
  const copies = [useEverywhere("export.read"), useEverywhere("health.read")].every(Boolean);
  const [adding, setAdding] = useState(false);
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={6} />;
  return (
    <>
      <Use person={p} about={q.data} writes={writes} />
      <Agreed person={p} writes={writes} />
      <Section title="Requests" aside={manages && <TextButton onClick={() => setAdding(true)}>Add a request</TextButton>}>
        {!q.data.requests.length ? <p className="quiet">None yet.</p> : (
          <List label="Privacy requests" rows={q.data.requests} id={(r: Ask) => r.id} name={(r) => kinds[r.kind]} sub={(r) => date(r.came_in)} columns={[{ name: "Status", phone: true, cell: (r) => (r.state !== "open" ? `${states[r.state]}${r.answered_on ? `, ${date(r.answered_on)}` : ""}` : r.late ? <Problem>{`Overdue since ${date(r.due_on!)}`}</Problem> : r.due_on ? `Due ${date(r.due_on)}` : "Waiting for proof of identity") }]} />
        )}
        {manages && q.data.requests.some((r) => r.state === "open") && <p><Link className="link" to="/settings/privacy">Open requests</Link></p>}
      </Section>
      {copies && <Copy person={p} />}
      {manages && everywhere && <Erase person={p} />}
      {adding && <NewRequest person={{ id: p.id, name: `${p.first_name} ${p.last_name}` }} onClose={() => setAdding(false)} />}
    </>
  );
}

/** A restriction, and an objection to news. */
function Use({ person: p, about, writes }: { person: Person; about: Schemas["PersonPrivacy"]; writes: boolean }) {
  const [doing, setDoing] = useState<"use" | "news">();
  const [ending, setEnding] = useState<Schemas["Limit"]>();
  const today = useToday();
  const now = about.limits.filter((l) => !l.ended_at), use = now.find((l) => l.what === "use"), news = now.find((l) => l.what === "news");
  const add = useChange((body: Schemas["NewLimit"], key) => ask(api.POST("/v1/people/{id}/limits", { ...at(p), headers: key, body })), { fresh, done: () => { setDoing(undefined); toast("Saved."); } });
  const end = useChange((told_on: string, key) => ask(api.POST("/v1/limits/{id}/end", { params: { path: { id: ending!.id } }, headers: key, body: { told_on } })), { fresh, done: () => { setEnding(undefined); toast("Saved."); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget);
    add.go({ what: doing!, why: String(form.get("why") ?? "").trim(), goes_on: doing === "use" ? form.getAll("goes_on").map(String) : [], agreed_how: String(form.get("agreed_how") ?? "").trim() || undefined });
  };
  const ways = (l: Schemas["Limit"]) => goesOn.filter(([k]) => l.goes_on.includes(k)).map(([, w]) => w.toLowerCase());
  const say = (l: Schemas["Limit"]) => [l.why, l.by, date(dayOf(l.made_at))].filter(Boolean).join(", ");
  return (
    <>
      {use && <Now label="Data use restricted" problem title="Their data is kept but not used" action={writes && <Button onClick={() => { end.clear(); setEnding(use); }}>End restriction</Button>}><p>{ways(use).length ? `Only for ${new Intl.ListFormat(undefined, { type: "conjunction" }).format(ways(use))}, as agreed: ${use.agreed_how}.` : "No visits, bookings or bills."} Harbor sends them no messages, not even bills. Write to them yourself.</p></Now>}
      <Section title="Use of their data">
        <ul className="lines">
          <li><span><strong>{use ? "Data use is restricted" : "Restrict use"}</strong><small>{use ? say(use) : "Keep their data but stop using it, for example while a correction is checked"}</small></span>{!use && writes && <Button small onClick={() => { add.clear(); setDoing("use"); }}>Restrict</Button>}</li>
          <li><span><strong>{news ? "No news or offers" : "Stop news and offers"}</strong><small>{news ? say(news) : "When they object to marketing. It applies at once"}</small></span>{writes && (news ? <Button small onClick={() => { end.clear(); setEnding(news); }}>Allow again</Button> : <Button small onClick={() => { add.clear(); setDoing("news"); }}>Stop</Button>)}</li>
        </ul>
      </Section>
      {doing && (
        <Dialog title={doing === "use" ? `Restrict the use of ${p.first_name}'s data` : `Stop news and offers for ${p.first_name}`} wide={doing === "use"} onClose={() => setDoing(undefined)}>
          <form onSubmit={submit} noValidate>
            {doing === "use" && <p>Harbor then sends them no messages, leaves them out of lists and exports, and does not let them in or book classes for them.</p>}
            <Field label="Reason" name="why" hint={doing === "use" ? "Such as Says the birth date is wrong" : "Such as Asked by email on 4 May"} error={add.wrong("why")} autoComplete="off" />
            {doing === "use" && <>
              <fieldset><legend>What they agreed can continue</legend>{goesOn.map(([k, w]) => <Tick key={k} label={w} name="goes_on" value={k} />)}{about.billed_here && <p className="hint">Harbor bills a membership of theirs. They have to agree to billing, or the membership has to end first.</p>}{add.wrong("goes_on") && <p className="wrong">{add.wrong("goes_on")}</p>}</fieldset>
              <Field label="How they agreed" optional name="agreed_how" hint="Needed when anything continues, such as Email of 4 May" error={add.wrong("agreed_how")} autoComplete="off" />
            </>}
            {add.error && !["why", "goes_on", "agreed_how"].some(add.wrong) && <Failed error={add.error} />}
            <footer><Button onClick={() => setDoing(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>{doing === "use" ? "Restrict" : "Stop"}</Button></footer>
          </form>
        </Dialog>
      )}
      {ending && (
        <Dialog title={ending.what === "use" ? "End the restriction" : "Allow news and offers again"} onClose={() => setEnding(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); end.go(String(new FormData(e.currentTarget).get("told_on") || today)); }} noValidate>
            <p>{ending.what === "use" ? "Tell them before their data is used again." : "Only when they asked for it. They still have to say yes to news under Messages."}</p>
            <DateField label={ending.what === "use" ? "They were told on" : "They asked on"} name="told_on" start={today} max={today} error={end.wrong("told_on")} />
            {end.error && !end.wrong("told_on") && <Failed error={end.error} />}
            <footer><Button onClick={() => setEnding(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={end.busy}>{ending.what === "use" ? "End restriction" : "Allow"}</Button></footer>
          </form>
        </Dialog>
      )}
    </>
  );
}

const abouts: Record<string, string> = { health: "Health questions", photo: "Photos" };

/** What they agreed to beside messages. Taking it back is as short as giving it. */
function Agreed({ person: p, writes }: { person: Person; writes: boolean }) {
  const q = useQuery({ queryKey: ["agreed", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/agreed", at(p))) });
  const signers = useQuery({ queryKey: ["papers", p.id, "signers"], retry: false, queryFn: () => ask(api.GET("/v1/people/{id}/papers", { params: { path: { id: p.id }, query: {} } })) });
  const [on, setOn] = useState<{ about: string; agreed: boolean }>();
  const [past, setPast] = useState(false);
  const save = useChange((body: Schemas["NewAgreed"], key) => ask(api.POST("/v1/people/{id}/agreed", { ...at(p), headers: key, body })), { fresh: ["agreed", "papers"], done: () => { setOn(undefined); toast("Saved."); } });
  const from = signers.data?.signers ?? [];
  return (
    <Section title="Consent" aside={Boolean(q.data?.length) && <TextButton onClick={() => setPast(true)}>History</TextButton>}>
      <p className="quiet">For messages, see the Messages tab.</p>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : (
        <ul className="lines">{Object.entries(abouts).map(([k, w]) => {
          const now = q.data.find((a) => a.about === k);
          return <li key={k}><span><strong>{w}</strong><small>{!now ? "Not asked yet" : [now.agreed ? "Agreed" : "Not agreed", now.how, now.given_by && `by ${now.given_by}`, date(dayOf(now.noted_at))].filter(Boolean).join(", ")}</small></span>{writes && <span className="pair" role="group" aria-label={w}>{[true, false].map((yes) => <Button key={String(yes)} small aria-pressed={now?.agreed === yes} onClick={() => { if (now?.agreed !== yes) { save.clear(); setOn({ about: k, agreed: yes }); } }}>{yes ? "Yes" : "No"}</Button>)}</span>}</li>;
        })}</ul>
      )}
      {on && (
        <Dialog title={`${abouts[on.about]}: ${on.agreed ? "yes" : "no"}`} onClose={() => setOn(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); const form = new FormData(e.currentTarget); save.go({ ...on, how: String(form.get("how") ?? "").trim(), given_by_id: String(form.get("given_by_id") ?? "") || undefined }); }} noValidate>
            {on.about === "health" && !on.agreed && <p>Their health answers are deleted now, unless their records are on hold. This cannot be undone.</p>}
            <Field label="How they said so" name="how" hint="Such as Told staff at the desk" error={save.wrong("how")} autoComplete="off" />
            {from.length > 0 && <Choose label="Said by" name="given_by_id" defaultValue="" error={save.wrong("given_by_id")}><option value="">{p.first_name}</option>{from.map((s) => <option key={s.person_id} value={s.person_id}>{s.name}</option>)}</Choose>}
            {save.error && !save.wrong("how") && !(from.length > 0 && save.wrong("given_by_id")) && <Failed error={save.error} />}
            <footer><Button onClick={() => setOn(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>{on.about === "health" && !on.agreed ? "Save and delete answers" : "Save"}</Button></footer>
          </form>
        </Dialog>
      )}
      {past && <Dialog title="History of consent" wide onClose={() => setPast(false)}><ul className="lines">{q.data?.map((a) => <li key={a.id}><span><strong>{`${abouts[a.about] ?? a.about}: ${a.agreed ? "yes" : "no"}`}</strong>{a.words && <span className="said">{a.words}</span>}<small>{[a.how, a.given_by && `by ${a.given_by}`, a.noted_by, date(dayOf(a.noted_at))].filter(Boolean).join(", ")}</small></span></li>)}</ul><footer><Button kind="main" onClick={() => setPast(false)}>Done</Button></footer></Dialog>}
    </Section>
  );
}

/** Their copy. Staff read their own notes first, as those may name other people. */
function Copy({ person: p }: { person: Person }) {
  const [reading, setReading] = useState(false);
  const [zip, setZip] = useState<string>();
  return (
    <Section title="Copy of their data">
      <ul className="lines"><li><span><strong>Prepare a copy</strong><small>Everything Harbor has about them, with a page to read, files for other programs and their signed papers</small></span>{zip ? <Ready id={zip} /> : <Button small onClick={() => setReading(true)}>Prepare</Button>}</li></ul>
      {reading && <CopyDialog person={p} onMade={(id) => { setReading(false); setZip(id); }} onClose={() => setReading(false)} />}
    </Section>
  );
}

function CopyDialog({ person: p, onMade, onClose }: { person: Person; onMade: (id: string) => void; onClose: () => void }) {
  const texts = useQuery({ queryKey: ["copy-texts", p.id], gcTime: 0, queryFn: () => ask(api.GET("/v1/people/{id}/export/texts", at(p))) });
  const papers = useQuery({ queryKey: ["papers", p.id, "signers"], retry: false, queryFn: () => ask(api.GET("/v1/people/{id}/papers", { params: { path: { id: p.id }, query: {} } })) });
  const [out, setOut] = useState<string[]>([]);
  const write = useChange((given_to: string | undefined, key) => sure(() => api.POST("/v1/people/{id}/export", { ...at(p), headers: key, body: { given_to, leave_out: out } })), { done: (e) => onMade(e.id) });
  const from = papers.data?.signers ?? [];
  return (
    <Dialog title={`Copy of ${p.first_name}'s data`} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); write.go(String(new FormData(e.currentTarget).get("given_to") ?? "") || undefined); }} noValidate>
        {from.length > 0 && <Choose label="Copy for" name="given_to" defaultValue="" hint="A guardian needs proof on file under Documents" error={write.wrong("given_to")}><option value="">{p.first_name}</option>{from.map((s) => <option key={s.person_id} value={s.person_id}>{s.name}</option>)}</Choose>}
        {texts.error ? <Failed error={texts.error} again={() => texts.refetch()} /> : !texts.data ? <Loading rows={3} /> : !texts.data.length ? <p>There are no notes from staff to check.</p> : (
          <fieldset><legend>Notes from staff</legend><p className="hint">Untick any that say something about another person.</p>
            {texts.data.map((t) => <Tick key={t.key} checked={!out.includes(t.key)} onChange={(e) => setOut(e.target.checked ? out.filter((k) => k !== t.key) : [...out, t.key])} label={<span><small>{t.what}</small><span className="said">{t.text}</span></span>} />)}
          </fieldset>
        )}
        {write.error && !write.wrong("given_to") && <Failed error={write.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={write.busy} disabled={!texts.data}>Prepare copy</Button></footer>
      </form>
    </Dialog>
  );
}

function Ready({ id }: { id: string }) {
  const q = useQuery({ queryKey: ["person-export", id], gcTime: 0, refetchInterval: (s) => (s.state.data?.state === "writing" || !s.state.data ? 1_500 : false), queryFn: () => ask(api.GET("/v1/exports/{id}", { params: { path: { id } } })) });
  if (q.error || q.data?.state === "failed") return <span className="wrong">It did not work. Try again.</span>;
  return q.data?.url ? <LinkButton small to={q.data.url} reloadDocument>Download</LinkButton> : <span className="quiet" role="status">Preparing</span>;
}

/** What would go, what stays and why, the request, and what is left to do elsewhere. */
function Erase({ person: p }: { person: Person }) {
  const me = useSession().data?.id;
  const q = useQuery({ queryKey: ["erasure", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/erasure", at(p))), refetchInterval: (s) => (s.state.data?.asked?.agreed_at && !s.state.data.stops.length ? 3_000 : false) });
  const [doing, setDoing] = useState<"look" | "agree" | "there">();
  const again = ["erasure", "person", "person-privacy", "people"], close = () => setDoing(undefined);
  const request = useChange((why: string, key) => sure(() => api.POST("/v1/people/{id}/erasure", { ...at(p), headers: key, body: { why } })), { fresh: again, done: () => { close(); toast("Request saved."); } });
  const agree = useChange((_: void, key) => sure(() => api.POST("/v1/people/{id}/erasure/agree", { ...at(p), headers: key })), { fresh: again, done: () => { close(); toast("Approved."); } });
  const stop = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/erasure/stop", { ...at(p), headers: key })), { fresh: again, done: () => toast("Request stopped.") });
  const there = useChange((_: void, key) => sure(() => api.POST("/v1/people/{id}/erasure/gone-there", { ...at(p), headers: key })), { fresh: again, done: () => { close(); toast("Saved."); } });
  const task = useChange((id: string, key) => ask(api.POST("/v1/erasure-tasks/{id}/done", { params: { path: { id } }, headers: key })), { fresh: ["erasure"] });
  if (q.error) return q.error instanceof Failure && q.error.status === 403 ? null : <Section title="Erase their data"><Failed error={q.error} again={() => q.refetch()} /></Section>;
  if (!q.data) return <Section title="Erase their data"><Loading rows={2} /></Section>;
  const e = q.data, a = e.asked, mine = Boolean(a && !a.agreed_at && a.others_may_agree && a.asked_by_id === me), waits = e.stops.some((s) => s.code === "there");
  const error = stop.error ?? task.error;
  return (
    <Section title="Erase their data">
      {error && <Failed error={error} />}
      <ul className="lines">
        <li><span><strong>{e.erased_at ? `Erased on ${date(dayOf(e.erased_at))}` : !a ? "Erase this person" : a.agreed_at ? (e.stops.length ? "Approved, and waiting" : "Being erased now") : "Waiting for approval"}</strong>
          <small>{e.erased_at ? "Only what is listed here is left" : !a ? "See what is deleted and what stays first. A second staff member has to approve" : `${a.why}. ${a.asked_by} asked on ${date(dayOf(a.asked_at))}. ${a.agreed_at ? `${a.agreed_by} approved. Harbor tries again every day until nothing stops it` : mine ? "You asked, so another person has to approve" : a.others_may_agree ? "A second person has to approve" : "No one else here can approve, so one person can"}`}</small></span>
          {!e.erased_at && (!a ? <Button small onClick={() => { request.clear(); setDoing("look"); }}>Review</Button> : <span className="pair"><Button small busy={stop.busy} onClick={() => stop.go()}>{mine ? "Withdraw" : "Stop"}</Button>{!a.agreed_at && !mine && <Button small onClick={() => { agree.clear(); setDoing("agree"); }}>Review and approve</Button>}</span>)}
        </li>
        {a && waits && <li><span><strong>Erase them in your current system</strong><small>It still runs this person. Harbor erases them once an import no longer has them, or when you confirm it here. The due date of the request does not move</small></span><Button small onClick={() => { there.clear(); setDoing("there"); }}>Confirm</Button></li>}
        {e.elsewhere.map((t) => <li key={t.id}><span><strong>{t.what}</strong><small>{t.done_at ? `Done, ${[t.done_by, date(dayOf(t.done_at))].filter(Boolean).join(", ")}` : t.note ?? "To do outside Harbor"}</small></span>{!t.done_at && <Button small disabled={task.busy} onClick={() => task.go(t.id)}>Mark as done</Button>}</li>)}
      </ul>
      {e.erased_at && e.stays.length > 0 && <Stays of={e} />}
      {(doing === "look" || doing === "agree") && (
        <Dialog title={`Erase ${p.first_name} ${p.last_name}?`} wide onClose={close}>
          <form onSubmit={(ev) => { ev.preventDefault(); if (doing === "agree") agree.go(); else request.go(String(new FormData(ev.currentTarget).get("why") ?? "").trim()); }} noValidate>
            {e.stops.length > 0 && <div role="alert"><h3>Before they can be erased</h3><ul>{e.stops.map((s) => <li key={s.text}>{s.text}</li>)}</ul></div>}
            <div><h3>Deleted</h3><ul className="lines">{e.goes.map((g, n) => <li key={g.what + n}><span>{g.what}</span><span className="quiet">{count(g.rows)}</span></li>)}</ul></div>
            <Stays of={e} />
            {e.works_here && <p>They also have a staff account. It stays with its name and email until it is removed under Users, and so does the history of what they did as staff.</p>}
            <p>What is deleted cannot be restored.</p>
            {doing === "look" && <Field label="Who asked for it, and when" name="why" hint="Such as Asked by email on 4 May. Do not write a name here, as this text stays" error={request.wrong("why")} autoComplete="off" />}
            {[request.error, agree.error].map((x, n) => x && !request.wrong("why") && <Failed key={n} error={x} />)}
            <footer><Button onClick={close}>Cancel</Button><Button type="submit" kind="main" busy={request.busy || agree.busy} disabled={e.stops.some((s) => s.code !== "there")}>{doing === "agree" ? "Approve and erase" : "Request erasure"}</Button></footer>
          </form>
        </Dialog>
      )}
      {doing === "there" && <Sure title="Are they erased in your current system?" does={a?.agreed_at ? "Confirm and erase here" : "Confirm"} busy={there.busy} onDo={() => there.go()} onClose={close}><p>Only confirm when you have checked it there. If an import still has them, Harbor stops that row and shows it to you.</p>{there.error && <Failed error={there.error} />}</Sure>}
    </Section>
  );
}

function Stays({ of: e }: { of: Erasing }) {
  if (!e.stays.length) return null;
  return <div><h3>Kept</h3><ul className="lines">{e.stays.map((s, n) => <li key={s.what + n}><span><strong>{s.what}</strong><small>{`${s.why} ${s.until ? `Deleted on ${date(s.until)}.` : ""}`}</small></span><span className="quiet">{count(s.rows)}</span></li>)}</ul></div>;
}
