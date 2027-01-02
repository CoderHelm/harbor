import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas, sure } from "../../api";
import { date, money } from "../../format";
import { Area, Button, DateField, Dialog, Loading } from "../../ui";
import { addDays } from "../../ui/dates";
import { useDo, wrong, Wrong } from "./shared";

type Said = Schemas["BilledThrough"];

/** What each payer is billed from the day after the last billed one. */
function Bills({ of: { bills, through }, saved }: { of: Said; saved?: boolean }) {
  if (!bills.length) return <p>There is nothing left to bill up to the end of this month.</p>;
  const next = bills.filter((b) => !b.by_hand), older = bills.filter((b) => b.by_hand);
  const list = (rows: Said["bills"], name: string) => (
    <table className="bills" aria-label={name}>
      <tbody>{rows.map((b) => <tr key={`${b.account_id} ${b.month}`}><th scope="row">{b.payer ?? "Unknown"}<span className="quiet">{date(b.from)}{b.to !== b.from && ` to ${date(b.to)}`}</span></th><td className="num">{money(b.amount_minor, b.currency)}{b.before_tax && <span className="quiet">before tax</span>}</td></tr>)}</tbody>
    </table>
  );
  return (
    <div className="from-last-day">
      <p>Harbor bills from {date(addDays(through, 1))} on. {saved ? "No one was charged now." : "No one is charged when you save."}</p>
      {next.length > 0 && <><h3>In the next billing run</h3>{list(next, "In the next billing run")}</>}
      {older.length > 0 && <><h3>Waiting for your decision</h3><p className="quiet">No billing run looks back this far. These months go to Months not billed.</p>{list(older, "Waiting for your decision")}</>}
      <p className="quiet">For the plan only, up to the end of this month.{bills.some((b) => b.before_tax) && " The club adds tax to these amounts on the bill."}</p>
    </div>
  );
}

/** A person says until when another system billed a membership, and sees what that leaves to bill before it is saved. */
export function LastDay({ row, onClose }: { row: Schemas["BilledUntilUnknown"]; onClose: () => void }) {
  const [through, setThrough] = useState<string | null>(null), [reason, setReason] = useState("");
  const path = { membership_id: row.membership_id }, name = row.person ?? row.payer ?? "this member";
  const look = useQuery({ queryKey: ["billing", "billed-through", row.membership_id, through], enabled: Boolean(through), retry: false, gcTime: 0, queryFn: () => ask(api.GET("/v1/billing/unbilled/{membership_id}/billed-through", { params: { path, query: { through: through! } } })) });
  const save = useDo((seen: Said, key) => sure(() => api.POST("/v1/billing/unbilled/{membership_id}/billed-through", { params: { path }, headers: key, body: { through: seen.through, reason: reason.trim(), shown: seen.bills.map(({ account_id, month, amount_minor }) => ({ account_id, month, amount_minor })) } })), undefined, () => void look.refetch());
  if (save.data) return (
    <Dialog title="Last billed day saved" onClose={onClose}>
      <p>The other system billed {name} up to {date(save.data.through)}.</p>
      <Bills of={save.data} saved />
      <footer><Button kind="main" onClick={onClose}>Done</Button></footer>
    </Dialog>
  );
  const seen = through && !look.isFetching && !look.error ? look.data : undefined;
  return (
    <Dialog title="Add last billed day" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (seen && !save.isPending) save.mutate(seen); }}>
        <p>{name}, {row.plan}, since {date(row.starts_on)}{row.ends_on && `, left on ${date(row.ends_on)}`}.</p>
        <DateField label="Last day the other system billed" value={through} onChange={setThrough} error={wrong(look.error, "through") ?? wrong(save.error, "through")} hint={`If it billed nothing, enter ${date(addDays(row.starts_on, -1))}.`} />
        {through && look.isFetching && <Loading rows={2} />}
        {through && !look.isFetching && <Wrong error={look.error} fields={["through"]} />}
        {seen && <Bills of={seen} />}
        <Area label="How do you know?" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(save.error, "reason")} hint="Activity keeps your name and this answer." />
        <Wrong error={save.error} fields={["reason", "through"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!seen || !reason.trim()}>Save</Button></footer>
      </form>
    </Dialog>
  );
}
