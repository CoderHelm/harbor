import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useDeferredValue, useRef, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { date, dayOf } from "../../format";
import { useEverywhere } from "../../session";
import { Area, Button, Choose, DateField, Dialog, Failed, Field, Finish, IconButton, Loading, Menu, Page, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { eventWords, Sure, useChange } from "./common";
import { Mail } from "./mail";
import { howOf } from "./message-kinds";

type Text = Schemas["MessageText"];
type Block = Schemas["MessageBlock"];
type Loaded = Schemas["MessageKindText"];
type Scope = { club_id?: string; language: string };

/** A club writes its own text. The one for every club takes someone who may at all of them. */
function useWrites(scope: Scope) {
  const everywhere = useEverywhere("messages.send");
  return Boolean(scope.club_id) || everywhere;
}

/** One message: whom it is for, its words beside how they look, and every version there was. */
export function MessageEditor({ kind }: { kind: string }) {
  const [query, setQuery] = useSearchParams();
  const { clubs } = useClub();
  const setup = useQuery({ queryKey: ["message-setup"], queryFn: () => ask(api.GET("/v1/message-setup")) });
  const language = query.get("language") ?? setup.data?.language ?? "", club = query.get("club") ?? "";
  const scope: Scope = { club_id: club || undefined, language };
  const q = useQuery({ queryKey: ["message-text", kind, scope], enabled: Boolean(language), refetchOnWindowFocus: false, queryFn: () => ask(api.GET("/v1/message-kinds/{kind}/text", { params: { path: { kind }, query: scope } })) });
  const error = q.error ?? setup.error, d = q.data;
  const pick = (name: string, value: string) => setQuery((was) => { const now = new URLSearchParams(was); if (value) now.set(name, value); else now.delete(name); return now; }, { replace: true });
  if (error) return <Page title="Message"><Failed error={error} again={() => q.refetch()} /></Page>;
  if (!d) return <Page title="Message"><Loading /></Page>;
  return (
    <Page title={d.kind.name} about={d.kind.own && d.kind.event ? eventWords(d.kind.event) : d.kind.when} actions={<Actions kind={d.kind} scope={scope} />}>
      <div className="whose">
        <Choose label="Text for" value={club} onChange={(e) => pick("club", e.target.value)}><option value="">Every club</option>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
        <Language value={language} onChange={(l) => pick("language", l)} />
        <p>{{ club: "This club's own text", all: club ? "The text for every club" : "Your own text", harbor: "Harbor's standard text" }[d.from]}</p>
      </div>
      <How kind={d.kind} />
      <Write key={`${club} ${language}`} data={d} scope={scope} />
    </Page>
  );
}

const languages: [string, string][] = [["en", "English"], ["es", "Spanish"], ["fr", "French"], ["de", "German"], ["it", "Italian"], ["pt", "Portuguese"], ["nl", "Dutch"], ["pl", "Polish"], ["ru", "Russian"], ["zh", "Chinese"], ["ja", "Japanese"], ["ko", "Korean"], ["ar", "Arabic"], ["he", "Hebrew"]];
export function Language({ value, onChange, name, empty, label = "Language" }: { value?: string; onChange?: (value: string) => void; name?: string; empty?: string; label?: string }) {
  const known = languages.some(([c]) => c === value) || !value;
  return <Choose label={label} name={name} {...(onChange ? { value, onChange: (e) => onChange(e.target.value) } : { defaultValue: value })}>{empty && <option value="">{empty}</option>}{!known && <option value={value}>{value}</option>}{languages.map(([c, n]) => <option key={c} value={c}>{n}</option>)}</Choose>;
}

/** On or off, and by which way. */
function How({ kind: k }: { kind: Schemas["MessageKind"] }) {
  const [open, setOpen] = useState(false);
  const everywhere = useEverywhere("messages.send");
  const save = useChange((form: FormData, key) => ask(api.PUT("/v1/message-kinds/{kind}", { params: { path: { kind: k.kind } }, headers: key, body: { switched_on: form.has("on"), email: form.has("email"), sms: form.has("sms"), any_hour: form.has("any_hour"), ahead: k.ahead == null ? undefined : Number(form.get("ahead")) || undefined, version: k.version } })), { fresh: ["message-kinds", "message-text"], done: () => { setOpen(false); toast("Saved."); } });
  if (k.missing) return <p className="says-how"><Problem>It cannot be sent yet.</Problem> {k.missing} You can write its text now.</p>;
  if (k.kind === "footer" || k.kind === "gathered") return null;
  const says = [k.switched_on ? `Sent by ${howOf(k).toLowerCase()}` : "Switched off", k.switched_on && k.ahead != null && `${k.ahead} ${k.ahead_unit} ahead`, k.switched_on && (k.any_hour ? "at any time" : "outside quiet hours"), k.news && "only to people who agreed to get news"].filter(Boolean).join(", ");
  return (
    <p className="says-how">{says}. {everywhere && <TextButton onClick={() => setOpen(true)}>Change</TextButton>}
      {open && (
        <Dialog title="How it goes" onClose={() => setOpen(false)}>
          <form onSubmit={(e) => { e.preventDefault(); save.go(new FormData(e.currentTarget)); }} noValidate>
            <Tick label="Send it" name="on" defaultChecked={k.switched_on} />
            <Tick label="By email" name="email" defaultChecked={k.email} />
            {!k.to_staff && <Tick label="By text message, to people who agreed to get texts" name="sms" defaultChecked={k.sms} />}
            <Tick label="During quiet hours too" name="any_hour" defaultChecked={k.any_hour} />
            {k.ahead != null && <Field label={k.ahead_unit === "hours" ? "Hours ahead" : k.kind === "paper_reminder" ? "Days after" : "Days ahead"} name="ahead" type="number" inputMode="numeric" min={1} max={120} defaultValue={k.ahead} error={save.wrong("ahead")} />}
            {save.error && !save.wrong("ahead") && <Failed error={save.error} />}
            <footer><Button onClick={() => setOpen(false)}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save</Button></footer>
          </form>
        </Dialog>
      )}
    </p>
  );
}

function Actions({ kind: k, scope }: { kind: Schemas["MessageKind"]; scope: Scope }) {
  const go = useNavigate();
  const [ending, setEnding] = useState(false);
  const everywhere = useEverywhere("messages.send");
  const end = useChange((_: null, key) => ask(api.POST("/v1/message-kinds/{kind}/end", { params: { path: { kind: k.kind } }, headers: key })), { fresh: ["message-kinds"], done: () => { toast(`${k.name} is deleted.`); go("/messages/texts"); } });
  const test = useChange((_: null, key) => ask(api.POST("/v1/message-kinds/{kind}/test", { params: { path: { kind: k.kind } }, headers: key, body: { ...scope, dark: false } })), { fresh: ["messages"], done: (t) => toast(`Test sent to ${t.address}.`) });
  return (
    <>
      {test.error && <Problem>{test.error.message}</Problem>}
      {k.own && everywhere && <Button onClick={() => setEnding(true)}>Delete message</Button>}
      <Button busy={test.busy} onClick={() => test.go(null)}>Send me a test</Button>
      {ending && <Sure title={`Delete ${k.name}?`} does="Delete message" busy={end.busy} onDo={() => end.go(null)} onClose={() => setEnding(false)}><p>It will no longer be sent. Messages already sent stay in the list.</p>{end.error && <Failed error={end.error} />}</Sure>}
    </>
  );
}

const blockWords = { text: "Text", button: "Button", details: "Details", address: "The club's address" } as const;
const fresh: { [K in Block["type"]]: () => Extract<Block, { type: K }> } = {
  text: () => ({ type: "text", text: "" }), button: () => ({ type: "button", text: "", link: "account" }), details: () => ({ type: "details", rows: [{ label: "", value: "" }] }), address: () => ({ type: "address" }),
};

function Write({ data: d, scope }: { data: Loaded; scope: Scope }) {
  const kind = d.kind.kind;
  const writes = useWrites(scope);
  const start = d.draft?.text ?? d.text;
  const [text, setText] = useState<Text>(start);
  const [publishing, setPublishing] = useState(false);
  const changed = JSON.stringify(text) !== JSON.stringify(start);
  const shown = useDeferredValue(text);
  const [dark, setDark] = useState(false);
  const [as, setAs] = useState<"phone" | "computer" | "sms">("computer");
  const look = useQuery({
    queryKey: ["message-preview", kind, scope, shown, dark], placeholderData: keepPreviousData, gcTime: 60_000,
    queryFn: () => ask(api.POST("/v1/message-kinds/{kind}/preview", { params: { path: { kind } }, body: { ...scope, text: shown, dark } })),
  });
  const save = useChange((_: null, key) => ask(api.PUT("/v1/message-kinds/{kind}/draft", { params: { path: { kind } }, headers: key, body: { ...scope, text, version: d.draft?.version ?? 0 } })), { fresh: ["message-text", "message-kinds"], done: () => toast("Draft saved.") });
  const wrongs = look.data?.wrongs ?? [];
  const wrong = (field: string) => wrongs.find((w) => w.field === field)?.says ?? save.wrong(field);
  const other = wrongs.filter((w) => !["subject", "preview", "sms"].includes(w.field) && !/^blocks\.\d+$/.test(w.field));

  // A word goes to where the cursor was last.
  const last = useRef<HTMLInputElement | HTMLTextAreaElement | null>(null);
  const put = (word: string) => {
    const at = last.current?.isConnected ? last.current : document.querySelector<HTMLTextAreaElement>(".mail-form textarea");
    if (!at) return;
    at.focus();
    at.setRangeText(`{{${word}}}`, at.selectionStart ?? at.value.length, at.selectionEnd ?? at.value.length, "end");
    at.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const set = (n: number, block: Block) => setText((t) => ({ ...t, blocks: t.blocks.map((b, i) => (i === n ? block : b)) }));
  const move = (n: number, to: number) => setText((t) => { const all = [...t.blocks], [one] = all.splice(n, 1); all.splice(to, 0, one!); return { ...t, blocks: all }; });
  const drop = (n: number) => setText((t) => ({ ...t, blocks: t.blocks.filter((_, i) => i !== n) }));
  const add = (type: Block["type"]) => setText((t) => ({ ...t, blocks: [...t.blocks, fresh[type]()] }));

  return (
    <>
      <div className="writing mail-writing">
        <form className="mail-form" onSubmit={(e) => { e.preventDefault(); if (changed) save.go(null); }} onFocus={(e) => { if (e.target instanceof HTMLTextAreaElement || (e.target instanceof HTMLInputElement && e.target.type === "text")) last.current = e.target; }} noValidate>
          <div className="fill"><Menu words="Insert a field" end={false} items={d.words.map((w) => ({ name: `${w.label}, such as ${w.example.split("\n")[0]}`, do: () => put(w.name) }))} /></div>
          <Field label="Subject" type="text" value={text.subject} onChange={(e) => setText({ ...text, subject: e.target.value })} error={wrong("subject")} autoComplete="off" />
          <Field label="Preview line" type="text" optional hint="Shown next to the subject in the inbox" value={text.preview ?? ""} onChange={(e) => setText({ ...text, preview: e.target.value })} error={wrong("preview")} autoComplete="off" />
          {text.blocks.map((b, n) => (
            <fieldset key={n} className="piece">
              <legend>{blockWords[b.type]}</legend>
              <Menu label={`Move or take out ${blockWords[b.type].toLowerCase()} ${n + 1}`} words="Move" look="link" items={[...(n > 0 ? [{ name: "Up", do: () => move(n, n - 1) }] : []), ...(n < text.blocks.length - 1 ? [{ name: "Down", do: () => move(n, n + 1) }] : []), { name: "Remove", line: true, do: () => drop(n) }]} />
              {b.type === "text" ? <Area label={`Text ${n + 1}`} rows={Math.min(14, Math.max(3, b.text.split("\n").length + Math.floor(b.text.length / 70)))} value={b.text} onChange={(e) => set(n, { ...b, text: e.target.value })} error={wrong(`blocks.${n}`)} />
                : b.type === "button" ? <div className="two"><Field label="Button text" type="text" value={b.text} onChange={(e) => set(n, { ...b, text: e.target.value })} error={wrong(`blocks.${n}`)} autoComplete="off" /><Choose label="Opens" value={b.link} onChange={(e) => set(n, { ...b, link: e.target.value })} hint={d.links.find((l) => l.name === b.link)?.known === false ? "Hidden until this page is set under Setup" : undefined}>{d.links.map((l) => <option key={l.name} value={l.name}>{l.label}</option>)}</Choose></div>
                  : b.type === "details" ? (
                    <>
                      {b.rows.map((r, i) => (
                        <div key={i} className="detail">
                          <Field label="Name" type="text" value={r.label} onChange={(e) => set(n, { ...b, rows: b.rows.map((x, k) => (k === i ? { ...x, label: e.target.value } : x)) })} autoComplete="off" />
                          <Field label="Value" type="text" value={r.value} onChange={(e) => set(n, { ...b, rows: b.rows.map((x, k) => (k === i ? { ...x, value: e.target.value } : x)) })} autoComplete="off" />
                          <IconButton icon="close" label={`Remove ${r.label || "this row"}`} onClick={() => set(n, { ...b, rows: b.rows.filter((_, k) => k !== i) })} />
                        </div>
                      ))}
                      {wrong(`blocks.${n}`) && <Problem>{wrong(`blocks.${n}`)}</Problem>}
                      <TextButton onClick={() => set(n, { ...b, rows: [...b.rows, { label: "", value: "" }] })}>Add a row</TextButton>
                    </>
                  ) : <p className="quiet">Name, address and phone, from <Link className="link" to="/messages/setup">Setup</Link>.</p>}
            </fieldset>
          ))}
          <Menu words="Add to the email" end={false} items={(Object.keys(blockWords) as Block["type"][]).map((t) => ({ name: blockWords[t], do: () => add(t) }))} />
          <Area label="As a text message" rows={3} optional value={text.sms ?? ""} onChange={(e) => setText({ ...text, sms: e.target.value })} error={wrong("sms")} hint={look.data && look.data.sms_parts > 1 ? `Sent and billed as ${look.data.sms_parts} messages` : "For people who agreed to get texts"} />
        </form>
        <section aria-label="How it looks" className="mail-look">
          <div className="views" role="group" aria-label="Shown as">
            {([["computer", "Computer"], ["phone", "Phone"], ["sms", "Text message"]] as const).map(([v, w]) => <button key={v} type="button" aria-pressed={as === v} onClick={() => setAs(v)}>{w}</button>)}
            <button type="button" className="last" aria-pressed={dark} onClick={() => setDark(!dark)}>Dark</button>
          </div>
          {look.error ? <Failed error={look.error} again={() => look.refetch()} /> : !look.data ? <Loading rows={8} /> : as === "sms" ? (
            look.data.sms ? <p className="sms">{look.data.sms}</p> : <p className="quiet">There is no text message yet.</p>
          ) : look.data.mail ? (
            <div className={`mailbox ${as}${dark ? " dark" : ""}`}><p><strong>{look.data.mail.subject}</strong>{look.data.mail.preview && <small>{look.data.mail.preview}</small>}</p><Mail html={look.data.mail.html} label={look.data.mail.text} /></div>
          ) : <p className="quiet">Write a subject to see a preview.</p>}
        </section>
      </div>
      {other.map((w) => <p key={w.says}><Problem>{w.says}</Problem></p>)}
      <Versions data={d} scope={scope} />
      {save.error && !["subject", "preview", "sms"].some(save.wrong) && <Failed error={save.error} />}
      {changed && !writes && <Finish actions={<Button onClick={() => setText(start)}>Undo changes</Button>}>This text is for every club. Choose your club above to write its own.</Finish>}
      {writes && (changed || d.draft) && (
        <Finish actions={<>{changed && <Button onClick={() => setText(start)}>Undo changes</Button>}{changed ? <Button kind="main" busy={save.busy} onClick={() => save.go(null)}>Save draft</Button> : <Button kind="main" disabled={wrongs.length > 0} onClick={() => setPublishing(true)}>Publish</Button>}</>}>
          {changed ? "You have changes that are not saved." : wrongs.length ? "Fix the marked fields to publish it." : "This draft is not published yet."}
        </Finish>
      )}
      {publishing && d.draft && <Publish kind={d.kind} scope={scope} version={d.draft.version} onLater={() => setText(d.text)} onClose={() => setPublishing(false)} />}
    </>
  );
}

function Publish({ kind: k, scope, version, onLater, onClose }: { kind: Schemas["MessageKind"]; scope: Scope; version: number; /** It goes out on another day, so what is sent now is shown again. */ onLater: () => void; onClose: () => void }) {
  const { clubs } = useClub();
  const [day, setDay] = useState<string | null>(null);
  const publish = useChange((_: null, key) => ask(api.POST("/v1/message-kinds/{kind}/publish", { params: { path: { kind: k.kind } }, headers: key, body: { ...scope, version, starts_on: day } })), { fresh: ["message-text", "message-kinds"], done: () => { if (day) onLater(); toast(day ? `It will be sent from ${date(day)}.` : "Published. It is sent from now on."); onClose(); } });
  return (
    <Dialog title={`Publish ${k.name}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); publish.go(null); }}>
        <p>{scope.club_id ? `${clubs.find((c) => c.id === scope.club_id)?.name ?? "This club"} sends` : "Every club without its own text will send"} this text from then on. Messages that are already waiting do not change. You can go back to any version.</p>
        <DateField label="Start date" optional value={day} onChange={(d) => { setDay(d); publish.clear(); }} hint="Leave empty to start now. Any other date starts at midnight at each club." error={publish.wrong("starts_on")} />
        {publish.error && !publish.wrong("starts_on") && <Failed error={publish.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={publish.busy}>Publish</Button></footer>
      </form>
    </Dialog>
  );
}

function Versions({ data: d, scope }: { data: Loaded; scope: Scope }) {
  const [asking, setAsking] = useState<number | null>();
  const [off, setOff] = useState<Schemas["MessageTextVersion"]>();
  const writes = useWrites(scope);
  const back = useChange((number: number | null, key) => ask(api.POST("/v1/message-kinds/{kind}/back", { params: { path: { kind: d.kind.kind } }, headers: key, body: { ...scope, number: number ?? undefined } })), { fresh: ["message-text", "message-kinds", "message-preview"], done: () => { setAsking(undefined); toast("Published. It is sent from now on."); } });
  const stop = useChange((number: number, key) => ask(api.POST("/v1/message-kinds/{kind}/call-off", { params: { path: { kind: d.kind.kind } }, headers: key, body: { ...scope, number } })), { fresh: ["message-text", "message-kinds"], done: () => { setOff(undefined); toast("Cancelled."); } });
  const now = d.versions.find((v) => v.state === "live"), own = Boolean(now && !now.back), behind = scope.club_id ? "the text for every club" : "Harbor's standard text";
  if (!d.versions.length) return null;
  return (
    <Section title="Versions" aside={writes && own && !(d.kind.own && !scope.club_id) && <TextButton onClick={() => setAsking(null)}>Go back to {behind}</TextButton>}>
      <ul className="lines">{d.versions.map((v) => <li key={v.number}><span><strong>{v.back ? `Back to ${behind}` : `Version ${v.number}`}</strong><small>{v.state === "waits" ? `Starts on ${date(v.starts_on!)}, published ` : v.state === "called_off" ? "Cancelled, published " : ""}{date(dayOf(v.published_at))}{v.published_by && ` by ${v.published_by}`}</small></span>{v.state === "live" ? <span>In use</span> : v.state === "waits" ? writes && <Button small onClick={() => { stop.clear(); setOff(v); }}>Cancel version</Button> : writes && !v.back && <Button small onClick={() => setAsking(v.number)}>Use it again</Button>}</li>)}</ul>
      {off && <Sure title={`Cancel version ${off.number}?`} does="Cancel version" keep="Keep it" busy={stop.busy} onDo={() => stop.go(off.number)} onClose={() => setOff(undefined)}><p>It will not start on {date(off.starts_on!)}. The version stays in this list.</p>{stop.error && <Failed error={stop.error} />}</Sure>}
      {asking !== undefined && <Sure title={asking === null ? `Go back to ${behind}?` : `Use version ${asking} again?`} does="Use it" busy={back.busy} onDo={() => back.go(asking)} onClose={() => setAsking(undefined)}><p>It will be sent from now on. The versions stay in this list{d.draft ? ", and so does your draft" : ""}.</p>{back.error && <Failed error={back.error} />}</Sure>}
    </Section>
  );
}
