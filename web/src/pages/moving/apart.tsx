import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { date, many, money } from "../../format";
import { Button, Failed, List, Problem, Section, TextButton, Tick } from "../../ui";
import { type Move, useDo } from "./use";
import { Why } from "./why";

type Apart = Schemas["PayersApart"];
const silent: Record<string, string> = { unclear: "not clear who pays", nobody: "not clear who pays", unread: "could not be read", missing: "not there", ended: "it has ended" };
const causes: Record<string, string> = { payer: "Who pays", price: "The price", payer_and_price: "Who pays, and the price", currency: "The currency", ended: "Ended in the import", unclear: "Not clear in the import", nobody: "Nobody would be billed", unread: "Not read in the import", missing: "Not in the import" };
const said = (side: Schemas["WhoPays"][], currency: string) => side.map((p) => `${p.payer} ${money(p.amount_minor, currency)}`).join(", ") || "nobody";
const here = (a: Apart) => (a.says === "nobody" ? "it is not here, so nobody pays" : said(a.harbor, a.currency));
const there = (a: Apart) => silent[a.says] ?? said(a.import, a.import_currency ?? a.currency);

/** Memberships for which Harbor would ask others, or for another amount, than the last complete import says. */
export function WhoPays({ move: m, turn }: { move: Move; turn?: string }) {
  const q = useQuery({ queryKey: ["move", m.id, "who-pays", turn], queryFn: () => ask(api.GET("/v1/moves/{id}/who-pays", { params: { path: { id: m.id }, query: { turn } } })) });
  const [keys, setKeys] = useState<string[]>([]);
  const [why, setWhy] = useState(false);
  const [most, setMost] = useState(50);
  const say = useDo((reason: string, key) => sure(() => api.POST("/v1/moves/{id}/who-pays", { params: { path: { id: m.id } }, headers: key, body: { keys: picked.map((a) => a.key), reason, turn } })), () => { setWhy(false); setKeys([]); });
  const rows = q.data?.memberships ?? [];
  const picked = rows.filter((a) => !a.reason && keys.includes(a.key));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data || !rows.length) return null;
  const { compared_with: last, newer } = q.data;
  const open = rows.filter((a) => !a.reason).length;
  const cause = picked[0]?.says, same = rows.filter((a) => !a.reason && a.says === cause);
  return (
    <Section title="Who pays how much is not the same">
      <p>{open ? <Problem>Harbor and the last complete import do not agree on {many(open, "membership")}.</Problem> : "Somebody has said for each of these that Harbor is right."} {open > 0 && "Set each right in Harbor or in the files, or say why Harbor is right. Nobody is charged before that."}</p>
      {last && <p>Compared with <Link className="link" to={`/move/${last.id}`}>{last.name}</Link>, made on {date(last.taken_at)}.</p>}
      {newer.map((n) => (
        <p key={n.id}><Problem><Link className="link" to={`/move/${n.id}`}>{n.name}</Link> of {date(n.taken_at)} is newer and is not compared. {n.why === "changes" ? "It holds only what changed. Send a complete export to compare it." : "It was not loaded. Load it to compare it."}</Problem></p>
      ))}
      <List label="Who pays how much is not the same" first="Membership" rows={rows.slice(0, most)} id={(a) => a.key} name={(a) => (a.person_id ? <Link to={`/members/${a.person_id}`}>{a.payer}</Link> : a.payer)} sub={(a) => `${a.plan}, number ${a.old_id}, from ${date(a.from)}`} columns={[
        { name: "What differs", cell: (a) => causes[a.says] ?? a.says },
        { name: "Who pays how much", phone: true, wraps: true, cell: (a) => (
          <>
            <span className="line">In the import: {there(a)}</span>
            <span className="line">In Harbor: {here(a)}</span>
            {a.reason ? <small>Harbor is right. {a.reason}, {a.reason_by}</small> : (
              <>
                {a.person_id && ["payer", "payer_and_price"].includes(a.says) && <span className="line"><Link className="link" to={`/members/${a.person_id}/payments`}>Change who pays<span className="hidden"> for {a.payer}</span></Link></span>}
                {a.person_id && ["price", "payer_and_price"].includes(a.says) && <span className="line"><Link className="link" to={`/members/${a.person_id}`}>Change the price<span className="hidden"> of {a.payer}</span></Link></span>}
                {a.says === "nobody" && last && <span className="line"><Link className="link" to={`/move/${last.id}`}>See the refused rows<span className="hidden"> of {a.payer}, number {a.old_id}</span></Link></span>}
                <Tick label={<>Harbor is right<span className="hidden"> about {a.payer}, number {a.old_id}</span></>} disabled={Boolean(cause) && a.says !== cause} checked={keys.includes(a.key)} onChange={(e) => setKeys(e.target.checked ? [...keys, a.key] : keys.filter((k) => k !== a.key))} />
              </>
            )}
          </>
        ) },
      ]} more={rows.length > most ? { busy: false, load: () => setMost(most + 100) } : undefined} />
      {picked.length > 0 && (
        <p role="group" aria-label="Chosen memberships">
          <Button onClick={() => { say.reset(); setWhy(true); }}>Say why Harbor is right about {many(picked.length, "membership")}</Button>{" "}
          {same.length > picked.length && <TextButton onClick={() => setKeys(same.slice(0, 1000).map((a) => a.key))}>Choose all {Math.min(same.length, 1000)} with the same cause</TextButton>}
        </p>
      )}
      {why && picked.length > 0 && (
        <Why title="Harbor is right" does="Harbor is right" busy={say.isPending} error={say.error} hint="It is kept for each membership with your name, and counts until either side changes." onClose={() => setWhy(false)} onSay={(reason) => say.mutate(reason, { onError: () => { q.refetch(); } })}>
          <p>{cause === "nobody" ? `Nobody will be billed for ${picked.length === 1 ? picked[0]!.plan : `these ${picked.length} memberships`}.` : picked.length === 1 ? `Harbor will charge ${here(picked[0]!)} for ${picked[0]!.plan}.` : `Harbor will charge these ${picked.length} memberships as it has them. What differs: ${causes[cause!]?.toLowerCase() ?? cause}.`}</p>
        </Why>
      )}
    </Section>
  );
}
