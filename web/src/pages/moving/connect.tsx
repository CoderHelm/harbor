import { useState } from "react";
import { Link } from "react-router";
import api, { sure } from "../../api";
import { ago, moment } from "../../format";
import { Button, Dialog, Facts, Failed, Problem, Section, TextButton } from "../../ui";
import { useApp } from "./apps";
import { useConnection } from "./database";
import { type Move, useDo } from "./use";

/** How the current system's database is read: by Harbor itself, or by a program where the database already lets it in, with a key that can only hand over files. */
export function Connect({ move: m, source, minutes }: { move: Move; source: string; minutes?: number }) {
  const [open, setOpen] = useState(false);
  const c = useConnection(source).data, app = useApp(source).data;
  if (app) {
    return (
      <Section title={`From ${app.name}`} aside={<Link to={`/move/club/${m.id}/files/app`}>Open</Link>}>
        <Facts rows={[["Harbor reads", app.keeps ? "By itself" : "Not by itself"], ["Last read", app.read_at && `${moment(app.read_at)}, ${ago(app.read_at)}`], ["Problem", app.problem && <Problem key="p">{app.problem}</Problem>]]} />
      </Section>
    );
  }
  return (
    <>
    {!c && (
      <Section title="From the app you use today" aside={<Link to={`/move/club/${m.id}/files/app`}>Pick your app</Link>}>
        <p>Find it in the list and paste its key. Harbor tries it first and loads nothing before you say so.</p>
      </Section>
    )}
    <Section title="From its database" aside={<Link to={`/move/club/${m.id}/files/database`}>{c ? "Open" : "Connect the database"}</Link>}>
      {c ? (
        <Facts rows={[["Server", c.host], ["Harbor reads", c.keeps ? "By itself" : "Not by itself"], ["Last read", c.read_at && `${moment(c.read_at)}, ${ago(c.read_at)}`], ["Problem", c.problem && <Problem key="p">{c.problem}</Problem>]]} />
      ) : (
        <p>Type in the connection once and nobody makes files. Harbor reads everything there by itself, and only reads.{minutes !== undefined && <> If your provider only lets in a computer of yours, <TextButton onClick={() => setOpen(true)}>set up the reader</TextButton> there.</>}</p>
      )}
      {open && minutes !== undefined && <Reader source={source} minutes={minutes} onClose={() => setOpen(false)} />}
    </Section>
    </>
  );
}

function Reader({ source, minutes, onClose }: { source: string; minutes: number; onClose: () => void }) {
  const [key, setKey] = useState<string>();
  const make = useDo((_: void, once) => sure(() => api.POST("/v1/feeds/{source}/key", { params: { path: { source } }, headers: once })), (made) => setKey(made.key ?? undefined));
  const every = minutes % 60 === 0 ? `${minutes / 60}h` : `${minutes}m`;
  return (
    <Dialog title="Set up the reader" onClose={onClose} wide>
      {key ? (
        <>
          <p>Copy this now. The key is not shown again.</p>
          <pre className="letter" tabIndex={0} aria-label="Commands">{`export HARBOR_URL=${window.location.origin}\nexport HARBOR_KEY=${key}\nharbor bring --recipe ${source}.toml --every ${every}`}</pre>
          <p>It asks for the address, the name, the user and the password of the database, and says what it found. The password stays on that computer.</p>
          <div className="actions"><Button kind="main" onClick={onClose}>Done</Button></div>
        </>
      ) : (
        <>
          <p>The reader needs a key of its own. The key can hand over files from {source} and do nothing else. A key made before stops working.</p>
          <p>It also needs a recipe, which says where things are in that database. When you have none, <code>harbor recipe</code> writes a first one for you to correct.</p>
          {make.error !== null && <Failed error={make.error} />}
          <div className="actions"><Button onClick={onClose}>Cancel</Button><Button kind="main" busy={make.isPending} onClick={() => make.mutate()}>Make a key</Button></div>
        </>
      )}
    </Dialog>
  );
}
