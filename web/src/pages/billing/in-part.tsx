import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { date, money, monthName, soon } from "../../format";
import { Area, Button, Dialog, List, MoneyField, Problem, Section, toast } from "../../ui";
import { useSettled } from "../memberships/data";
import { useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Waits = Schemas["BilledInPart"];

const rights = ["billing.read", "billing.write"];
const who = (p: { payer?: string | null }) => p.payer ?? "Unknown";
const member = (w: Waits) => w.person ?? "This member";
const list = (parts: string[]) => new Intl.ListFormat("en").format(parts);
const period = (w: Waits) => (w.yearly ? `the year from ${date(w.period_from)}` : monthName(w.month));
const amounts = (w: Waits) => list(w.parts.map((p) => `${money(p.of_minor, w.currency)} a ${w.yearly ? "year" : "month"} from ${who(p)}`));

/** Months of which the old system billed the first days, while somebody pays a fixed amount. Harbor bills the rest after the answer. */
export function InPart({ rows, club }: { rows: Waits[]; club: string }) {
  const asked = useSearchParams()[0].get("asked"), [open, setOpen] = useState<Waits | undefined>(() => rows.find((w) => w.membership_id === asked)), id = (w: Waits) => `${w.membership_id} ${w.month}`;
  return (
    <Section title="Billed in part before Harbor">
      <p className="quiet">Your old system billed the first days of these months. Harbor bills the rest once you say how much of the fixed amount was in that bill. Until then the whole membership waits, and everything else is billed.</p>
      <List label="Billed in part before Harbor" first="Member" rows={rows} id={id} name={member} sub={amounts} open={setOpen} current={open && id(open)} columns={[
        { name: "Old system", cell: (w) => `Billed there up to ${soon(w.billed_to)}`, wraps: true },
        { name: "Left", right: true, phone: true, cell: (w) => `Not billed: ${money(w.amount_minor, w.currency)}` },
      ]} />
      {open && <HowMuch key={id(open)} waits={open} club={club} onClose={() => setOpen(undefined)} />}
    </Section>
  );
}

function HowMuch({ waits: w, club, onClose }: { waits: Waits; club: string; onClose: () => void }) {
  const [billed, setBilled] = useState<(number | null)[]>(() => w.parts.map((p) => p.in_files_minor ?? null)), [reason, setReason] = useState("");
  const can = useCan(club), may = rights.every(can), path = { membership_id: w.membership_id, month: w.month };
  const over = (n: number) => (billed[n] ?? 0) > w.parts[n]!.of_minor;
  const all = billed.every((b, n) => b !== null && !over(n));
  const said = { amount_minor: w.amount_minor, parts: w.parts.map((p, n) => ({ account_id: p.account_id, of_minor: p.of_minor, billed_minor: billed[n] ?? 0 })) };
  const text = may && !w.cannot_bill && all ? JSON.stringify(said) : null, settled = useSettled(text);
  const pays = useQuery({
    queryKey: ["rest-of-month", w.membership_id, w.month, settled], enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0, gcTime: 0,
    queryFn: () => ask(api.POST("/v1/billing/unbilled/{membership_id}/{month}/rest/preview", { params: { path }, body: JSON.parse(settled!) as typeof said })),
  });
  // The button saves what is shown, so it waits until the two are the same.
  const shown = text && !pays.error ? pays.data : undefined, ready = Boolean(shown && settled === text && !pays.isPlaceholderData);
  const bill = useDo((_: void, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/{month}/rest", { params: { path }, headers: key, body: { ...said, reason } })), () => { toast("Billed."); onClose(); });
  const one = w.parts.length === 1 ? w.parts[0] : undefined;
  return (
    <Dialog title={one ? `How much of the ${money(one.of_minor, w.currency)} for ${period(w)} did your old system already bill to ${who(one)}?` : `How much of each fixed amount for ${period(w)} did your old system already bill?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (ready && reason.trim() && !bill.isPending) bill.mutate(); }}>
        <p>{member(w)}, {w.plan}. Billed there up to {soon(w.billed_to)}. Not billed: {money(w.amount_minor, w.currency)} before any added tax.</p>
        {w.cannot_bill ? <p><Problem>{w.cannot_bill}</Problem></p> : may ? <>
          {w.parts.map((p, n) => (
            <MoneyField key={p.account_id} label={one ? "Already billed" : `${who(p)}, of ${money(p.of_minor, w.currency)}`} currency={w.currency} value={billed[n] ?? null}
              onChange={(minor) => setBilled((b) => b.map((was, at) => (at === n ? minor : was)))} error={over(n) ? `Enter ${money(p.of_minor, w.currency)} or less.` : undefined}
              hint={`${billed[n] !== null && billed[n] === p.in_files_minor ? "From the files. Check it. " : ""}Count it whether it is paid or not. Leave out what was given back.`} />
          ))}
          <p role="status">{shown && shown.payers.map((p) => `${who(p)} pays ${money(p.amount_minor, shown.currency)}.`).join(" ")}</p>
          <Wrong error={text ? pays.error : null} />
          <Area label="How you know" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(bill.error, "reason")} />
          <Wrong error={bill.error} fields={["reason"]} />
        </> : <WhoCan to="answer this" needs={rights} club={club} />}
        <footer><Button onClick={onClose}>{may ? "Cancel" : "Close"}</Button>{may && !w.cannot_bill && <Button type="submit" kind="main" busy={bill.isPending} disabled={!ready || !reason.trim()}>Bill the rest of {w.yearly ? "the year" : monthName(w.month)}</Button>}</footer>
      </form>
    </Dialog>
  );
}
