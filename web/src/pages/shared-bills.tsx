import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { once, type Schemas, sure } from "../api";
import { ago } from "../format";
import { Button, Dialog, Failed, Field, Problem, Section } from "../ui";
import { failure, other } from "./moving/use";

/** Whether some bills are paid by several payers, when the files do not say it. */
export function SharedBills({ import: i }: { import: Schemas["Import"] }) {
  const [saying, setSaying] = useState(false);
  const told = i.shared_bills;
  if (!told || ["file", "nothing", "changes"].includes(told.said)) return null;
  const said = told.nobody_shares;
  const file = <span className="code">membership_payers.csv</span>;
  return (
    <Section title="Shared bills">
      {told.against.length > 0 ? (
        <>
          <p><Problem>Some bills were paid by more than one payer</Problem>, but no file says who pays what. Send {file} with the rest of your files.</p>
          <p className="quiet">Seen at {told.against.slice(0, 5).join(", ")}{told.against.length > 5 && ` and ${told.against.length - 5} more`}.</p>
        </>
      ) : told.said === "before" ? (
        <p><Problem>{file} is missing</Problem>. It came with an earlier delivery. Send all files again, with this one.</p>
      ) : said ? (
        <p>{said.name} wrote that nobody shares a bill, {ago(said.said_at)}. {said.signed_in} was signed in.</p>
      ) : (
        <>
          <p>Your files do not say if a bill is shared, for example between two parents or with an employer. If some are, send {file}. If none are, write it here. A club can only switch once this is known.</p>
          <div className="actions"><Button onClick={() => setSaying(true)}>Nobody shares a bill</Button></div>
        </>
      )}
      {saying && <Say id={i.id} onClose={() => setSaying(false)} />}
    </Section>
  );
}

function Say({ id, onClose }: { id: string; onClose: () => void }) {
  const client = useQueryClient();
  const [key] = useState(once);
  const [name, setName] = useState("");
  const say = useMutation({
    mutationFn: () => sure(() => api.POST("/v1/imports/{id}/nobody-shares", { params: { path: { id } }, headers: key, body: { name: name.trim() } })),
    onSuccess: (i) => { client.setQueryData(["import", id], i); for (const k of ["move", "moves"]) client.invalidateQueries({ queryKey: [k] }); onClose(); },
  });
  const send = (e: FormEvent) => { e.preventDefault(); say.mutate(); };
  return (
    <Dialog title="Nobody shares a bill" onClose={onClose}>
      <form onSubmit={send}>
        <p>Harbor will bill the whole price of every membership to one payer. This counts for every club that comes from this system.</p>
        <Field label="Your name" hint="It is kept with the day and with who is signed in." required maxLength={200} autoComplete="name" value={name} onChange={(e) => setName(e.target.value)} error={failure(say.error, "name")} />
        {other(say.error, "name") !== undefined && <Failed error={say.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending} disabled={!name.trim()}>Nobody shares a bill</Button></div>
      </form>
    </Dialog>
  );
}
