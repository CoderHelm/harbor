import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import api, { Failure, type Schemas, ask, once, sure } from "../api";
import { useClub } from "../club";
import { Area, Button, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Page, Section, Tick, toast } from "../ui";
import { Proof } from "./developer-proof";
import { EmailsWait } from "./emails-to-confirm";
import "./developers.css";

type App = Schemas["RegisteredApp"];
const useApps = () => useQuery({ queryKey: ["apps"], queryFn: () => ask(api.GET("/v1/apps")) });
const guide = "https://github.com/CoderHelm/harbor/tree/main/docs/developers";

/** The words of the sign-in page, so staff choose from what members will read. */
const scopes = [
  ["profile", "Name, contact details and children"], ["bookings", "Bookings, and booking a class"], ["membership", "Membership, freezing and cancelling"],
  ["documents", "Documents to sign"], ["billing", "Balance, receipts and paying"],
] as const;

export function Developers() {
  const apps = useApps();
  return (
    <Page title="Developers" about="Show your classes and prices on your own website, and let members book there." actions={apps.data?.length ? <LinkButton kind="main" to="/developers/new">Add a website or app</LinkButton> : undefined}>
      <EmailsWait />
      {apps.error ? <Failed error={apps.error} again={() => apps.refetch()} /> : !apps.data ? <Loading rows={3} /> : apps.data.length === 0
        ? <Empty title="No website or app yet" action={<LinkButton kind="main" to="/developers/new">Add a website or app</LinkButton>}>Add your website to get its key.</Empty>
        : (
          <List
            label="Websites and apps" rows={apps.data} id={(a) => a.id} name={(a) => a.name} sub={(a) => a.origins[0] ?? "No website"} to={(a) => `/developers/${a.id}`}
            columns={[{ name: "Publishable key", cell: (a) => a.key }, { name: "Members signed in", right: true, phone: true, cell: (a) => <>{a.signed_in}{a.not_tied > 0 && <small>{a.not_tied} not tied to a device</small>}</> }]}
          />
        )}
      <div className="builders">
        <Section title="For whoever builds it">
          <Facts rows={[
            ["Guide", <a className="link" href={guide}>Start in five minutes</a>],
            ["API", <a className="link" href="/v1/reference">Every route, with examples</a>],
            ["OpenAPI file", <a className="link" href="/v1/openapi.json">{window.location.origin}<wbr />/v1/openapi.json</a>],
            ["React", <a className="link" href={guide}>Build the packages from the repository</a>],
            ["Without React", <>{window.location.origin}<wbr />/elements/harbor.js</>],
          ]} />
        </Section>
      </div>
    </Page>
  );
}

const lines = (text: string) => text.split("\n").map((l) => l.trim()).filter(Boolean);

export function DeveloperApp() {
  const { id } = useParams();
  const apps = useApps();
  const app = apps.data?.find((a) => a.id === id);
  if (id === "new") return <Page title="Add a website or app"><EmailsWait /><Form /></Page>;
  if (apps.error) return <Page title="Website or app"><Failed error={apps.error} again={() => apps.refetch()} /></Page>;
  if (!apps.data) return <Page title="Website or app"><Loading rows={5} /></Page>;
  if (!app) return <Page title="Not found"><Empty title="This one is gone" action={<LinkButton to="/developers">See the others</LinkButton>} /></Page>;
  // A new version is a new form, so what is typed always starts from what is saved.
  return <Page title={app.name} about={`${app.signed_in === 1 ? "1 member is signed in." : `${app.signed_in || "No"} members are signed in.`}${app.not_tied > 0 ? ` ${app.not_tied} of these sign-ins ${app.not_tied === 1 ? "is" : "are"} not tied to a device.` : ""}`}><Key app={app} /><Form key={app.version} app={app} /><div className="developer proof"><Proof app={app} /></div></Page>;
}

function Key({ app }: { app: App }) {
  const copy = async () => { await navigator.clipboard.writeText(app.key); toast("Key copied."); };
  return (
    <Section title="Publishable key" aside={<button type="button" className="link" onClick={() => void copy()}>Copy</button>}>
      <Facts rows={[["Key", app.key], ["Is it a secret?", "No. It opens only what the club shows everybody, and browsers may use it only from the addresses below."]]} />
    </Section>
  );
}

function Form({ app }: { app?: App }) {
  const client = useQueryClient();
  const go = useNavigate();
  const { clubs } = useClub();
  const [name, setName] = useState(app?.name ?? "");
  const [origins, setOrigins] = useState(app?.origins.join("\n") ?? "");
  const [redirects, setRedirects] = useState(app?.redirects.join("\n") ?? "");
  const [may, setMay] = useState<string[]>(app?.scopes ?? []);
  const [join, setJoin] = useState(app?.may_join ?? false);
  const [some, setSome] = useState<string[] | null>(app?.clubs ?? null);
  const [ending, setEnding] = useState(false);
  // One key for one press of Save. A new one only after an answer.
  const [key, renew] = useState(once);
  const save = useMutation({
    mutationFn: () => {
      const body: Schemas["AppFields"] = { name, origins: lines(origins), redirects: lines(redirects), scopes: may, clubs: some, may_join: join };
      return app
        ? sure(() => api.PUT("/v1/apps/{id}", { params: { path: { id: app.id }, header: { "If-Match": `"${app.version}"` } }, headers: key, body }))
        : sure(() => api.POST("/v1/apps", { headers: key, body }));
    },
    onSettled: () => renew(once()),
    onSuccess: async (saved) => {
      await client.invalidateQueries({ queryKey: ["apps"] });
      toast(app ? "Saved." : `${saved.name} was added.`);
      if (!app) go(`/developers/${saved.id}`, { replace: true });
    },
  });
  const wrong = save.error instanceof Failure ? save.error : undefined;
  const at = (field: string) => (wrong?.field === field ? wrong.message : undefined);
  const flip = (list: string[], one: string) => (list.includes(one) ? list.filter((x) => x !== one) : [...list, one]);
  const submit = (e: FormEvent) => { e.preventDefault(); save.mutate(); };
  return (
    <form className="developer" onSubmit={submit}>
      <Section title="Website">
        <Field label="Name" hint="Members see it when they sign in." required maxLength={100} value={name} onChange={(e) => setName(e.target.value)} error={at("name")} />
        <Area label="Addresses of the site" optional hint="One on each line, such as https://www.example.com. Nothing after the host." spellCheck={false} value={origins} onChange={(e) => setOrigins(e.target.value)} error={at("origins")} />
      </Section>
      <Section title="Members signing in">
        <Area label="Pages they come back to" optional hint="One on each line, such as https://www.example.com/account. They have to be the same letter by letter." spellCheck={false} value={redirects} onChange={(e) => setRedirects(e.target.value)} error={at("redirects")} />
        <fieldset aria-describedby={at("scopes") ? "scopes-wrong" : undefined}>
          <legend>What it may ask members for</legend>
          {scopes.map(([scope, words]) => <Tick key={scope} label={words} checked={may.includes(scope)} onChange={() => setMay(flip(may, scope))} />)}
          <Tick label="New people can join through it" checked={join} onChange={() => setJoin(!join)} />
          {at("scopes") && <p id="scopes-wrong" className="wrong">{at("scopes")}</p>}
        </fieldset>
      </Section>
      {clubs.length > 1 && (
        <Section title="Clubs">
          <fieldset>
            <legend className="hidden">Clubs it shows</legend>
            <Tick label="Every club" checked={some === null} onChange={() => setSome(some === null ? clubs.map((c) => c.id) : null)} />
            {some !== null && clubs.map((c) => <Tick key={c.id} label={c.name} checked={some.includes(c.id)} onChange={() => setSome(flip(some, c.id))} />)}
            {at("clubs") && <p className="wrong">{at("clubs")}</p>}
          </fieldset>
        </Section>
      )}
      {save.error && !wrong?.field && <Failed error={save.error} />}
      <div className="actions">
        <Button type="submit" kind="main" busy={save.isPending}>{app ? "Save" : "Add"}</Button>
        {app ? <button type="button" className="link" onClick={() => setEnding(true)}>Switch it off</button> : <Link to="/developers">Leave</Link>}
      </div>
      {ending && app && <End app={app} onClose={() => setEnding(false)} />}
    </form>
  );
}

function End({ app, onClose }: { app: App; onClose: () => void }) {
  const client = useQueryClient();
  const go = useNavigate();
  const [key] = useState(once);
  const end = useMutation({
    mutationFn: () => sure(() => api.DELETE("/v1/apps/{id}", { params: { path: { id: app.id } }, headers: key })),
    onSuccess: async () => { await client.invalidateQueries({ queryKey: ["apps"] }); toast(`${app.name} is switched off.`); go("/developers", { replace: true }); },
  });
  return (
    <Dialog title={`Switch ${app.name} off?`} onClose={onClose}>
      <p>Its key stops working now, the site shows no classes or prices, and {app.signed_in === 1 ? "1 member is" : `${app.signed_in} members are`} signed out. It cannot be switched on again.</p>
      {end.error && <Failed error={end.error} />}
      <div className="actions"><Button onClick={onClose}>Keep it</Button><Button kind="main" busy={end.isPending} onClick={() => end.mutate()}>Switch it off</Button></div>
    </Dialog>
  );
}
