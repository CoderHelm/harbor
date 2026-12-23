import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { date, local, many, phone } from "../../format";
import { Button, Empty, Failed, Field, Finish, Loading, Page, PersonField, Problem, Section, type Someone, TextButton, Tick } from "../../ui";
import { seen } from "./data";
import { useSave, wrongIn } from "./saving";

type Side = Schemas["Side"];
const fields: [take: string, name: string, show: (s: Side) => string | null | undefined][] = [
  ["first_name", "First name", (s) => s.first_name], ["last_name", "Last name", (s) => s.last_name], ["preferred_name", "Goes by", (s) => s.preferred_name],
  ["birth_date", "Birth date", (s) => s.birth_date && date(s.birth_date)], ["email", "Email", (s) => s.email], ["phone", "Phone", (s) => s.phone && phone(s.phone)], ["address", "Address", (s) => s.address],
  ["home_club", "Home club", (s) => s.home_club], ["category", "Category", (s) => s.category],
];
const facts: [name: string, show: (s: Side) => string][] = [
  ["Memberships", (s) => (s.memberships ? `${many(s.memberships, "membership")}, ${s.live_memberships} now` : "None")], ["Household", (s) => s.household ?? "None"], ["Notes", (s) => String(s.notes)], ["Known since", (s) => date(s.joined_on ?? s.created_at.slice(0, 10))],
];

/** Two records of one person, side by side, made one. */
export function Merge({ person, name }: { person: string; name: string }) {
  const [query, setQuery] = useSearchParams();
  const other = query.get("with") ?? "";
  return (
    <Page title="Make two records one" about={`For when ${name} is in Harbor twice.`}>
      {other ? <Compare key={person + other} person={person} other={other} onOther={() => setQuery({}, { replace: true })} /> : <div className="pick"><PersonField label="The other record" value={null} onChange={(p: Someone | null) => p && setQuery({ with: p.id })} /></div>}
    </Page>
  );
}

function Compare({ person, other, onOther }: { person: string; other: string; onOther: () => void }) {
  const go = useNavigate();
  const q = useQuery({ queryKey: ["family", person, "merge", other], queryFn: () => ask(api.GET("/v1/people/{id}/merge/{other}", { params: { path: { id: person, other } } })), retry: false });
  const [take, setTake] = useState<string[]>([]);
  const [theirs, setTheirs] = useState<string[]>([]);
  const [reason, setReason] = useState("");
  const save = useSave(
    (key) => sure(() => api.POST("/v1/people/{id}/merge", { params: seen(person, q.data!.keep.version), headers: key, body: { other_id: other, other_version: q.data!.other.version, take, reason, emails: theirs } })),
    () => go(`/members/${person}`), () => "The two records are one now.",
  );
  if (q.error) return <><Failed error={q.error} /><Button onClick={onOther}>Choose another</Button></>;
  if (!q.data) return <Loading rows={8} />;
  const { keep, other: gone, stops, settles, doubts, undecided } = q.data;
  if (stops.length) return <Empty title="These cannot be made one yet" action={<Button onClick={onOther}>Choose another</Button>}>{stops.map((s) => <span className="stop" key={s.text}>{s.text} {s.program_id ? <Link className="link" to={`/programs/${s.program_id}`}>Open the program</Link> : s.person_id && <Link className="link" to={`/members/${s.person_id}`}>Open the membership</Link>}</span>)}</Empty>;
  const wrong = wrongIn(save);
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
      {doubts.length > 0 && <div role="note">{doubts.map((d) => <p key={d}><Problem>{local(d)}</Problem></p>)}</div>}
      <div className="scroll">
        <table className="compare">
          <thead><tr><th scope="col"><span className="hidden">Detail</span></th><th scope="col">Stays</th><th scope="col">Joins it</th></tr></thead>
          <tbody>
            {fields.map(([code, word, show]) => {
              const a = show(keep), b = show(gone);
              // With only one of them, that one is kept.
              const choose = Boolean(a && b && a !== b), taken = take.includes(code);
              const cell = (text: string | null | undefined, mine: boolean) => (choose
                ? <label className="tick"><input type="radio" name={code} checked={taken !== mine} onChange={() => setTake((t) => (mine ? t.filter((x) => x !== code) : [...t, code]))} />{text}</label>
                : <span className={text ? undefined : "quiet"}>{text || "Empty"}</span>);
              return <tr key={code}><th scope="row">{word}</th><td>{cell(a, true)}</td><td>{cell(b, false)}</td></tr>;
            })}
            {facts.map(([word, show]) => <tr key={word}><th scope="row">{word}</th><td>{show(keep)}</td><td>{show(gone)}</td></tr>)}
          </tbody>
        </table>
      </div>
      <p><TextButton onClick={() => go(`/members/${other}/merge?with=${person}`)}>Keep the other record instead</TextButton></p>
      <Section title="What happens">
        <p>Memberships, balances, ways to pay, bookings, notes, household and old numbers of both come together. Links and numbers of either record keep working.</p>
        {(keep.email || gone.email) && <p>They are signed out of every website and app, and set up passkeys and passwords again.{keep.email && gone.email && keep.email.toLowerCase() !== gone.email.toLowerCase() && " We write to both emails, and whoever reads one can say that it was not them."}</p>}
        {settles.length > 0 && <ul className="settles">{settles.map((s) => <li key={s}>{local(s)}</li>)}</ul>}
        {undecided.length > 0 && <><p>They may act for somebody else, and no person has decided yet whose {undecided.length === 1 ? "this email is" : "these emails are"}.</p>{undecided.map((e) => <Tick key={e} label={`${e} is theirs`} checked={theirs.includes(e)} onChange={(on) => setTheirs((all) => (on.target.checked ? [...all, e] : all.filter((x) => x !== e)))} />)}</>}
        <div className="pick why"><Field label="How do you know it is one person?" value={reason} onChange={(e) => setReason(e.target.value)} error={wrong("reason")} autoComplete="off" /></div>
        {save.error && !wrong("reason") && <Failed error={save.error} />}
      </Section>
      <Finish actions={<><Button onClick={onOther}>Choose another</Button><Button type="submit" kind="blue" busy={save.isPending}>Make one record</Button></>}>This cannot be undone.</Finish>
    </form>
  );
}
