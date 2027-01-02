import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { useGoAfter, useKept } from "../../kept";
import { many } from "../../format";
import { Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Page, Problem, Section, TextButton, Tick, toast } from "../../ui";
import { useSession } from "../../session";
import { openTrip, useArrival } from "./door";
import { ClubPicker, Copy, useClubs, useOptions, useRoles, when } from "./parts";
import { clubNames } from "./rights";
import { WhoCanSignIn } from "./rule";

type Provider = Schemas["Provider"];
type Trial = { problem: string | null; email?: string; name?: string; groups?: string[]; amr?: string[]; says_when?: boolean; can_check_again?: boolean };
const useProviders = () => useQuery({
  queryKey: ["providers"], queryFn: () => ask(api.GET("/v1/sign-in/providers")), refetchOnMount: "always",
  refetchInterval: (q) => (q.state.data?.some((p) => p.state === "checking") ? 1_500 : false),
});

type Kind = { name: string; app: string[]; issuer: { label: string; hint: string; from: (typed: string) => string; back: (issuer: string) => string } | null; secret: string; second: string; groups?: string };
const kinds: Record<string, Kind> = {
  microsoft: {
    name: "Microsoft", secret: "The Value of the secret, not its ID.",
    app: ["In the Entra admin center, open App registrations and choose New registration.", "Choose accounts in this organizational directory only.", "Under Redirect URI, choose Web and paste the return address.", "Under Token configuration, add the optional ID claims email, xms_edov and auth_time. Add amr as well if you require two step.", "Under Certificates & secrets, make a client secret."],
    issuer: { label: "Directory (tenant) ID", hint: "On the overview page of the app.", from: (s) => (s.includes("/") ? s.trim() : `https://login.microsoftonline.com/${s.trim()}/v2.0`), back: (s) => s.replace("https://login.microsoftonline.com/", "").replace("/v2.0", "") },
    second: "Needs the optional claim amr in Entra.", groups: "Add a groups claim in Entra, for the groups assigned to the application. Microsoft sends each group's Object ID.",
  },
  okta: {
    name: "Okta", secret: "On the General tab of the app.",
    app: ["In the Okta admin console, open Applications and choose Create App Integration.", "Choose OIDC and Web Application.", "Allow the grant types Authorization Code and Refresh Token.", "Paste the return address under Sign-in redirect URIs.", "Assign the people or groups who may use Harbor."],
    issuer: { label: "Okta address", hint: "Such as example.okta.com.", from: (s) => (s.includes("://") ? s.trim() : `https://${s.trim()}`), back: (s) => s.replace("https://", "") },
    second: "Okta sends this by itself.", groups: "Add a groups claim named groups to the app, with a filter for the groups you need.",
  },
  google: {
    name: "Google", secret: "Shown when you make the OAuth client.", issuer: null, second: "Turn on the auth_time and amr claims for the client in Google.",
    app: ["In the Google Cloud console, make a project for Harbor.", "On the consent screen, choose Internal.", "Under Credentials, make an OAuth client ID of the type Web application.", "Paste the return address under Authorized redirect URIs."],
  },
  openid: {
    name: "OpenID Connect", secret: "From the provider.", second: "The provider has to send amr with mfa in it.",
    app: ["Make a web application with your provider that uses the authorization code flow and a client secret.", "Give it the return address as the redirect address.", "Have it send the claims email and email_verified."],
    issuer: { label: "Issuer", hint: "The address that has /.well-known/openid-configuration under it.", from: (s) => s.trim(), back: (s) => s }, groups: "The provider has to send a claim named groups.",
  },
};
const states: Record<string, string> = { on: "On", checking: "Checking", problem: "Needs a fix", checked: "Not tried yet", tried: "Ready to turn on" };
type Row = { id: string; name: string; about: string; state: ReactNode; second: string; used: string; to?: string };

export function Ways() {
  const [providers, options, session] = [useProviders(), useOptions(), useSession()];
  const back = options.data?.emergency;
  const rows: Row[] = [
    ...(providers.data ?? []).map((p) => ({
      id: p.id, name: p.name, about: p.domains.join(", "), to: `/settings/sign-in/${p.id}`, used: many(p.people, "person", "people"),
      state: p.state === "problem" ? <Problem>{states.problem}</Problem> : states[p.state], second: p.proof_claim ? "Required" : `As ${kinds[p.kind]?.name ?? "the provider"} asks`,
    })),
    ...(options.data?.ways.some((w) => w.kind === "password") || back === "password" ? [{ id: "password", name: "Email and password", about: back ? "For the emergency administrator" : "For people without a company account", state: "On", second: "Required", used: "" }] : []),
    ...(options.data?.links || back === "link" ? [{ id: "link", name: "One time link", about: "Made where Harbor is running", state: "On", second: "", used: "" }] : []),
  ];
  return (
    <Page title="Sign in" about="How staff sign in to Harbor.">
      {providers.error ? <Failed error={providers.error} again={() => providers.refetch()} /> : !providers.data || !options.data ? <Loading rows={5} /> : (
        <>
          <div className="section">
            <List label="Ways to sign in" rows={rows} id={(r) => r.id} name={(r) => (r.to ? <Link to={r.to} className="opens">{r.name}</Link> : r.name)} sub={(r) => r.about}
              columns={[
                { name: "State", phone: true, cell: (r) => r.state }, { name: "Two step", cell: (r) => r.second || <span className="quiet">None</span> }, ...(rows.some((r) => r.used) ? [{ name: "Used by", cell: (r: Row) => r.used }] : []),
                { name: "Edit", quiet: true, right: true, cell: (r) => r.to && <span className="link">Edit</span> },
              ]} />
          </div>
          {!session.data?.emergency && (
            <Section title="Connect a company account">
              <p>People then use the account they already have, with its second step, and lose access here when they lose it there.</p>
              <p className="actions">{Object.entries(kinds).map(([kind, k]) => <LinkButton key={kind} to={`/settings/sign-in/new/${kind}`}>{k.name}</LinkButton>)}</p>
            </Section>
          )}
          {session.data && <WhoCanSignIn session={session.data} directories={providers.data.filter((p) => p.state === "on")} />}
          {!session.data?.emergency && <Sessions />}
        </>
      )}
    </Page>
  );
}

function Sessions() {
  const client = useQueryClient();
  const kept = useQuery({ queryKey: ["sign-in-settings"], queryFn: async () => { const r = await api.GET("/v1/sign-in/settings"); return { ...(await ask(Promise.resolve(r))), etag: r.response.headers.get("etag") ?? "" }; } });
  const [form, setForm] = useState<{ idle: number; hours: number }>();
  const now = form ?? (kept.data && { idle: kept.data.idle_minutes, hours: kept.data.session_hours });
  const save = useKept(
    (_: void, key) => sure(() => api.PUT("/v1/sign-in/settings", { params: { header: { "If-Match": kept.data!.etag } }, headers: key, body: { idle_minutes: now!.idle, session_hours: now!.hours } })),
    async () => { await client.invalidateQueries({ queryKey: ["sign-in-settings"] }); client.invalidateQueries({ queryKey: ["session"] }); setForm(undefined); toast("Changes saved."); },
  );
  if (kept.error) return <Failed error={kept.error} again={() => kept.refetch()} />;
  if (!now) return null;
  const pick = (have: number, list: number[]) => [...new Set([...list, have])].toSorted((a, b) => a - b);
  return (
    <Section title="Staying signed in">
      <form className="narrow" onSubmit={(e) => { e.preventDefault(); if (form && !save.isPending) save.mutate(); }}>
        <div className="two">
          <Choose label="Lock a screen nobody uses after" value={now.idle} onChange={(e) => setForm({ ...now, idle: Number(e.target.value) })}>{pick(now.idle, [5, 10, 15, 30, 60, 120, 240]).map((n) => <option key={n} value={n}>{n < 60 || n % 60 ? `${n} minutes` : many(n / 60, "hour")}</option>)}</Choose>
          <Choose label="Sign in again after" value={now.hours} onChange={(e) => setForm({ ...now, hours: Number(e.target.value) })}>{pick(now.hours, [1, 4, 8, 10, 12]).map((n) => <option key={n} value={n}>{many(n, "hour")}</option>)}</Choose>
        </div>
        {save.error && <Failed error={save.error} />}
        {form && <div className="actions end"><Button onClick={() => { setForm(undefined); save.reset(); }}>Undo changes</Button><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></div>}
      </form>
    </Section>
  );
}

export function Way() {
  const { id, kind } = useParams();
  const providers = useProviders();
  const nothing = <Page title="Sign in"><Empty title="There is no such provider" action={<LinkButton to="/settings/sign-in">Go to Sign in</LinkButton>} /></Page>;
  if (kind) return kinds[kind] ? <Setup key={kind} kind={kind} /> : nothing;
  if (providers.error) return <Page title="Sign in"><Failed error={providers.error} again={() => providers.refetch()} /></Page>;
  if (!providers.data) return <Page title="Sign in"><Loading /></Page>;
  const p = providers.data.find((p) => p.id === id);
  return p ? <Setup key={p.id} kind={p.kind} saved={p} /> : nothing;
}

function Setup({ kind, saved }: { kind: string; saved?: Provider }) {
  const k = kinds[kind] ?? kinds.openid!;
  const go = useGoAfter();
  const client = useQueryClient();
  // They can paste a new secret here and nothing else.
  const emergency = Boolean(useSession().data?.emergency);
  const [editing, setEditing] = useState(!saved);
  const [removing, setRemoving] = useState(false);
  const [form, setForm] = useState({
    name: saved?.name ?? (kind === "openid" ? "" : k.name), issuer: saved ? (k.issuer?.back(saved.issuer) ?? "") : "", client_id: saved?.client_id ?? "", client_secret: "",
    domains: saved?.domains.join(", ") ?? "", second: saved ? Boolean(saved.proof_claim) : false,
  });
  const settle = () => { for (const key of ["providers", "sign-in", "audit"]) client.invalidateQueries({ queryKey: [key] }); };
  useArrival((purpose) => { if (purpose === "try") settle(); });
  const set = (field: keyof typeof form) => (e: { target: { value: string } }) => setForm({ ...form, [field]: e.target.value });
  const save = useKept(
    (_: void, key) => {
      // Proof someone set up through the API is kept as it is.
      const proof = form.second ? (saved?.proof_claim ? { claim: saved.proof_claim, values: saved.proof_values } : { claim: "amr", values: ["mfa"] }) : { claim: "", values: [] };
      const common = { name: form.name, client_id: form.client_id, domains: form.domains.split(/[\s,]+/).filter(Boolean), proof };
      const issuer = k.issuer ? k.issuer.from(form.issuer) : "https://accounts.google.com";
      return saved
        ? sure(() => api.PATCH("/v1/sign-in/providers/{id}", { params: { path: { id: saved.id }, header: { "If-Match": `"${saved.version}"` } }, headers: key, body: emergency ? { client_secret: form.client_secret } : { ...common, ...(issuer !== saved.issuer ? { issuer } : {}), ...(form.client_secret ? { client_secret: form.client_secret } : {}) } }))
        : sure(() => api.POST("/v1/sign-in/providers", { headers: key, body: { ...common, kind, issuer, client_secret: form.client_secret, address: window.location.origin, groups_claim: k.groups && "groups" } }));
    },
    (p) => { settle(); setForm((f) => ({ ...f, client_secret: "" })); setEditing(false); if (!saved) go(`/settings/sign-in/${p.id}`, `${p.name} is added.`, { replace: true }); },
  );
  const turn = useKept(
    (on: boolean, key) => { const params = { path: { id: saved!.id } }; return sure(() => (on ? api.POST("/v1/sign-in/providers/{id}/on", { params, headers: key }) : api.POST("/v1/sign-in/providers/{id}/off", { params, headers: key }))); },
    (_, on) => { settle(); toast(`Sign-in with ${saved!.name} is ${on ? "on" : "off"}.`); },
  );
  const remove = useKept(
    (_: void, key) => sure(() => api.DELETE("/v1/sign-in/providers/{id}", { params: { path: { id: saved!.id } }, headers: key })),
    () => { settle(); toast(`${saved!.name} is removed.`); go("/settings/sign-in"); },
  );
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const placed = ["name", "issuer", "client_id", "client_secret", "domains"].some(wrong);
  const trial = saved?.trial as Trial | null | undefined;
  const ready = saved && !editing && saved.state !== "checking" && saved.state !== "problem";
  return (
    <Page title={saved ? saved.name : `Connect ${k.name}`} about={saved && (saved.state === "on" ? `On. Used by ${many(saved.people, "person", "people")}.` : `${states[saved.state]}.`)}>
      <div className="narrow">
        <Section title={`1. Make an app for Harbor ${kind === "openid" ? "with your provider" : `in ${k.name}`}`}>
          {!saved && <ol className="numbered">{k.app.map((line) => <li key={line}>{line}</li>)}</ol>}
          <div><Copy label="Return address" text={saved?.return_address ?? `${window.location.origin}/sign-in`} /></div>
        </Section>
        <Section title="2. Connect it">
          {saved && !editing ? (
            <>
              <Facts rows={[
                [k.issuer?.label ?? "", k.issuer && k.issuer.back(saved.issuer)], ["Client ID", saved.client_id], ["Client secret", "Kept encrypted, and never shown"], ["Email domains", saved.domains.join(", ")],
                ["Two step", saved.proof_claim ? "Required" : `As ${k.name} asks`],
              ]} />
              {saved.state === "checking" && <p role="status">Checking these with {saved.name}.</p>}
              {saved.problem && <p role="alert"><Problem>{saved.problem}</Problem></p>}
              <p><Button onClick={() => setEditing(true)}>{emergency ? "Paste a new client secret" : "Change"}</Button></p>
            </>
          ) : (
            <form noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
              {!emergency && <><Field label="Name on the sign-in button" value={form.name} error={wrong("name")} onChange={set("name")} />
              {k.issuer && <Field label={k.issuer.label} hint={k.issuer.hint} value={form.issuer} error={wrong("issuer")} spellCheck={false} onChange={set("issuer")} />}
              <Field label="Client ID" value={form.client_id} error={wrong("client_id")} spellCheck={false} autoComplete="off" onChange={set("client_id")} /></>}
              <Field label="Client secret" hint={saved && !emergency ? "Leave it empty to keep the one there is." : k.secret} type="password" autoComplete="new-password" value={form.client_secret} error={wrong("client_secret")} onChange={set("client_secret")} />
              {!emergency && <><Field label="Email domains" hint="Only addresses at these domains can come in, such as example.com." value={form.domains} error={wrong("domains")} onChange={set("domains")} />
              <Tick label={<span>Require two step<small>{k.second}</small></span>} checked={form.second} onChange={(e) => setForm({ ...form, second: e.target.checked })} /></>}
              {save.error && !placed && <Failed error={save.error} />}
              {saved?.state === "on" && !emergency && <p className="quiet">Changing anything but the name or the secret turns this off until you have tried it again.</p>}
              <div className="actions end">{saved ? <Button onClick={() => { save.reset(); setEditing(false); }}>Cancel</Button> : <LinkButton to="/settings/sign-in">Cancel</LinkButton>}<Button type="submit" kind="main" busy={save.isPending}>Save and check</Button></div>
            </form>
          )}
        </Section>
        {ready && (
          <Section title="3. Try it">
            {trial?.problem ? <p role="alert"><Problem>{trial.problem}</Problem></p> : trial && saved.tried_at ? (
              <Facts rows={[
                ["Signed in", <>{trial.name || trial.email}<small>{trial.email}, {when(saved.tried_at)}</small></>],
                ["Two step", trial.amr?.length ? `${saved.name} said: ${trial.amr.join(", ")}` : `${saved.name} did not say`],
                ["Hourly check", trial.can_check_again ? "Works" : "Not possible. People show who they are every hour."],
                ["Groups", k.groups && (trial.groups?.length ? trial.groups.join(", ") : "None sent")],
              ]} />
            ) : <p>You sign in for real in a new window. Nobody else sees this yet.</p>}
            <p><Button kind={saved.state === "checked" ? "main" : "plain"} onClick={() => openTrip("try", saved.id)}>{trial ? "Try again" : `Try ${saved.name}`}</Button></p>
          </Section>
        )}
        {ready && !emergency && (saved.state === "tried" || saved.state === "on") && (
          <Section title={saved.state === "on" ? "4. It is on" : "4. Turn it on"}>
            <p>{saved.state === "on" ? "Everyone sees it on the sign-in page." : "It appears on the sign-in page for everyone."} Someone nobody invited sees nothing until you give them a role.</p>
            {turn.error && <Failed error={turn.error} />}
            <p>{saved.state === "on" ? <Button busy={turn.isPending} onClick={() => turn.mutate(false)}>Turn off</Button> : <Button kind="main" busy={turn.isPending} onClick={() => turn.mutate(true)}>Turn on for everyone</Button>}</p>
          </Section>
        )}
        {ready && !emergency && k.groups && <Groups provider={saved} hint={k.groups} seen={trial?.groups ?? []} />}
        {saved && !editing && !emergency && <Section title="Remove it"><p>People who only sign in this way lose their way in.</p><p><Button onClick={() => { remove.reset(); setRemoving(true); }}>Remove {saved.name}</Button></p></Section>}
      </div>
      {removing && saved && (
        <Dialog title={`Remove ${saved.name}?`} onClose={() => setRemoving(false)}>
          <div className="stack">
            <p>{saved.people > 0 && `${many(saved.people, "person", "people")} can no longer sign in this way and ${saved.people === 1 ? "is" : "are"} signed out. `}Its secret is deleted and its groups are forgotten. This cannot be undone.</p>
            {remove.error && <Failed error={remove.error} />}
            <footer><Button onClick={() => setRemoving(false)}>Cancel</Button><Button kind="main" busy={remove.isPending} onClick={() => remove.mutate()}>Remove {saved.name}</Button></footer>
          </div>
        </Dialog>
      )}
    </Page>
  );
}

function Groups({ provider: p, hint, seen }: { provider: Provider; hint: string; seen: string[] }) {
  const client = useQueryClient();
  const [roles, clubs] = [useRoles(), useClubs()];
  const none = { group_value: "", label: "", role_id: "", clubs: null as string[] | null };
  const [form, setForm] = useState<typeof none>();
  const settle = () => client.invalidateQueries({ queryKey: ["providers"] });
  const add = useKept((_: void, key) => sure(() => api.POST("/v1/sign-in/providers/{id}/groups", { params: { path: { id: p.id } }, headers: key, body: form! })), () => { setForm(undefined); settle(); toast("Group added."); });
  const drop = useKept((rule: string, key) => sure(() => api.DELETE("/v1/sign-in/providers/{id}/groups/{rule}", { params: { path: { id: p.id, rule } }, headers: key })), () => { settle(); toast("Group removed."); });
  if (!roles.data || !clubs.data) return null;
  const wrong = (field: string) => (add.error instanceof Failure && add.error.field === field ? add.error.message : undefined);
  return (
    <Section title="Roles by group" aside={<TextButton onClick={() => { add.reset(); setForm({ ...none, role_id: roles.data.roles.find((r) => !r.everything)?.id ?? "" }); }}>Add a group</TextButton>}>
      <p className="quiet">Everyone in a group gets its role when they sign in, and loses it within the hour when they leave the group. {hint}</p>
      {p.groups.length > 0 && (
        <List label="Roles by group" first="Group" rows={p.groups} id={(g) => g.id} name={(g) => g.label || g.group_value} sub={(g) => g.label && g.group_value}
          columns={[{ name: "Role", cell: (g) => <>{g.role}<small>{clubNames(g.clubs, clubs.data)}</small></> }, { name: "Remove", quiet: true, right: true, phone: true, cell: (g) => <TextButton aria-label={`Remove ${g.label || g.group_value}`} disabled={drop.isPending} onClick={() => drop.mutate(g.id)}>Remove</TextButton> }]} />
      )}
      {drop.error && <Failed error={drop.error} />}
      {form && (
        <Dialog title="Add a group" onClose={() => setForm(undefined)}>
          <form noValidate onSubmit={(e) => { e.preventDefault(); if (!add.isPending) add.mutate(); }}>
            <Field label="Group" hint="Exactly as the provider sends it." value={form.group_value} error={wrong("group_value")} list="seen-groups" spellCheck={false} onChange={(e) => setForm({ ...form, group_value: e.target.value })} />
            <datalist id="seen-groups">{seen.map((g) => <option key={g} value={g} />)}</datalist>
            <Field label="Name to show" optional value={form.label} onChange={(e) => setForm({ ...form, label: e.target.value })} />
            <Choose label="Role" value={form.role_id} onChange={(e) => setForm({ ...form, role_id: e.target.value })}>{roles.data.roles.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>
            <ClubPicker clubs={clubs.data} at={form.clubs} error={wrong("clubs")} onChange={(at) => setForm({ ...form, clubs: at })} />
            {add.error && !wrong("group_value") && !wrong("clubs") && <Failed error={add.error} />}
            <footer><Button onClick={() => setForm(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={add.isPending}>Add group</Button></footer>
          </form>
        </Dialog>
      )}
    </Section>
  );
}
