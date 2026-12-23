import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link, useNavigate } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { count, month } from "../../format";
import { Aside, Button, Columns, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Menu, Now, Problem, Search, Section, TextButton } from "../../ui";
import { failure, match, type Move, other, useDo, when } from "./use";

type App = Schemas["Connector"];
type Connection = Schemas["AppConnection"];

const words = (file: string) => file.replaceAll("_", " ");
const title = (file: string) => words(file.charAt(0).toUpperCase() + file.slice(1));
const does = (a: App) => (a.acts ? "Works together with Harbor" : "Brings your data over");
const tried = (a: App) => (a.tried ? `Tried with a real account, ${month(`${a.tried}-01`, true)}` : "Tried with test data only");
const listed = (all: string[]) => new Intl.ListFormat("en").format(all);
const brings = (a: App) => (a.gives.length ? title(listed(a.gives.map(words))) : "What its exports hold");

/** The apps Harbor reads by itself. Asked again quickly while one of them is being read. */
export const useApp = (source: string) => useQuery({
  queryKey: ["feeds", "apps"], queryFn: () => ask(api.GET("/v1/apps")), select: (all) => all.find((c) => c.source === source) ?? null,
  refetchInterval: (q) => (q.state.data?.some((c) => c.doing !== "quiet") ? 2000 : 60_000),
});
const useApps = () => useQuery({ queryKey: ["connectors"], queryFn: () => ask(api.GET("/v1/connectors")) });

/** The app a club uses today: the list to pick it from, how to connect it, and what Harbor reads there. */
export function Apps({ move: m, source, code }: { move: Move; source: string; code?: string }) {
  const apps = useApps(), app = useApp(source);
  const to = `/move/club/${m.id}/files`;
  const error = apps.error ?? app.error;
  if (error) return <Failed error={error} again={() => { apps.refetch(); app.refetch(); }} />;
  if (!apps.data || app.data === undefined) return <Loading rows={8} />;
  const wanted = apps.data.find((a) => a.code === code);
  if (code && !wanted) return <Empty title="This app is not in the list" action={<LinkButton to={`${to}/app`}>All apps</LinkButton>} />;
  if (wanted) return <Connect app={wanted} source={source} saved={app.data} files={to} />;
  const now = apps.data.find((a) => a.code === app.data?.connector);
  return app.data ? <Connected key={app.data.version} app={now} connection={app.data} files={to} /> : <Pick apps={apps.data} to={to} />;
}

function Pick({ apps, to }: { apps: App[]; to: string }) {
  const [text, setText] = useState("");
  const shown = apps.filter((a) => a.name.toLowerCase().includes(text.trim().toLowerCase()));
  return (
    <Section title="Which app do you use today" aside={<Link to={to}>My app is not here</Link>}>
      {apps.length > 0 && <Search label="Search the apps" hint="Name of your app" value={text} onChange={setText} />}
      {shown.length ? (
        <List
          label="Apps" first="App" rows={shown} id={(a) => a.code} name={(a) => a.name} sub={(a) => `${does(a)}. ${tried(a)}`} to={(a) => `${to}/app/${a.code}`}
          columns={[
            { name: "Brings", cell: brings },
            { name: "How", phone: true, right: true, cell: (a) => (a.by === "api" ? "With a key" : "With its exports") },
          ]}
        />
      ) : <p className="quiet">{apps.length ? "No app has that name here." : "There is no app in this list yet."} Any system that can export its members works as well: <Link to={to}>send its files</Link>, or connect its database.</p>}
      <p className="quiet below">The names only say what Harbor reads from. None of these companies made or approved this.</p>
    </Section>
  );
}

/** What a connector brings and what it cannot, before anybody types a key. */
function Beside({ app: a }: { app: App }) {
  return (
    <>
      <Aside title="What it brings"><div className="apart"><p>{brings(a)}.</p><p>{tried(a)}.</p></div></Aside>
      {a.lacks.length > 0 && <Aside title="What it cannot bring"><div className="apart">{a.lacks.map((l) => <p key={l.what}><strong>{l.what}.</strong> {l.why}</p>)}</div></Aside>}
    </>
  );
}

const Guide = ({ app: a }: { app: App }) => <ol className="guide">{a.guide.map((g) => <li key={g}>{g}</li>)}</ol>;

function Connect({ app: a, source, saved, files }: { app: App; source: string; saved: Connection | null; files: string }) {
  const go = useNavigate();
  const mine = saved?.connector === a.code ? saved : null;
  const save = useDo(
    (body: Schemas["ConnectApp"], key) => sure(() => api.PUT("/v1/feeds/{source}/app", { params: { path: { source } }, headers: { ...key, ...(saved && match(saved.version)) }, body })),
    () => go(`${files}/app`),
  );
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    save.mutate({ connector: a.code, settings: Object.fromEntries(a.asks.map((x) => [x.name, String(f.get(x.name) ?? "")])), key: String(f.get("key") ?? "") || null });
  };
  const fields = a.asks.map((x) => `settings.${x.name}`);
  if (a.by === "files") {
    return (
      <Columns aside={<Beside app={a} />}>
        <Section title={`Export from ${a.name}`}>
          <Guide app={a} />
          {a.reports.map((r) => <p key={r.name}><strong>{r.name}</strong>{Boolean(r.headings?.length) && <>, with {listed(r.headings ?? [])}</>}</p>)}
          <div className="actions"><LinkButton to={files} kind="main">Send the files</LinkButton></div>
        </Section>
      </Columns>
    );
  }
  return (
    <Columns aside={<Beside app={a} />}>
      <Section title={`Connect ${a.name}`}>
        <Guide app={a} />
        <form onSubmit={submit} autoComplete="off">
          {a.asks.map((x) => (
            <Field key={x.name} label={x.label} name={x.name} required hint={x.hint} autoCapitalize="none" spellCheck={false} defaultValue={mine?.settings[x.name] ?? (x.kind === "time_zone" ? Intl.DateTimeFormat().resolvedOptions().timeZone : undefined)} error={failure(save.error, `settings.${x.name}`)} />
          ))}
          <Field label={a.key} name="key" type="password" autoComplete="new-password" required={!mine} hint={mine ? "Leave it empty to keep the one there is." : "Kept encrypted, and never shown again."} error={failure(save.error, "key")} />
          {other(save.error, "key", ...fields) !== undefined && <Failed error={save.error} />}
          <p>Harbor only reads there. It tries the key at once and loads nothing before you say so.</p>
          <div className="actions"><LinkButton to={`${files}/app`}>{saved ? "Cancel" : "Another app"}</LinkButton><Button type="submit" kind="main" busy={save.isPending}>{mine ? "Save and try it" : "Connect"}</Button></div>
        </form>
      </Section>
    </Columns>
  );
}

const use = (c: Connection, act: Schemas["ConnectionAct"], key: Record<string, string>) =>
  ask(api.POST("/v1/feeds/{source}/app", { params: { path: { source: c.source } }, headers: key, body: { do: act } }));

function Connected({ app: a, connection: c, files }: { app?: App; connection: Connection; files: string }) {
  const [leaving, setLeaving] = useState(false);
  const act = useDo((what: Schemas["ConnectionAct"], key) => use(c, what, key));
  const quiet = c.doing === "quiet", found = c.found;
  const refused = found?.files.reduce((n, f) => n + f.refused, 0) ?? 0;
  return (
    <Columns aside={a && <Beside app={a} />}>
      {c.problem && quiet && <Now problem title="Harbor could not read it"><p>{c.problem}</p>{c.read_at && <p>What was brought before is still in Harbor.</p>}</Now>}
      <Section title={c.name} aside={<Link to={`${files}/app/${c.connector}`}>Change</Link>}>
        <Facts rows={[...(a?.asks.map((x): [string, string | undefined] => [x.label, c.settings[x.name]]) ?? []), [a?.key ?? "Key", "Kept encrypted, and never shown"]]} />
      </Section>
      <Section title="What we found" aside={quiet && <TextButton onClick={() => act.mutate("try")}>Look again</TextButton>}>
        {c.doing === "trying" ? <p role="status">Harbor is reading there now. A large club takes some minutes, and nothing is loaded yet.</p> : !found ? <p className="quiet">Nothing was counted yet.</p> : (
          <>
            <p>Counted {when(found.at).replace("Today", "today")}. Counting loads nothing. Compare the numbers with what {c.name} shows itself.</p>
            <List
              label="What we found" first="What" rows={found.files} id={(f) => f.file} name={(f) => title(f.file)}
              sub={(f) => f.refused > 0 && <Problem>{count(f.refused)} would not come</Problem>} columns={[{ name: "Rows", phone: true, right: true, cell: (f) => count(f.rows) }]}
            />
            {refused > 0 && <><p className="below">Why they would not come:</p><ul className="reasons">{found.problems.map((p) => <li key={p}>{p}</li>)}</ul></>}
          </>
        )}
      </Section>
      <Section title="Keep current">
        {c.keeps || c.read_at || c.doing === "reading" ? (
          <Facts rows={[
            ["Harbor reads", c.keeps ? "By itself" : "Not by itself"], ["Last read", c.read_at && when(c.read_at)],
            ["Now", !quiet && "Reading"], ["Next", quiet && c.next_at && when(c.next_at)], ["What came", <Link key="files" className="link" to={files}>Deliveries</Link>],
          ]} />
        ) : <p>Harbor brings everything once, and after that what changed, until the day you switch. Every delivery is checked like any other file.</p>}
        {act.error !== null && <Failed error={act.error} />}
        <div className="actions">
          {(c.keeps || found) && <Button kind={c.keeps ? undefined : "main"} busy={act.isPending} disabled={!quiet} onClick={() => act.mutate(c.keeps ? "read" : "keep")}>{c.keeps ? "Read now" : "Start reading"}</Button>}
          {c.keeps ? <Menu words="More" items={[{ name: "Stop reading", do: () => act.mutate("stop") }, { name: "Remove the connection", do: () => setLeaving(true), line: true }]} end={false} /> : <Button onClick={() => setLeaving(true)}>Remove the connection</Button>}
        </div>
      </Section>
      {leaving && <Remove connection={c} onClose={() => setLeaving(false)} />}
    </Columns>
  );
}

function Remove({ connection: c, onClose }: { connection: Connection; onClose: () => void }) {
  const go = useDo((_: void, key) => sure(() => api.DELETE("/v1/feeds/{source}/app", { params: { path: { source: c.source } }, headers: key })), onClose);
  return (
    <Dialog title="Remove the connection" onClose={onClose}>
      <p>Harbor stops reading there and forgets the key. What was brought stays, and nothing changes in {c.name}.</p>
      {go.error !== null && <Failed error={go.error} />}
      <div className="actions"><Button onClick={onClose}>Cancel</Button><Button kind="main" busy={go.isPending} onClick={() => go.mutate()}>Remove it</Button></div>
    </Dialog>
  );
}
