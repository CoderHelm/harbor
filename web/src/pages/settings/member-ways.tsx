import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { many } from "../../format";
import { useKept } from "../../kept";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Page, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { EmailsWait } from "../emails-to-confirm";
import { Addresses } from "./email";
import { Copy, when } from "./parts";

const here = "/settings/member-sign-in";
const guide = "https://github.com/CoderHelm/harbor/blob/main/docs/install.md#an-address-for-members";
const useSettings = () => useQuery({ queryKey: ["member-sign-in"], queryFn: () => ask(api.GET("/v1/member-sign-in")), refetchOnMount: "always" });
const useProviders = () => useQuery({
  queryKey: ["member-providers"], queryFn: () => ask(api.GET("/v1/member-sign-in/providers")), refetchOnMount: "always",
  refetchInterval: (q) => (q.state.data?.some((p) => p.state === "checking") ? 1_500 : false),
});
const states: Record<string, string> = { on: "On", checking: "Checking", problem: "Needs a fix" };

export function MemberWays() {
  const [settings, providers] = [useSettings(), useProviders()];
  const error = settings.error ?? providers.error;
  return (
    <Page title="Members' sign-in" about="How members sign in on your website and in your apps.">
      {error ? <Failed error={error} again={() => { settings.refetch(); providers.refetch(); }} /> : !settings.data || !providers.data ? <Loading rows={5} /> : (
        <>
          <EmailsWait />
          <Address now={settings.data} />
          <Settings key={settings.data.version} now={settings.data} />
          <Section title="Accounts members have somewhere else" aside={ready(settings.data) && <Link className="link" to={`${here}/new`}>Add one</Link>}>
            {providers.data.length > 0 ? (
              <List label="Accounts members have somewhere else" rows={providers.data} id={(p) => p.id} name={(p) => p.name} sub={(p) => p.issuer} to={(p) => `${here}/${p.id}`}
                columns={[{ name: "State", phone: true, cell: (p) => (p.state === "problem" ? <Problem>{states.problem}</Problem> : states[p.state]) }, { name: "Members", right: true, cell: (p) => p.people }]} />
            ) : <p className="quiet">{ready(settings.data) ? "Let members sign in with an account they have already, such as the one for their email." : "Confirm the address for members first. The other company sends them back to it."}</p>}
          </Section>
        </>
      )}
    </Page>
  );
}

type Now = Schemas["MemberSignInSettings"];
/** Whether somebody confirmed the address members open Harbor at now. */
const ready = (now: Now) => Boolean(now.here) && now.address === now.here;

function useSave(now: Now, done?: () => void) {
  const client = useQueryClient();
  return useKept(
    (body: Schemas["MemberSignInFields"], key) => sure(() => api.PUT("/v1/member-sign-in", { params: { header: { "If-Match": `"${now.version}"` } }, headers: key, body })),
    async () => { done?.(); await client.invalidateQueries({ queryKey: ["member-sign-in"] }); client.invalidateQueries({ queryKey: ["audit"] }); toast("Changes saved."); },
  );
}

function Address({ now }: { now: Now }) {
  const [asking, setAsking] = useState(false);
  const save = useSave(now, () => setAsking(false));
  const ends = now.passkeys_that_end;
  const confirm = () => save.mutate({ address: now.here });
  return (
    <div className="narrow">
      <Section title="Address for members">
        {!now.here ? <p>Members need an address of their own before they can sign in. <a className="link" href={guide} target="_blank" rel="noreferrer">Add it to this Harbor</a>, then come back here.</p> : (
          <>
            <Facts rows={[["Members open", now.here]]} />
            {ready(now) ? <p className="quiet">Passkeys work at this address only.</p> : (
              <>
                {now.address && <p role="alert"><Problem>{now.on ? "Nobody can sign in until you confirm the new address. " : ""}{`Before, it was ${now.address}.`}</Problem></p>}
                {ends > 0 && <p>{many(ends, "passkey")} {ends === 1 ? "ends" : "end"} when you confirm it, because a passkey works only at the address it was made for.</p>}
                {save.error && !asking && <Failed error={save.error} />}
                <p><Button kind="main" busy={save.isPending} onClick={() => { save.reset(); if (ends > 0) setAsking(true); else confirm(); }}>Confirm this address</Button></p>
              </>
            )}
          </>
        )}
      </Section>
      {asking && (
        <Dialog title="Confirm the new address?" onClose={() => setAsking(false)}>
          <div className="stack">
            <p>{many(ends, "passkey")} {ends === 1 ? "ends" : "end"}. Those members sign in another way once, and can make a new one.</p>
            {save.error && <Failed error={save.error} />}
            <footer><Button onClick={() => setAsking(false)}>Cancel</Button><Button kind="main" busy={save.isPending} onClick={confirm}>Confirm</Button></footer>
          </div>
        </Dialog>
      )}
    </div>
  );
}

function Settings({ now }: { now: Now }) {
  const [form, setForm] = useState({ on: now.on, passkeys: now.passkeys, password: now.password, old_password: now.old_password });
  const save = useSave(now);
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const changed = form.on !== now.on || form.passkeys !== now.passkeys || form.password !== now.password || form.old_password !== now.old_password;
  return (
    <form className="narrow" noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!save.isPending) save.mutate(form.on === now.on ? { ...form, on: undefined } : form); }}>
      <Section title="Members' sign-in">
        <Tick label={<span>Members can sign in<small>While this is off, nobody can sign in on your website or in your apps, and whoever is signed in there gets no answer.</small></span>} checked={form.on} disabled={!ready(now) && !now.on} onChange={(e) => setForm({ ...form, on: e.target.checked })} />
        {!now.sends_codes && <p><Problem>Harbor cannot send email here, so no member is offered a code. Nobody can sign in for the first time without one, unless they come from a sign-in of your own.</Problem></p>}
      </Section>
      <Section title="Ways to sign in">
        <div className="stack">
          <Tick label={<span>Passkeys<small>A fingerprint, a face or the lock of their phone. Offered after a member signed in another way.</small></span>} checked={form.passkeys} onChange={(e) => setForm({ ...form, passkeys: e.target.checked })} />
          <Choose label="Passwords" value={form.password} error={wrong("password")} hint={form.password === "alone" ? "15 characters or more." : form.password === "with_code" ? "8 characters or more, and then a code by email." : now.sends_codes ? "Members use a passkey or a code by email." : "Members use a passkey."} onChange={(e) => setForm({ ...form, password: e.target.value })}>
            <option value="off">Not used</option><option value="alone">Enough by themselves</option><option value="with_code" disabled={!now.sends_codes}>Followed by a code by email</option>
          </Choose>
          <Tick label={<span>The password from the system before<small>Works once for each member, while that system is connected. They can look, and confirm their email before they pay.</small></span>} checked={form.old_password} onChange={(e) => setForm({ ...form, old_password: e.target.checked })} />
        </div>
      </Section>
      {save.error && !wrong("password") && <Failed error={save.error} />}
      {changed && <div className="actions end"><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></div>}
    </form>
  );
}

export function MemberWay() {
  const { id } = useParams();
  const [settings, providers] = [useSettings(), useProviders()];
  const error = settings.error ?? providers.error;
  if (error) return <Page title="Members' sign-in"><Failed error={error} again={() => { settings.refetch(); providers.refetch(); }} /></Page>;
  if (!settings.data || !providers.data) return <Page title="Members' sign-in"><Loading /></Page>;
  if (id === "new") return ready(settings.data) ? <NewWay back={`${settings.data.address}/v1/oauth/back`} /> : <Page title="Members' sign-in"><Empty title="Confirm the address for members first" action={<LinkButton to={here}>Go to Members' sign-in</LinkButton>} /></Page>;
  const p = providers.data.find((p) => p.id === id);
  return p ? <OneWay p={p} /> : <Page title="Members' sign-in"><Empty title="This one is gone" action={<LinkButton to={here}>See the others</LinkButton>} /></Page>;
}

function NewWay({ back }: { back: string }) {
  const go = useNavigate();
  const client = useQueryClient();
  const [form, setForm] = useState({ name: "", issuer: "", client_id: "", client_secret: "" });
  const set = (field: keyof typeof form) => (e: { target: { value: string } }) => setForm({ ...form, [field]: e.target.value });
  const save = useKept(
    (_: void, key) => sure(() => api.POST("/v1/member-sign-in/providers", { headers: key, body: form })),
    (p) => { client.invalidateQueries({ queryKey: ["audit"] }); client.invalidateQueries({ queryKey: ["member-providers"] }).then(() => go(`${here}/${p.id}`, { replace: true })); },
  );
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const placed = Object.keys(form).some(wrong);
  return (
    <Page title="Add an account members have" about="Any company that speaks OpenID Connect.">
      <div className="narrow">
        <Section title="1. Make an app for Harbor there">
          <p>Choose a web application with a client secret, and give it this address to come back to. Harbor asks who somebody is, and not for their name or email.</p>
          <div><Copy label="Return address" text={back} /></div>
        </Section>
        <Section title="2. Connect it">
          <form noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
            <Field label="Name on the button" value={form.name} error={wrong("name")} maxLength={50} onChange={set("name")} />
            <Field label="Issuer" hint="The address that has /.well-known/openid-configuration under it." value={form.issuer} error={wrong("issuer")} spellCheck={false} onChange={set("issuer")} />
            <Field label="Client ID" value={form.client_id} error={wrong("client_id")} spellCheck={false} autoComplete="off" onChange={set("client_id")} />
            <Field label="Client secret" hint="Kept encrypted, and never shown again." type="password" autoComplete="new-password" value={form.client_secret} error={wrong("client_secret")} onChange={set("client_secret")} />
            {save.error && !placed && <Failed error={save.error} />}
            <div className="actions end"><LinkButton to={here}>Cancel</LinkButton><Button type="submit" kind="main" busy={save.isPending}>Save and check</Button></div>
          </form>
        </Section>
      </div>
    </Page>
  );
}

function OneWay({ p }: { p: Schemas["MemberProvider"] }) {
  const go = useNavigate();
  const client = useQueryClient();
  const [removing, setRemoving] = useState(false);
  const remove = useKept(
    (_: void, key) => sure(() => api.DELETE("/v1/member-sign-in/providers/{id}", { params: { path: { id: p.id } }, headers: key })),
    () => { for (const key of ["member-providers", "audit"]) client.invalidateQueries({ queryKey: [key] }); toast(`${p.name} is removed.`); go(here, { replace: true }); },
  );
  return (
    <Page title={p.name} about={p.state === "on" ? `On. Used by ${many(p.people, "member")}.` : `${states[p.state]}.`}>
      <div className="narrow">
        {p.state === "checking" && <p role="status">Checking this with {p.name}.</p>}
        {p.problem && <p role="alert"><Problem>{p.problem}</Problem></p>}
        <Section title="Connection">
          <Facts rows={[["Issuer", p.issuer], ["Client ID", p.client_id], ["Client secret", "Kept encrypted, and never shown"]]} />
          {p.return_address && <div><Copy label="Return address" text={p.return_address} /></div>}
          <p className="quiet">To change something, remove it and add it again.</p>
        </Section>
        <Section title="Remove it">
          <p>Members who use it sign in with a code by email from then on. Nobody is signed out.</p>
          <p><Button onClick={() => { remove.reset(); setRemoving(true); }}>Remove {p.name}</Button></p>
        </Section>
      </div>
      {removing && (
        <Dialog title={`Remove ${p.name}?`} onClose={() => setRemoving(false)}>
          <div className="stack">
            <p>{p.people > 0 && `${many(p.people, "member")} can no longer sign in this way. `}Its secret is deleted. This cannot be undone.</p>
            {remove.error && <Failed error={remove.error} />}
            <footer><Button onClick={() => setRemoving(false)}>Cancel</Button><Button kind="main" busy={remove.isPending} onClick={() => remove.mutate()}>Remove {p.name}</Button></footer>
          </div>
        </Dialog>
      )}
    </Page>
  );
}

type Change = Schemas["EmailChange"];
/** Emails that changed in a way somebody should look at, since that is how an account is taken over at a desk. */
export function ChangedEmails() {
  const client = useQueryClient();
  const changes = useQuery({ queryKey: ["email-changes"], queryFn: () => ask(api.GET("/v1/email-changes")), refetchOnMount: "always" });
  const [open, setOpen] = useState<Change>();
  const [how, setHow] = useState(""), [theirs, setTheirs] = useState(false);
  const settle = useKept(
    (c: Change, key) => sure(() => api.POST("/v1/email-changes/{id}/settle", { params: { path: { id: c.id } }, headers: key, body: { how, theirs } })),
    (_, c) => { setOpen(undefined); toast(`Settled for ${c.name}.`); for (const key of ["email-changes", "audit"]) client.invalidateQueries({ queryKey: [key] }); },
  );
  const wrong = settle.error instanceof Failure && settle.error.field === "how" ? settle.error.message : undefined;
  return (
    <Page title="Changed emails" about="Somebody said a new email was not theirs, it changed more than once within a week, or we could not tell the email before.">
      {changes.error ? <Failed error={changes.error} again={() => changes.refetch()} /> : !changes.data ? <Loading rows={4} /> : changes.data.length === 0 ? <Empty title="Nothing to look at" /> : (
        <List label="Changed emails" rows={changes.data} id={(c) => c.id} name={(c) => c.name} sub={(c) => <>{c.objected_at ? <Problem>The old email said it was not them. They cannot sign in.</Problem> : c.not_sent ? <Problem>Nobody was told at the old email. Call them.</Problem> : `Changed ${c.changes} times in a week.`}<br /><Addresses text={`${c.before.join(", ")}, now ${c.email}`} /></>} to={(c) => `/members/${c.person_id}`}
          columns={[
            { name: "Changed", cell: (c) => when(c.made_at) },
            { name: "Settle", quiet: true, right: true, phone: true, cell: (c) => <TextButton aria-label={`Settle ${c.name}`} onClick={() => { settle.reset(); setHow(""); setTheirs(false); setOpen(c); }}>Settle</TextButton> },
          ]} />
      )}
      {open && (
        <Dialog title={`Is ${open.email} right?`} onClose={() => setOpen(undefined)}>
          <form noValidate onSubmit={(e) => { e.preventDefault(); if (!settle.isPending) settle.mutate(open); }}>
            {open.objected_at && open.still_there
              ? <>
                <p><Problem>Whoever has the old email said this one is not theirs, and it is still on their record.</Problem></p>
                <p>Whoever reads {open.email} can sign in as {open.name} once this is settled. Put the right one on <Link className="link" to={`/members/${open.person_id}`}>their page</Link> first, then settle it here.</p>
                <Tick label="I checked with them in person. The new email is theirs." checked={theirs} onChange={(e) => setTheirs(e.target.checked)} />
              </>
              : <p>Check it with {open.name} in person. If it is wrong, put the right one on their page first, and settle it then. This settles every change of their email up to now, and they can sign in again.</p>}
            <Field label="How you know" hint="Such as: came to the desk with a passport." maxLength={200} value={how} error={wrong} onChange={(e) => setHow(e.target.value)} />
            {settle.error && !wrong && <Failed error={settle.error} />}
            <footer><Button onClick={() => setOpen(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={settle.isPending}>It is right</Button></footer>
          </form>
        </Dialog>
      )}
    </Page>
  );
}
