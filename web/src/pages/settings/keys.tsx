import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, Failure, once, type Schemas, sure } from "../../api";
import { moment } from "../../format";
import { useMay, useSession } from "../../session";
import { Button, Choose, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Page, Section, SidePanel, TextButton, toast } from "../../ui";
import { History } from "../history";
import { ClubPicker, Copy, RightsPicker, useClubs, when } from "./parts";
import { clubNames, rightOfKey, sensitive } from "./rights";

type Key = Schemas["ApiKey"];
/** Only a person decides who comes in, so a key is not offered these. */
const never = ["staff.manage", "settings.manage"];
const gone = (k: Key) => Boolean(k.revoked_at) || Boolean(k.expires_at && new Date(k.expires_at) < new Date());

export function Keys() {
  const client = useQueryClient();
  const keys = useQuery({ queryKey: ["keys"], queryFn: () => ask(api.GET("/v1/keys")), refetchOnMount: "always" });
  const clubs = useClubs();
  const [ending, setEnding] = useState<Key>(), [looking, setLooking] = useState<Key>();
  const reads = useMay("audit.read");
  const revoke = useMutation({
    mutationFn: (k: Key) => { const key = once(); return sure(() => api.DELETE("/v1/keys/{id}", { params: { path: { id: k.id } }, headers: key })); },
    onSuccess: (_, k) => { setEnding(undefined); toast(`${k.name} is turned off.`); for (const key of ["keys", "audit"]) client.invalidateQueries({ queryKey: [key] }); },
  });
  const working = keys.data?.filter((k) => !gone(k)) ?? [];
  const old = keys.data?.filter(gone) ?? [];
  const list = (label: string, rows: Key[], off?: boolean) => (
    <List
      label={label} rows={rows} id={(k) => k.id} open={reads ? setLooking : undefined} current={looking?.id} name={(k) => k.name} sub={(k) => <><span className="code">{k.key_prefix}…</span> made by {String((k.made_by as { name?: string } | null)?.name ?? "the command line")}</>}
      columns={[
        { name: "Can do", cell: (k) => k.permissions.map((p) => <span key={p} className="own-line">{rightOfKey(p)}{sensitive.includes(p) && <small>Sensitive</small>}</span>) },
        { name: "Clubs", cell: (k) => clubNames(k.clubs, clubs.data ?? []) },
        { name: "Last used", cell: (k) => <span title={k.last_used_at ? moment(k.last_used_at) : undefined}>{when(k.last_used_at)}</span> },
        { name: "Ends", phone: off, cell: (k) => (k.revoked_at ? `Turned off ${when(k.revoked_at)}` : when(k.expires_at)) },
        ...(off ? [] : [{ name: "Turn off", quiet: true, right: true, phone: true, cell: (k: Key) => <TextButton aria-label={`Turn off ${k.name}`} onClick={() => { revoke.reset(); setEnding(k); }}>Turn off</TextButton> }]),
      ]}
    />
  );
  return (
    <Page title="API keys" about="Each key lets one program work with Harbor, and do only what you choose." actions={<LinkButton kind="main" to="/settings/keys/new">Add a key</LinkButton>}>
      {keys.error ? <Failed error={keys.error} again={() => keys.refetch()} /> : !keys.data ? <Loading rows={5} /> : (
        <>
          <div className="section tidy">{working.length ? list("Keys that work", working) : <Empty title="No keys yet" />}</div>
          {old.length > 0 && <Section title="No longer working">{list("Keys that no longer work", old, true)}</Section>}
        </>
      )}
      {looking && (
        <SidePanel title={looking.name} about={clubNames(looking.clubs, clubs.data ?? [])} onClose={() => setLooking(undefined)}>
          <Section title="The key itself"><History find={{ subject_type: "api_key", subject_id: looking.id }} here={looking.id} /></Section>
          <Section title="What it did"><History find={{ by: looking.id }} empty="Nothing yet." /></Section>
        </SidePanel>
      )}
      {ending && (
        <Dialog title={`Turn off ${ending.name}?`} onClose={() => setEnding(undefined)}>
          <div className="stack">
            <p>{ending.last_used_at ? `Last used: ${when(ending.last_used_at)}. ` : ""}Whatever uses this key stops working at once. This cannot be undone.</p>
            {revoke.error && <Failed error={revoke.error} />}
            <footer><Button onClick={() => setEnding(undefined)}>Cancel</Button><Button kind="main" busy={revoke.isPending} onClick={() => revoke.mutate(ending)}>Turn off key</Button></footer>
          </div>
        </Dialog>
      )}
    </Page>
  );
}

export function NewKey() {
  const go = useNavigate();
  const client = useQueryClient();
  const [session, clubs] = [useSession(), useClubs()];
  const [form, setForm] = useState({ name: "", permissions: [] as string[], clubs: null as string[] | null, days: "365" });
  const [made, setMade] = useState<string>();
  const [key] = useState(once);
  const make = useMutation({
    mutationFn: () => {
      const { days, ...rest } = form;
      const expires_at = days ? new Date(Date.now() + Number(days) * 86_400_000).toISOString() : null;
      return sure(() => api.POST("/v1/keys", { headers: key, body: { ...rest, expires_at } }));
    },
    onSuccess: (r) => { setMade(r.key ?? ""); client.invalidateQueries({ queryKey: ["keys"] }); },
    onError: () => Object.assign(key, once()),
  });
  const wrong = (field: string) => (make.error instanceof Failure && make.error.field === field ? make.error.message : undefined);
  if (made !== undefined) return (
    <Page title={form.name} about="Copy the key now. Harbor does not keep it and cannot show it again.">
      <div className="narrow stack">
        {made ? <Copy label="Secret key" text={made} hint="Send it with each request in the header X-Api-Key. Keep it on a server, never in a web page or an app." /> : <p>This key was already shown. Turn it off and add another one.</p>}
        <div className="actions end"><Button kind="main" onClick={() => go("/settings/keys")}>I have saved the key</Button></div>
      </div>
    </Page>
  );
  if (!session.data || !clubs.data) return <Page title="Add a key"><Loading /></Page>;
  const every = Object.keys(session.data.permissions).filter((p) => !never.includes(p));
  return (
    <Page title="Add a key">
      <form className="narrow" noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!make.isPending) make.mutate(); }}>
        <Field label="What it is for" hint="Such as the name of the program." value={form.name} error={wrong("name")} onChange={(e) => setForm({ ...form, name: e.target.value })} />
        <Choose label="Works for" value={form.days} error={wrong("expires_at")} onChange={(e) => setForm({ ...form, days: e.target.value })}><option value="30">30 days</option><option value="90">90 days</option><option value="365">1 year</option><option value="">Until you turn it off</option></Choose>
        <ClubPicker clubs={clubs.data} at={form.clubs} error={wrong("clubs")} onChange={(at) => setForm({ ...form, clubs: at })} />
        <Section title="Can do">
          {(every.includes("billing.write") || every.includes("memberships.write") || every.includes("people.write")) && <p>Whatever you choose, a person who just signed in has to approve, start or go on with a billing run, approve a write-off, change the payment provider or who pays or shares a bill, write down what a company agreed to pay, and give back more than the limit of the club.</p>}
          <RightsPicker forKey every={every} chosen={form.permissions} session={session.data} onChange={(permissions) => setForm({ ...form, permissions })} />
        </Section>
        {make.error && !wrong("name") && !wrong("clubs") && !wrong("expires_at") && <Failed error={make.error} />}
        <div className="actions end"><LinkButton to="/settings/keys">Cancel</LinkButton><Button type="submit" kind="main" busy={make.isPending}>Add key</Button></div>
      </form>
    </Page>
  );
}
