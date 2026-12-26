import { useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { useNavigate } from "react-router";
import api, { Failure, type Schemas, sure } from "../../api";
import { useKept } from "../../kept";
import { countries, currencies, currencyOf, likelyCountry } from "../../countries";
import { count } from "../../format";
import { Button, Choose, type Col, Failed, Field, type FilterField, LinkButton, ListPage, Page, toast, type View } from "../../ui";

type Club = Schemas["ClubRow"];
const states: Record<string, string> = { open: "Open", planned: "Not open yet", closed: "Closed" };
const named = new Intl.DisplayNames(undefined, { type: "region" });
const columns: Col<Club>[] = [
  { key: "state", name: "Status", width: 140, cell: (c) => <span className={c.state === "open" ? "quiet" : "stands"}>{states[c.state] ?? c.state}</span>, phone: "right" },
  { key: "country", name: "Country", width: 180, sort: "country", cell: (c) => named.of(c.country) },
  { key: "time_zone", name: "Time zone", width: 180, cell: (c) => c.time_zone.split("/").at(-1)!.replaceAll("_", " "), phone: "below" },
  { key: "currency", name: "Currency", width: 110, cell: (c) => c.currency, phone: "below" },
  { key: "active", name: "Active memberships", width: 170, right: true, sort: "active", cell: (c) => count(c.active ?? 0) },
];
const views: View[] = [{ id: "all", name: "All" }, { id: "open", name: "Open", where: ["state:any:open"] }, { id: "planned", name: "Not open yet", where: ["state:any:planned"] }, { id: "closed", name: "Closed", where: ["state:any:closed"] }];
const fields: FilterField[] = [
  { key: "state", name: "Status", kind: "choice", options: Object.entries(states).map(([value, name]) => ({ value, name })) }, { key: "active", name: "Active memberships", kind: "number" },
];

export const Clubs = () => (
  <ListPage<Club> list="clubs" title="Clubs" noun={["club", "clubs"]} hint="Name of a club" sort="name" first={{ name: "Club", width: 280, sort: "name", cell: (c) => c.name }} columns={columns} views={views} fields={fields} to={(c) => `/members?club=${c.id}`}
    actions={<LinkButton kind="main" to="/settings/clubs/new">Add a club</LinkButton>} empty={{ title: "No clubs yet" }} />
);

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
