import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { useClock } from "../../club";
import { date, many, money } from "../../format";
import { Button, Failed, List, Problem, Section, TextButton, Tick } from "../../ui";
import { plainly } from "../plainly";
import { type Move, useDo } from "./use";
import { Why } from "./why";

type Apart = Schemas["PayersApart"];
const silent: Record<string, string> = { unclear: "not clear who pays", nobody: "its rows were refused", unread: "could not be read", missing: "not there" };
const stands: Record<string, string> = { ended: "it has ended", pending: "it has not begun", frozen: "it is frozen" };
const causes: Record<string, string> = { payer: "Who pays", price: "The price", currency: "The currency", starts: "The first day", frozen_there: "Frozen only in the import", frozen_here: "Frozen only in Harbor", ended: "Ended in the import", ends_here_only: "Ends only in Harbor", unclear: "Not clear in the import", nobody: "Billed by neither system", unread: "Not read in the import", missing: "Not in the import" };
const said = (side: Schemas["WhoPays"][], currency: string) => side.map((p) => `${p.payer} ${money(p.amount_minor, currency)}`).join(", ") || "nobody";
const differs = (a: Apart) => a.says.map((s) => causes[s] ?? s).join(", ");
const same = (a: Apart, b: Apart) => a.says.join() === b.says.join();
const unpaid = (a: Apart) => a.says[0] === "nobody";
const amount = (says: string[]) => (says.some((s) => ["price", "currency"].includes(s)) ? "amount" : "value");
const keep = (a?: Apart) => (!a ? "" : unpaid(a) ? "Mark as not billed" : `Keep Harbor's ${amount(a.says)}`);
const rowsOf = (a: Apart) => a.rows.map((r) => `${r.file}, line ${r.line}`).join(", ");
const here = (a: Apart) => (unpaid(a) ? "it is not here, so nobody pays" : stands[a.harbor_state] ?? said(a.harbor, a.currency));
const there = (a: Apart) => silent[a.says[0]!] ?? stands[a.import_state ?? ""] ?? said(a.import, a.import_currency ?? a.currency);

const change: Record<string, string> = { price: "Change the price", frozen_there: "Freeze it here too", frozen_here: "End the freeze", ended: "End it here too", ends_here_only: "Look at its last day", starts: "Look at its first day" };

/** Memberships for which Harbor would ask others, or for another amount, than the last complete import says. */
export function WhoPays({ move: m, turn }: { move: Move; turn?: string }) {
  const at = useClock();
  const q = useQuery({ queryKey: ["move", m.id, "who-pays", turn], queryFn: () => ask(api.GET("/v1/moves/{id}/who-pays", { params: { path: { id: m.id }, query: { turn } } })) });
  const [keys, setKeys] = useState<string[]>([]);
  const [why, setWhy] = useState(false);
  const [most, setMost] = useState(50);
  const say = useDo((reason: string, key) => sure(() => api.POST("/v1/moves/{id}/who-pays", { params: { path: { id: m.id } }, headers: key, body: { keys: picked.map((a) => a.key), reason, turn } })), () => { setWhy(false); setKeys([]); });
  const rows = q.data?.memberships ?? [];
  const picked = rows.filter((a) => !a.reason && keys.includes(a.key));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data || !rows.length) return null;
  const { compared_with: last, newer, old } = q.data;
  const open = rows.filter((a) => !a.reason).length;
  const first = picked[0], alike = first ? rows.filter((a) => !a.reason && same(a, first)) : [];
  const nobody = rows.filter((a) => !a.reason && unpaid(a)), about = first && unpaid(first);
  const shared = [...nobody.reduce((all, a) => all.set(a.cause ?? "", [...(all.get(a.cause ?? "") ?? []), a]), new Map<string, Apart[]>())].filter(([, of]) => of.length > 1).sort((a, b) => b[1].length - a[1].length);
  return (
    <Section title="Billing differences">
      <p>{open ? <Problem>Harbor and the last complete import do not agree on {many(open, "membership")}.</Problem> : "Each of these has a reason."} {open > 0 && "Correct each in Harbor, or keep what Harbor has and add a reason. Nobody is charged before that."}</p>
      {last && <p>Compared with <Link className="link" to={`/move/${last.id}`}>{last.name}</Link>, {last.time_known ? "made" : "which came"} on {at.moment(last.taken_at, m.club_id)}.{last.time_known && !last.refreshed && " That is when it was read. Your system does not say how new its data was."}</p>}
      {old && <p><Problem>{old}</Problem></p>}
      {newer.map((n) => (
        <p key={n.id}><Problem><Link className="link" to={`/move/${n.id}`}>{n.name}</Link> from {at.moment(n.taken_at, m.club_id)} is newer and is not compared. {n.why === "changes" ? "It holds only what changed. Send a complete export to compare it." : "It was not loaded. Load it to compare it."}</Problem></p>
      ))}
      {nobody.length > 0 && <p><Problem>{many(nobody.length, "membership")} of these would not be billed by either system.</Problem> Your current system is paid for {nobody.length === 1 ? "it, and its rows were" : "them, and their rows were"} refused, so Harbor does not have {nobody.length === 1 ? "it" : "them"}. Correct the files and load them again. What should stay out needs a reason for each membership.</p>}
      {shared.slice(0, 5).map(([what, of]) => <p key={what}><Problem>{of.length} have one cause: {plainly(what)}</Problem> That is most likely one thing to correct in your current system or in the files, and not {of.length}.</p>)}
      {q.data.skipped.map((s) => <p key={`${s.what} ${s.value}`}>{many(s.rows, "row")} {s.rows === 1 ? "was" : "were"} left out because {s.what} is "{s.value}"{s.priced > 0 && <Problem>, and {s.priced} of them {s.priced === 1 ? "has" : "have"} a price, {s.sums.map((x) => money(x.amount_minor, x.currency)).join(" and ")}{s.priced > 1 && " together"}</Problem>}.</p>)}
      <List headed label="Billing differences" first="Membership" rows={rows.slice(0, most)} id={(a) => a.key} name={(a) => (a.person_id ? <Link to={`/members/${a.person_id}`}>{a.payer}</Link> : a.payer)} sub={(a) => [a.plan, a.old_id && `number ${a.old_id}`, a.other_club && `at ${a.other_club}`, a.from && `from ${date(a.from)}`].filter(Boolean).join(", ")} columns={[
        { name: "What differs", wraps: true, cell: differs },
        { name: "Who pays how much", phone: true, wraps: true, cell: (a) => (
          <>
            <span className="line">In the import: {there(a)}</span>
            {unpaid(a) && a.prices.length > 0 && <span className="line">Its price: {a.prices.map((n) => money(n, a.currency)).join(" or ")}</span>}
            <span className="line">In Harbor: {here(a)}</span>
            {a.other_club && !a.reason && <span className="line">It belongs to {a.other_club}. {a.payer} pays at this club too, so this club is asked as well.</span>}
            {a.why && <span className="line">{rowsOf(a)}: {plainly(a.why)}</span>}
            {a.reason ? <small>{unpaid(a) ? "Not billed." : `Harbor's ${amount(a.says)} kept.`} {a.reason}, {a.reason_by}</small> : (
              <>
                {a.person_id && a.says.includes("payer") && <span className="line"><Link className="link" to={`/members/${a.person_id}/payments`}>Change who pays<span className="hidden"> for {a.payer}</span></Link></span>}
                {a.person_id && a.says.some((s) => change[s]) && <span className="line"><Link className="link" to={`/members/${a.person_id}`}>{change[a.says.find((s) => change[s])!]}<span className="hidden"> of {a.payer}</span></Link></span>}
                {a.rows.length > 0 && last && <span className="line"><Link className="link" to={`/move/${last.id}`}>See the refused rows<span className="hidden"> of {a.payer}{a.old_id && `, number ${a.old_id}`}</span></Link></span>}
                {unpaid(a) ? <TextButton onClick={() => { say.reset(); setKeys([a.key]); setWhy(true); }}>Mark as not billed<span className="hidden"> for {a.payer}{a.old_id && `, number ${a.old_id}`}</span></TextButton> : <Tick label={<>{keep(a)}<span className="hidden"> for {a.payer}, number {a.old_id}</span></>} disabled={Boolean(first) && !same(a, first!)} checked={keys.includes(a.key)} onChange={(e) => setKeys(e.target.checked ? [...keys, a.key] : keys.filter((k) => k !== a.key))} />}
              </>
            )}
          </>
        ) },
      ]} more={rows.length > most ? { busy: false, load: () => setMost(most + 100) } : undefined} />
      {picked.length > 0 && !about && (
        <div className="actions" role="group" aria-label="Chosen memberships">
          <Button onClick={() => { say.reset(); setWhy(true); }}>{keep(first)} for {many(picked.length, "membership")}</Button>
          {alike.length > picked.length && <TextButton onClick={() => setKeys(alike.slice(0, 1000).map((a) => a.key))}>Choose all {Math.min(alike.length, 1000)} with the same cause</TextButton>}
        </div>
      )}
      {why && picked.length > 0 && (
        <Why title={keep(first)} does={keep(first)} busy={say.isPending} error={say.error} hint="It is kept for each membership with your name, and counts until either side changes." onClose={() => { setWhy(false); if (about) setKeys([]); }} onSay={(reason) => say.mutate(reason, { onError: () => { q.refetch(); } })}>
          <p>{about ? `Harbor will not bill anybody for ${first!.plan} of ${first!.payer}. If it can be corrected, correct it in your current system and export again.${first!.other_club ? ` This counts for this club only. ${first!.other_club} is asked by itself.` : ""}` : picked.length === 1 ? `${first!.plan} of ${first!.payer} stays as Harbor has it: ${here(first!)}.` : `Harbor will charge these ${picked.length} memberships as it has them. What differs: ${differs(first!).toLowerCase()}.`}</p>
        </Why>
      )}
    </Section>
  );
}
