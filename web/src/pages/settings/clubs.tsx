import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, Failure, once, spent, sure } from "../../api";
import { countries, currencies, currencyOf, likelyCountry } from "../../countries";
import { Button, Choose, Empty, Failed, Field, LinkButton, List, Loading, Page, toast } from "../../ui";

export function Clubs() {
  const clubs = useQuery({ queryKey: ["clubs"], queryFn: () => ask(api.GET("/v1/clubs")) });
  return (
    <Page title="Clubs" actions={<LinkButton kind="main" to="/settings/clubs/new">Add a club</LinkButton>}>
      {clubs.error ? <Failed error={clubs.error} again={() => clubs.refetch()} /> : !clubs.data ? <Loading rows={3} /> : !clubs.data.length ? <Empty title="No clubs yet" /> : (
        <List label="Clubs" rows={clubs.data} id={(c) => c.id} first="Club" name={(c) => c.name} columns={[{ name: "Time zone", cell: (c) => c.time_zone.split("/").at(-1)!.replaceAll("_", " ") }, { name: "Currency", right: true, phone: true, cell: (c) => c.currency }]} />
      )}
    </Page>
  );
}

export function NewClub() {
  const go = useNavigate();
  const client = useQueryClient();
  const [lists] = useState(() => ({ countries: countries(), currencies: currencies(), zones: Intl.supportedValuesOf("timeZone") }));
  const [form, setForm] = useState(() => { const country = likelyCountry(); return { name: "", country, currency: currencyOf(country), time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone }; });
  const [key] = useState(once);
  const add = useMutation({
    mutationFn: () => sure(() => api.POST("/v1/clubs", { headers: key, body: form })),
    onSuccess: () => {
      toast(`${form.name.trim()} is added.`);
      for (const k of ["clubs", "overview", "audit"]) client.invalidateQueries({ queryKey: [k] });
      go("/settings/clubs");
    },
    onError: (e) => { if (spent(e)) Object.assign(key, once()); },
  });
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
