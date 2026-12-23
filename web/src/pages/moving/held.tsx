import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { count, date, many, money, today } from "../../format";
import { Area, Button, DateField, Effect, Failed, Finish, List, Problem, Section, TextButton, Tick } from "../../ui";
import { addDays } from "../../ui/dates";
import { failure, type Move, type Turn, useDo } from "./use";
import { Why } from "./why";

type Payer = Schemas["OffPayer"];
const ways: Record<string, string> = { bank: "Bank account", card: "Card" };

export const usePayers = (move: string, turn: string) => useQuery({ queryKey: ["move", move, "off", turn], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/payers", { params: { path: { id: move, turn } } })) });
const heldOf = (payers?: Payer[]) => (payers ?? []).filter((p) => p.held);

/** How many Harbor bills nothing yet, and what that comes to. Nothing when there are none. */
export function HeldNow({ move, turn }: { move: string; turn: string }) {
  const held = heldOf(usePayers(move, turn).data);
  if (!held.length) return null;
  const sum = held.reduce((n, p) => n + p.held_minor, 0);
  return <p><Problem>{many(held.length, "payer")} {held.length === 1 ? "is" : "are"} billed nothing yet, because a payment in your current system may still be on its way. {money(sum, held[0]!.currency)} has fallen due for them so far.</Problem></p>;
}

/** Asked while letting Harbor charge, for payers of whom nobody has said how their last payment ended. */
export function LastOnes({ payers, value, onChange, error }: { payers: Payer[]; value: string; onChange: (text: string) => void; error?: string }) {
  const unsaid = payers.filter((p) => p.last_charge === "not_said").length;
  if (!unsaid) return null;
  return (
    <Area label={`How you know that the last payment there has ended for ${many(unsaid, "payer")}`} optional maxLength={500} value={value} onChange={(e) => onChange(e.target.value)} error={error}
      hint="A bank can send a payment back weeks later. Leave this empty, and Harbor bills them nothing until somebody has said it. The others do not wait." />
  );
}

/** Payers whose last payment in the current system may still come back. They stay here until that has ended. */
export function Held({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = usePayers(m.id, t.id);
  const [chosen, setChosen] = useState<string[]>([]);
  const [most, setMost] = useState(20);
  const [asking, setAsking] = useState<"ended" | "ends">();
  const [until, setUntil] = useState<string | null>(null);
  const say = useDo((body: Schemas["LastCharge"], key) => sure(() => api.PUT("/v1/moves/{id}/turns/{turn}/last-charges", { params: { path: { id: m.id, turn: t.id } }, headers: key, body })), () => { setAsking(undefined); setChosen([]); });
  const held = heldOf(q.data), picked = held.filter((p) => chosen.includes(p.id));
  if (!held.length) return null;
  const all = picked.length === held.length;
  const flip = (id: string) => setChosen(chosen.includes(id) ? chosen.filter((c) => c !== id) : [...chosen, id]);
  const start = (how: "ended" | "ends") => { say.reset(); setUntil(null); setAsking(how); };
  const whose = picked.length === 1 ? picked[0]!.name : many(picked.length, "payer");
  return (
    <Section title="Last payment still open" aside={<TextButton onClick={() => setChosen(all ? [] : held.map((p) => p.id))}>{all ? "Choose none" : `Choose all ${count(held.length)}`}</TextButton>}>
      <p>Look each of them up in your current system or with its payment provider. Harbor bills them from the day after their last payment there has ended.</p>
      <List
        headed label="Last payment still open" first="Payer" rows={held.slice(0, most)} id={(p) => p.id} name={(p) => <Tick label={p.name} checked={chosen.includes(p.id)} onChange={() => flip(p.id)} />}
        sub={(p) => p.old_id && `Number ${p.old_id}`} more={held.length > most ? { busy: false, load: () => setMost(most + 100) } : undefined}
        columns={[
          { name: "Paid there by", cell: (p) => (p.pays_by ? ways[p.pays_by] ?? p.pays_by : "Not known") },
          { name: "Due so far", right: true, cell: (p) => money(p.held_minor, p.currency) },
          { name: "Last payment there", phone: true, wraps: true, cell: (p) => <>{p.until ? `Ends on ${date(p.until)}` : <Problem>Still open</Problem>}{p.reason && <small>{p.reason}</small>}</> },
          { name: "Member", quiet: true, right: true, cell: (p) => p.person_id && <Link className="link" to={`/members/${p.person_id}`}>Open<span className="hidden"> {p.name}</span></Link> },
        ]}
      />
      {picked.length > 0 && <Finish actions={<><Button onClick={() => setChosen([])}>Clear</Button><Button onClick={() => start("ends")}>Still on its way</Button><Button kind="blue" onClick={() => start("ended")}>It has ended</Button></>}>{many(picked.length, "payer")} chosen</Finish>}
      {asking && (
        <Why title={asking === "ended" ? "Their last payment there has ended" : "Their last payment there is on its way"} label="How you know" does={asking === "ended" ? "It has ended" : "Keep them waiting"} blue={asking === "ended"} busy={say.isPending} error={failure(say.error, "until") ? undefined : say.error}
          onClose={() => setAsking(undefined)} onSay={(reason) => say.mutate({ payers: picked.map((p) => p.id), settled: asking === "ended", until: asking === "ends" ? until : null, reason }, { onError: () => { q.refetch(); } })}>
          <Effect>
            {asking === "ended"
              ? <><p>Harbor may bill {whose} from now on, also what has fallen due so far.</p><p><Problem>If a payment there is still collected, that person pays twice.</Problem></p></>
              : <p>Harbor bills {whose} nothing until then. What falls due is kept, and no day is lost.</p>}
          </Effect>
          {asking === "ends" && <DateField label="It will have ended on" optional hint="Leave it empty when nobody knows yet." value={until} onChange={setUntil} min={today()} max={addDays(today(), 90)} error={failure(say.error, "until")} />}
        </Why>
      )}
      {q.error && <Failed error={q.error} again={() => q.refetch()} />}
    </Section>
  );
}
