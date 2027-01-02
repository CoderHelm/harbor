import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../api";
import { count, many, money } from "../format";
import { may, useSession } from "../session";
import { Area, Button, Choose, Dialog, Failed, List, MoneyField, Problem, Section, TextButton } from "../ui";
import { failure, other, useDo } from "./moving/use";
import { plainly } from "./plainly";

type Lost = Schemas["BalanceOut"];
const amount = (minor: number, currency: string) => `${money(Math.abs(minor), currency)} ${minor < 0 ? "in credit" : "owed"}`;
const said = (b: Lost) => (b.amount_minor == null ? (b.amount_text ? `"${b.amount_text}", which cannot be read` : "No amount that can be read") : amount(b.amount_minor, b.currency));
const where = (b: Lost) => `${b.file.includes(".") ? b.file : `${b.file}.csv`}, line ${count(b.line)}`;
const decided: Record<string, string> = { again: "To be loaded again.", by_hand: "Entered by hand.", left_out: "Left out." };

/** Balances that an import could not bring. The switch waits until each has an answer. */
export function LostBalances({ import: i }: { import: Schemas["Import"] }) {
  const q = useQuery({ queryKey: ["imports", "balances", i.id], queryFn: () => ask(api.GET("/v1/imports/{id}/balances", { params: { path: { id: i.id } } })) });
  const can = may(useSession().data, ["billing.write"]);
  const [about, setAbout] = useState<Lost>();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  const rows = q.data ?? [];
  if (!rows.length) return null;
  const open = rows.filter((b) => b.open), credit = open.some((b) => b.amount_minor == null || b.amount_minor < 0);
  const causes = [...rows.reduce((all, b) => all.set(b.cause, [...(all.get(b.cause) ?? []), b]), new Map<string, Lost[]>())];
  return (
    <div id="balances">
      <Section title="Balances not imported">
        <p>
          {open.length ? <><Problem>{many(open.length, "balance")} {open.length === 1 ? "waits" : "wait"} for a decision, and the club cannot switch before that.</Problem> A lost credit would charge somebody too much, and nobody would ask for a lost debt.{credit && " Harbor charges nobody whose credit may be missing."}</> : "Somebody has decided about each of these."}
          {open.length > 0 && !can && " Somebody who may change bills has to decide."}
        </p>
        {causes.map(([cause, of]) => (
          <div key={cause}>
            <h3>{plainly(cause)}</h3>
            <List headed label={plainly(cause)} first="Who" rows={of} id={(b) => b.id} name={(b) => (b.person_id ? <Link to={`/members/${b.person_id}`}>{b.payer}</Link> : b.payer)} sub={(b) => <>{[b.club ?? "Its club is not in Harbor", where(b)].join(", ")}<span className="on-phone">In the file: {said(b)}</span></>} columns={[
              { name: "In the file", wraps: true, cell: said },
              { name: "In Harbor", wraps: true, cell: (b) => (b.harbor_minor == null ? "Nothing" : b.harbor_minor === 0 ? money(0, b.club_currency ?? b.currency) : amount(b.harbor_minor, b.club_currency ?? b.currency)) },
              { name: "Decision", phone: true, wraps: true, cell: (b) => (
                <>
                  {b.decision && <span className="line">{b.open ? <Problem>{b.decision === "again" ? "Waits for the corrected file." : "Harbor has another amount now."}</Problem> : decided[b.decision]} <small>{b.reason}, {b.decided_by}</small></span>}
                  {can && (b.open || b.decision !== "by_hand") && <TextButton onClick={() => setAbout(b)}>{b.decision ? "Change it" : "Decide"}<span className="hidden"> about the balance of {b.payer}, {where(b)}</span></TextButton>}
                </>
              ) },
            ]} />
          </div>
        ))}
      </Section>
      {about && <Decide key={about.id} id={i.id} about={about} onClose={() => setAbout(undefined)} />}
    </div>
  );
}

const does: Record<string, string> = { again: "Import again", by_hand: "Enter manually", left_out: "Leave out" };

function Decide({ id, about: b, onClose }: { id: string; about: Lost; onClose: () => void }) {
  const [what, setWhat] = useState("again"), [reason, setReason] = useState("");
  const [minor, setMinor] = useState<number | null>(b.amount_minor == null ? null : Math.abs(b.amount_minor));
  const [side, setSide] = useState(b.amount_minor == null ? "" : b.amount_minor < 0 ? "credit" : "owed");
  const known = Boolean(b.club_currency && (b.person_id || b.company_id));
  const hand = what === "by_hand", signed = minor && side ? (side === "credit" ? -minor : minor) : null;
  const say = useDo((_: void, key) => sure(() => api.POST("/v1/imports/{id}/balances/{balance}", { params: { path: { id, balance: b.id } }, headers: key, body: { decision: what, amount_minor: hand ? signed : null, reason: reason.trim() } })), onClose);
  const send = (e: FormEvent) => { e.preventDefault(); say.mutate(); };
  return (
    <Dialog title={`The balance of ${b.payer}`} onClose={onClose}>
      <form onSubmit={send}>
        <p>{said(b)}, {where(b)}. {plainly(b.why)}</p>
        <fieldset>
          <legend>Decision</legend>
          {Object.entries(does).map(([key, word]) => <label key={key} className="tick"><input type="radio" name="what" checked={what === key} disabled={key === "by_hand" && !known} onChange={() => setWhat(key)} />{word}</label>)}
        </fieldset>
        {what === "again" && <p>Correct it in your current system or in the file, and send the files again. The club cannot switch before it has come in.</p>}
        {what === "left_out" && <p>{b.amount_minor == null ? "Harbor asks nobody for it, and gives nobody credit for it." : b.amount_minor < 0 ? `${b.payer} does not get this credit in Harbor.` : `Harbor does not ask ${b.payer} for this.`}</p>}
        {!known && <p>It cannot be entered by hand, because {b.club_currency ? "whoever it is of" : "its club"} is not in Harbor.</p>}
        {hand && known && (
          <>
            {b.harbor_minor != null && b.harbor_minor !== 0 && <p><Problem>Harbor already has {amount(b.harbor_minor, b.club_currency!)} from another row.</Problem> Enter both together. What you enter takes its place.</p>}
            <Choose label="Which way" required value={side} onChange={(e) => setSide(e.target.value)}><option value="">Choose</option><option value="owed">They owe the club</option><option value="credit">They have credit</option></Choose>
            <MoneyField label="All of it" currency={b.club_currency!} value={minor} onChange={setMinor} error={failure(say.error, "amount_minor")} hint="It becomes the opening balance of this payer at this club." />
          </>
        )}
        <Area label="Why" hint="It is kept with your name." required maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} error={failure(say.error, "reason")} />
        {other(say.error, "reason", "amount_minor") !== undefined && <Failed error={say.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending} disabled={!reason.trim() || (hand && !signed)}>{does[what]}</Button></div>
      </form>
    </Dialog>
  );
}
