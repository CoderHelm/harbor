import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useDay } from "../../club";
import { useEverywhere } from "../../session";
import { Area, Button, Choose, Failed, Field, Finish, IconButton, Loading, Menu, Page, Section, TextButton, Tick, toast } from "../../ui";
import { Sure, useChange } from "./common";
import { kindWords } from "./documents";
import { approved, AskApproval, draftOf, liveOf, Publish, Review, standsNow, Versions, waits } from "./paper-texts";
import { Words } from "./words";

type Text = Schemas["Text"];
type Question = Schemas["Question"];
const fills = { first_name: "First name", full_name: "Full name", birth_date: "Birth date", club: "Club", today: "Today", signer: "Who signs", plan: "Plan", price: "Price", starts_on: "First day", ends_on: "Last day", commitment_ends_on: "Commitment ends", frozen_from: "Frozen from", frozen_until: "Frozen until", balance: "Balance" };
const kinds: Record<string, string> = { yes_no: "Yes or no", text: "Text", choice: "Multiple choice", date: "Date", number: "Number" };

/** A text is written as a draft beside how it reads, and published when it is right. What is published never changes. */
export function Editor({ id }: { id: string }) {
  const writes = useEverywhere("documents.write");
  const q = useQuery({ queryKey: ["templates", id], refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/document-templates/{id}", { params: { path: { id } } })) });
  if (q.error) return <Page title="Text"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Text"><Loading /></Page>;
  return writes ? <Write template={q.data} /> : <Read template={q.data} />;
}

/** For whoever may read a text and not change it. */
function Read({ template: t }: { template: Schemas["Template"] }) {
  const live = liveOf(t);
  return (
    <Page title={t.name} about={kindWords[t.kind] ?? t.kind}>
      {!live ? <p className="quiet">Not in use yet.</p> : <section aria-label="Preview" className="reads"><h2>{live.title}</h2><Words text={live.body} /></section>}
      {live && live.questions.length > 0 && <Section title="Questions"><ul className="lines">{live.questions.map((q) => <li key={q.key}><span><strong>{q.label}</strong><small>{kinds[q.type] ?? q.type}</small></span></li>)}</ul></Section>}
      <Versions template={t} />
    </Page>
  );
}

function Write({ template: t }: { template: Schemas["Template"] }) {
  const go = useNavigate(), day = useDay("");
  const draft = draftOf(t), from = draft ?? t.versions.find((v) => v.state !== "called_off"), ready = approved(t), waiting = waits(t);
  const start: Text = { title: from?.title ?? "", body: from?.body ?? "", questions: from?.questions ?? [] };
  const [text, setText] = useState(start);
  const [publishing, setPublishing] = useState(false);
  const [asking, setAsking] = useState(false);
  const [retiring, setRetiring] = useState(false);
  const changed = JSON.stringify(text) !== JSON.stringify(start), signs = t.kind !== "letter";
  const save = useChange((body: Text, key) => ask(api.PUT("/v1/document-templates/{id}/draft", { params: { path: { id: t.id }, header: { "If-Match": `"${draft?.version ?? 0}"` } }, headers: key, body })), { fresh: ["templates"], done: () => toast("Draft saved.") });
  const retire = useChange((_: null, key) => ask(api.POST("/v1/document-templates/{id}/retire", { params: { path: { id: t.id } }, headers: key })), { fresh: ["templates"], done: () => { toast(`${t.name} is no longer used.`); go("/documents/texts"); } });
  const put = (word: string) => setText((x) => ({ ...x, body: `${x.body}{{${word}}}` }));
  const questions = text.questions ?? [];
  const setQ = (n: number, part: Partial<Question>) => setText({ ...text, questions: questions.map((q, i) => (i === n ? { ...q, ...part } : q)) });
  return (
    <Page title={t.name} about={`${kindWords[t.kind] ?? t.kind}. ${standsNow(t, day)}`} actions={<Menu words="More" items={[{ name: "Stop using it", do: () => setRetiring(true) }]} />}>
      {draft && !changed && <Review template={t} draft={draft} />}
      <div className="writing">
        <form onSubmit={(e) => { e.preventDefault(); save.go(text); }} noValidate>
          <Field label="Title" value={text.title} onChange={(e) => setText({ ...text, title: e.target.value })} error={save.wrong("title")} autoComplete="off" />
          <Area label="Text" rows={20} value={text.body} onChange={(e) => setText({ ...text, body: e.target.value })} error={save.wrong("body")} hint="Start a line with # for a heading or - for a list. Put **two stars** around words to make them bold." />
          <Menu words="Insert a field" end={false} items={Object.entries(fills).map(([word, name]) => ({ name, do: () => put(word) }))} />
        </form>
        <section aria-label="Preview" className="reads"><h2>{text.title}</h2><Words text={text.body.replace(/\{\{\s*(\w+)\s*\}\}/g, (all, w: string) => (w in fills ? `[${fills[w as keyof typeof fills]}]` : all))} /></section>
      </div>
      {signs && (
        <Section title="Questions" aside={<TextButton onClick={() => setText({ ...text, questions: [...questions, { key: `q${Date.now().toString(36)}`, label: "", type: "yes_no", choices: [], needed: true, health: false }] })}>Add a question</TextButton>}>
          {!questions.length ? <p className="quiet">No questions. They only read and sign.</p> : questions.map((q, n) => (
            <div key={q.key} className="question">
              <Field label="Question" value={q.label} onChange={(e) => setQ(n, { label: e.target.value })} autoComplete="off" />
              <Choose label="Answer" value={q.type} onChange={(e) => setQ(n, { type: e.target.value })}>{Object.entries(kinds).map(([v, w]) => <option key={v} value={v}>{w}</option>)}</Choose>
              <IconButton icon="close" label={`Remove ${q.label || "this question"}`} onClick={() => setText({ ...text, questions: questions.filter((_, i) => i !== n) })} />
              {q.type === "choice" && <Area label="Choices" rows={3} hint="One per line" value={(q.choices ?? []).join("\n")} onChange={(e) => setQ(n, { choices: e.target.value.split("\n") })} />}
              <div className="quick"><Tick label="Required" checked={q.needed} onChange={(e) => setQ(n, { needed: e.target.checked })} /><Tick label="Health information, so fewer staff can see it" checked={q.health} onChange={(e) => setQ(n, { health: e.target.checked })} /></div>
            </div>
          ))}
        </Section>
      )}
      <Versions template={t} loses={changed || Boolean(draft)} onStart={(v) => { setText({ title: v.title, body: v.body, questions: v.questions }); toast(`This is the text of version ${v.number}. Save it as a draft when it is ready.`); }} />
      {(changed || draft) && (
        <Finish actions={<>
          <Button busy={save.busy} disabled={!changed} onClick={() => save.go(text)}>Save draft</Button>
          {ready ? <Button kind="main" disabled={changed || !draft} onClick={() => setPublishing(true)}>Publish</Button>
            : (changed || !waiting) && <Button kind="main" disabled={changed || !draft} onClick={() => setAsking(true)}>Ask for approval</Button>}
        </>}>{changed ? "You have changes that are not saved." : ready ? "This draft is not published yet." : waiting ? "This draft is waiting for approval." : "Someone else has to approve this draft before it is published."}</Finish>
      )}
      {save.error && !save.wrong("title") && !save.wrong("body") && <Failed error={save.error} />}
      {asking && draft && <AskApproval template={t} draft={draft} onClose={() => setAsking(false)} />}
      {publishing && draft && <Publish template={t} draft={draft} signs={signs} onClose={() => setPublishing(false)} />}
      {retiring && <Sure title={`Stop using ${t.name}?`} does="Stop using it" busy={retire.busy} onDo={() => retire.go(null)} onClose={() => setRetiring(false)}><p>Signed papers are kept.</p>{retire.error && <Failed error={retire.error} />}</Sure>}
    </Page>
  );
}
