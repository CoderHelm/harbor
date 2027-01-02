import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { Failed, Line, List, Loading, Menu, PersonField, Problem, Section, type Someone, TextButton, Tick, toast } from "../../ui";
import { seen } from "./data";
import { Ask, useSave, wrongIn } from "./saving";

type Contact = Schemas["CompanyContact"];
/** What a contact does, in the order Harbor keeps it. */
const roles = [["books", "Books, and gets the messages about rentals", "Books"], ["signs", "Signs", "Signs"], ["bills", "Gets the bills", "Gets the bills"], ["on_site", "Is there on the day", "Is there on the day"]] as const;
const does = (c: Contact) => roles.filter(([role]) => c.roles.includes(role)).map(([, , short]) => short).join(", ");

export const useContacts = (company: string) =>
  useQuery({ queryKey: ["companies", company, "contacts"], enabled: company !== "", queryFn: () => ask(api.GET("/v1/companies/{id}/contacts", { params: { path: { id: company } } })) });

/** The people who speak for a company, a school or a club. */
export function Contacts({ company, writes }: { company: Schemas["Company"]; writes: boolean }) {
  const q = useContacts(company.id), [doing, setDoing] = useState<"new" | Contact>();
  const end = useSave((key, c: Contact) => ask(api.POST("/v1/company-contacts/{id}/end", { params: seen(c.id, c.version), headers: key })));
  const close = () => setDoing(undefined);
  return (
    <Section title="Contacts" aside={writes && <TextButton onClick={() => setDoing("new")}>Add a contact</TextButton>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : q.data.length ? (
        <List label="Contacts" rows={q.data} id={(c) => c.id} name={(c) => <Link className="link" to={`/members/${c.person_id}`}>{c.name}</Link>} sub={(c) => <>{c.email ?? <Problem>No email address</Problem>}<span className="on-phone">{does(c)}</span></>} columns={[
          { name: "What they do", cell: does },
          { name: "Change", right: true, quiet: true, phone: true, cell: (c) => writes && <Menu label={`More for ${c.name}`} words="More" look="button plain small" items={[{ name: "Change", do: () => setDoing(c) }, { name: "Remove", line: true, do: () => end.mutate(c, { onSuccess: () => toast(`${c.name} is no longer a contact.`) }) }]} /> },
        ]} />
      ) : <p className="quiet">Nobody yet. Messages about a rental go to the contact who books.</p>}
      {end.error && <Failed error={end.error} />}
      {doing && <OneContact company={company} contact={doing === "new" ? undefined : doing} onClose={close} />}
    </Section>
  );
}

function OneContact({ company, contact, onClose }: { company: Schemas["Company"]; contact?: Contact; onClose: () => void }) {
  const [who, setWho] = useState<Someone | null>(null), [on, setOn] = useState<string[]>(contact?.roles ?? ["books"]), [adult, setAdult] = useState(false);
  const save = useSave((key) => (contact
    ? ask(api.PATCH("/v1/company-contacts/{id}", { params: seen(contact.id, contact.version), headers: key, body: { roles: on } }))
    : ask(api.POST("/v1/companies/{id}/contacts", { params: { path: { id: company.id } }, headers: key, body: { person_id: who!.id, roles: on, adult } }))), onClose, () => (contact ? `${contact.name} changed.` : `${who!.name} added.`));
  const unknown = adult || (save.error instanceof Failure && save.error.kind === "adult_unknown"), wrong = wrongIn(save);
  return (
    <Ask title={contact ? `Change ${contact.name}` : `Add a contact for ${company.name}`} button={contact ? "Save" : "Add contact"} ready={(contact !== undefined || who !== null) && on.length > 0 && (!unknown || adult)} save={save} onClose={onClose} fields={["person_id", "roles"]}>
      {!contact && <PersonField label="Who" value={who} onChange={(p) => { setWho(p); setAdult(false); save.reset(); }} error={wrong("person_id")} />}
      {!contact && unknown && who && <Line label="Age"><Tick label={`${who.name} is an adult`} checked={adult} onChange={(e) => setAdult(e.target.checked)} /><p className="hint">Harbor has no birth date. Only an adult can be a contact.</p></Line>}
      <Line label="What they do">
        {roles.map(([role, name]) => <Tick key={role} label={name} checked={on.includes(role)} onChange={(e) => setOn(e.target.checked ? [...on, role] : on.filter((r) => r !== role))} />)}
        {wrong("roles") && <p className="wrong">{wrong("roles")}</p>}
      </Line>
    </Ask>
  );
}
