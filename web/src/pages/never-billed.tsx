import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { once, type Schemas, sure } from "../api";
import { date, many, money } from "../format";
import { Button, Dialog, Failed, Field, List, Problem, Section, TextButton, Tick } from "../ui";
import { failure, other } from "./moving/use";

/** Memberships that began long ago and that nobody was billed for, by the files. A person has to say that it is so. */
export function NeverBilled({ import: i }: { import: Schemas["Import"] }) {
  const [ids, setIds] = useState<string[]>([]);
  const [saying, setSaying] = useState(false);
  const rows = i.never_billed, picked = rows.filter((m) => ids.includes(m.id));
  if (!rows.length) return null;
  return (
    <Section title="Never billed">
      <p><Problem>{many(i.never_billed_count, "membership")} began more than a month ago, and your files say that nobody was ever billed for {i.never_billed_count === 1 ? "it" : "them"}.</Problem> Harbor would start to bill. If somebody has paid, send the last day already billed instead.</p>
      {i.state === "done" && <p>These did not come in. Once you have said it, send your files again.</p>}
      <List headed label="Never billed" first="Who pays" rows={rows} id={(m) => m.id} name={(m) => m.payer} sub={(m) => `Number ${m.id}`} columns={[
        { name: "Since", phone: true, cell: (m) => date(m.starts_on) },
        { name: "Price", cell: (m) => money(m.amount_minor, m.currency) },
        { name: "Never billed", phone: true, cell: (m) => <Tick label={<>Never billed<span className="hidden"> to {m.payer}, number {m.id}</span></>} checked={ids.includes(m.id)} onChange={(e) => setIds(e.target.checked ? [...ids, m.id] : ids.filter((x) => x !== m.id))} /> },
      ]} />
      {i.never_billed_count > rows.length && <p className="quiet">The first {rows.length} are shown. The next ones come when these are answered.</p>}
      <p role="group" aria-label="Chosen memberships">
        {picked.length > 0 && <><Button onClick={() => setSaying(true)}>Say that {many(picked.length, "membership")} {picked.length === 1 ? "was" : "were"} never billed</Button>{" "}</>}
        {picked.length < rows.length && rows.length > 1 && <TextButton onClick={() => setIds(rows.map((m) => m.id))}>Choose all {rows.length}</TextButton>}
      </p>
      {saying && <Say id={i.id} memberships={picked} onClose={() => setSaying(false)} onSaid={() => { setSaying(false); setIds([]); }} />}
    </Section>
  );
}

function Say({ id, memberships, onClose, onSaid }: { id: string; memberships: Schemas["NeverBilled"][]; onClose: () => void; onSaid: () => void }) {
  const client = useQueryClient();
  const [key] = useState(once);
  const [name, setName] = useState("");
  const say = useMutation({
    mutationFn: () => sure(() => api.POST("/v1/imports/{id}/never-billed", { params: { path: { id } }, headers: key, body: { name: name.trim(), memberships: memberships.map((m) => m.id) } })),
    onSuccess: (i) => { client.setQueryData(["import", id], i); for (const k of ["move", "moves"]) client.invalidateQueries({ queryKey: [k] }); onSaid(); },
  });
  const send = (e: FormEvent) => { e.preventDefault(); say.mutate(); };
  return (
    <Dialog title="Never billed" onClose={onClose}>
      <form onSubmit={send}>
        <p>{memberships.length === 1 ? `Nobody was ever billed for the membership of ${memberships[0]!.payer}.` : `Nobody was ever billed for these ${memberships.length} memberships.`} Harbor bills what falls due for {memberships.length === 1 ? "it" : "them"} once it runs the payments of the club.</p>
        <Field label="Your name" hint="It is kept with each membership, with the day and with who is signed in." required maxLength={200} autoComplete="name" value={name} onChange={(e) => setName(e.target.value)} error={failure(say.error, "name")} />
        {other(say.error, "name") !== undefined && <Failed error={say.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending} disabled={!name.trim()}>Never billed</Button></div>
      </form>
    </Dialog>
  );
}
