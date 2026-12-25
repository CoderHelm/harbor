import { useQuery } from "@tanstack/react-query";
import { useDeferredValue, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { useToday } from "../../club";
import { count, date, many } from "../../format";
import { everywhere, useSession } from "../../session";
import { Area, Aside, Button, Choose, Columns, DateField, Empty, Failed, Field, List, Loading, Page, PersonField, Search, Section, type Someone, TextButton, toast } from "../../ui";
import { addDays, addMonths } from "../../ui/dates";
import { seen, usePlans } from "./data";
import { Ask, useSave, wrongIn } from "./saving";

type Company = Schemas["Company"];
type Agreement = Schemas["Agreement"];
const pays = (e: Schemas["Employee"]) => e.plan ?? <span className="quiet">{e.person_id ? "No plan" : "Not in Harbor yet"}</span>;

export function Companies() {
  const [text, setText] = useState("");
  const search = useDeferredValue(text.trim());
  const [adding, setAdding] = useState(false);
  const go = useNavigate();
  const session = useSession().data, writes = everywhere(session, "people.write") && everywhere(session, "memberships.write");
  const q = useQuery({ queryKey: ["companies", "list", search], queryFn: () => ask(api.GET("/v1/companies", { params: { query: { search: search || undefined } } })), placeholderData: (before) => before });
  return (
    <Page title="Companies" about="Companies that pay a part for their people." actions={writes && <Button kind="main" onClick={() => setAdding(true)}>Add a company</Button>}>
      {(search || Boolean(q.data?.length)) && <Search label="Search companies" hint="Name" value={text} onChange={setText} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : !q.data.length ? (search ? <Empty title="No company matches" /> : <Empty title="No companies yet" />) : (
        <List label="Companies" first="Company" rows={q.data} id={(c) => c.id} to={(c) => `/companies/${c.id}`} name={(c) => c.name} sub={(c) => c.contact_name ?? c.contact_email} columns={[
          { name: "Agreements", right: true, cell: (c) => (c.agreements ? count(c.agreements) : <span className="quiet">None now</span>) },
          { name: "People on the list", right: true, cell: (c) => <>{count(c.employees)}<small>{count(c.members)} in Harbor</small></> },
          { name: "Pays for", right: true, phone: true, cell: (c) => many(c.shares, "membership") },
        ]} />
      )}
      {adding && <Details onClose={() => setAdding(false)} onDone={(c) => go(`/companies/${c.id}`)} />}
    </Page>
  );
}

function Details({ company: c, onClose, onDone }: { company?: Company; onClose: () => void; onDone?: (c: Company) => void }) {
  const [name, setName] = useState(c?.name ?? "");
  const [contact, setContact] = useState(c?.contact_name ?? "");
  const [email, setEmail] = useState(c?.contact_email ?? "");
  const body = { name, contact_name: contact || null, contact_email: email || null };
  const save = useSave((key) => (c ? ask(api.PATCH("/v1/companies/{id}", { params: seen(c.id, c.version), headers: key, body })) : ask(api.POST("/v1/companies", { headers: key, body }))), (made) => { onClose(); onDone?.(made); }, () => (c ? "Company changed." : `${name} added.`));
  const wrong = wrongIn(save);
  return (
    <Ask title={c ? "Change the company" : "Add a company"} button={c ? "Save" : "Add company"} save={save} onClose={onClose} fields={["name", "contact_name", "contact_email"]}>
      <Field label="Name" value={name} onChange={(e) => setName(e.target.value)} error={wrong("name")} autoComplete="off" />
      <div className="two"><Field label="Contact" optional value={contact} onChange={(e) => setContact(e.target.value)} error={wrong("contact_name")} autoComplete="off" /><Field label="Email" optional type="email" value={email} onChange={(e) => setEmail(e.target.value)} error={wrong("contact_email")} autoComplete="off" /></div>
    </Ask>
  );
}

export function CompanyPage() {
  const { id = "" } = useParams();
  const session = useSession().data, writes = everywhere(session, "people.write") && everywhere(session, "memberships.write");
  const today = useToday("");
  const [doing, setDoing] = useState<"details" | "agreement" | "list" | "one" | Agreement>();
  const q = useQuery({ queryKey: ["companies", id], queryFn: () => ask(api.GET("/v1/companies/{id}", { params: { path: { id } } })) });
  const leave = useSave((key, e: Schemas["Employee"]) => ask(api.POST("/v1/company-people/{id}/leave", { params: seen(e.id, e.version), headers: key })));
  if (q.error) return <Page title="Company"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Company"><Loading rows={8} /></Page>;
  const c = q.data, close = () => setDoing(undefined);
  return (
    <Page title={c.name} about={`Pays a part of ${many(c.shares, "membership")}.`} actions={writes && <Button kind="main" onClick={() => setDoing("list")}>Add people</Button>}>
      <Columns aside={<Aside title="Contact"><ul>{c.contact_name && <li>{c.contact_name}</li>}{c.contact_email && <li><a href={`mailto:${c.contact_email}`}>{c.contact_email}</a></li>}{!c.contact_name && !c.contact_email && <li className="quiet">Nobody yet</li>}</ul>{writes && <TextButton onClick={() => setDoing("details")}>Change</TextButton>}</Aside>}>
        <Section title="Agreements" aside={writes && <TextButton onClick={() => setDoing("agreement")}>Add</TextButton>}>
          {c.agreements_list.length ? (
            <table className="log headed few">
              <thead><tr><th scope="col">Agreement</th><th scope="col">Pays</th><th scope="col">Dates</th><th scope="col"><span className="hidden">Change</span></th></tr></thead>
              <tbody>{c.agreements_list.map((a) => (
                <tr key={a.id}>
                  <th scope="row">{a.name}<small>{a.who_qualifies}</small></th>
                  <td>{a.basis_points / 100}% of {a.plan ?? "any plan"}<small>{a.family_allowed ? `And ${many(a.family_allowed, "membership")} of family` : "Not for family"}</small></td>
                  <td>{a.ends_on && a.ends_on < today ? <>Ended <span className="whole-name">{date(a.ends_on)}</span></> : <>From <span className="whole-name">{date(a.starts_on)}</span></>}{a.ends_on && a.ends_on >= today && <small>Until {date(a.ends_on)}</small>}<small>{many(a.used_by, "membership")}</small></td>
                  <td className="right">{writes && <TextButton aria-label={`Change ${a.name}`} onClick={() => setDoing(a)}>Change</TextButton>}</td>
                </tr>
              ))}</tbody>
            </table>
          ) : <p className="quiet">None yet. Without one the company pays nothing.</p>}
        </Section>
        <Section title="People" aside={writes && <TextButton onClick={() => setDoing("one")}>Add a member</TextButton>}>
          {c.people.length ? (
            <List label="People on the list" rows={c.people} id={(e) => e.id} name={(e) => (e.person_id ? <Link className="link" to={`/members/${e.person_id}`}>{e.name}</Link> : e.name)} sub={(e) => e.email ?? (e.number ? `Number ${e.number}` : undefined)} columns={[
              { name: "Company pays for", cell: pays },
              { name: "Remove", right: true, quiet: true, phone: true, cell: (e) => <>{writes && <TextButton disabled={leave.isPending} aria-label={`Remove ${e.name}`} onClick={() => leave.mutate(e, { onSuccess: () => toast(`${e.name} is off the list.${e.plan ? " The company's part ends tomorrow." : ""}`) })}>Remove</TextButton>}<small className="only-small">{pays(e)}</small></> },
            ]} />
          ) : <p className="quiet">Nobody yet.</p>}
          {leave.error && <Failed error={leave.error} />}
        </Section>
      </Columns>
      {doing === "details" && <Details company={c} onClose={close} />}
      {doing === "agreement" && <NewAgreement company={c} onClose={close} />}
      {doing === "list" && <PasteList company={c} onClose={close} />}
      {doing === "one" && <AddOne company={c} onClose={close} />}
      {typeof doing === "object" && <ChangeAgreement agreement={doing} onClose={close} />}
    </Page>
  );
}

function NewAgreement({ company, onClose }: { company: Company; onClose: () => void }) {
  const plans = usePlans(), today = useToday("");
  const [name, setName] = useState("");
  const [who, setWho] = useState("");
  const [plan, setPlan] = useState("");
  const [percent, setPercent] = useState("50");
  const [family, setFamily] = useState("0");
  const [from, setFrom] = useState<string | null>(today);
  const [until, setUntil] = useState<string | null>(null);
  const save = useSave((key) => sure(() => api.POST("/v1/companies/{id}/agreements", { params: { path: { id: company.id } }, headers: key, body: { name, who_qualifies: who, plan_id: plan || null, basis_points: Math.round(Number(percent.replace(",", ".")) * 100) || 0, family_allowed: Number(family) || 0, starts_on: from!, ends_on: until } })), onClose, () => `${name} added.`);
  const wrong = wrongIn(save);
  return (
    <Ask title="Add an agreement" button="Add agreement" ready={from !== null} save={save} onClose={onClose} fields={["name", "who_qualifies", "plan_id", "basis_points", "family_allowed", "starts_on", "ends_on"]}>
      <Field label="Name" value={name} onChange={(e) => setName(e.target.value)} error={wrong("name")} autoComplete="off" />
      <Area label="Who qualifies" rows={2} value={who} onChange={(e) => setWho(e.target.value)} error={wrong("who_qualifies")} />
      <div className="two">
        <Field label="Pays, in percent" inputMode="decimal" value={percent} onChange={(e) => setPercent(e.target.value)} error={wrong("basis_points")} autoComplete="off" />
        <Choose label="Of" value={plan} onChange={(e) => setPlan(e.target.value)} error={wrong("plan_id")}><option value="">Any plan</option>{plans.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}</Choose>
      </div>
      <Field label="Memberships of family for each person" inputMode="numeric" value={family} onChange={(e) => setFamily(e.target.value.replace(/\D/g, ""))} error={wrong("family_allowed")} autoComplete="off" />
      <div className="two"><DateField label="First day" from={today} value={from} onChange={setFrom} error={wrong("starts_on")} /><DateField label="Last day" optional value={until} onChange={setUntil} min={from ?? undefined} quick={[{ name: "1 year", day: addDays(addMonths(from ?? today, 12), -1) }]} error={wrong("ends_on")} /></div>
    </Ask>
  );
}

function ChangeAgreement({ agreement: a, onClose }: { agreement: Agreement; onClose: () => void }) {
  const [who, setWho] = useState(a.who_qualifies);
  const [family, setFamily] = useState(String(a.family_allowed));
  const [until, setUntil] = useState(a.ends_on ?? null);
  const save = useSave((key) => sure(() => api.PATCH("/v1/company-agreements/{id}", { params: seen(a.id, a.version), headers: key, body: { who_qualifies: who, family_allowed: Number(family) || 0, ends_on: until } })), onClose, () => `${a.name} changed.`);
  const wrong = wrongIn(save);
  return (
    <Ask title={`Change ${a.name}`} button="Save" save={save} onClose={onClose} fields={["who_qualifies", "family_allowed", "ends_on"]}>
      <Area label="Who qualifies" rows={2} value={who} onChange={(e) => setWho(e.target.value)} error={wrong("who_qualifies")} />
      <Field label="Memberships of family for each person" inputMode="numeric" value={family} onChange={(e) => setFamily(e.target.value.replace(/\D/g, ""))} error={wrong("family_allowed")} autoComplete="off" />
      <DateField label="Last day" optional value={until} onChange={setUntil} hint={until && a.used_by > 0 ? `${many(a.used_by, "membership")} lose the company's part the day after.` : undefined} error={wrong("ends_on")} />
      <p className="quiet">The company pays {a.basis_points / 100}%. For another part, end this one and add a new one.</p>
    </Ask>
  );
}

/** One person on each line: a name, then an email and a number when there are any, in any order. */
export const readList = (text: string) =>
  text.split("\n").map((l) => l.split(/[,;\t]/).map((c) => c.trim()).filter(Boolean)).filter((cells) => cells.length > 0).map((cells) => {
    const email = cells.find((c) => c.includes("@")), number = cells.find((c) => c !== email && /\d/.test(c));
    const name = cells.filter((c) => c !== email && c !== number).join(" ");
    return { name: name || email || number!, email: email ?? null, number: number ?? null };
  });

function PasteList({ company, onClose }: { company: Company; onClose: () => void }) {
  const [text, setText] = useState("");
  const people = readList(text);
  const save = useSave((key) => ask(api.POST("/v1/companies/{id}/people", { params: { path: { id: company.id } }, headers: key, body: { people } })), onClose, (made) => `${many(made.added, "person", "people")} added, ${count(made.matched)} found in Harbor.${made.already ? ` ${count(made.already)} on the list already.` : ""}`);
  return (
    <Ask title={`Add people of ${company.name}`} button={people.length ? `Add ${many(people.length, "person", "people")}` : "Add"} ready={people.length > 0} save={save} onClose={onClose} fields={["people"]}>
      <Area label="One person on each line" rows={8} value={text} onChange={(e) => setText(e.target.value)} hint="Name, email and number. Copy the rows from a spreadsheet." placeholder="Dana Whitlock, dana@example.com, 1042" error={wrongIn(save)("people")} />
    </Ask>
  );
}

function AddOne({ company, onClose }: { company: Company; onClose: () => void }) {
  const [who, setWho] = useState<Someone | null>(null);
  const [number, setNumber] = useState("");
  const save = useSave((key) => ask(api.POST("/v1/companies/{id}/people", { params: { path: { id: company.id } }, headers: key, body: { people: [{ person_id: who!.id, number: number || null }] } })), onClose, () => `${who!.name} is on the list.`);
  return (
    <Ask title="Add a member" button={who ? `Add ${who.name}` : "Add"} ready={who !== null} save={save} onClose={onClose}>
      <PersonField label="Who" value={who} onChange={setWho} />
      <Field label="Number at the company" optional value={number} onChange={(e) => setNumber(e.target.value)} autoComplete="off" />
    </Ask>
  );
}
