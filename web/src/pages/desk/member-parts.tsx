import { useQuery } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClock, useClub, useDay } from "../../club";
import { date, size } from "../../format";
import { useMay } from "../../session";
import { Button, Choose, Dialog, Facts, Failed, Field, List, Loading, Problem, Section, TextButton, toast } from "../../ui";
import { Say } from "../adult";
import { useAddFile } from "./add-file";
import { Face, save, useChange } from "./common";
import { kindWords, whyWords } from "./documents";
import { Visits } from "./entries";
import { Language } from "./message-text";
import { MessageList, useMessages } from "./messages";
import { cameBy, Keeping, otherName, Paper, Signers } from "./papers";
import "../desk.css";

type Person = { id: string; first_name: string; last_name: string };
type Doc = Schemas["DocumentRow"];

/** The papers of one person: what is still to sign, what was signed, and files staff added. */
export function MemberPapers({ person: p }: { person: Person }) {
  const at = useClock();
  const { id: club } = useClub();
  const papers = useQuery({ queryKey: ["papers", p.id, club], queryFn: () => ask(api.GET("/v1/people/{id}/papers", { params: { path: { id: p.id }, query: { club_id: club || undefined } } })) });
  const [link, setLink] = useState<Schemas["SigningLink"]>();
  const writes = useMay("documents.write");
  const [health, setHealth] = useState<string>();
  const [open, setOpen] = useState<Doc>();
  const file = useAddFile(p.id);
  const [taking, setTaking] = useState<Schemas["Attachment"]>();
  const send = useChange((sends: boolean, key) => ask(api.POST("/v1/people/{id}/sign-links", { params: { path: { id: p.id } }, headers: key, body: { at_desk: false, send: sends, address: window.location.origin, club_id: club || undefined } })), { fresh: ["messages"], done: setLink });
  const unknown = Boolean(send.wrong("adult"));
  const fetchFile = useChange(({ id, attached }: { id: string; name: string; attached?: boolean }) => ask(attached ? api.GET("/v1/attachments/{id}/file", { params: { path: { id } }, parseAs: "blob" }) : api.GET("/v1/documents/{id}/file", { params: { path: { id } }, parseAs: "blob" })), { done: (blob, asked) => save(blob as unknown as Blob, asked.name) });
  const remove = useChange((form: FormData, key) => ask(api.POST("/v1/attachments/{id}/remove", { params: { path: { id: taking!.id } }, headers: key, body: { why: String(form.get("why") ?? "").trim() } })), { fresh: ["papers"], done: () => { setTaking(undefined); toast("File removed."); } });
  if (papers.error) return <Failed error={papers.error} again={() => papers.refetch()} />;
  if (!papers.data) return <Loading />;
  const { needed, links_by_hand, documents, attachments, signers, hold, forget } = papers.data;
  const error = (unknown ? null : send.error) ?? fetchFile.error;
  return (
    <>
      {error && <Failed error={error} />}
      {needed.length > 0 && (
        <Section title="To sign" aside={writes && <><TextButton disabled={send.busy} onClick={() => send.go(true)}>Send a link</TextButton>{links_by_hand && <TextButton disabled={send.busy} onClick={() => send.go(false)}>Copy a link</TextButton>}</>}>
          <ul className="lines">{needed.map((n) => <li key={n.requirement_id}><span><strong>{n.title}</strong><small>{whyWords(n)}</small></span>{n.stops_entry && <Problem>Required to check in</Problem>}</li>)}</ul>
        </Section>
      )}
      <Section title="Signed and written">
        {!documents.length ? <p className="quiet">Nothing yet.</p> : (
          <List label="Documents" first="Document" rows={documents} id={(d) => d.id} name={(d) => d.title} sub={(d) => kindWords[d.kind] ?? d.kind} columns={[
            { name: "Date", cell: (d: Doc) => date(at.day(d.created_at, d.club_id ?? "")) },
            { name: "Signed by", cell: (d) => d.signed_name && <>{d.signed_name}{otherName(d) && <small>Name on file {otherName(d)}</small>}<small>{d.taken_back_at ? "No longer valid" : cameBy(d)}</small></> },
            { name: "Good until", cell: (d) => (d.good_until ? date(d.good_until) : d.signed_name && "Does not expire") },
            { name: "Open", quiet: true, right: true, phone: true, cell: (d) => <Button small aria-label={`Open ${d.title}`} onClick={() => setOpen(d)}>Open</Button> },
          ]} />
        )}
      </Section>
      <Section title="Files" aside={writes && <TextButton onClick={file.pick}>Add a file</TextButton>}>
        {file.field}
        {!attachments.length ? <p className="quiet">No files yet. You can add a PDF or a photo of up to 4 MB.</p> : (
          <ul className="lines">{attachments.map((a) => <li key={a.id}><span><strong>{a.name}</strong><small>{[a.private && "Private", size(a.size_bytes), a.added_by, date(at.day(a.created_at)), "not scanned for viruses"].filter(Boolean).join(", ")}</small></span>{writes && <Button small onClick={() => { remove.clear(); setTaking(a); }}>Remove</Button>}<Button small busy={fetchFile.busy} onClick={() => fetchFile.go({ id: a.id, name: a.name, attached: true })}>Download</Button></li>)}</ul>
        )}
      </Section>
      <Signers rows={signers} />
      <Keeping person={p} hold={hold} forget={forget} />
      {open && <Paper doc={open} busy={fetchFile.busy} onDownload={() => fetchFile.go({ id: open.id, name: `${open.title} ${p.first_name} ${p.last_name}.pdf` })} onHealth={() => { setHealth(open.id); setOpen(undefined); }} onClose={() => setOpen(undefined)} />}
      {link && (
        <Dialog title={link.sent ? "The link is on its way" : "A link to sign"} onClose={() => setLink(undefined)}>
          <p>{link.sent ? `${link.signer} will get it by email.` : `For ${link.signer} only.`} It works until {at.moment(link.expires_at)}.</p>
          {link.url ? <><p>The signed paper will show that you shared this link yourself.</p><p><code className="command">{link.url}</code></p></> : !link.sent && <p>It was already shown once. Create a new one if you lost it.</p>}
          <footer>{link.url && <Button onClick={() => navigator.clipboard.writeText(link.url!).then(() => toast("Copied."))}>Copy</Button>}<Button kind="main" onClick={() => setLink(undefined)}>Done</Button></footer>
        </Dialog>
      )}
      {unknown && <Say person={{ ...p, adult: false }} onClose={send.clear} />}
      {health && <Health id={health} onClose={() => setHealth(undefined)} />}
      {taking && (
        <Dialog title={`Remove ${taking.name}?`} onClose={() => setTaking(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); remove.go(new FormData(e.currentTarget)); }} noValidate>
            <p>No one will be able to open it. The file is deleted after 30 days.</p>
            <Field label="Why" name="why" hint="Such as Added to the wrong person" error={remove.wrong("why")} autoComplete="off" />
            {remove.error && !remove.wrong("why") && <Failed error={remove.error} />}
            <footer><Button onClick={() => setTaking(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={remove.busy}>Remove file</Button></footer>
          </form>
        </Dialog>
      )}
    </>
  );
}

function Health({ id, onClose }: { id: string; onClose: () => void }) {
  const q = useQuery({ queryKey: ["health", id], gcTime: 0, queryFn: () => ask(api.GET("/v1/documents/{id}/health-answers", { params: { path: { id } } })) });
  const said = (v: unknown) => (v === true ? "Yes" : v === false ? "No" : String(v));
  return <Dialog title="About health" onClose={onClose}>{q.error ? <Failed error={q.error} /> : !q.data ? <Loading rows={2} /> : <Facts rows={q.data.map((a) => [a.label, said(a.value)])} />}<p className="hint">The history shows that you opened this.</p></Dialog>;
}

/** When they came, and what they come in with. */
export function MemberVisits({ person: p }: { person: Person }) {
  const day = useDay();
  const cards = useQuery({ queryKey: ["cards", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/cards", { params: { path: { id: p.id } } })) });
  const [adding, setAdding] = useState(false);
  const [ending, setEnding] = useState<string>();
  const [code, setCode] = useState(false);
  const picture = useRef<HTMLInputElement>(null);
  const choice = useQuery({ queryKey: ["photo", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/photo/choice", { params: { path: { id: p.id } } })) }), says = choice.data;
  const askAgain = useChange((_: null, key) => ask(api.PUT("/v1/people/{id}/photo/choice", { params: { path: { id: p.id } }, headers: key, body: { declined: false } })), { fresh: ["photo", "entries"], done: () => toast("The front desk will ask for a photo at the next visit.") });
  const add = useChange((form: FormData, key) => ask(api.POST("/v1/people/{id}/cards", { params: { path: { id: p.id } }, headers: key, body: { value: String(form.get("value") ?? "").trim(), kind: String(form.get("kind")) } })), { fresh: ["cards"], done: () => setAdding(false) });
  const end = useChange((form: FormData, key) => ask(api.POST("/v1/people/{id}/cards/end", { params: { path: { id: p.id } }, headers: key, body: { value: ending!, reason: String(form.get("reason") ?? "").trim() } })), { fresh: ["cards"], done: () => { setEnding(undefined); toast("The card no longer works."); } });
  const put = useChange((f: File, key) => ask(api.PUT("/v1/people/{id}/photo", { params: { path: { id: p.id } }, headers: { ...key, "content-type": f.type }, body: f as never, bodySerializer: (b: unknown) => b as BodyInit })), { fresh: ["photo", "entries"], done: () => toast("Photo saved.") });
  const kinds: Record<string, string> = { card: "Card", band: "Band", barcode: "Barcode" };
  return (
    <>
      <Section title="Ways to check in" aside={<><TextButton onClick={() => setCode(true)}>Show the code</TextButton><TextButton onClick={() => setAdding(true)}>Add a card</TextButton></>}>
        {cards.error ? <Failed error={cards.error} again={() => cards.refetch()} /> : !cards.data ? <Loading rows={2} /> : !cards.data.length ? <p className="quiet">No card. The code on their phone always works.</p> : (
          <ul className="lines">{cards.data.map((c) => <li key={c.value + c.created_at}><span><strong>{c.value}</strong><small>{c.ended_at ? `Ended ${date(day(c.ended_at))}. ${c.ended_why ?? ""}` : kinds[c.kind] ?? c.kind}</small></span>{!c.ended_at && <Button small onClick={() => setEnding(c.value)}>Switch off</Button>}</li>)}</ul>
        )}
      </Section>
      <Section title="Photo" aside={<TextButton disabled={put.busy} onClick={() => picture.current?.click()}>{says && !says.photo ? "Add a photo" : "Choose a photo"}</TextButton>}>
        <input ref={picture} type="file" hidden accept="image/jpeg,image/png,image/webp" aria-label="Photo" onChange={(e) => { const f = e.target.files?.[0]; if (f) put.go(f); e.target.value = ""; }} />
        {(put.error ?? askAgain.error ?? choice.error) && <Failed error={put.error ?? askAgain.error ?? choice.error} />}
        <div className="photo-row">
          <Face id={p.id} name={`${p.first_name} ${p.last_name}`} photo={says?.photo} large />
          {says?.declined
            ? <div><strong>{says.by_parent ? "No photo, parent’s choice" : "Chose not to have a photo"}</strong><p className="quiet">{says.by_parent ? "A parent" : "They"} decided this{says.said_at && ` on ${date(day(says.said_at))}`}.{says.said_to && ` Recorded by ${says.said_to}.`} The front desk won’t ask again.</p><Button small busy={askAgain.busy} onClick={() => askAgain.go(null)}>Ask again at the next visit</Button></div>
            : <p className="quiet">The front desk sees it next to the name. JPEG, PNG or WebP, up to 2 MB.</p>}
        </div>
      </Section>
      <Section title="Visits"><Visits person={p.id} /></Section>
      {adding && (
        <Dialog title="Add a card" onClose={() => setAdding(false)}>
          <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="Number" name="value" hint="Scan it here" error={add.wrong("value")} autoComplete="off" />
            <Choose label="Kind" name="kind">{Object.entries(kinds).map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose>
            {add.error && !add.wrong("value") && <Failed error={add.error} />}
            <footer><Button onClick={() => setAdding(false)}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add card</Button></footer>
          </form>
        </Dialog>
      )}
      {ending && (
        <Dialog title={`Switch off ${ending}?`} onClose={() => setEnding(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); end.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="Why" name="reason" hint="Such as Lost" error={end.wrong("reason")} autoComplete="off" />
            {end.error && !end.wrong("reason") && <Failed error={end.error} />}
            <footer><Button onClick={() => setEnding(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={end.busy}>Switch off</Button></footer>
          </form>
        </Dialog>
      )}
      {code && <Code person={p} onClose={() => setCode(false)} />}
    </>
  );
}

/** The changing code, drawn as a picture that a scanner reads. */
function Code({ person: p, onClose }: { person: Person; onClose: () => void }) {
  const q = useQuery({ queryKey: ["entry-code", p.id], gcTime: 0, staleTime: 0, refetchInterval: (s) => (s.state.data ? Math.max(2_000, new Date(s.state.data.good_until).getTime() - Date.now() - 2_000) : false), queryFn: () => ask(api.GET("/v1/people/{id}/entry-code", { params: { path: { id: p.id } } })) });
  return <Dialog title={`Code of ${p.first_name}`} onClose={onClose}>{q.error ? <Failed error={q.error} /> : !q.data ? <Loading rows={2} /> : <img className="code-picture" alt="Entry code" src={`data:image/svg+xml,${encodeURIComponent(q.data.picture)}`} />}<p className="hint">It changes every few seconds, so a photo of it soon stops working.</p></Dialog>;
}

/** Who reads what is about them, what that person agreed to, and what was sent. */
export function MemberMessages({ person: p }: { person: Person }) {
  const reads = useMay("messages.send");
  const who = useQuery({ queryKey: ["message-reader", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/message-reader", { params: { path: { id: p.id } } })) });
  return (
    <>
      {who.error ? <Failed error={who.error} again={() => who.refetch()} /> : !who.data ? <Loading rows={4} /> : who.data.themselves ? <Allowed person={p} /> : <OfChild name={p.first_name} who={who.data} />}
      {reads && <Sent person={p.id} />}
    </>
  );
}

/** The messages about a child go to an adult, whose own choices count. So there is nothing to choose here. */
function OfChild({ name, who: { email, sms } }: { name: string; who: Schemas["MessageReader"] }) {
  const to = (r: Schemas["ReaderOf"]) => r.person_id ? <Link className="link" to={`/members/${r.person_id}/messages`}>{r.name}</Link> : "an adult at another club", one = email && sms && email.person_id === sms.person_id;
  return (
    <Section title="Who gets the messages">
      {!email && !sms && <p>Nobody gets messages about {name}. Add a parent or guardian with an email address.</p>}
      {email && <p>{one || !sms ? "Messages" : "Emails"} about {name} go to {to(email)}.</p>}
      {sms && !one && <p>{email ? "Texts" : "Only texts"} about {name} go to {to(sms)}.{!email && " For emails, add a parent or guardian with an email address."}</p>}
      {(email || sms) && <p className="hint">What they chose for themselves counts for these messages too.</p>}
    </Section>
  );
}

/** What an adult agreed to be sent, and in which language. */
function Allowed({ person: p }: { person: Person }) {
  const day = useDay();
  const all = useQuery({ queryKey: ["consents", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/consents", { params: { path: { id: p.id } } })) });
  const writes = useMay("people.write");
  const set = useChange(({ c, agreed }: { c: Schemas["Consent"]; agreed: boolean }, key) => ask(api.POST("/v1/people/{id}/consents", { params: { path: { id: p.id } }, headers: key, body: { channel: c.channel, purpose: c.purpose, agreed, how: "Told staff" } })), { fresh: ["consents"], done: () => toast("Saved.") });
  const spoken = useQuery({ queryKey: ["language", p.id], queryFn: () => ask(api.GET("/v1/people/{id}/language", { params: { path: { id: p.id } } })) });
  const speak = useChange((language: string, key) => ask(api.PUT("/v1/people/{id}/language", { params: { path: { id: p.id } }, headers: key, body: { language: language || undefined } })), { fresh: ["language"], done: () => toast("Saved.") });
  const channel: Record<string, string> = { email: "Email", sms: "Text message" };
  return (
    <>
      <Section title="Allowed">
        {set.error && <Failed error={set.error} />}
        {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !all.data ? <Loading rows={4} /> : (
          <ul className="lines">{all.data.map((c) => <li key={c.channel + c.purpose}><span><strong>{c.purpose === "news" ? "News" : "About the membership"}, {(channel[c.channel] ?? c.channel).toLowerCase()}</strong><small>{c.how ? `${c.how}${c.noted_at ? `, ${date(day(c.noted_at))}` : ""}` : c.agreed ? "Allowed until they opt out" : "Not asked yet"}</small></span>{writes ? <Answer consent={c} busy={set.busy} onSay={(agreed) => set.go({ c, agreed })} /> : c.agreed ? "Yes" : "No"}</li>)}</ul>
        )}
      </Section>
      {spoken.data && writes && <Section title="Language of messages">{speak.error && <Failed error={speak.error} />}<div className="whose"><Language empty="The language of the club" value={spoken.data.language ?? ""} onChange={(l) => speak.go(l)} /></div></Section>}
    </>
  );
}

/** Yes and No side by side, with what holds now pressed in. The first answer is written down also when it changes nothing. */
function Answer({ consent: c, busy, onSay }: { consent: Schemas["Consent"]; busy: boolean; onSay: (agreed: boolean) => void }) {
  return <span className="pair" role="group" aria-label={`${c.purpose === "news" ? "News" : "About the membership"}, ${c.channel === "email" ? "email" : "text message"}`}>{[true, false].map((yes) => <Button key={String(yes)} small disabled={busy} aria-pressed={c.agreed === yes} onClick={() => { if (c.agreed !== yes || !c.how) onSay(yes); }}>{yes ? "Yes" : "No"}</Button>)}</span>;
}

function Sent({ person }: { person: string }) {
  return <Section title="Sent"><MessageList query={useMessages({ person_id: person })} person /></Section>;
}
