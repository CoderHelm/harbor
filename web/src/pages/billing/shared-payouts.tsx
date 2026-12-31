import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useClock, useClub } from "../../club";
import { date, many, money } from "../../format";
import { useSession } from "../../session";
import { Area, Button, Choose, Dialog, Empty, Failed, LinkButton, List, Loading, Page, Problem, Section, Sum, Tick, toast } from "../../ui";
import { useDo, wrong, Wrong } from "./shared";

type Payout = Schemas["SharedPayout"];
type Line = Schemas["SharedLine"];
type Fee = Schemas["SharedFee"];
const what: Record<string, string> = { payment: "Payment", refund: "Refund", dispute: "Dispute", fee: "Fee", other: "Other" };

const useShared = () => {
  const held = useSession().data?.permissions, may = Boolean(held && "billing.write" in held && "billing.read" in held);
  return useQuery({ queryKey: ["billing", "shared-payouts"], enabled: may, queryFn: () => ask(api.GET("/v1/billing/shared-payouts")) });
};

/** On the payouts of all clubs, where some of them use one account at the provider. Whoever may not bill at all of them does not see it. */
export function SharedLink() {
  const { data } = useShared(), waiting = data?.payouts.reduce((n, p) => n + p.waiting, 0) ?? 0;
  if (!data || !(data.payouts.length || data.fees.length)) return null;
  return <LinkButton to="/matching/shared">{waiting ? `Shared payouts, ${many(waiting, "line")} to look at` : "Shared payouts"}</LinkButton>;
}

/** Payouts of an account at the provider that several clubs use, with what each club got. */
export function SharedPayouts() {
  const [open, setOpen] = useState<string>(), [line, setLine] = useState<{ line: Line; of: Payout }>(), [fee, setFee] = useState<Fee>();
  const q = useShared(), at = useClock(), title = "Payouts that clubs share";
  if (q.error) return <Page title={title}><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title={title}><Loading rows={8} /></Page>;
  const { payouts, fees } = q.data, shown = payouts.find((p) => p.id === open);
  return (
    <Page title={title} about="These clubs use one account at the payment provider, so the bank gets one sum for all of them. Each club has its own part in its books.">
      {!payouts.length && !fees.length && <Empty title="No clubs share a payout" action={<LinkButton to="/matching">Go to payouts</LinkButton>} />}
      {payouts.length > 0 && (
        <Section title="Payouts">
          <List headed label="Payouts that clubs share" first="Arrived" rows={payouts} id={(p) => p.id} name={(p) => date(p.arrived_on)} sub={(p) => p.provider_ref} short={(p) => p.waiting > 0 && <Problem>{many(p.waiting, "line")} to look at</Problem>} open={(p) => setOpen(p.id)} current={open} columns={[
            { name: "Clubs", right: true, cell: (p) => p.parts.length },
            { name: "Of no club yet", right: true, cell: (p) => (p.waiting ? <>{money(p.waiting_minor, p.currency)}<small><Problem>{many(p.waiting, "line")} to look at</Problem></small></> : <span className="quiet">None</span>) },
            { name: "In the bank", right: true, phone: true, cell: (p) => money(p.net_minor, p.currency) },
          ]} />
        </Section>
      )}
      {fees.length > 0 && (
        <Section title="Fees that always go to one club">
          <List headed label="Fees that always go to one club" first="Fee" rows={fees} id={(f) => f.id} name={(f) => f.what} sub={(f) => f.note} open={setFee} current={fee?.id} columns={[
            { name: "Club", phone: true, cell: (f) => f.club },
            { name: "Chosen by", cell: (f) => <>{f.made_by ?? "Unknown"}<small>{date(at.day(f.made_at, f.club_id))}</small></> },
          ]} />
        </Section>
      )}
      {shown && !line && <Whole payout={shown} onLine={(l) => setLine({ line: l, of: shown })} onClose={() => setOpen(undefined)} />}
      {line && <Give line={line.line} payout={line.of} onClose={() => setLine(undefined)} />}
      {fee && <Change fee={fee} onClose={() => setFee(undefined)} />}
    </Page>
  );
}

/** One payout as it stands at the bank: the part of each club, and what nobody knows the club of. */
function Whole({ payout: p, onLine, onClose }: { payout: Payout; onLine: (line: Line) => void; onClose: () => void }) {
  const given = p.parts.reduce((sum, x) => sum + x.net_minor, 0);
  return (
    <Dialog title={money(p.net_minor, p.currency)} onClose={onClose}>
      <p className="quiet">Reached the bank on {date(p.arrived_on)}. {p.provider_ref}</p>
      <Sum lines={[[`In the books of ${many(p.parts.length, "club")}`, money(given, p.currency)], ["Of no club yet", money(p.waiting_minor, p.currency)]]} total={["In the bank", money(p.net_minor, p.currency)]} />
      {p.waiting > 0 && (
        <Section title="Of no club yet">
          <List label="Of no club yet" rows={p.lines} id={(l) => l.id} name={(l) => (l.what ? `${what[l.kind]}, ${l.what}` : what[l.kind] ?? l.kind)} sub={(l) => l.provider_ref} open={onLine} columns={[{ name: "Amount", right: true, phone: true, cell: (l) => money(l.gross_minor - l.fee_minor, p.currency) }]} />
          {p.waiting > p.lines.length && <p className="quiet">The largest {p.lines.length} of {p.waiting}. The others follow when these have a club.</p>}
        </Section>
      )}
      {p.parts.length > 0 && <Section title="Clubs"><List label="Clubs" first="Club" rows={p.parts} id={(x) => x.payout_id} name={(x) => x.club} to={(x) => `/matching/${x.payout_id}`} columns={[{ name: "Part", right: true, phone: true, cell: (x) => money(x.net_minor, p.currency) }]} /></Section>}
      <footer><Button onClick={onClose}>Close</Button></footer>
    </Dialog>
  );
}

function Give({ line: l, payout: { currency, club_ids }, onClose }: { line: Line; payout: Payout; onClose: () => void }) {
  const { clubs } = useClub(), [club, setClub] = useState(""), [note, setNote] = useState(""), [always, setAlways] = useState(false);
  const save = useDo((_: void, key) => ask(api.POST("/v1/billing/shared-lines/{id}/club", { params: { path: { id: l.id } }, headers: key, body: { club_id: club, note, from_now_on: always } })), () => { toast("In the books of that club."); onClose(); });
  return (
    <Dialog title="Which club does this belong to?" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending && club) save.mutate(); }}>
        <p>{what[l.kind] ?? l.kind}{l.what && `, ${l.what}`}{l.provider_ref && `, ${l.provider_ref}`}: {money(l.gross_minor - l.fee_minor, currency)}. It goes into the books of the club you choose{l.kind === "fee" ? " as a fee" : ", and is listed there until somebody says what it was"}.</p>
        <Choose label="Club" value={club} onChange={(e) => setClub(e.target.value)} error={wrong(save.error, "club_id")}><option value="">Choose a club</option>{clubs.filter((c) => club_ids.includes(c.id)).map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
        <Area label="How you know" rows={2} value={note} onChange={(e) => setNote(e.target.value)} error={wrong(save.error, "reason")} />
        {l.can_repeat && <Tick label="Do the same with such fees from now on" checked={always} onChange={(e) => setAlways(e.target.checked)} />}
        <Wrong error={save.error} fields={["club_id", "reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!club}>Give it to this club</Button></footer>
      </form>
    </Dialog>
  );
}

function Change({ fee: f, onClose }: { fee: Fee; onClose: () => void }) {
  const { clubs } = useClub(), [club, setClub] = useState(f.club_id), [note, setNote] = useState("");
  const save = useDo((_: void, key) => ask(api.POST("/v1/billing/shared-fees/{id}", { params: { path: { id: f.id } }, headers: key, body: { club_id: club || null, note } })), () => { toast("Changed."); onClose(); });
  return (
    <Dialog title={f.what} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
        <p>Such fees go to {f.club} by themselves. A change counts for payouts that arrive from now on. What is in the books stays there.</p>
        <Choose label="From now on they go to" value={club} onChange={(e) => setClub(e.target.value)} error={wrong(save.error, "club_id")}><option value="">Nobody, ask each time</option>{clubs.filter((c) => f.club_ids.includes(c.id)).map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
        <Area label="Why" rows={2} value={note} onChange={(e) => setNote(e.target.value)} error={wrong(save.error, "reason")} />
        <Wrong error={save.error} fields={["club_id", "reason"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={club === f.club_id}>Change it</Button></footer>
      </form>
    </Dialog>
  );
}
