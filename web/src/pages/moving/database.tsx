import { useQuery } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useEffect, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { ago, count, moment } from "../../format";
import { Area, Aside, Button, Choose, Columns, Dialog, Facts, Failed, Field, List, Loading, Now, Problem, Section, TextButton, toast } from "../../ui";
import { useMay, useSession } from "../../session";
import { failure, match, type Move, other, useDo } from "./use";

type Connection = Schemas["SourceConnection"];
type Typed = Schemas["ConnectTo"];

export const kinds = { postgres: "PostgreSQL", mysql: "MySQL or MariaDB" };
const ports = { postgres: 5432, mysql: 3306 };
const title = (file: string) => (file.charAt(0).toUpperCase() + file.slice(1)).replaceAll("_", " ");

/** The systems Harbor reads by itself. Asked again quickly while one of them is being read. */
export const useConnection = (source: string) => useQuery({
  queryKey: ["feeds", "connections"], queryFn: () => ask(api.GET("/v1/connections")), select: (all) => all.find((c) => c.source === source) ?? null,
  refetchInterval: (q) => (q.state.data?.some((c) => c.doing !== "quiet") ? 2000 : 60_000),
});

/** The database of the current system: how to reach it, what is in it, and whether Harbor keeps reading it. */
export function Database({ move: m, source }: { move: Move; source: string }) {
  const q = useConnection(source);
  const [changing, setChanging] = useState(false);
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (q.data === undefined) return <Loading rows={8} />;
  const c = q.data;
  return (
    <Columns aside={<Beside />}>
      {!c || changing ? (
        <Section title="Connect"><Form source={source} saved={c} onDone={() => setChanging(false)} onCancel={c ? () => setChanging(false) : undefined} /></Section>
      ) : (
        <>
          {c.problem && c.doing === "quiet" && <Now problem title="Harbor could not read it"><p>{c.problem}</p>{c.read_at && <p>What was brought before is still in Harbor.</p>}</Now>}
          <Section title="Connection" aside={<TextButton onClick={() => setChanging(true)}>Change</TextButton>}>
            <Facts rows={[
              ["Database", kinds[c.engine as keyof typeof kinds] ?? c.engine], ["Server", <>{c.host}, port {c.port}</>], ["Name", c.database], ["User", c.user], ["Rights", rights(c)], ["Password", "Kept encrypted, and never shown"],
              ["Certificates", c.certificates && "Their own, besides the public ones"],
            ]} />
          </Section>
          <Found connection={c} />
          {c.proposed && !c.recipe && <First key={c.version} connection={c} />}
          {c.recipe && (
            <Section title="People included">
              <p>Everyone, unless you <Link to={`/move/club/${m.id}/files`}>choose only some</Link> under Change the updates.</p>
            </Section>
          )}
          {c.recipe && <Keep connection={c} files={`/move/club/${m.id}/files`} />}
        </>
      )}
    </Columns>
  );
}

/** Said in every case, also when the server does not answer that question. */
const rights = (c: Connection) => {
  if (c.doing === "trying") return "Checking";
  if (c.may_write === false) return "Can only read";
  if (c.may_write) return <Problem>This user can also change data there. Harbor only reads, but ask for one who can do nothing else</Problem>;
  if (!c.found && !c.proposed) return "Not known yet";
  return "Harbor could not tell whether this user can change data. It only reads";
};

function Found({ connection: c }: { connection: Connection }) {
  const attempt = useDo((_: void, key) => use(c, "try", key));
  if (c.doing === "trying") return <Section title="What Harbor found"><p role="status">Harbor is reading there now. A large club takes some minutes, and nothing is loaded yet.</p></Section>;
  const again = c.recipe && c.doing === "quiet" && <TextButton onClick={() => attempt.mutate()}>Test again</TextButton>;
  return (
    <Section title="What Harbor found" aside={again}>
      {attempt.error !== null && <Failed error={attempt.error} />}
      {c.found ? (
        <>
          <p>{c.found.refreshed ? `The data there is from ${moment(c.found.at)}.` : `Read on ${moment(c.found.at)}. The other system does not say how old its data is.`} Compare the numbers with what it shows itself.</p>
          <List headed label="What Harbor found" first="What" rows={c.found.files} id={(f) => f.file} name={(f) => title(f.file)} columns={[{ name: "Rows", phone: true, right: true, cell: (f) => count(f.rows) }]} />
        </>
      ) : <p className="quiet">{c.proposed && !c.recipe ? "Harbor is let in, and found tables that look like members or memberships." : "Nothing was counted yet."}</p>}
    </Section>
  );
}

const use = (c: Connection, act: Schemas["ConnectionAct"], key: Record<string, string>) =>
  ask(api.POST("/v1/feeds/{source}/connection", { params: { path: { source: c.source } }, headers: key, body: { do: act } }));
const save = (source: string, saved: Connection | null | undefined, body: Typed, key: Record<string, string>) =>
  sure(() => api.PUT("/v1/feeds/{source}/connection", { params: { path: { source } }, headers: { ...key, ...(saved && match(saved.version)) }, body }));
const same = (c: Connection): Typed => ({ engine: c.engine as Typed["engine"], host: c.host, port: c.port, database: c.database, user: c.user, recipe: c.recipe });

/** The recipe Harbor wrote itself. It is a guess until somebody who knows the system has read it. */
function First({ connection: c }: { connection: Connection }) {
  const [recipe, setRecipe] = useState(c.proposed ?? "");
  const keep = useDo((_: void, key) => save(c.source, c, { ...same(c), recipe }, key), () => toast("The recipe is saved. Harbor tries it now."));
  return (
    <Section title="Check the recipe">
      <form onSubmit={(e) => { e.preventDefault(); keep.mutate(); }}>
        <p>Harbor wrote down which table holds what. Read it with somebody who knows your current system, and correct what is wrong.</p>
        <Area label="Recipe" className="recipe" rows={22} spellCheck={false} value={recipe} onChange={(e) => setRecipe(e.target.value)} error={failure(keep.error, "recipe")} />
        {other(keep.error, "recipe") !== undefined && <Failed error={keep.error} />}
        <div className="actions"><Button type="submit" kind="main" busy={keep.isPending}>Save and test</Button></div>
      </form>
    </Section>
  );
}

function Keep({ connection: c, files }: { connection: Connection; files: string }) {
  const [leaving, setLeaving] = useState(false);
  const act = useDo((what: Schemas["ConnectionAct"], key) => use(c, what, key));
  const quiet = c.doing === "quiet";
  const start = c.keeps ? "read" : "keep";
  return (
    <Section title="Keep current">
      {c.keeps || c.read_at || c.doing === "reading" ? (
        <Facts rows={[
          ["Harbor reads", c.keeps ? "By itself" : "Not by itself"], ["Last read", c.read_at && `${moment(c.read_at)}, ${ago(c.read_at)}`],
          ["Now", !quiet && "Reading"], ["Next", quiet && c.next_at && moment(c.next_at)], ["What came", <Link key="files" className="link" to={files}>Deliveries</Link>],
        ]} />
      ) : <p>Harbor brings everything once, and after that only what changed, until the day you switch. Every delivery is checked like any other file.</p>}
      {act.error !== null && <Failed error={act.error} />}
      <div className="actions">
        <Button kind={c.keeps ? undefined : "main"} busy={act.isPending} disabled={!quiet} onClick={() => act.mutate(start)}>{c.keeps ? "Read now" : "Start reading"}</Button>
        {c.keeps && <Button onClick={() => act.mutate("stop")}>Stop</Button>}
        <Button onClick={() => setLeaving(true)}>Remove the connection</Button>
      </div>
      {leaving && <Remove connection={c} onClose={() => setLeaving(false)} />}
    </Section>
  );
}

function Remove({ connection: c, onClose }: { connection: Connection; onClose: () => void }) {
  const go = useDo((_: void, key) => sure(() => api.DELETE("/v1/feeds/{source}/connection", { params: { path: { source: c.source } }, headers: key })), onClose);
  return (
    <Dialog title="Remove the connection" onClose={onClose}>
      <p>Harbor stops reading there and forgets the password. What was brought stays, and nothing changes in your current system.</p>
      {go.error !== null && <Failed error={go.error} />}
      <div className="actions"><Button onClick={onClose}>Cancel</Button><Button kind="main" busy={go.isPending} onClick={() => go.mutate()}>Remove</Button></div>
    </Dialog>
  );
}

function Form({ source, saved, onDone, onCancel }: { source: string; saved: Connection | null; onDone: () => void; onCancel?: () => void }) {
  const [engine, setEngine] = useState<Typed["engine"]>((saved?.engine as Typed["engine"]) ?? "postgres");
  const [pasted, setPasted] = useState(false);
  const go = useDo((body: Typed, key) => save(source, saved, body, key), onDone);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = e.currentTarget, f = new FormData(form), text = (name: string) => String(f.get(name) ?? "");
    // A whole connection was pasted, often with the password in it. It is not sent, and does not stay on the screen.
    const pasted = /[@/]/.test(text("host"));
    setPasted(pasted);
    if (pasted) {
      const server = form.elements.namedItem("host") as HTMLInputElement;
      server.value = "";
      return server.focus();
    }
    go.mutate({
      engine, host: text("host"), port: Number(text("port")), database: text("database"), user: text("user"), password: text("password") || null, recipe: text("recipe") || null,
      certificates: text("certificates") || (saved?.certificates && f.get("own") !== "no" ? null : ""), time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    });
  };
  const at = (field: string) => failure(go.error, field);
  return (
    <form onSubmit={submit} autoComplete="off">
      <p>Harbor only reads there. It tries the connection at once and loads nothing before you start it.</p>
      <Choose label="Kind of database" value={engine} onChange={(e) => setEngine(e.target.value as Typed["engine"])} error={at("engine")}>
        {Object.entries(kinds).map(([k, name]) => <option key={k} value={k}>{name}</option>)}
      </Choose>
      <div className="two">
        <Field label="Server" name="host" required placeholder="reports.example.com" autoCapitalize="none" spellCheck={false} defaultValue={saved?.host} error={pasted ? "Type only the name of the server, without a user, a password or a slash. What was here may have held a password, so it was taken out." : at("host")} />
        <Field key={engine} label="Port" name="port" type="number" min={1} max={65535} required defaultValue={saved?.engine === engine ? saved.port : ports[engine]} error={at("port")} />
      </div>
      <Field label="Name of the database" name="database" required autoCapitalize="none" spellCheck={false} defaultValue={saved?.database} error={at("database")} />
      <div className="two">
        <Field label="User" name="user" required autoCapitalize="none" autoComplete="off" spellCheck={false} defaultValue={saved?.user} error={at("user")} />
        <Field label="Password" name="password" type="password" autoComplete="new-password" required={!saved} error={at("password")} hint={saved ? "Leave it empty to keep the one there is." : "Kept encrypted, and never shown again."} />
      </div>
      <Area label="Recipe" name="recipe" className="recipe" optional rows={saved?.recipe ? 14 : 4} spellCheck={false} defaultValue={saved?.recipe ?? ""} error={at("recipe")} hint="It says which table holds what. Leave it empty and Harbor writes a first one for you to check." />
      {saved?.certificates && <Choose label="Their certificates" name="own"><option value="yes">Keep them</option><option value="no">Remove them</option></Choose>}
      <Area label={saved?.certificates ? "New certificates" : "Their certificates"} name="certificates" className="recipe" optional spellCheck={false} error={at("certificates")} hint="Only when your provider sent you a file with certificates. Paste all of it." />
      {other(go.error, "engine", "host", "port", "database", "user", "password", "recipe", "certificates") !== undefined && <Failed error={go.error} />}
      <div className="actions">{onCancel && <Button onClick={onCancel}>Cancel</Button>}<Button type="submit" kind="main" busy={go.isPending}>{saved ? "Save and test" : "Connect"}</Button></div>
    </form>
  );
}

function Beside() {
  return (
    <>
      <Address />
      <Aside title="Ask your provider for">
        <p>The server, the port and the name of the database. A user who can only read, with a password. That Harbor is let in, over an encrypted connection.</p>
      </Aside>
    </>
  );
}

/** Most databases answer only to addresses on a list. */
function Address() {
  // Whoever looks after the install answers a moment later, with a change or with why not.
  const [asked, setAsked] = useState(false);
  useEffect(() => { if (!asked) return; const t = setTimeout(() => setAsked(false), 60_000); return () => clearTimeout(t); }, [asked]);
  const q = useQuery({ queryKey: ["feeds", "address"], queryFn: () => ask(api.GET("/v1/connections/address")), refetchInterval: (x) => (x.state.data?.changing ? 15_000 : asked ? 3000 : false) });
  const may = useMay("settings.manage");
  const shared = useSession().data?.team;
  const [asking, setAsking] = useState(false);
  const fix = useDo((on: boolean, key) => sure(() => api.PUT("/v1/connections/address", { headers: key, body: { on } })), () => { setAsking(false); setAsked(true); });
  const a = q.data;
  if (!a) return null;
  let says: ReactNode = "Your provider has to let in the computer Harbor runs on.";
  if (shared && !a.address) says = "Harbor calls from a different address each time. If your provider only lets in known addresses, send files instead.";
  else if (a.changing) says = "AWS is changing the address. It takes up to half an hour.";
  else if (asked && !a.problem) says = "Harbor asked for the change. The answer comes within a minute.";
  else if (a.address) says = <>Your provider has to let in <strong>{a.address}</strong>.{a.can && " It goes away by itself two weeks after nothing uses it."}</>;
  else if (a.can) says = "Harbor calls from a different address each time. If your provider only lets in known addresses, Harbor needs one of its own.";
  return (
    <Aside title="Fixed address">
      <p>{says}</p>
      {a.problem && <p><Problem>{a.problem}</Problem></p>}
      {a.can && !a.changing && !(asked && !a.problem) && may && <p className="links"><TextButton onClick={() => setAsking(true)}>{a.address ? "Release address" : "Get an address"}</TextButton></p>}
      {asking && (
        <Dialog title={a.address ? "Release the address" : "Get an address"} onClose={() => setAsking(false)}>
          <p>{a.address ? "Harbor calls from other addresses again. If you want one later, it will not be the same." : <>AWS charges for it by the hour for as long as you have it. Harbor releases it by itself two weeks after nothing uses it. <a className="link" href="https://harborforclubs.com/docs/costs/#only-while-you-read-another-system" target="_blank" rel="noreferrer">What AWS charges for</a></>}</p>
          {fix.error !== null && <Failed error={fix.error} />}
          <div className="actions"><Button onClick={() => setAsking(false)}>Cancel</Button><Button kind="main" busy={fix.isPending} onClick={() => fix.mutate(!a.address)}>{a.address ? "Release address" : "Get address"}</Button></div>
        </Dialog>
      )}
    </Aside>
  );
}
