import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, sure, type Schemas } from "../../api";
import { useClock } from "../../club";
import { count as number, date, many } from "../../format";
import { Area, Button, Choose, Dialog, Facts, Failed, List, Problem, Section, toast } from "../../ui";
import { Part, part, said } from "../differs";
import { useCan, useDo, WhoCan, wrong, Wrong } from "./shared";

type Days = Schemas["DaysSaidPaid"];

const rights = ["billing.read", "billing.write"];
const upTo = (d: Days) => (d.settled_to ? `Billed up to ${date(d.settled_to)}` : "Not billed yet");
const harbor = (d: Days) => (d.billed_too === "closed" ? "Billed and paid here too" : d.billed_too === "open" ? "Billed here too, not paid yet" : upTo(d));

const kind = (d: Days) => JSON.stringify([d.club_id, d.paid_to, d.billed_too, d.not_billed, d.differs]);
/** Those that one answer can be for. */
export const alike = (all: Days[], one: Days) => all.filter((d) => kind(d) === kind(one));

export const useSaidPaid = ({ club, importId, on = true }: { club?: string; importId?: string; on?: boolean }) =>
  useQuery({ queryKey: ["billing", "said-paid", club, importId], enabled: on, queryFn: () => ask(api.GET("/v1/billing/said-paid", { params: { query: { club_id: club || undefined, import_id: importId } } })) });

/** Days that the files of another system call paid, while Harbor has not billed them or has billed them too. The memberships in
 * `beside` are asked about together with what else changes of them. */
export function SaidPaid({ club, importId, beside = [] }: { club?: string; importId?: string; beside?: (string | null | undefined)[] }) {
  const [open, setOpen] = useState<Days>(), at = useClock();
  const q = useSaidPaid({ club, importId });
  // Whoever may load files may not have to do with bills.
  if (q.error && importId) return null;
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  const days = q.data?.days.filter((d) => !beside.includes(d.membership_id));
  if (!q.data || !days?.length) return null;
  const { count, days: all } = q.data;
  return (
    <Section title="Paid in the other system?">
      <p className="quiet">The files say that these days are paid. Harbor charges nobody by itself for days it has not billed, until you say who is right.</p>
      <List label="Days that files call paid" first="Member" rows={days} id={(d) => d.id} name={(d) => d.person ?? d.payer ?? "A company"} sub={(d) => d.plan} open={setOpen} current={open?.id} columns={[
        { name: "In the files", phone: true, cell: (d) => <><Problem>Paid up to {date(d.paid_to)}</Problem>{d.differs.map((c) => <small key={c.what}>{Part(c)}: {said(c.now)}</small>)}</> },
        { name: "In Harbor", cell: (d) => <>{harbor(d)}{d.differs.map((c) => <small key={c.what}>{Part(c)}: {said(c.before)}</small>)}</> },
        { name: "Said on", right: true, cell: (d) => date(at.day(d.told_at, d.club_id)) },
      ]} />
      {count > all.length && <p className="quiet">The oldest {number(all.length)} of {number(count)}. The others come once these are answered.</p>}
      {open && <Who key={open.id} days={open} like={alike(days, open)} onClose={() => setOpen(undefined)} />}
    </Section>
  );
}

export function Who({ days: d, like, onClose }: { days: Days; like: Days[]; onClose: () => void }) {
  const [right, setRight] = useState(""), [all, setAll] = useState(""), [reason, setReason] = useState("");
  const can = useCan(d.club_id), may = rights.every(can), who = d.person ?? d.payer ?? "this member", change = d.differs.length > 0;
  const ids = all ? like.map((l) => l.id) : [d.id];
  const does = useDo((_: void, key) => sure(() => api.POST("/v1/clubs/{id}/billing/said-paid", { params: { path: { id: d.club_id } }, headers: key, body: { ids, harbor_is_right: right === "harbor", as_harbor_has_it: right === "harbor" && change, reason } })), () => { toast("Saved."); onClose(); });
  return (
    <Dialog title={`Has ${who} paid up to ${date(d.paid_to)}?`} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!does.isPending && right && reason.trim()) does.mutate(); }}>
        <Facts rows={[["Plan", d.plan], ["Paid by", d.payer], ["In the files", `Paid up to ${date(d.paid_to)}`], ["In Harbor", harbor(d)], ...d.differs.map((c): [string, string] => [Part(c), `${said(c.before)} in Harbor, ${said(c.now)} in the files`])]} />
        {change && <p>The files also change {d.differs.map(part).join(" and ")}, and nobody has said yes to that. Your answer here is only about the days.{d.not_billed && " To bill them with the change, say yes to it on the import first."} {d.import_id && <Link className="link" to={`/move/${d.import_id}`}>Open the import</Link>}</p>}
        {d.billed_too === "closed" && <p><Problem>These days may be paid twice.</Problem> Harbor gives nothing back by itself. If both took the money, give it back once.</p>}
        {may ? <>
          <Choose label="Who is right" value={right} onChange={(e) => setRight(e.target.value)}>
            <option value="">Choose</option>
            <option value="files">The files. These days are paid{d.not_billed ? ", so Harbor never bills them" : ""}</option>
            <option value="harbor">Harbor. The other system was not paid{!d.not_billed ? "" : change ? ", so Harbor bills them as it has them now" : ", so Harbor bills them"}</option>
          </Choose>
          {like.length > 1 && <Choose label="This answer is for" value={all} onChange={(e) => setAll(e.target.value)}>
            <option value="">{who} only</option>
            <option value="all">{many(like.length, "member")} with the same days</option>
          </Choose>}
          <Area label="How you know" rows={2} value={reason} onChange={(e) => setReason(e.target.value)} error={wrong(does.error, "reason")} />
          <Wrong error={does.error} fields={["reason"]} />
        </> : <WhoCan to="answer this" needs={rights} club={d.club_id} />}
        <footer><Button onClick={onClose}>{may ? "Cancel" : "Close"}</Button>{may && <Button type="submit" kind="main" busy={does.isPending} disabled={!right || !reason.trim()}>Save</Button>}</footer>
      </form>
    </Dialog>
  );
}
