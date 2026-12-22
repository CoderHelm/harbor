import { useState } from "react";
import api, { sure } from "../../api";
import { Button, Dialog, Failed, Section, TextButton } from "../../ui";
import { useDo } from "./use";

/** How the current system's database is read: a program where the database already lets it in, with a key that can only hand over files. */
export function Connect({ source, minutes }: { source: string; minutes: number }) {
  const [open, setOpen] = useState(false);
  return (
    <Section title="From its database" aside={<TextButton onClick={() => setOpen(true)}>Set up the reader</TextButton>}>
      <p>Harbor's reader takes everything from the current system's database, so nobody makes files. It runs on a computer the database already lets in, and only reads.</p>
      {open && <Reader source={source} minutes={minutes} onClose={() => setOpen(false)} />}
    </Section>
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
