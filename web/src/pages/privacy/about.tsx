import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { date, dayOf } from "../../format";
import { Area, Button, Choose, Dialog, Facts, Failed, Field, LinkButton, Loading, Problem, Section, TextButton, toast } from "../../ui";
import { useChange } from "../desk/common";

type Settings = Schemas["PrivacyPage"];
const open = <Problem>Not entered yet</Problem>;

/** Who answers for the data, what people are told, and the record the club may have to show. */
export function About() {
  const q = useQuery({ queryKey: ["privacy-settings"], queryFn: () => ask(api.GET("/v1/privacy/settings")) });
  const [editing, setEditing] = useState(false);
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  const s = q.data;
  return (
    <>
      <Section title="Responsible for the data" aside={<TextButton onClick={() => setEditing(true)}>Edit</TextButton>}>
        <Facts rows={[
          ["Legal name", s.controller ?? open], ["Address", s.address ? <span className="said">{s.address}</span> : open], ["Contact", s.contact_name || s.contact_email ? <>{s.contact_name}{s.contact_email && <small>{s.contact_email}</small>}</> : open],
          ["Data protection officer", s.officer ?? "None entered"], ["Representative in the EU", s.representative], ["Authority for complaints", s.authority ?? open],
          ["Children agree themselves from", `${s.child_age} years`], ["Data location", s.runs_in ? `AWS region ${s.runs_in}` : s.region ?? open], ["Other safety measures", s.security && <span className="said">{s.security}</span>],
        ]} />
      </Section>
      <Section title="Who receives data">
        <ul className="lines">
          {s.connected.map((r) => <li key={r.name + r.what}><span><strong>{r.name}</strong><small>{[r.what, r.place, "from your Harbor settings"].filter(Boolean).join(", ")}</small></span></li>)}
          {s.receivers.map((r) => <li key={r.name}><span><strong>{r.name}</strong><small>{[r.what, r.place].filter(Boolean).join(", ")}</small></span></li>)}
        </ul>
        <p className="quiet">You need a data processing agreement with each company that handles data for you. Your lawyer can tell you which ones.</p>
      </Section>
      <Notices />
      <Processing />
      {s.hosted && <HostedCopies />}
      {editing && <Edit of={s} onClose={() => setEditing(false)} />}
    </>
  );
}

function HostedCopies() {
  return (
    <Section title="When your organization leaves">
      <p>Download a copy under Your organization first. When you delete the organization, it closes at once and an administrator can open it again for 30 days.</p>
      <ul className="lines">
        <li><span><strong>After 30 days</strong><small>The database, files, pictures, daily copies, signed papers, accounts and keys are deleted</small></span></li>
        <li><span><strong>35 days later</strong><small>The server's own backups no longer have it</small></span></li>
        <li><span><strong>After 90 days</strong><small>Technical logs with ids and network addresses are deleted</small></span></li>
        <li><span><strong>Kept</strong><small>The organization's name and address, when it was opened and closed, and the name of the person who closed it</small></span></li>
      </ul>
    </Section>
  );
}

function Edit({ of: s, onClose }: { of: Settings; onClose: () => void }) {
  const [list, setList] = useState(s.receivers.map((r, n) => ({ ...r, n })));
  const save = useChange((body: Schemas["PrivacySettings"], key) => ask(api.PUT("/v1/privacy/settings", { params: { header: { "If-Match": `"${s.version}"` } }, headers: key, body })), { fresh: ["privacy-settings", "processing-record"], done: () => { toast("Changes saved."); onClose(); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim() || undefined;
    save.go({
      controller: get("controller"), address: get("address"), contact_name: get("contact_name"), contact_email: get("contact_email"), officer: get("officer"), representative: get("representative"), authority: get("authority"),
      child_age: Number(form.get("child_age")), region: s.runs_in ? s.region : get("region"), security: get("security"),
      receivers: list.map(({ n }) => ({ name: get(`name-${n}`) ?? "", what: get(`what-${n}`) ?? "", place: get(`place-${n}`) })),
    });
  };
  const fields = ["controller", "address", "contact_name", "contact_email", "officer", "representative", "authority", "child_age", "region", "security", "receivers"];
  return (
    <Dialog title="Responsible for the data" wide onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <Field label="Legal name" name="controller" defaultValue={s.controller ?? ""} error={save.wrong("controller")} autoComplete="organization" />
        <Area label="Address" name="address" rows={2} defaultValue={s.address ?? ""} error={save.wrong("address")} />
        <div className="two"><Field label="Privacy contact" name="contact_name" defaultValue={s.contact_name ?? ""} error={save.wrong("contact_name")} autoComplete="off" /><Field label="Email" type="email" name="contact_email" defaultValue={s.contact_email ?? ""} error={save.wrong("contact_email")} autoComplete="off" /></div>
        <Field label="Data protection officer" optional name="officer" defaultValue={s.officer ?? ""} hint="Some clubs must have one. Ask your lawyer" error={save.wrong("officer")} autoComplete="off" />
        <Field label="Representative in the EU" optional name="representative" defaultValue={s.representative ?? ""} hint="For a club outside the EU with members there" error={save.wrong("representative")} autoComplete="off" />
        <Field label="Authority for complaints" name="authority" defaultValue={s.authority ?? ""} error={save.wrong("authority")} autoComplete="off" />
        <Choose label="Children agree themselves from" name="child_age" defaultValue={s.child_age} hint="The age differs by country" error={save.wrong("child_age")}>{[13, 14, 15, 16].map((n) => <option key={n} value={n}>{n} years</option>)}</Choose>
        {!s.runs_in && <Field label="Data location" name="region" defaultValue={s.region ?? ""} hint="The country and the company that hosts this server" error={save.wrong("region")} autoComplete="off" />}
        <Area label="Other safety measures" optional name="security" defaultValue={s.security ?? ""} hint="What your club does outside Harbor, such as locked offices and staff training" error={save.wrong("security")} />
        <fieldset><legend>Others who receive data</legend>
          {list.map((r) => <div className="two" key={r.n}><Field label="Name" name={`name-${r.n}`} defaultValue={r.name} autoComplete="off" /><Field label="Data" name={`what-${r.n}`} defaultValue={r.what} autoComplete="off" /><Field label="Country" optional name={`place-${r.n}`} defaultValue={r.place ?? ""} autoComplete="off" /><div className="field"><TextButton onClick={() => setList(list.filter((x) => x.n !== r.n))}>Remove {r.name || "this one"}</TextButton></div></div>)}
          <TextButton onClick={() => setList([...list, { name: "", what: "", place: undefined, n: Math.max(-1, ...list.map((x) => x.n)) + 1 }])}>Add a company</TextButton>
          {save.wrong("receivers") && <p className="wrong">{save.wrong("receivers")}</p>}
        </fieldset>
        {save.error && !fields.some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save changes</Button></footer>
      </form>
    </Dialog>
  );
}

function Notices() {
  const q = useQuery({ queryKey: ["privacy-notices"], queryFn: () => ask(api.GET("/v1/privacy/notices")) });
  const [adding, setAdding] = useState(false);
  const [own, setOwn] = useState(false);
  const add = useChange((form: FormData, key) => ask(api.POST("/v1/privacy/notices", { headers: key, body: { link: own ? undefined : String(form.get("link") ?? "").trim(), words: own ? String(form.get("words") ?? "").trim() : undefined } })), { fresh: ["privacy-notices"], done: () => { setAdding(false); toast("New version saved."); } });
  const [now, ...older] = q.data ?? [];
  return (
    <Section title="Privacy notice" aside={<TextButton onClick={() => { add.clear(); setOwn(Boolean(now?.words)); setAdding(true); }}>{now ? "Add a version" : "Add"}</TextButton>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : !now ? <p>{open} Harbor does not write the notice for you. Ask your lawyer for the text.</p> : (
        <ul className="lines">{[now, ...older].map((n) => <li key={n.number}><span><strong>Version {n.number}</strong><small>{date(dayOf(n.made_at))}</small>{n.link ? <a className="link" href={n.link} target="_blank" rel="noreferrer">{n.link}</a> : n === now && <span className="said">{n.words}</span>}</span></li>)}</ul>
      )}
      {adding && (
        <Dialog title="New version of the privacy notice" wide onClose={() => setAdding(false)}>
          <form onSubmit={(e) => { e.preventDefault(); add.go(new FormData(e.currentTarget)); }} noValidate>
            <fieldset className="ways"><legend>Notice</legend>{[[false, "Link to your website"], [true, "Text"]].map(([v, w]) => <label key={String(v)}><input type="radio" name="own" checked={own === v} onChange={() => setOwn(Boolean(v))} />{w}</label>)}</fieldset>
            {own ? <Area label="Text" name="words" rows={10} defaultValue={now?.words ?? ""} error={add.wrong("words")} /> : <Field label="Address" type="url" name="link" defaultValue={now?.link ?? ""} hint="Starts with https://" error={add.wrong("link")} autoComplete="off" />}
            {add.error && !add.wrong("words") && !add.wrong("link") && <Failed error={add.error} />}
            <footer><Button onClick={() => setAdding(false)}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Save version</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

function Processing() {
  const q = useQuery({ queryKey: ["processing-record"], queryFn: () => ask(api.GET("/v1/privacy/record")) });
  return (
    <Section title="Record of processing" aside={<LinkButton small to="/v1/privacy/record.csv" reloadDocument>Download</LinkButton>}>
      <p className="quiet">What Harbor holds about people, why, and for how long. Add what your club does with data outside Harbor yourself.</p>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={6} /> : (
        <>
          {q.data.open.length > 0 && <><h3>To complete</h3><ul>{q.data.open.map((o) => <li key={o}>{o}</li>)}</ul></>}
          <ul className="lines">{q.data.processing.map((p) => <li key={p.name}><span><strong>{p.name}</strong><small>{p.purpose}</small><small>{p.ground}</small><small>{p.kept}</small></span></li>)}</ul>
        </>
      )}
    </Section>
  );
}
