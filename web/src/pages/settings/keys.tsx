import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useNavigate } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { useClub } from "../../club";
import { useKept } from "../../kept";
import { moment } from "../../format";
import { useMay, useSession } from "../../session";
import { Button, Choose, Dialog, Empty, Failed, Field, LinkButton, List, Loading, Page, Section, TextButton, toast } from "../../ui";
import { ClubPicker, Copy, RightsTable, useClubs, useKeyRights, when } from "./parts";
import { clubNames, rightOfKey, toStart } from "./rights";

type Key = Schemas["ApiKey"];
/** Only a person decides who comes in, so a key is not offered these either. */
const never = ["staff.manage", "settings.manage"];
const gone = (k: Key) => Boolean(k.revoked_at) || Boolean(k.expires_at && new Date(k.expires_at) < new Date());

/** On a phone: what the key can do, the sensitive things first, and where and how long. */
function Short({ of: k, rights, at, off }: { of: Key; rights: { name: string; sensitive: boolean }[]; at: string; off?: boolean }) {
  const [all, setAll] = useState(false);
  const words = [...rights].sort((a, b) => Number(b.sensitive) - Number(a.sensitive)).map((r) => rightOfKey(r.name)), more = all ? 0 : words.length - 2;
  return (
    <>
      {(more > 1 ? words.slice(0, 2) : words).map((w) => <span key={w} className="own-line">{w}</span>)}
      {more > 1 && <span className="own-line"><TextButton aria-label={`and ${more} more permissions of ${k.name}`} onClick={() => setAll(true)}>and {more} more</TextButton></span>}
      <span className="own-line">{at}{!off && `. ${k.expires_at ? `Expires ${when(k.expires_at).replace(/^Today/, "today")}` : "No end date"}`}</span>
    </>
  );
}

export function Keys() {
  const client = useQueryClient();
  const keys = useQuery({ queryKey: ["keys"], queryFn: () => ask(api.GET("/v1/keys")), refetchOnMount: "always" });
  const [clubs, rights] = [useClubs(), useKeyRights()];
  const [ending, setEnding] = useState<Key>(), sees = useMay("audit.read");
  const revoke = useKept(
    (k: Key, key) => sure(() => api.DELETE("/v1/keys/{id}", { params: { path: { id: k.id } }, headers: key })),
    (_, k) => { setEnding(undefined); toast(`${k.name} is turned off.`); for (const key of ["keys", "audit"]) client.invalidateQueries({ queryKey: [key] }); },
  );
  const working = keys.data?.filter((k) => !gone(k)) ?? [];
  const old = keys.data?.filter(gone) ?? [];
  const list = (label: string, rows: Key[], off?: boolean) => (
    <List
      label={label} rows={rows} id={(k) => k.id} name={(k) => k.name} sub={(k) => <><span className="code">{k.key_prefix}…</span> made by {String((k.made_by as { name?: string } | null)?.name ?? "the command line")}</>}
      short={(k) => <Short of={k} rights={(rights.data ?? []).filter((r) => k.permissions.includes(r.name))} at={clubNames(k.clubs, clubs.data ?? [])} off={off} />}
      columns={[
        { name: "Permissions", cell: (k) => (rights.data ?? []).filter((r) => k.permissions.includes(r.name)).map((r) => <span key={r.name} className="own-line">{rightOfKey(r.name)}{r.sensitive && <small>Sensitive</small>}</span>) },
        { name: "Clubs", cell: (k) => clubNames(k.clubs, clubs.data ?? []) },
        { name: "Last used", cell: (k) => <span title={k.last_used_at ? moment(k.last_used_at) : undefined}>{when(k.last_used_at)}</span> },
        ...(rows.some((k) => k.permissions.includes("export.read")) ? [{ name: "Copy of everything", cell: (k: Key) => k.permissions.includes("export.read") && <span title={k.last_copy_at ? moment(k.last_copy_at) : undefined}>{k.last_copy_at ? `Taken ${when(k.last_copy_at)}` : "Never taken"}</span> }] : []),
        ...(sees ? [{ name: "Activity", quiet: true, cell: (k: Key) => <Link className="link" aria-label={`Activity of ${k.name}`} to={`/activity?by=${k.id}`}>See activity</Link> }] : []),
        { name: off ? "Ended" : "Expires", phone: off, cell: (k) => (k.revoked_at ? `Turned off ${when(k.revoked_at)}` : when(k.expires_at, "No end date")) },
        ...(off ? [] : [{ name: "Turn off", quiet: true, right: true, phone: true, cell: (k: Key) => <TextButton aria-label={`Turn off ${k.name}`} onClick={() => { revoke.reset(); setEnding(k); }}>Turn off</TextButton> }]),
      ]}
    />
  );
  return (
    <Page title="API keys" about="Each key lets one program work with Harbor, and do only what you choose." actions={<LinkButton kind="main" to="/settings/keys/new">Add a key</LinkButton>}>
      {keys.error || rights.error ? <Failed error={keys.error ?? rights.error} again={() => { keys.refetch(); rights.refetch(); }} /> : !keys.data || !rights.data ? <Loading rows={5} /> : (
        <>
          <div className="section tidy">{working.length ? list("Keys that work", working) : <Empty title="No keys yet" />}</div>
          {old.length > 0 && <Section title="No longer working">{list("Keys that no longer work", old, true)}</Section>}
        </>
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
  const [session, clubs, here, rights] = [useSession(), useClubs(), useClub(), useKeyRights()];
  const [form, setForm] = useState<{ name: string; days: string; permissions?: string[]; clubs?: string[] | null }>({ name: "", days: "365" });
  const [made, setMade] = useState<string>();
  const every = (rights.data ?? []).map((r) => r.name).filter((p) => !never.includes(p));
  const permissions = form.permissions ?? toStart.filter((p) => every.includes(p));
  // One club to start with. All of them is a choice somebody makes.
  const at = form.clubs === undefined ? (clubs.data ?? []).filter((c, _, all) => c.id === (here.club ?? all[0])?.id).map((c) => c.id) : form.clubs;
  const ends = Boolean(rights.data?.some((r) => r.needs_last_day && permissions.includes(r.name)));
  const days = form.days || (ends ? "365" : "");
  const make = useKept(
    (_: void, key) => {
      const expires_at = days ? new Date(Date.now() + Number(days) * 86_400_000).toISOString() : null;
      return sure(() => api.POST("/v1/keys", { headers: key, body: { name: form.name, permissions, clubs: at, expires_at } }));
    },
    (r) => { setMade(r.key ?? ""); client.invalidateQueries({ queryKey: ["keys"] }); },
  );
  const wrong = (field: string) => (make.error instanceof Failure && make.error.field === field ? make.error.message : undefined);
  if (made !== undefined) return (
    <Page title={form.name} about="Copy the key now. Harbor does not keep it and cannot show it again.">
      <div className="narrow stack">
        {made ? <Copy label="Secret key" text={made} hint="Send it with each request in the header X-Api-Key. Keep it on a server, never in a web page or an app." /> : <p>This key was already shown. Turn it off and add another one.</p>}
        <div className="actions end"><Button kind="main" onClick={() => go("/settings/keys")}>I have saved the key</Button></div>
      </div>
    </Page>
  );
  if (rights.error) return <Page title="Add a key"><Failed error={rights.error} again={() => rights.refetch()} /></Page>;
  if (!session.data || !clubs.data || !rights.data) return <Page title="Add a key"><Loading /></Page>;
  return (
    <Page title="Add a key">
      <form className="one-role" noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!make.isPending) make.mutate(); }}>
        <div className="two">
          <Field label="Name" hint="The program that uses this key" value={form.name} error={wrong("name")} onChange={(e) => setForm({ ...form, name: e.target.value })} />
          <Choose label="Expires" value={days} hint={ends ? "A key that can change something or see something sensitive expires within a year." : undefined} error={wrong("expires_at")} onChange={(e) => setForm({ ...form, days: e.target.value })}><option value="30">In 30 days</option><option value="90">In 90 days</option><option value="365">In 1 year</option>{!ends && <option value="">No end date</option>}</Choose>
        </div>
        <ClubPicker clubs={clubs.data} at={at} error={wrong("clubs")} onChange={(chosen) => setForm({ ...form, clubs: chosen })} />
        <RightsTable forKey={rights.data} every={every} chosen={permissions} session={session.data} error={wrong("permissions")} onChange={(chosen) => setForm({ ...form, permissions: chosen })} />
        {make.error && !wrong("name") && !wrong("clubs") && !wrong("permissions") && !wrong("expires_at") && <Failed error={make.error} />}
        <div className="actions end"><LinkButton to="/settings/keys">Cancel</LinkButton><Button type="submit" kind="main" busy={make.isPending}>Add key</Button></div>
      </form>
    </Page>
  );
}
