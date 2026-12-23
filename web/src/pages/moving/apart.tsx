import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { date, many, moment, money } from "../../format";
import { Button, Failed, List, Problem, Section, TextButton, Tick } from "../../ui";
import { type Move, useDo } from "./use";
import { Why } from "./why";

type Apart = Schemas["PayersApart"];
const silent: Record<string, string> = { unclear: "not clear who pays", nobody: "its rows were refused", unread: "could not be read", missing: "not there", ended: "it has ended" };
const causes: Record<string, string> = { payer: "Who pays", price: "The price", payer_and_price: "Who pays, and the price", currency: "The currency", ended: "Ended in the import", unclear: "Not clear in the import", nobody: "Billed by neither system", unread: "Not read in the import", missing: "Not in the import" };
const said = (side: Schemas["WhoPays"][], currency: string) => side.map((p) => `${p.payer} ${money(p.amount_minor, currency)}`).join(", ") || "nobody";
const what = (says?: string) => (says && ["price", "payer_and_price", "currency"].includes(says) ? "amount" : "value");
const keep = (says?: string) => (says === "nobody" ? "Mark as not billed" : `Keep Harbor's ${what(says)}`);
const kept = (says: string) => `Harbor's ${what(says)} kept`;
const here = (a: Apart) => (a.says === "nobody" ? "it is not here, so nobody pays" : said(a.harbor, a.currency));
const rowsOf = (a: Apart) => a.rows.map((r) => `${r.file}, line ${r.line}`).join(", ");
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
  const nobody = rows.filter((a) => !a.reason && a.says === "nobody");
  const shared = [...nobody.reduce((all, a) => all.set(a.cause ?? "", [...(all.get(a.cause ?? "") ?? []), a]), new Map<string, Apart[]>())].filter(([, of]) => of.length > 1).sort((a, b) => b[1].length - a[1].length);
  const cause = picked[0]?.says, same = rows.filter((a) => !a.reason && a.says === cause);
  return (
    <Section title="Billing differences">
      <p>{open ? <Problem>Harbor and the last complete import do not agree on {many(open, "membership")}.</Problem> : "Each of these has a reason."} {open > 0 && "Correct each in Harbor, or keep what Harbor has and add a reason. Nobody is charged before that."}</p>
      {last && <p>Compared with <Link className="link" to={`/move/${last.id}`}>{last.name}</Link>, from {moment(last.taken_at)}.</p>}
      {newer.map((n) => (
        <p key={n.id}><Problem><Link className="link" to={`/move/${n.id}`}>{n.name}</Link> from {moment(n.taken_at)} is newer and is not compared. {n.why === "changes" ? "It holds only what changed. Send a complete export to compare it." : "It was not loaded. Load it to compare it."}</Problem></p>
      ))}
      {nobody.length > 0 && <p><Problem>{many(nobody.length, "membership")} of these would not be billed by either system.</Problem> Your current system is paid for {nobody.length === 1 ? "it, and its rows were" : "them, and their rows were"} refused, so Harbor does not have {nobody.length === 1 ? "it" : "them"}. Correct the files and load them again. What should stay out needs a reason for each membership.</p>}
      {shared.slice(0, 5).map(([what, of]) => <p key={what}><Problem>{of.length} have one cause: {what}</Problem> That is most likely one thing to correct in your current system or in the files, and not {of.length}.</p>)}
      {q.data.skipped.map((s) => <p key={`${s.what} ${s.value}`}>{many(s.rows, "row")} {s.rows === 1 ? "was" : "were"} left out because {s.what} is "{s.value}"{s.priced > 0 && <Problem>, and {s.priced} of them {s.priced === 1 ? "has" : "have"} a price, {s.sums.map((x) => money(x.amount_minor, x.currency)).join(" and ")}{s.priced > 1 && " together"}</Problem>}.</p>)}
      <List label="Billing differences" first="Membership" rows={rows.slice(0, most)} id={(a) => a.key} name={(a) => (a.person_id ? <Link to={`/members/${a.person_id}`}>{a.payer}</Link> : a.payer)} sub={(a) => [a.plan, a.old_id && `number ${a.old_id}`, a.from && `from ${date(a.from)}`].filter(Boolean).join(", ")} columns={[
        { name: "What differs", cell: (a) => causes[a.says] ?? a.says },
        { name: "Who pays how much", phone: true, wraps: true, cell: (a) => (
          <>
            <span className="line">In the import: {there(a)}</span>
            {a.says === "nobody" && a.prices.length > 0 && <span className="line">Its price: {a.prices.map((n) => money(n, a.currency)).join(" or ")}</span>}
            <span className="line">In Harbor: {here(a)}</span>
            {a.why && <span className="line">{rowsOf(a)}: {a.why}</span>}
            {a.reason ? <small>{a.says === "nobody" ? "Not billed." : `${kept(a.says)}.`} {a.reason}, {a.reason_by}</small> : (
              <>
                {a.person_id && ["payer", "payer_and_price"].includes(a.says) && <span className="line"><Link className="link" to={`/members/${a.person_id}/payments`}>Change who pays<span className="hidden"> for {a.payer}</span></Link></span>}
                {a.person_id && ["price", "payer_and_price"].includes(a.says) && <span className="line"><Link className="link" to={`/members/${a.person_id}`}>Change the price<span className="hidden"> of {a.payer}</span></Link></span>}
                {a.rows.length > 0 && last && <span className="line"><Link className="link" to={`/move/${last.id}`}>See the refused rows<span className="hidden"> of {a.payer}{a.old_id && `, number ${a.old_id}`}</span></Link></span>}
                {a.says === "nobody" ? <TextButton onClick={() => { say.reset(); setKeys([a.key]); setWhy(true); }}>Mark as not billed<span className="hidden"> for {a.payer}{a.old_id && `, number ${a.old_id}`}</span></TextButton> : <Tick label={<>{keep(a.says)}<span className="hidden"> for {a.payer}, number {a.old_id}</span></>} disabled={Boolean(cause) && a.says !== cause} checked={keys.includes(a.key)} onChange={(e) => setKeys(e.target.checked ? [...keys, a.key] : keys.filter((k) => k !== a.key))} />}
              </>
            )}
          </>
        ) },
      ]} more={rows.length > most ? { busy: false, load: () => setMost(most + 100) } : undefined} />
      {picked.length > 0 && cause !== "nobody" && (
        <div className="actions" role="group" aria-label="Chosen memberships">
          <Button onClick={() => { say.reset(); setWhy(true); }}>{keep(cause)} for {many(picked.length, "membership")}</Button>
          {same.length > picked.length && <TextButton onClick={() => setKeys(same.slice(0, 1000).map((a) => a.key))}>Choose all {Math.min(same.length, 1000)} with the same cause</TextButton>}
        </div>
      )}
      {why && picked.length > 0 && (
        <Why title={keep(cause)} does={keep(cause)} busy={say.isPending} error={say.error} hint="It is kept for each membership with your name, and counts until either side changes." onClose={() => { setWhy(false); if (cause === "nobody") setKeys([]); }} onSay={(reason) => say.mutate(reason, { onError: () => { q.refetch(); } })}>
          <p>{cause === "nobody" ? `Harbor will not bill anybody for ${picked[0]!.plan} of ${picked[0]!.payer}${picked[0]!.prices.length ? `, ${picked[0]!.prices.map((n) => money(n, picked[0]!.currency)).join(" or ")}` : ""}. If it can be corrected, correct it in your current system and export again.` : picked.length === 1 ? `Harbor will charge ${here(picked[0]!)} for ${picked[0]!.plan}.` : `Harbor will charge these ${picked.length} memberships as it has them. What differs: ${causes[cause!]?.toLowerCase() ?? cause}.`}</p>
        </Why>
      )}
    </Section>
  );
}
