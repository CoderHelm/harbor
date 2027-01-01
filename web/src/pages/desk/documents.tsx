import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router";
import api, { ask, onceFor, type Schemas } from "../../api";
import { useClub, useDay } from "../../club";
import { age, count, date, many } from "../../format";
import { useEverywhere, useMay } from "../../session";
import { Button, Choose, Dialog, Empty, Failed, Field, List, Loading, Page, Section, Tick, toast, Views } from "../../ui";
import { ChooseClub } from "../choose-club";
import { Before } from "./before";
import { eventWords, Sure, useChange, useEvents, useOneClub } from "./common";
import { SecondPerson } from "./paper-texts";
import { KeepRules, SigningRules } from "./papers";
import { Editor } from "./template";

export const kindWords: Record<string, string> = { waiver: "Waiver", contract: "Contract", form: "Form", letter: "Letter" };
export const useTemplates = () => useQuery({ queryKey: ["templates"], queryFn: () => ask(api.GET("/v1/document-templates")) });
export const whyWords = (n: Schemas["Needed"]) => (n.why === "never" ? "Never signed" : n.why === "ran_out" ? `Expired${n.last_signed_on ? `, signed ${date(n.last_signed_on)}` : ""}` : n.why === "taken_back" ? "The last signature is no longer valid" : n.why === "grown_up" ? "Now an adult, so they have to sign again" : n.why === "age_unknown" ? "Birth date needed first" : "The text has changed");
type Text = Schemas["TemplateRow"];

export function Documents() {
  const { "*": view = "" } = useParams();
  const [adding, setAdding] = useState<"text" | "rule" | "letter">();
  const [page, id] = view.split("/");
  const rule = useSearchParams()[0].get("rule");
  const writes = useMay("documents.write"), everywhere = useEverywhere("documents.write");
  if (page === "texts" && id) return <Editor key={id} id={id} />;
  const button = page === "texts" && everywhere ? <Button kind="main" onClick={() => setAdding("text")}>Write a text</Button> : page === "rules" && writes ? <Button kind="main" onClick={() => setAdding("rule")}>Require a signature</Button> : page === "letters" && everywhere ? <Button kind="main" onClick={() => setAdding("letter")}>Add a letter</Button> : undefined;
  return (
    <Page title="Signatures" actions={button}>
      <Views label="Documents" items={[{ to: "/documents", name: "To sign", end: true }, { to: "/documents/rules", name: "Who signs what" }, { to: "/documents/texts", name: "Texts" }, { to: "/documents/letters", name: "Letters" }]} />
      {!page ? <Unsigned rule={rule} /> : page === "texts" ? <><Texts /><SecondPerson /><Before kinds={["document", "form", "requirement"]}>Older papers from Website</Before></> : page === "rules" ? <Rules /> : page === "letters" ? <Letters /> : <Empty title="There is nothing at this address" />}
      {adding === "text" && <NewText onClose={() => setAdding(undefined)} />}
      {adding === "rule" && <NewRule onClose={() => setAdding(undefined)} />}
      {adding === "letter" && <NewLetter onClose={() => setAdding(undefined)} />}
    </Page>
  );
}

const behind = { missing: "Have not signed", must_sign: "Must sign", age_unknown: "Age not known" };
const nobody = { missing: "Everybody has signed", must_sign: "Nobody has to sign this", age_unknown: "Every age is known" };

/** The people behind the numbers of one rule, as many as the rule says. */
function OfRule({ id }: { id: string }) {
  const asked = useSearchParams()[0].get("who"), who = asked === "must_sign" || asked === "age_unknown" ? asked : "missing";
  const people = useInfiniteQuery({
    queryKey: ["rule-people", id, who], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam: after }) => ask(api.GET("/v1/signature-rules/{id}/people", { params: { path: { id }, query: { who, after } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const first = people.data?.pages[0], rows = people.data?.pages.flatMap((p) => p.rows) ?? [];
  return (
    <>
      <Views label="People of this rule" items={Object.entries(behind).map(([key, name]) => ({ to: `/documents?rule=${id}&who=${key}`, name, on: key === who }))} />
      {people.error ? <Failed error={people.error} again={() => people.refetch()} /> : !first ? <Loading /> : !rows.length ? <Empty title={nobody[who]} /> : (
        <>
          <p className="says-how">{first.document}. {first.total && many(first.total.count, "person", "people")}{first.total && !first.total.exact && ", still being counted"}</p>
          <List label={behind[who]} rows={rows} id={(p) => p.id} name={(p) => p.name} sub={(p) => p.email ?? "No email"} to={(p) => `/members/${p.id}/documents`} columns={[
            { name: "Club", phone: true, cell: (p) => p.club }, { name: "Born", cell: (p) => (p.birth_date ? date(p.birth_date) : <span className="quiet">Not known</span>) },
          ]} />
          {people.hasNextPage && <Button busy={people.isFetchingNextPage} onClick={() => people.fetchNextPage()}>Show more</Button>}
        </>
      )}
    </>
  );
}

function Unsigned({ rule }: { rule: string | null }) {
  if (rule) return <OfRule key={rule} id={rule} />;
  return <UnsignedAtClub />;
}

function UnsignedAtClub() {
  const club = useOneClub().club?.id;
  const people = useQuery({ queryKey: ["unsigned", club], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/documents/unsigned", { params: { query: { club_id: club! } } })) });
  const [sent, setSent] = useState<Record<string, string>>({});
  const writes = useMay("documents.write");
  const send = useChange((id: string, key) => ask(api.POST("/v1/people/{id}/sign-links", { params: { path: { id } }, headers: key, body: { at_desk: false, send: true, address: window.location.origin, club_id: club } })), { fresh: ["messages"], done: (link, id) => setSent((s) => ({ ...s, [id]: link.signer })) });
  if (!club) return <ChooseClub>Unsigned papers are shown for one club at a time.</ChooseClub>;
  if (people.error) return <Failed error={people.error} again={() => people.refetch()} />;
  if (!people.data) return <Loading />;
  if (!people.data.people.length) return <Empty title="Everything is signed">People appear here when they have something to sign or a signature has expired.</Empty>;
  return (
    <>
      <p className="says-how">{many(people.data.count, "person", "people")} still {people.data.count === 1 ? "has" : "have"} something to sign.{people.data.count > people.data.people.length && ` Showing the first ${count(people.data.people.length)}.`}</p>
      {send.error && <Failed error={send.error} />}
      <List label="People with something to sign" rows={people.data.people} id={(p) => p.person_id} name={(p) => p.name} sub={(p) => (p.birth_date && age(p.birth_date) < 18 ? `${age(p.birth_date)} years old` : p.email ?? "No email")} to={(p) => `/members/${p.person_id}/documents`} columns={[
        { name: "What", cell: (p) => p.papers.map((n) => <span key={n.requirement_id} className="line">{n.title}<small>{whyWords(n)}</small></span>) },
        { name: "At check-in", cell: (p) => (p.papers.some((n) => n.stops_entry) ? "Can’t check in yet" : "Can check in") },
        ...(writes ? [{ name: "Send", quiet: true, right: true, phone: true, cell: (p: Schemas["Unsigned"]) => (sent[p.person_id] ? <span className="quiet">Sent to {sent[p.person_id]}</span> : <Button small disabled={send.busy} onClick={() => send.go(p.person_id)}>Send link</Button>) }] : []),
      ]} />
    </>
  );
}

function Texts() {
  const day = useDay("");
  const texts = useTemplates();
  if (texts.error) return <Failed error={texts.error} again={() => texts.refetch()} />;
  if (!texts.data) return <Loading />;
  if (!texts.data.length) return <Empty title="No texts yet">Waivers, contracts and letters are written here.</Empty>;
  return <List label="Texts" rows={texts.data} id={(t) => t.id} name={(t) => t.name} sub={(t) => kindWords[t.kind] ?? t.kind} to={(t) => `/documents/texts/${t.id}`} columns={[
    { name: "In use", phone: true, cell: (t) => (t.live ? <>Version {t.live}{t.live_since && <small>Since {date(t.live_on ?? day(t.live_since))}</small>}</> : <span className="quiet">Not yet</span>) },
    ...(texts.data.some((t) => t.next) ? [{ name: "Next", cell: (t: Text) => t.next && <>Version {t.next}<small>From {date(t.next_on!)}</small></> }] : []),
    ...(texts.data.some((t) => t.draft) ? [{ name: "Draft", cell: (t: Text) => t.draft && "Changes not published" }] : []), { name: "Signed", right: true, cell: (t) => (t.kind === "letter" ? null : count(t.signed_count)) },
  ]} />;
}

function NewText({ onClose }: { onClose: () => void }) {
  const go = useNavigate();
  const add = useChange((form: FormData, key) => { const name = String(form.get("name") ?? "").trim(); return ask(api.POST("/v1/document-templates", { headers: key, body: { name, kind: String(form.get("kind")), title: name || "Title", body: "Write the text here.", questions: [] } })); }, { fresh: ["templates"], done: (t) => go(`/documents/texts/${t.id}`) });
  return (
    <Dialog title="Write a text" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
        <Field label="Name" name="name" hint="Such as Waiver for juniors" error={add.wrong("name")} autoComplete="off" />
        <Choose label="Kind" name="kind">{Object.entries(kindWords).map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose>
        {add.error && !add.wrong("name") && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Start writing</Button></footer>
      </form>
    </Dialog>
  );
}

const signers: Record<string, string> = { self: "The person, or a guardian for a child", payer: "The person who pays" };
function whoWords(r: Schemas["Requirement"]) {
  const ages = r.age_from != null && r.age_to != null ? `aged ${r.age_from} to ${r.age_to}` : r.age_to != null ? `aged ${r.age_to} or younger` : r.age_from != null ? `aged ${r.age_from} or older` : "";
  return [`Everyone${ages ? ` ${ages}` : ""}`, r.plan && `on ${r.plan}`, r.club && `at ${r.club}`, r.activity && `who books ${r.activity}`].filter(Boolean).join(" ");
}

function Rules() {
  const rules = useQuery({ queryKey: ["requirements"], queryFn: () => ask(api.GET("/v1/document-requirements")) });
  const [ending, setEnding] = useState<Schemas["Requirement"]>();
  const writes = useMay("documents.write");
  const end = useChange((id: string, key) => ask(api.POST("/v1/document-requirements/{id}/end", { params: { path: { id } }, headers: key })), { fresh: ["requirements", "unsigned"], done: () => { setEnding(undefined); toast("This signature is no longer required."); } });
  if (rules.error) return <Failed error={rules.error} again={() => rules.refetch()} />;
  if (!rules.data) return <Loading />;
  if (!rules.data.length) return <><Empty title="No signatures required yet">Publish a text first, then choose who has to sign it.</Empty><Links /><KeepRules /></>;
  return (
    <>
      <List label="Who signs what" first="Text" rows={rules.data} id={(r) => r.id} name={(r) => r.template} sub={whoWords} columns={[
        { name: "Signed by", cell: (r) => signers[r.signer] ?? r.signer }, { name: "Again", cell: (r) => <>{r.renew_months ? (r.renew_months === 12 ? "Every year" : `Every ${r.renew_months} months`) : "Once"}{r.each_version && <small>And when the text changes</small>}</> },
        { name: "At check-in", phone: true, cell: (r) => (r.stops_entry ? "Required" : "Reminder only") }, ...(writes ? [{ name: "End", quiet: true, right: true, cell: (r: Schemas["Requirement"]) => <Button small onClick={() => setEnding(r)}>End</Button> }] : []),
      ]} />
      <Links />
      <KeepRules />
      {ending && <Sure title={`Stop requiring ${ending.template}?`} does="Stop requiring it" busy={end.busy} onDo={() => end.go(ending.id)} onClose={() => setEnding(undefined)}><p>Signed papers are kept.</p>{end.error && <Failed error={end.error} />}</Sure>}
    </>
  );
}

function Links() {
  const { club } = useOneClub();
  return club ? <SigningRules key={club.id} club={club} /> : null;
}

function NewRule({ onClose }: { onClose: () => void }) {
  const { clubs } = useClub();
  const texts = useTemplates().data?.filter((t) => (t.live || t.next) && t.kind !== "letter") ?? [];
  const plans = useQuery({ queryKey: ["plans"], queryFn: () => ask(api.GET("/v1/plans")) }).data ?? [];
  const add = useChange(async (form: FormData, key) => {
    const get = (n: string) => String(form.get(n) ?? "").trim() || undefined, whole = (n: string) => (get(n) ? Number(get(n)) : undefined);
    const some = (n: string) => { const one = get(n); return one ? [one] : []; }, activity = get("activity") ?? null;
    const rule = await ask(api.POST("/v1/signature-rules", { headers: key, body: { document_id: get("template_id") ?? "", club_ids: some("club_id"), plan_ids: some("plan_id"), activity, age_from: whole("age_from") ?? null, age_to: whole("age_to") ?? null, signer: get("signer") === "payer" ? "payer" : "member", expires_months: whole("renew_months") ?? null, each_version: form.has("each_version"), when: activity ? "booking" : form.has("stops_entry") ? "entry" : "joining" } }));
    return ask(api.POST("/v1/signature-rules/{id}/publish", { params: { path: { id: rule.id }, header: { "If-Match": `"${rule.version}"` } }, headers: onceFor(rule.id, rule.version) }));
  }, { fresh: ["requirements", "unsigned"], done: (rule) => { toast(rule.state === "live" ? "This signature is now required." : "Sent for approval."); onClose(); } });
  const fields = ["age_from", "age_to", "activity"];
  if (!texts.length) return <Dialog title="Require a signature" onClose={onClose}><p>Write and publish a waiver, contract or form first.</p></Dialog>;
  return (
    <Dialog title="Require a signature" wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
        <Choose label="Text" name="template_id">{texts.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}</Choose>
        <div className="two"><Field label="From age" optional name="age_from" inputMode="numeric" error={add.wrong("age_from")} autoComplete="off" /><Field label="Up to age" optional name="age_to" inputMode="numeric" hint="Enter 17 for everyone under 18" error={add.wrong("age_to")} autoComplete="off" /></div>
        <div className="two"><Choose label="Plan" name="plan_id"><option value="">Any plan</option>{plans.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</Choose><Choose label="Club" name="club_id"><option value="">All clubs</option>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose></div>
        <div className="two"><Choose label="Signed by" name="signer">{Object.entries(signers).map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose><Choose label="How often" name="renew_months" defaultValue="12"><option value="">Once</option><option value="12">Every year</option><option value="6">Every 6 months</option><option value="24">Every 2 years</option></Choose></div>
        <div><Tick label="Required to check in" name="stops_entry" defaultChecked /><Tick label="Ask again when the text changes" name="each_version" /></div>
        {add.error && !fields.some(add.wrong) && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Require it</Button></footer>
      </form>
    </Dialog>
  );
}

function Letters() {
  const everywhere = useEverywhere("documents.write");
  const rules = useQuery({ queryKey: ["letter-rules"], queryFn: () => ask(api.GET("/v1/letter-rules")) });
  const end = useChange((id: string, key) => ask(api.POST("/v1/letter-rules/{id}/end", { params: { path: { id } }, headers: key })), { fresh: ["letter-rules"], done: () => toast("Harbor will no longer write this letter.") });
  if (rules.error) return <Failed error={rules.error} again={() => rules.refetch()} />;
  if (!rules.data) return <Loading />;
  if (!rules.data.length) return <Empty title="No letters yet">Harbor can write a letter when something happens, such as the end of a membership, and save it with the member's documents.</Empty>;
  return <Section title="Written automatically">{end.error && <Failed error={end.error} />}<ul className="lines">{rules.data.map((r) => <li key={r.id}><span><strong>{r.template}</strong><small>{eventWords(r.event_type)}</small></span>{everywhere && <Button small disabled={end.busy} onClick={() => end.go(r.id)}>Stop</Button>}</li>)}</ul></Section>;
}

function NewLetter({ onClose }: { onClose: () => void }) {
  const texts = useTemplates().data?.filter((t: Text) => (t.live || t.next) && t.kind === "letter") ?? [], events = useEvents().data ?? [];
  const add = useChange((form: FormData, key) => ask(api.POST("/v1/letter-rules", { headers: key, body: { event_type: String(form.get("event_type")), template_id: String(form.get("template_id")) } })), { fresh: ["letter-rules"], done: onClose });
  if (!texts.length) return <Dialog title="Add a letter" onClose={onClose}><p>Write and publish a letter first.</p></Dialog>;
  return (
    <Dialog title="Add a letter" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
        <Choose key={events.length} label="When" name="event_type" defaultValue="membership.state_changed:ended">{["membership.state_changed:frozen", "membership.state_changed:ended", ...events].map((e) => <option key={e} value={e}>{eventWords(e)}</option>)}</Choose>
        <Choose label="Write" name="template_id">{texts.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}</Choose>
        {add.error && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add letter</Button></footer>
      </form>
    </Dialog>
  );
}
