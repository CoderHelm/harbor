import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { useKept } from "../../kept";
import { countries, currencies, currencyOf, likelyCountry } from "../../countries";
import { count } from "../../format";
import { useMay } from "../../session";
import { Area, Bone, Button, Choose, type Col, Dialog, Failed, Field, type FilterField, LinkButton, ListPage, Page, Panel, toast, type View } from "../../ui";
import { useCan } from "../billing/shared";

type Club = Schemas["ClubRow"];
const states: Record<string, string> = { open: "Open", planned: "Not open yet", closed: "Closed" };
const named = new Intl.DisplayNames(undefined, { type: "region" });
const zone = (name: string) => name.split("/").at(-1)!.replaceAll("_", " ");
const columns: Col<Club>[] = [
  { key: "state", name: "Status", width: 140, cell: (c) => <span className={c.state === "open" ? "quiet" : "stands"}>{states[c.state] ?? c.state}</span>, phone: "right" },
  { key: "country", name: "Country", width: 180, sort: "country", cell: (c) => named.of(c.country) },
  { key: "time_zone", name: "Time zone", width: 180, cell: (c) => zone(c.time_zone), phone: "below" },
  { key: "currency", name: "Currency", width: 110, cell: (c) => c.currency, phone: "below" },
  { key: "active", name: "Active memberships", width: 170, right: true, sort: "active", cell: (c) => count(c.active ?? 0) },
];
const views: View[] = [{ id: "all", name: "All" }, { id: "open", name: "Open", where: ["state:any:open"] }, { id: "planned", name: "Not open yet", where: ["state:any:planned"] }, { id: "closed", name: "Closed", where: ["state:any:closed"] }];
const fields: FilterField[] = [
  { key: "state", name: "Status", kind: "choice", options: Object.entries(states).map(([value, name]) => ({ value, name })) }, { key: "active", name: "Active memberships", kind: "number" },
];

export const Clubs = () => (
  <ListPage<Club> list="clubs" title="Clubs" noun={["club", "clubs"]} hint="Name of a club" sort="name" first={{ name: "Club", width: 280, sort: "name", cell: (c) => c.name }} columns={columns} views={views} fields={fields} to={(c) => `/settings/clubs?open=${c.id}`} panel={(c, close) => <One key={c.id} of={c} onClose={close} />}
    actions={<LinkButton kind="main" to="/settings/clubs/new">Add a club</LinkButton>} empty={{ title: "No clubs yet" }} />
);

const Facts = ({ rows }: { rows: [string, ReactNode][] }) => <dl className="sheet-facts">{rows.map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>;

/** What Harbor knows of one club, and the way to what happens there. */
function One({ of: c, onClose }: { of: Club; onClose: () => void }) {
  const may = useCan(c.id)("settings.manage"), [editing, setEditing] = useState(false), members = useMay("people.read"), hours = useMay("content.read"), calendar = useMay("schedule.read"), bills = useMay("billing.read");
  const q = useQuery({ queryKey: ["clubs", "one", c.id], enabled: may, queryFn: () => ask(api.GET("/v1/clubs/{id}", { params: { path: { id: c.id } } })) });
  const its = q.data ?? c, links = [members && ["Members", `/members?club=${c.id}`], calendar && ["Calendar", `/schedule?club=${c.id}`], hours && ["Club hours", `/settings/club-hours?open=${c.id}`], bills && ["Billing setup", `/billing-setup?club=${c.id}`]].filter((l): l is string[] => Boolean(l));
  return (
    <Panel title={its.name} about={states[c.state] ?? c.state} follows onClose={onClose} foot={may && <Button kind="main" disabled={!q.data} onClick={() => setEditing(true)}>Edit name and address</Button>}>
      {may && <Facts rows={[["Address", q.data ? q.data.address ? <span className="their-words">{q.data.address}</span> : <span className="quiet">None yet</span> : q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Bone width="22ch" />]]} />}
      <h3>Fixed</h3>
      <Facts rows={[["Country", named.of(c.country)], ["Time zone", c.time_zone.replaceAll("_", " ")], ["Currency", c.currency]]} />
      <p className="hint">These stay as they were when the club was added, because its bills and its days are counted by them.</p>
      {links.length > 0 && <><h3>Go to</h3><nav className="actions" aria-label="Go to">{links.map(([name, to]) => <LinkButton key={name} small to={to!}>{name}</LinkButton>)}</nav></>}
      {editing && q.data && <Edit club={q.data} onClose={() => setEditing(false)} />}
    </Panel>
  );
}

function Edit({ club, onClose }: { club: Schemas["ClubCard"]; onClose: () => void }) {
  const client = useQueryClient(), [name, setName] = useState(club.name), [address, setAddress] = useState(club.address ?? "");
  const save = useKept(
    (_: void, key) => sure(() => api.PATCH("/v1/clubs/{id}", { params: { path: { id: club.id }, header: { "If-Match": `"${club.version}"` } }, headers: key, body: { name, address } })),
    () => {
      toast("Saved.");
      for (const k of ["clubs", "list", "overview", "audit", "billing"]) client.invalidateQueries({ queryKey: [k] });
      onClose();
    },
  );
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  return (
    <Dialog title={`Edit ${club.name}`} onClose={onClose}>
      <form noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
        <Field label="Name" value={name} error={wrong("name")} onChange={(e) => setName(e.target.value)} />
        <Area label="Address" hint="It stands on the invoices of this club." rows={4} value={address} error={wrong("address")} onChange={(e) => setAddress(e.target.value)} />
        {save.error && !["name", "address"].some(wrong) && <Failed error={save.error} />}
        <div className="actions end"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></div>
      </form>
    </Dialog>
  );
}

export function NewClub() {
  const go = useNavigate();
  const client = useQueryClient();
  const [lists] = useState(() => ({ countries: countries(), currencies: currencies(), zones: Intl.supportedValuesOf("timeZone") }));
  const [form, setForm] = useState(() => { const country = likelyCountry(); return { name: "", country, currency: currencyOf(country), time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone }; });
  const add = useKept(
    (_: void, key) => sure(() => api.POST("/v1/clubs", { headers: key, body: form })),
    () => {
      toast(`${form.name.trim()} is added.`);
      for (const k of ["clubs", "list", "overview", "audit"]) client.invalidateQueries({ queryKey: [k] });
      go("/settings/clubs");
    },
  );
  const wrong = (field: string) => (add.error instanceof Failure && add.error.field === field ? add.error.message : undefined);
  const set = (more: Partial<typeof form>) => setForm({ ...form, ...more });
  // A browser may say its zone by a name the list has not.
  const zones = lists.zones.includes(form.time_zone) ? lists.zones : [form.time_zone, ...lists.zones];
  return (
    <Page title="Add a club">
      <form className="narrow" noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!add.isPending) add.mutate(); }}>
        <Field label="Name" autoFocus value={form.name} error={wrong("name")} onChange={(e) => set({ name: e.target.value })} />
        <Choose label="Country" value={form.country} error={wrong("country")} onChange={(e) => set({ country: e.target.value, currency: currencyOf(e.target.value) || form.currency })}><option value="">Choose</option>{lists.countries.map((c) => <option key={c.code} value={c.code}>{c.name}</option>)}</Choose>
        <Choose label="Currency" value={form.currency} error={wrong("currency")} onChange={(e) => set({ currency: e.target.value })}><option value="">Choose</option>{lists.currencies.map((c) => <option key={c.code} value={c.code}>{c.name}</option>)}</Choose>
        <Choose label="Time zone" hint="Days begin and end by it." value={form.time_zone} error={wrong("time_zone")} onChange={(e) => set({ time_zone: e.target.value })}>{zones.map((z) => <option key={z} value={z}>{z.replaceAll("_", " ")}</option>)}</Choose>
        {add.error && !["name", "country", "currency", "time_zone"].some(wrong) && <Failed error={add.error} />}
        <div className="actions end"><LinkButton to="/settings/clubs">Cancel</LinkButton><Button type="submit" kind="main" busy={add.isPending}>Add club</Button></div>
      </form>
    </Page>
  );
}
