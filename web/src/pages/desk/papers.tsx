import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useToday } from "../../club";
import { date, dayOf, moment } from "../../format";
import { useEverywhere, useMay, useSession } from "../../session";
import { Area, Button, DateField, Dialog, Facts, Failed, Field, LinkButton, Loading, Section, TextButton, Tick, toast } from "../../ui";
import { Sure, useChange } from "./common";

type Doc = Schemas["DocumentRow"];
type Person = { id: string; first_name: string; last_name: string };

export function cameBy(d: Doc) {
  if (d.signed_through === "before") return `Signed in ${d.signed_in}, not in Harbor`;
  if (d.witnessed_by) return `At the desk with ${d.witnessed_by}`;
  if (d.signed_through === "email") return d.sent_to ? `Link sent to ${d.sent_to}` : "Link sent by email";
  return `Link passed on by hand${d.link_by ? ` by ${d.link_by}` : ""}`;
}

/** The name in Harbor of whoever the link was made for, when another one was typed. */
export const otherName = (d: Doc) => { const plain = (t?: string | null) => t?.trim().replace(/\s+/g, " ").toLocaleLowerCase(); return d.signer && d.signed_name && plain(d.signer) !== plain(d.signed_name) ? d.signer : undefined; };

/** One paper: who signed it, how that is known, and what can be done with it. */
export function Paper({ doc: d, busy, onDownload, onHealth, onClose }: { doc: Doc; busy: boolean; onDownload: () => void; onHealth: () => void; onClose: () => void }) {
  const [taking, setTaking] = useState(false);
  const writes = useMay("documents.write"), health = useMay("health.read");
  const back = useChange((form: FormData, key) => ask(api.POST("/v1/documents/{id}/take-back", { params: { path: { id: d.id } }, headers: key, body: { why: String(form.get("why") ?? "").trim() } })), { fresh: ["papers", "unsigned", "history"], done: () => { toast("It no longer counts."); onClose(); } });
  const rows: [string, React.ReactNode][] = [["Date", moment(d.created_at)]];
  if (d.signed_name) rows.push(["Signed by", d.signed_name], ["On record as", otherName(d)], ["How", cameBy(d)], ["Good until", d.good_until ? date(d.good_until) : "No end"]);
  if (d.proven_by) rows.push(["Code sent to", d.proven_by]);
  if (d.recorded_by) rows.push(["Brought in by", d.recorded_by]);
  if (d.taken_back_at) rows.push(["Stopped counting", `${date(dayOf(d.taken_back_at))}. ${d.taken_back_why}`]);
  if (d.file_sha256) rows.push(["Fingerprint", <code key="print" className="print">{d.file_sha256}</code>]);
  if (taking) return (
    <Dialog title={`${d.title} no longer counts`} onClose={() => setTaking(false)}>
      <form onSubmit={(e) => { e.preventDefault(); back.go(new FormData(e.currentTarget)); }} noValidate>
        <p>The paper is kept as it was signed. From now on it is asked for again.</p>
        <Field label="Why" name="why" hint="Such as The other parent does not agree" error={back.wrong("why")} autoComplete="off" />
        {back.error && !back.wrong("why") && <Failed error={back.error} />}
        <footer><Button onClick={() => setTaking(false)}>Cancel</Button><Button type="submit" kind="main" busy={back.busy}>Stop counting it</Button></footer>
      </form>
    </Dialog>
  );
  return (
    <Dialog title={d.title} onClose={onClose}>
      <Facts rows={rows} />
      {!d.file_sha256 && <p className="hint">There is no file. It was signed in {d.signed_in} and only written down here.</p>}
      <footer>{writes && d.signed_name && !d.taken_back_at && <Button onClick={() => setTaking(true)}>It no longer counts</Button>}{health && d.has_health_answers && <Button onClick={onHealth}>Health answers</Button>}{d.file_sha256 && <Button kind="main" busy={busy} onClick={onDownload}>Download</Button>}</footer>
    </Dialog>
  );
}

/** Who may sign for a child, and how staff know. */
export function Signers({ rows }: { rows: Schemas["Signer"][] }) {
  const [on, setOn] = useState<Schemas["Signer"]>();
  const writes = useMay("documents.write");
  const note = useChange((form: FormData, key) => ask(api.PUT("/v1/relationships/{id}/proof", { params: { path: { id: on!.relationship_id } }, headers: key, body: { how: String(form.get("how") ?? "").trim() } })), { fresh: ["papers"], done: () => { setOn(undefined); toast("Saved."); } });
  if (!rows.length) return null;
  return (
    <Section title="May sign for them">
      <ul className="lines">{rows.map((s) => <li key={s.relationship_id}><span><strong>{s.name}</strong><small>{s.proof ? `${s.proof}. ${[s.noted_by, s.noted_at && date(dayOf(s.noted_at))].filter(Boolean).join(", ")}` : "Nobody wrote down how we know"}</small></span>{writes && <Button small onClick={() => { note.clear(); setOn(s); }}>{s.proof ? "Change" : "Add proof"}</Button>}</li>)}</ul>
      {on && (
        <Dialog title={`How do you know that ${on.name} may sign?`} onClose={() => setOn(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); note.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="What you saw" name="how" defaultValue={on.proof ?? ""} hint="Such as Birth certificate seen at the desk. Do not write a number from it." error={note.wrong("how")} autoComplete="off" />
            {note.error && !note.wrong("how") && <Failed error={note.error} />}
            <footer><Button onClick={() => setOn(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={note.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

/** What a person can ask of a club about their own data, and what a claim asks of it. */
export function Keeping({ person: p, hold, forget: asked }: { person: Person; hold?: Schemas["PaperHold"] | null; forget?: Schemas["ForgetRequest"] | null }) {
  const [open, setOpen] = useState<"hold" | "forget" | "agree">();
  const [told, setTold] = useState<Schemas["Forgetting"]>();
  const [zip, setZip] = useState<string>();
  const settings = useEverywhere("settings.manage"), holds = useMay("settings.manage");
  const reads = [useEverywhere("export.read"), useEverywhere("health.read")].every(Boolean), deletes = [settings, useEverywhere("documents.write")].every(Boolean);
  const me = useSession().data?.id;
  const path = { params: { path: { id: p.id } } };
  const place = useChange((form: FormData, key) => ask(api.POST("/v1/people/{id}/hold", { ...path, headers: key, body: { why: String(form.get("why") ?? "").trim() } })), { fresh: ["papers"], done: () => { setOpen(undefined); toast("Everything about them is kept."); } });
  const end = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/hold/end", { ...path, headers: key })), { fresh: ["papers"], done: () => toast("The hold is over.") });
  const seen = (f: Schemas["Forgetting"]) => { setOpen(undefined); setTold(f); };
  const forget = useChange((form: FormData, key) => ask(api.POST("/v1/people/{id}/papers/forget", { ...path, headers: key, body: { why: String(form.get("why") ?? "").trim() } })), { fresh: ["papers"], done: seen });
  const agree = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/papers/forget/agree", { ...path, headers: key })), { fresh: ["papers"], done: seen });
  const stop = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/papers/forget/stop", { ...path, headers: key })), { fresh: ["papers"], done: () => toast("Nothing more is deleted.") });
  const write = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/export", { ...path, headers: key })), { done: (e) => setZip(e.id) });
  const error = end.error ?? write.error ?? stop.error;
  const mine = Boolean(asked && asked.others_may_agree && asked.asked_by_id === me);
  if (!reads && !holds && !deletes && !hold && !asked) return null;
  return (
    <Section title="Their data">
      {error && <Failed error={error} />}
      <ul className="lines">
        {reads && <li><span><strong>Give them everything</strong><small>All Harbor holds about them, with their signed papers, as one zip</small></span>{zip ? <Ready id={zip} /> : <Button small busy={write.busy} onClick={() => write.go()}>Prepare</Button>}</li>}
        {(hold || holds) && <li><span><strong>{hold ? "Everything is held" : "Hold everything"}</strong><small>{hold ? `${hold.why}. ${[hold.placed_by, date(dayOf(hold.placed_at))].filter(Boolean).join(", ")}` : "For a claim or a legal case, so that nothing is deleted"}</small></span>{hold ? settings && <Button small busy={end.busy} onClick={() => end.go()}>End the hold</Button> : <Button small onClick={() => { place.clear(); setOpen("hold"); }}>Hold</Button>}</li>}
        {(asked || deletes) && <li><span><strong>{asked ? (asked.approved_at ? "Their papers are being deleted" : "Delete their papers?") : "Delete their papers"}</strong><small>{asked ? `${asked.why}. ${asked.asked_by} asked on ${date(dayOf(asked.asked_at))}. ${asked.approved_at ? `${asked.approved_by} agreed. What is left goes on its day` : mine ? "You asked, so another person has to agree" : asked.others_may_agree ? "It waits for a second person" : "Nobody else here may agree, so one person can"}` : "When they ask for it. A second member of staff has to agree"}</small></span>{!deletes ? null : asked ? <span className="pair"><Button small busy={stop.busy} onClick={() => stop.go()}>{mine && !asked.approved_at ? "Take it back" : "Stop"}</Button>{!asked.approved_at && !mine && <Button small onClick={() => { agree.clear(); setOpen("agree"); }}>Agree</Button>}</span> : <Button small onClick={() => { forget.clear(); setOpen("forget"); }}>Delete</Button>}</li>}
      </ul>
      {open === "hold" && (
        <Dialog title={`Hold everything about ${p.first_name}`} onClose={() => setOpen(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); place.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="Why" name="why" hint="Such as Claim about a fall in the pool" error={place.wrong("why")} autoComplete="off" />
            {place.error && !place.wrong("why") && <Failed error={place.error} />}
            <footer><Button onClick={() => setOpen(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={place.busy}>Hold</Button></footer>
          </form>
        </Dialog>
      )}
      {open === "forget" && (
        <Dialog title={`Delete the papers of ${p.first_name}?`} onClose={() => setOpen(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); forget.go(new FormData(e.currentTarget)); }} noValidate>
            <p>Nothing goes yet. A second member of staff has to agree first.</p>
            <Field label="Who asked for it, and when" name="why" hint="Such as Asked by email on 4 May. This stays in the history" error={forget.wrong("why")} autoComplete="off" />
            {forget.error && !forget.wrong("why") && <Failed error={forget.error} />}
            <footer><Button onClick={() => setOpen(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={forget.busy}>Ask for it</Button></footer>
          </form>
        </Dialog>
      )}
      {open === "agree" && <Sure title={`Delete the papers of ${p.first_name}?`} does="Agree and delete" busy={agree.busy} onDo={() => agree.go()} onClose={() => setOpen(undefined)}><p>Signed papers and files past their time are deleted now and cannot be brought back. The history keeps that they were here, and not what was in them.</p>{agree.error && <Failed error={agree.error} />}</Sure>}
      {told && (
        <Dialog title={!told.goes ? "Nothing can go yet" : told.request.approved_at ? `${told.goes} deleted` : `${told.goes} can go`} onClose={() => setTold(undefined)}>
          {!told.request.approved_at && <p>Ask somebody else in the team to open this page and agree.</p>}
          {told.stays.length > 0 && <><p>These are kept longer, and go by themselves:</p><ul className="lines">{told.stays.map((s) => <li key={s.id}><span><strong>{s.title}</strong><small>{s.until ? `Kept until ${date(s.until)}` : "Kept while the membership goes on, while they are held, or while a bank asks about a payment"}</small></span></li>)}</ul></>}
          <footer><Button kind="main" onClick={() => setTold(undefined)}>Done</Button></footer>
        </Dialog>
      )}
    </Section>
  );
}

function Ready({ id }: { id: string }) {
  const q = useQuery({ queryKey: ["person-export", id], gcTime: 0, refetchInterval: (s) => (s.state.data?.state === "writing" || !s.state.data ? 1_500 : false), queryFn: () => ask(api.GET("/v1/exports/{id}", { params: { path: { id } } })) });
  if (q.error || q.data?.state === "failed") return <span className="wrong">It did not work. Try again.</span>;
  return q.data?.url ? <LinkButton small to={q.data.url} reloadDocument>Download</LinkButton> : <span className="quiet" role="status">Preparing</span>;
}

/** How somebody signs at this club. */
export function SigningRules({ club }: { club: { id: string; name: string } }) {
  const [open, setOpen] = useState(false);
  const rule = useQuery({ queryKey: ["signing-rule", club.id], queryFn: () => ask(api.GET("/v1/document-rules", { params: { query: { club_id: club.id } } })) });
  const change = useChange((form: FormData, key) => ask(api.PUT("/v1/document-rules", { headers: key, body: { club_id: club.id, version: rule.data!.version, links_by_hand: form.has("links_by_hand"), asks_code: form.has("asks_code"), needs_proof: form.has("needs_proof"), electronic: String(form.get("electronic") ?? "").trim() || undefined, lets_in_until: String(form.get("lets_in_until") ?? "") || undefined } })), { fresh: ["signing-rule", "papers", "unsigned"], done: () => { setOpen(false); toast("Saved."); } });
  const r = rule.data, sets = useMay("settings.manage"), today = useToday(club.id);
  return (
    <Section title={`Signing at ${club.name}`} aside={r && sets && <TextButton onClick={() => { change.clear(); setOpen(true); }}>Change</TextButton>}>
      {rule.error ? <Failed error={rule.error} again={() => rule.refetch()} /> : !r ? <Loading rows={3} /> : (
        <Facts rows={[
          ["Links", r.links_by_hand ? "Sent by Harbor, or copied by staff" : "Sent by Harbor only"],
          ["Code", r.asks_code ? "Needed with every link" : "Not asked for"],
          ["Signing for a child", r.needs_proof ? "Only once staff wrote down how they know" : "By whoever is a guardian in Harbor"],
          ["Before they sign", r.electronic ? "They read your own words" : "They read Harbor's words"],
          ["At the door", r.lets_in_until && today <= r.lets_in_until ? `A missing paper only reminds until ${date(r.lets_in_until)}` : "As each paper says"],
        ]} />
      )}
      {open && r && (
        <Dialog title={`Signing at ${club.name}`} wide onClose={() => setOpen(false)}>
          <form onSubmit={(e) => { e.preventDefault(); change.go(new FormData(e.currentTarget)); }} noValidate>
            <Tick label={<Told says="Staff may copy a link and pass it on" more="The paper then says who did" />} name="links_by_hand" defaultChecked={r.links_by_hand} />
            <Tick label={<Told says="Ask for a code with every link" more="Harbor emails six digits to the signer. A link somebody passed on opens nothing" />} name="asks_code" defaultChecked={r.asks_code} />
            <Tick label={<Told says="A guardian signs only after you checked their right to" more="Staff write down what they saw" />} name="needs_proof" defaultChecked={r.needs_proof} />
            <DateField label="Let people in without their papers until" optional name="lets_in_until" start={r.lets_in_until} from={today} hint="For a club that has just moved to Harbor. Until then they are only reminded" error={change.wrong("lets_in_until")} />
            <Words error={change.wrong("electronic")} start={r.electronic ?? ""} />
            {change.error && !change.wrong("electronic") && <Failed error={change.error} />}
            <footer><Button onClick={() => setOpen(false)}>Cancel</Button><Button type="submit" kind="main" busy={change.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

const Told = ({ says, more }: { says: string; more: string }) => <span>{says}<small className="tick-more">{more}</small></span>;
const Words = ({ start, error }: { start: string; error?: string }) => <Area label="What they read before they sign" optional name="electronic" rows={5} defaultValue={start} hint="Empty uses Harbor's words. Say that they can have paper instead, and a copy" error={error} />;

const kinds: Record<string, string> = { waiver: "Waivers", contract: "Contracts", form: "Forms", letter: "Letters", attachment: "Files staff added", health: "Answers about health" };

/** How long each kind of paper is kept. */
export function KeepRules() {
  const rules = useQuery({ queryKey: ["keep-rules"], queryFn: () => ask(api.GET("/v1/document-keeping")) });
  const [on, setOn] = useState<Schemas["KeepRule"]>();
  const sets = useEverywhere("settings.manage");
  const change = useChange((form: FormData, key) => ask(api.PUT("/v1/document-keeping", { headers: key, body: { ...on!, years: Number(form.get("years")), by_itself: form.has("by_itself") } })), { fresh: ["keep-rules"], done: () => { setOn(undefined); toast("Saved."); } });
  const years = (n: number) => (n === 1 ? "1 year" : `${n} years`);
  return (
    <Section title="How long papers are kept">
      <p className="quiet">Counted from the last of these: the day of the paper, the day it runs out, the end of the last membership, and the 18th birthday.</p>
      {rules.error ? <Failed error={rules.error} again={() => rules.refetch()} /> : !rules.data ? <Loading rows={4} /> : (
        <ul className="lines">{rules.data.map((r) => <li key={r.kind}><span><strong>{kinds[r.kind] ?? r.kind}</strong><small>{years(r.years)}. {r.by_itself ? "Then deleted by itself" : "Then deleted when the person asks"}</small></span>{sets && <Button small onClick={() => { change.clear(); setOn(r); }}>Change</Button>}</li>)}</ul>
      )}
      {on && (
        <Dialog title={`${kinds[on.kind] ?? on.kind}: how long they are kept`} onClose={() => setOn(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); change.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="Years" name="years" inputMode="numeric" defaultValue={on.years} hint="Ask your lawyer what the law wants where you are" error={change.wrong("years")} autoComplete="off" />
            <Tick label="Delete them by itself after that" name="by_itself" defaultChecked={on.by_itself} />
            {change.error && !change.wrong("years") && <Failed error={change.error} />}
            <footer><Button onClick={() => setOn(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={change.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}
