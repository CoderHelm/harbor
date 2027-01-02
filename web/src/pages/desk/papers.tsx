import { useMutation, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, sure, type Schemas } from "../../api";
import { useClock, useDay, useToday } from "../../club";
import { date } from "../../format";
import { useEverywhere, useMay, useSession } from "../../session";
import { Area, Button, DateField, Dialog, Facts, Failed, Field, Loading, Section, TextButton, Tick, toast } from "../../ui";
import { Sure, useChange } from "./common";

type Doc = Schemas["DocumentRow"];
type Person = { id: string; first_name: string; last_name: string };

export function cameBy(d: Doc) {
  if (d.signed_through === "before") return `Signed in ${d.signed_in}, not in Harbor`;
  if (d.witnessed_by) return `At the desk with ${d.witnessed_by}`;
  if (d.signed_through === "email") return d.sent_to ? `Link sent to ${d.sent_to}` : "Link sent by email";
  return `Link shared by staff${d.link_by ? ` by ${d.link_by}` : ""}`;
}

/** The name in Harbor of whoever the link was made for, when another one was typed. */
export const otherName = (d: Doc) => { const plain = (t?: string | null) => t?.trim().replace(/\s+/g, " ").toLocaleLowerCase(); return d.signer && d.signed_name && plain(d.signer) !== plain(d.signed_name) ? d.signer : undefined; };

/** One paper: who signed it, how that is known, and what can be done with it. */
export function Paper({ doc: d, busy, onDownload, onHealth, onClose }: { doc: Doc; busy: boolean; onDownload: () => void; onHealth: () => void; onClose: () => void }) {
  const [taking, setTaking] = useState(false), at = useClock();
  const writes = useMay("documents.write"), health = useMay("health.read");
  const back = useChange((form: FormData, key) => ask(api.POST("/v1/documents/{id}/take-back", { params: { path: { id: d.id } }, headers: key, body: { why: String(form.get("why") ?? "").trim() } })), { fresh: ["papers", "unsigned", "history"], done: () => { toast("Marked as not valid."); onClose(); } });
  const rows: [string, React.ReactNode][] = [["Date", at.moment(d.created_at, d.club_id ?? "")]];
  if (d.signed_name) rows.push(["Signed by", d.signed_name], ["Name on file", otherName(d)], ["How", cameBy(d)], ["Good until", d.good_until ? date(d.good_until) : "Does not expire"]);
  if (d.proven_by) rows.push(["Code sent to", d.proven_by]);
  if (d.recorded_by) rows.push(["Brought in by", d.recorded_through === "key" ? `The API key ${d.recorded_by}` : d.recorded_by]);
  if (d.taken_back_at) rows.push(["Not valid since", `${date(at.day(d.taken_back_at, d.club_id ?? ""))}. ${d.taken_back_why}`]);
  if (d.file_sha256) rows.push(["Fingerprint", <code key="print" className="print">{d.file_sha256}</code>]);
  if (taking) return (
    <Dialog title={`Mark ${d.title} as not valid`} onClose={() => setTaking(false)}>
      <form onSubmit={(e) => { e.preventDefault(); back.go(new FormData(e.currentTarget)); }} noValidate>
        <p>The signed paper is kept, and they will be asked to sign again.</p>
        <Field label="Why" name="why" hint="Such as The other parent does not agree" error={back.wrong("why")} autoComplete="off" />
        {back.error && !back.wrong("why") && <Failed error={back.error} />}
        <footer><Button onClick={() => setTaking(false)}>Cancel</Button><Button type="submit" kind="main" busy={back.busy}>Mark as not valid</Button></footer>
      </form>
    </Dialog>
  );
  return (
    <Dialog title={d.title} onClose={onClose}>
      <Facts rows={rows} />
      {!d.file_sha256 && <p className="hint">There is no file. It was signed in {d.signed_in} and only recorded here.</p>}
      <footer>{writes && d.signed_name && !d.taken_back_at && <Button onClick={() => setTaking(true)}>Mark as not valid</Button>}{health && d.has_health_answers && <Button onClick={onHealth}>Health answers</Button>}{d.file_sha256 && <Button kind="main" busy={busy} onClick={onDownload}>Download</Button>}</footer>
    </Dialog>
  );
}

/** Who may sign for a child, and how staff know. */
export function Signers({ rows }: { rows: Schemas["Signer"][] }) {
  const day = useDay();
  const [on, setOn] = useState<Schemas["Signer"]>();
  const writes = useMay("documents.write");
  const note = useChange((form: FormData, key) => ask(api.PUT("/v1/relationships/{id}/proof", { params: { path: { id: on!.relationship_id } }, headers: key, body: { how: String(form.get("how") ?? "").trim() } })), { fresh: ["papers"], done: () => { setOn(undefined); toast("Saved."); } });
  if (!rows.length) return null;
  return (
    <Section title="May sign for them">
      <ul className="lines">{rows.map((s) => <li key={s.relationship_id}><span><strong>{s.name}</strong><small>{s.proof ? `${s.proof}. ${[s.noted_by, s.noted_at && date(day(s.noted_at))].filter(Boolean).join(", ")}` : "No proof on file"}</small></span>{writes && <Button small onClick={() => { note.clear(); setOn(s); }}>{s.proof ? "Change" : "Add proof"}</Button>}</li>)}</ul>
      {on && (
        <Dialog title={`How do you know that ${on.name} can sign?`} onClose={() => setOn(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); note.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="What you saw" name="how" defaultValue={on.proof ?? ""} hint="For example, saw birth certificate at the desk. Don't enter any document numbers." error={note.wrong("how")} autoComplete="off" />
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
  const day = useDay();
  const [open, setOpen] = useState<"hold" | "forget" | "agree">();
  const [told, setTold] = useState<Schemas["Forgetting"]>();
  const [zip, setZip] = useState<string>();
  const settings = useEverywhere("settings.manage"), holds = useMay("settings.manage");
  const reads = [useEverywhere("export.read"), useEverywhere("health.read")].every(Boolean), deletes = [settings, useEverywhere("documents.write")].every(Boolean);
  const me = useSession().data?.id;
  const path = { params: { path: { id: p.id } } };
  const place = useChange((form: FormData, key) => ask(api.POST("/v1/people/{id}/hold", { ...path, headers: key, body: { why: String(form.get("why") ?? "").trim() } })), { fresh: ["papers"], done: () => { setOpen(undefined); toast("Their records are on hold."); } });
  const end = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/hold/end", { ...path, headers: key })), { fresh: ["papers"], done: () => toast("The hold has ended.") });
  const seen = (f: Schemas["Forgetting"]) => { setOpen(undefined); setTold(f); };
  const forget = useChange((form: FormData, key) => ask(api.POST("/v1/people/{id}/papers/forget", { ...path, headers: key, body: { why: String(form.get("why") ?? "").trim() } })), { fresh: ["papers"], done: seen });
  const agree = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/papers/forget/agree", { ...path, headers: key })), { fresh: ["papers"], done: seen });
  const stop = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/papers/forget/stop", { ...path, headers: key })), { fresh: ["papers"], done: () => toast("Deletion stopped.") });
  const write = useChange((_: void, key) => sure(() => api.POST("/v1/people/{id}/export", { ...path, headers: key })), { done: (e) => setZip(e.id) });
  const error = end.error ?? write.error ?? stop.error;
  const mine = Boolean(asked && asked.others_may_agree && asked.asked_by_id === me);
  if (!reads && !holds && !deletes && !hold && !asked) return null;
  return (
    <Section title="Their data">
      {error && <Failed error={error} />}
      <ul className="lines">
        {reads && <li><span><strong>Export their data</strong><small>Everything Harbor has about them, with their signed papers, in one zip file</small></span>{zip ? <Ready id={zip} /> : <Button small busy={write.busy} onClick={() => write.go()}>Prepare</Button>}</li>}
        {(hold || holds) && <li><span><strong>{hold ? "Records are on hold" : "Put records on hold"}</strong><small>{hold ? `${hold.why}. ${[hold.placed_by, date(day(hold.placed_at))].filter(Boolean).join(", ")}` : "For a claim or a legal case. Nothing will be deleted"}</small></span>{hold ? settings && <Button small busy={end.busy} onClick={() => end.go()}>End the hold</Button> : <Button small onClick={() => { place.clear(); setOpen("hold"); }}>Hold</Button>}</li>}
        {(asked || deletes) && <li><span><strong>{asked ? (asked.approved_at ? "Their papers are being deleted" : "Delete their papers?") : "Delete their papers"}</strong><small>{asked ? `${asked.why}. ${asked.asked_by} asked on ${date(day(asked.asked_at))}. ${asked.approved_at ? `${asked.approved_by} approved. The rest is deleted on its day` : mine ? "You asked, so another person has to approve" : asked.others_may_agree ? "Waiting for a second person" : "No one else here can approve, so one person can"}` : "When they ask for it. A second staff member has to approve"}</small></span>{!deletes ? null : asked ? <span className="pair"><Button small busy={stop.busy} onClick={() => stop.go()}>{mine && !asked.approved_at ? "Withdraw" : "Stop"}</Button>{!asked.approved_at && !mine && <Button small onClick={() => { agree.clear(); setOpen("agree"); }}>Approve</Button>}</span> : <Button small onClick={() => { forget.clear(); setOpen("forget"); }}>Delete</Button>}</li>}
      </ul>
      {open === "hold" && (
        <Dialog title={`Put the records of ${p.first_name} on hold`} onClose={() => setOpen(undefined)}>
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
            <p>Nothing is deleted yet. A second staff member has to approve first.</p>
            <Field label="Who asked for it, and when" name="why" hint="Such as Asked by email on 4 May. This stays in the history" error={forget.wrong("why")} autoComplete="off" />
            {forget.error && !forget.wrong("why") && <Failed error={forget.error} />}
            <footer><Button onClick={() => setOpen(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={forget.busy}>Request deletion</Button></footer>
          </form>
        </Dialog>
      )}
      {open === "agree" && <Sure title={`Delete the papers of ${p.first_name}?`} does="Approve and delete" busy={agree.busy} onDo={() => agree.go()} onClose={() => setOpen(undefined)}><p>Signed papers and files that no longer have to be kept are deleted now and cannot be restored. The history shows that they existed, but not what was in them.</p>{agree.error && <Failed error={agree.error} />}</Sure>}
      {told && (
        <Dialog title={!told.goes ? "Nothing can be deleted yet" : told.request.approved_at ? `${told.goes} deleted` : `${told.goes} can be deleted`} onClose={() => setTold(undefined)}>
          {!told.request.approved_at && <p>Ask someone else on your team to open this page and approve.</p>}
          {told.stays.length > 0 && <><p>These are kept longer, then deleted automatically:</p><ul className="lines">{told.stays.map((s) => <li key={s.id}><span><strong>{s.title}</strong><small>{s.until ? `Kept until ${date(s.until)}` : "Kept while the membership is active, the records are on hold or a payment is disputed"}</small></span></li>)}</ul></>}
          <footer><Button kind="main" onClick={() => setTold(undefined)}>Done</Button></footer>
        </Dialog>
      )}
    </Section>
  );
}

function Ready({ id }: { id: string }) {
  const q = useQuery({ queryKey: ["person-export", id], gcTime: 0, refetchInterval: (s) => (s.state.data?.state === "writing" || !s.state.data ? 1_500 : false), queryFn: () => ask(api.GET("/v1/exports/{id}", { params: { path: { id } } })) });
  const get = useMutation({ mutationFn: () => sure(() => api.GET("/v1/exports/{id}/link", { params: { path: { id } } })), onSuccess: ({ url }) => window.location.assign(url), onError: (e) => toast(e.message) });
  if (q.error || q.data?.state === "failed") return <span className="wrong">{q.data?.reason ?? "It did not work. Try again."}</span>;
  return q.data?.url ? <Button small busy={get.isPending} onClick={() => get.mutate()}>Download</Button> : <span className="quiet" role="status">Preparing</span>;
}

/** How someone signs at this club. */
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
          ["Code", r.asks_code ? "Required with every link" : "Not required"],
          ["Signing for a child", r.needs_proof ? "Only after staff record proof" : "Any guardian on file"],
          ["Before they sign", r.electronic ? "They see your own text" : "They see Harbor's standard text"],
          ["At the door", r.lets_in_until && today <= r.lets_in_until ? `Missing papers are only a reminder until ${date(r.lets_in_until)}` : "Set for each paper"],
        ]} />
      )}
      {open && r && (
        <Dialog title={`Signing at ${club.name}`} wide onClose={() => setOpen(false)}>
          <form onSubmit={(e) => { e.preventDefault(); change.go(new FormData(e.currentTarget)); }} noValidate>
            <Tick label={<Told says="Staff can copy a link and share it" more="The signed paper shows who shared it" />} name="links_by_hand" defaultChecked={r.links_by_hand} />
            <Tick label={<Told says="Require a code with every link" more="Harbor emails a six digit code to the signer, so a forwarded link does not work on its own" />} name="asks_code" defaultChecked={r.asks_code} />
            <Tick label={<Told says="Guardians can sign only after you check their proof" more="Staff record what they saw" />} name="needs_proof" defaultChecked={r.needs_proof} />
            <DateField label="Let people check in without signed papers until" optional name="lets_in_until" start={r.lets_in_until} from={today} hint="For a club that just moved to Harbor. Until that day, people are only reminded" error={change.wrong("lets_in_until")} />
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
const Words = ({ start, error }: { start: string; error?: string }) => <Area label="Text they see before they sign" optional name="electronic" rows={5} defaultValue={start} hint="Leave empty for Harbor's standard text. Your own text should say that they can sign on paper instead and keep a copy" error={error} />;

const kinds: Record<string, string> = { waiver: "Waivers", contract: "Contracts", form: "Forms", letter: "Letters", attachment: "Files staff added", health: "Health answers" };

/** How long each kind of paper is kept. */
export function KeepRules() {
  const rules = useQuery({ queryKey: ["keep-rules"], queryFn: () => ask(api.GET("/v1/document-keeping")) });
  const [on, setOn] = useState<Schemas["KeepRule"]>();
  const sets = useEverywhere("settings.manage");
  const change = useChange((form: FormData, key) => ask(api.PUT("/v1/document-keeping", { headers: key, body: { ...on!, years: Number(form.get("years")), by_itself: form.has("by_itself") } })), { fresh: ["keep-rules"], done: () => { setOn(undefined); toast("Saved."); } });
  const years = (n: number) => (n === 1 ? "1 year" : `${n} years`);
  return (
    <Section title="How long papers are kept">
      <p className="quiet">Counted from the latest of these: the date of the paper, the day it expires, the end of the last membership, and the 18th birthday.</p>
      {rules.error ? <Failed error={rules.error} again={() => rules.refetch()} /> : !rules.data ? <Loading rows={4} /> : (
        <ul className="lines">{rules.data.map((r) => <li key={r.kind}><span><strong>{kinds[r.kind] ?? r.kind}</strong><small>{years(r.years)}. {r.by_itself ? "Then deleted automatically" : "Then deleted when the person asks"}</small></span>{sets && <Button small onClick={() => { change.clear(); setOn(r); }}>Change</Button>}</li>)}</ul>
      )}
      {on && (
        <Dialog title={`${kinds[on.kind] ?? on.kind}: how long they are kept`} onClose={() => setOn(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); change.go(new FormData(e.currentTarget)); }} noValidate>
            <Field label="Years" name="years" inputMode="numeric" defaultValue={on.years} hint="Ask your lawyer what the law requires where you are" error={change.wrong("years")} autoComplete="off" />
            <Tick label="Delete them automatically after that" name="by_itself" defaultChecked={on.by_itself} />
            {change.error && !change.wrong("years") && <Failed error={change.error} />}
            <footer><Button onClick={() => setOn(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={change.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}
