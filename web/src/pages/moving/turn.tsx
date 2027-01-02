import { useQuery } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { useClock, useClub } from "../../club";
import { ago, count, date, local, many, money } from "../../format";
import { useGoAfter } from "../../kept";
import { takesAll, useSession } from "../../session";
import { Area, Button, DateField, Dialog, Effect, Empty, Failed, Field, List, Loading, Menu, More, Now, Problem, Section, TextButton, Tick } from "../../ui";
import { addDays } from "../../ui/dates";
import { useCan } from "../billing/shared";
import { WhoPays } from "./apart";
import { GetFile } from "./get-file";
import { Held, HeldNow, LastOnes, usePayers } from "./held";
import { failure, match, type Move, other, type Turn, underWay, useDo } from "./use";
import { StillToSettle, UnderWay } from "./under-way";
import { Why } from "./why";

/** One switch, of the club, some people or some classes: what is left to do about it, and the way back. */
export function TurnView({ move: m, turn: id, lost }: { move: Move; turn: string; lost?: boolean }) {
  const t = m.turns.find((o) => o.id === id);
  const [back, setBack] = useState(false);
  const go = useGoAfter();
  if (!t) return <Empty title="There is no such switch" action={<Button onClick={() => go(`/move/club/${m.id}/switch`)}>Go to the switch</Button>} />;
  const what = t.what === "club" ? "The whole club" : t.name;
  const live = t.state === "switched", bills = live && !t.rehearsal && t.what !== "classes";
  const waits = ["switched", "closed"].includes(t.state) && !t.rehearsal && t.what !== "classes" && t.confirmed_at !== null;
  const title = `${t.rehearsal ? "Rehearsal" : what}: ${underWay(t.state, lost)?.replace(/^./, (first) => first.toLowerCase())}`;
  if (["switching", "returning"].includes(t.state)) return <UnderWay move={m} turn={t} label="Where it stands" title={title} lost={lost} />;
  return (
    <>
      <Now
        label="Where it stands" title={title} problem={bills && !t.confirmed_at}
        action={live && <Button onClick={() => setBack(true)}>Go back</Button>}
      >
        <p>
          {[t.switched_at && `Switched ${ago(t.switched_at)} by ${t.started_by}.`, t.returned_at && `Went back ${ago(t.returned_at)}: ${t.why_back}`, t.state === "stopped" && `${local(t.failure ?? "")} Nothing changed.`].filter(Boolean).join(" ")}
        </p>
        {t.state === "stopped" && m.state === "preparing" && <StillToSettle move={m} />}
        {bills && !t.confirmed_at && <p><Problem>{t.off_at ? "Harbor charges none of them until an export made after your current system stopped agrees with it." : "Harbor charges none of them until your current system has stopped."}</Problem></p>}
        {bills && t.confirmed_at && <p>{t.off_by} said that your current system bills none of them, and {t.confirmed_by} let Harbor charge them {ago(t.confirmed_at)}.</p>}
        {waits && <HeldNow move={m.id} turn={t.id} />}
      </Now>
      {waits && <Held move={m} turn={t} />}
      {bills && <Off move={m} turn={t} />}
      {bills && <Unbilled move={m} turn={t} />}
      {bills && !t.confirmed_at && <WhoPays move={m} turn={t.id} />}
      {bills && !t.confirmed_at && <Begin move={m} turn={t} />}
      {["switched", "back", "closed"].includes(t.state) && t.what !== "classes" && !t.rehearsal && <Parts move={m} here={t.state !== "back"} />}
      {["back"].includes(t.state) && t.what !== "classes" && !t.rehearsal && <Billed move={m} turn={t} />}
      {t.state === "back" && <Changes move={m} turn={t} />}
      {t.state === "back" && <Debts move={m} turn={t} />}
      {back && <GoBack move={m} turn={t} onClose={() => setBack(false)} />}
    </>
  );
}

/** What the payments of these people still need. The confirmation is refused until it is settled or taken on by name. */
function Payments({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const { choose } = useClub();
  const club = m.club_id;
  const q = useQuery({ queryKey: ["moving", "ready", club, t.id], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/clubs/{id}/moving/ready", { params: { path: { id: club! }, query: { turn: t.id } } })) });
  const left = q.data?.blockers.reduce((sum, b) => sum + b.count - b.accepted, 0) ?? 0;
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!club || !left) return null;
  return <p><Problem>{many(left, "thing")} about their payments {left === 1 ? "is" : "are"} still to be looked at.</Problem> <Link className="link" to={`/moving-payments/open${t.what === "people" ? `?turn=${t.id}` : ""}`} onClick={() => choose(club)}>See them</Link></p>;
}

/** The current system bills again after this, so it has to know of every bill that several people share. */
function GoBack({ move: m, turn: t, onClose }: { move: Move; turn: Turn; onClose: () => void }) {
  const bills = t.what !== "classes" && !t.rehearsal;
  const params = { path: { id: m.id, turn: t.id } };
  const q = useQuery({ queryKey: ["move", m.id, "shares", t.id], enabled: bills, queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/shares", { params })) });
  const [told, setTold] = useState<string>();
  const list = q.data?.shares ?? [], mark = q.data?.mark;
  const give = useDo((reason: string, key) => sure(() => api.POST("/v1/moves/{id}/turns/{turn}/back", { params, headers: key, body: { reason, shares: told ?? null } })), onClose);
  return (
    <Why title="Go back" does="Go back" blue wide={list.length > 0} busy={give.isPending} error={give.error} hint={t.rehearsal ? "For a rehearsal, say so." : undefined}
      ready={!bills || (!!q.data && (!list.length || told === mark))} onClose={onClose} onSay={(reason) => give.mutate(reason, { onError: () => { q.refetch(); } })}>
      <Effect>
        <p>Your current system runs {t.what === "club" ? "this club" : t.name} again. Staff can no longer change it in Harbor{t.what === "classes" ? "." : ", and Harbor charges nobody."}</p>
        <p>Harbor lists everything that was changed here since, for you to enter there. Nothing is lost.</p>
      </Effect>
      {bills && (q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={2} /> : list.length > 0 && (
        <>
          <p>These bills are shared by several payers. Set up in your current system who pays what, before it bills again. <GetFile name="shared-bills.csv" get={() => api.GET("/v1/moves/{id}/turns/{turn}/shares.csv", { params, parseAs: "blob" })}>Download the list</GetFile></p>
          <List headed label="Shared bills" first="Payer" rows={list} id={(s) => `${s.membership_id}${s.payer_id}${s.from}`} name={(s) => s.payer} sub={(s) => [s.plan, s.old_id && `number ${s.old_id}`, s.to && `until ${date(s.to)}`].filter(Boolean).join(", ")} columns={[
            { name: "Pays", phone: true, cell: (s) => s.pays }, { name: "Amount", phone: true, right: true, cell: (s) => <>{money(s.amount_minor, s.currency)}<small>of {money(s.whole_minor, s.currency)}</small></> },
          ]} />
          <Tick label="Our current system has every one of these" checked={told === mark} onChange={(e) => setTold(e.target.checked ? mark : undefined)} />
        </>
      ))}
    </Why>
  );
}

function Off({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = usePayers(m.id, t.id);
  const [most, setMost] = useState(20);
  const [asking, setAsking] = useState(false);
  const off = useDo((payers: number, key) => sure(() => api.POST("/v1/moves/{id}/turns/{turn}/off", { params: { path: { id: m.id, turn: t.id } }, headers: key, body: { payers } })), () => setAsking(false));
  if (t.confirmed_at) return null;
  return (
    <Section title="Payers to stop in the old system" aside={<GetFile name="stop-billing-these.csv" get={() => api.GET("/v1/moves/{id}/turns/{turn}/payers.csv", { params: { path: { id: m.id, turn: t.id } }, parseAs: "blob" })}>Download the list</GetFile>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : (
        <>
          <p>In your current system, stop the billing of each of these {many(q.data.length, "payer")}. Take out planned runs, retries and payment links too. Then say so here.</p>
          <List headed label="Payers to stop in the old system" first="Payer" rows={q.data.slice(0, most)} id={(p) => p.id} name={(p) => (p.person_id ? <Link to={`/members/${p.person_id}`}>{p.name}</Link> : p.name)} sub={(p) => <>{p.old_id && `Number ${p.old_id}`}{p.stays && <span className="line"><Problem>Still billed there: {p.stays}</Problem></span>}</>} columns={[
            { name: "Pays for", phone: true, wraps: true, cell: (p) => p.plans },
          ]} />
          {q.data.length > most && <More busy={false} load={() => setMost(most + 100)} />}
          <Payments move={m} turn={t} />
          {t.off_at ? <p>{t.off_by} confirmed {ago(t.off_at)} that their billing has stopped. <TextButton onClick={() => setAsking(true)}>Confirm again</TextButton></p> : <div className="actions"><Button kind="blue" onClick={() => setAsking(true)}>Confirm billing has stopped</Button></div>}
          {asking && (
            <Dialog title="Your current system bills none of them" onClose={() => setAsking(false)}>
              <Effect><p>Harbor does not charge these {many(q.data.length, "payer")} yet. First it compares one more export, made after this.</p><p><Problem>If your current system still bills one of them, that person pays twice.</Problem></p></Effect>
              {off.error && <Failed error={off.error} again={() => { off.reset(); q.refetch(); }} />}
              <div className="actions"><Button onClick={() => setAsking(false)}>Cancel</Button><Button kind="blue" busy={off.isPending} onClick={() => off.mutate(q.data.length)}>I have checked, they are off</Button></div>
            </Dialog>
          )}
        </>
      )}
    </Section>
  );
}

/** The last look before Harbor charges anybody: an export made after the old billing stopped. */
function Begin({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const at = useClock();
  const params = { path: { id: m.id, turn: t.id } };
  const apart = useQuery({ queryKey: ["move", m.id, "who-pays", t.id], enabled: Boolean(t.off_at), queryFn: () => ask(api.GET("/v1/moves/{id}/who-pays", { params: { path: { id: m.id }, query: { turn: t.id } } })) });
  const payers = useQuery({ queryKey: ["move", m.id, "off", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/payers", { params })) });
  const [asking, setAsking] = useState(false);
  const [day, setDay] = useState<string | null>(null);
  const [time, setTime] = useState("");
  const [settled, setSettled] = useState("");
  const [itself, setItself] = useState(true);
  const club = useCan(null)("settings.manage") && t.what === "club";
  const begin = useDo((body: Schemas["Confirm"], key) => sure(() => api.POST("/v1/moves/{id}/turns/{turn}/confirm", { params, headers: key, body })), () => setAsking(false));
  if (!t.off_at) return null;
  const last = apart.data?.compared_with, unsaid = last && !last.time_known;
  const error = apart.error ?? payers.error;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!payers.data || (unsaid && (!day || !time))) return;
    begin.mutate({ payers: payers.data.length, made_at: unsaid ? new Date(`${day}T${time}`).toISOString() : null, settled: settled.trim() || null, bills_by_itself: club ? itself : null });
  };
  return (
    <Section title="Final comparison before charging">
      {error ? <Failed error={error} again={() => { apart.refetch(); payers.refetch(); }} /> : !apart.data || !payers.data ? <Loading rows={2} /> : (
        <>
          <p>Make one more complete export in your current system now that it bills nobody here. It shows what changed there until the end: a price, a freeze, somebody who left.</p>
          {!last || apart.data.old ? (
            <p><Problem>{apart.data.old ?? "No complete export was loaded yet."}</Problem> <Link className="link" to={`/move/club/${m.id}/files`}>Send the export</Link></p>
          ) : (
            <p><Button kind="blue" onClick={() => { begin.reset(); setAsking(true); }}>Start charging in Harbor</Button></p>
          )}
        </>
      )}
      {asking && last && payers.data && (
        <Dialog title="Start charging in Harbor" onClose={() => setAsking(false)}>
          <form onSubmit={submit}>
            <Effect><p>Harbor may charge these {many(payers.data.length, "payer")} from now on. Everything on this page has to be settled first.</p></Effect>
            {club && <><Tick label="Harbor bills this club by itself after the first run" checked={itself} onChange={(e) => setItself(e.target.checked)} /><p className="quiet">{itself ? "A person starts the first run with a small group. After it, Harbor bills on the 1st at 6:00 AM and charges what is stored. You can change the day under Billing setup." : "A person works out each month and starts it."}</p></>}
            {unsaid && (
              <>
                <p>The files of {last.name} do not say when they were made. They came on {at.moment(last.taken_at, m.club_id)}.</p>
                <div className="two"><DateField label="Made on" value={day} onChange={setDay} known error={failure(begin.error, "made_at")} /><Field label="At" type="time" required value={time} onChange={(e) => setTime(e.target.value)} /></div>
              </>
            )}
            {payers.data && <LastOnes payers={payers.data} value={settled} onChange={setSettled} error={failure(begin.error, "settled")} />}
            {other(begin.error, "made_at") !== undefined && <Failed error={begin.error} again={() => { begin.reset(); apart.refetch(); payers.refetch(); }} />}
            <div className="actions"><Button onClick={() => setAsking(false)}>Cancel</Button><Button type="submit" kind="blue" busy={begin.isPending}>Start charging in Harbor</Button></div>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

type Due = Schemas["Unbilled"];
const shared = (d: Due) => d.parts.map((p) => `${p.payer} ${money(p.amount_minor, d.currency)}`).join(", ");

function Unbilled({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "unbilled", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/unbilled", { params: { path: { id: m.id, turn: t.id } } })) });
  const [about, setAbout] = useState<{ due: Due[]; there: boolean }>();
  const [through, setThrough] = useState<string | null>(null);
  const [why, setWhy] = useState("");
  const [billed, setBilled] = useState<string[]>([]);
  const say = useDo((body: Schemas["WhoBilled"], key) => sure(() => api.PUT("/v1/moves/{id}/turns/{turn}/unbilled", { params: { path: { id: m.id, turn: t.id } }, headers: key, body })), () => setAbout(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={3} />;
  const open = q.data.filter((d) => !d.reason);
  const start = (due: Due[], there: boolean) => { setAbout({ due, there }); setThrough(due[0]!.there ?? due[0]!.to); setWhy(""); setBilled(due[0]!.parts.map((p) => p.id)); say.reset(); };
  // Who was billed there is answered for one bill at a time.
  const only = about?.there && about.due.length === 1 && about.due[0]!.parts.length > 1 ? about.due[0]! : undefined;
  const some = only && billed.length < only.parts.length;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!about || (about.there && !through) || (only && !billed.length)) return;
    say.mutate({ memberships: about.due.map((d) => d.membership_id), through: !about.there ? null : some ? only.to : through, only: some ? billed : null, reason: why });
  };
  return (
    <Section title="Unbilled days" aside={open.length > 1 && <><TextButton onClick={() => start(open, true)}>All billed there</TextButton><TextButton onClick={() => start(open, false)}>Harbor bills all</TextButton></>}>
      {!q.data.length ? <p className="quiet">None. Every day is billed by one system.</p> : (
        <>
          <p>Harbor knows of no bill for these days. They fell due, or the last export says that your current system has billed them already. Look each up there.</p>
          <List headed label="Unbilled days" first="Payer" rows={q.data} id={(d) => d.membership_id} name={(d) => (d.person_id ? <Link to={`/members/${d.person_id}`}>{d.payer}</Link> : d.payer)} sub={(d) => (d.parts.length > 1 ? `${d.plan}. ${shared(d)}` : d.plan)} columns={[
            { name: "Days", cell: (d) => <>{date(d.from)} to {date(d.to)}{d.gap && <small><Problem>Too old for a run. Bill the older days by hand.</Problem></small>}{d.there && <small><Problem>Billed there through {date(d.there)}, by the last export.</Problem></small>}</> },
            { name: "Amount", right: true, cell: (d) => money(d.amount_minor, d.currency) },
            { name: "Who bills it", phone: true, right: true, cell: (d) => (d.reason ? <>Harbor<small>{d.reason}, {d.reason_by}</small></> : <Menu words="Choose who bills" look="link" label={`Choose who bills ${d.payer}`} items={[{ name: "Our current system did", do: () => start([d], true) }, { name: "Harbor should", do: () => start([d], false) }]} />) },
          ]} />
        </>
      )}
      {about && (
        <Dialog title={about.there ? "Your current system billed them" : "Harbor bills them"} onClose={() => setAbout(undefined)}>
          <form onSubmit={submit}>
            <p>{about.due.length === 1 ? about.due[0]!.payer : many(about.due.length, "membership")}</p>
            {!only && about.due.some((d) => d.parts.length > 1) && <p>Several people pay {about.due.length === 1 ? `this one: ${shared(about.due[0]!)}` : "some of these"}. Your answer counts for all of them.{about.there && " If one was left out there, answer for that bill by itself."}</p>}
            {only && (
              <fieldset className="which">
                <legend>Who was billed there</legend>
                {only.parts.map((p) => <Tick key={p.id} label={`${p.payer}, ${money(p.amount_minor, only.currency)}`} checked={billed.includes(p.id)} onChange={(e) => setBilled(e.target.checked ? [...billed, p.id] : billed.filter((b) => b !== p.id))} />)}
              </fieldset>
            )}
            {only && !billed.length && <p><Problem>If nobody was, close this and choose that Harbor should bill them.</Problem></p>}
            {some && billed.length > 0 && <p>This is for {date(only.from)} to {date(only.to)}. The others stay on a list of open parts until you bill or waive each of them.</p>}
            {some ? null : about.there ? <DateField label="Billed there through" value={through} onChange={setThrough} known hint={through ? `Harbor bills from ${date(addDays(through, 1))}.` : undefined} error={failure(say.error, "through")} /> : <p>The next run bills these days. Be sure that nobody else has.</p>}
            <Area label="How you confirmed it" required maxLength={500} value={why} onChange={(e) => setWhy(e.target.value)} hint="Such as the name of the report you looked at." error={failure(say.error, "reason")} />
            {other(say.error, "through", "reason") !== undefined && <Failed error={say.error} />}
            <div className="actions"><Button onClick={() => setAbout(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending}>Save</Button></div>
          </form>
        </Dialog>
      )}
    </Section>
  );
}

type Part = Schemas["OpenPart"];

/** What one of several payers still owes, because the current system billed only the others. */
function Parts({ move: m, here }: { move: Move; here: boolean }) {
  const q = useQuery({ queryKey: ["move", m.id, "parts"], queryFn: () => ask(api.GET("/v1/moves/{id}/parts", { params: { path: { id: m.id } } })) });
  const [billing, setBilling] = useState<Part>();
  const [waiving, setWaiving] = useState<Part>();
  const params = (p: Part) => ({ path: { id: m.id, part: p.id } });
  const bill = useDo((p: Part, key) => sure(() => api.POST("/v1/moves/{id}/parts/{part}/bill", { params: params(p), headers: key, body: { not_billed_elsewhere: true } })), () => setBilling(undefined));
  const waive = useDo(({ p, reason }: { p: Part; reason: string }, key) => sure(() => api.POST("/v1/moves/{id}/parts/{part}/waive", { params: params(p), headers: key, body: { reason } })), () => setWaiving(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data?.length) return null;
  const open = q.data.filter((p) => p.state === "open").length;
  const choices = (p: Part) => [...(here ? [{ name: "Bill it in Harbor", do: () => { bill.reset(); setBilling(p); } }] : []), { name: "Waive amount", do: () => { waive.reset(); setWaiving(p); } }];
  return (
    <Section title="Open shares of bills">
      <p>{open ? <Problem>Nobody has billed {many(open, "part")}. {here ? "Bill or waive each of them." : "Bill each of them in your current system, then waive it here."}</Problem> : "Every one is dealt with."}</p>
      <List headed label="Open shares of bills" first="Payer" rows={q.data} id={(p) => p.id} name={(p) => (p.person_id ? <Link to={`/members/${p.person_id}`}>{p.payer}</Link> : p.payer)} sub={(p) => p.plan} columns={[
        { name: "Days", cell: (p) => `${date(p.from)} to ${date(p.to)}` },
        { name: "Amount", phone: true, right: true, cell: (p) => money(p.amount_minor, p.currency) },
        { name: "What happened", phone: true, right: true, cell: (p) => (p.state === "open" ? <Menu words="Settle" look="link" label={`Settle the part of ${p.payer}`} items={choices(p)} /> : p.state === "billed" ? <><Link to={`/invoices/${p.invoice_id}`}>Billed</Link><small>{p.settled_by}</small></> : <>Waived<small>{p.reason}, {p.settled_by}</small></>) },
      ]} />
      {billing && (
        <Dialog title={`Bill ${billing.payer}`} onClose={() => setBilling(undefined)}>
          <Effect><p>{billing.payer} gets a bill for {money(billing.amount_minor, billing.currency)}, and tax where it applies.</p><p><Problem>If your previous system bills this part too, {billing.payer} pays twice.</Problem></p></Effect>
          {bill.error && <Failed error={bill.error} />}
          <div className="actions"><Button onClick={() => setBilling(undefined)}>Cancel</Button><Button kind="blue" busy={bill.isPending} onClick={() => bill.mutate(billing)}>I have checked, bill it</Button></div>
        </Dialog>
      )}
      {waiving && (
        <Why title={`Waive the share of ${waiving.payer}`} does="Waive amount" busy={waive.isPending} error={waive.error} onClose={() => setWaiving(undefined)} onSay={(reason) => waive.mutate({ p: waiving, reason })}>
          <p>Harbor never bills these {money(waiving.amount_minor, waiving.currency)}.</p>
        </Why>
      )}
    </Section>
  );
}

/** What became of a bill. What was paid is only said beside it where that is not all of it. */
function became(b: Schemas["BilledHere"]) {
  const parts = b.state === "paid" || b.state === "credited" ? [] : [b.paid_minor > 0 && `${money(b.paid_minor, b.currency)} paid`, b.written_off_minor > 0 && `${money(b.written_off_minor, b.currency)} written off`].filter(Boolean);
  const whole = parts.length && b.bill_minor !== b.amount_minor ? ` of ${money(b.bill_minor ?? 0, b.currency)}` : "";
  return `${b.state.charAt(0).toUpperCase()}${b.state.slice(1)}${parts.length ? `: ${parts.join(" and ")}${whole}` : ""}`;
}

function Billed({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "billed", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/billed", { params: { path: { id: m.id, turn: t.id } } })) });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={2} />;
  return (
    <Section title="Bills from Harbor" aside={q.data.length > 0 && <GetFile name="billed-by-harbor.csv" get={() => api.GET("/v1/moves/{id}/turns/{turn}/billed.csv", { params: { path: { id: m.id, turn: t.id } }, parseAs: "blob" })}>Download</GetFile>}>
      {!q.data.length ? <p className="quiet">Nothing. Your current system can bill as before.</p> : (
        <>
          <p><Problem>Set these paid through dates in your current system before you turn its billing on.</Problem></p>
          <List headed label="Bills from Harbor" first="Paid for" rows={q.data} id={(b) => `${b.membership_old_id}${b.old_id}${b.payer}${b.plan}${b.from}`} name={(b) => b.members.map((p) => p.name).join(", ") || b.payer} sub={(b) => [b.plan, b.membership_old_id && `number ${b.membership_old_id}`, `paid by ${b.payer}`].filter(Boolean).join(", ")} columns={[
            { name: "Paid through", phone: true, cell: (b) => date(b.to) }, { name: "Amount", right: true, cell: (b) => money(b.amount_minor, b.currency) }, { name: "Payment", right: true, cell: became },
          ]} />
        </>
      )}
    </Section>
  );
}

type Change = Schemas["ChangeBack"];

const typed = (c: Change) => (c.kind === "removed" ? "Take it out there" : c.lines.map((l) => <span className="line" key={l.field}>{l.field}: <strong>{l.now || "nothing"}</strong>{c.kind === "changed" && `, was ${l.was || "nothing"}`}</span>));
/** Open bills are no change to type in. They have a list of their own. */
const debts = "debts";
/** No export has a file for these, so a person says that they are done. */
const byHand = (c: Change) => c.file.startsWith("class_") || c.file === "membership_changes";

function Changes({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const session = useSession().data;
  const q = useQuery({ queryKey: ["move", m.id, "changes", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/changes", { params: { path: { id: m.id, turn: t.id } } })) });
  const [numbering, setNumbering] = useState<Change>();
  const settle = useDo(({ c, state, source_key }: { c: Change; state: string; source_key?: string }, key) => ask(api.PUT("/v1/moves/{id}/changes/{change}", { params: { path: { id: m.id, change: c.id } }, headers: { ...key, ...match(c.version) }, body: { state, source_key } })), () => setNumbering(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={5} />;
  const all = q.data.filter((c) => c.file !== debts);
  const file = { params: { path: { id: m.id, turn: t.id } }, parseAs: "blob" as const };
  const words: Record<string, string> = { open: "To enter", entered: "Entered", harbor: "Only in Harbor", theirs: "The old system's value is used" };
  const kinds: Record<string, string> = { added: "New", changed: "Changed", removed: "Taken out" };
  const open = all.filter((c) => c.state === "open").length;
  return (
    <Section title="Changes to enter" aside={all.length > 0 && <><GetFile name="changed-in-harbor.csv" get={() => api.GET("/v1/moves/{id}/turns/{turn}/changes.csv", file)}>Download the list</GetFile>{takesAll(session) && <GetFile name="changed-in-harbor.zip" get={() => api.GET("/v1/moves/{id}/turns/{turn}/changes.zip", file)}>As files</GetFile>}</>}>
      {!all.length ? <p className="quiet">Nothing was changed in Harbor while it ran this.</p> : (
        <>
          <p>{open ? `${many(open, "change is", "changes are")} not in your current system yet. Enter each there. Harbor ticks it when the next export has it, and no export writes over it before.` : "Every change is dealt with."}</p>
          <List headed label="Changes to enter" first="Who or what" rows={all} id={(c) => c.id} name={(c) => c.person ?? c.file.replaceAll("_", " ")} sub={(c) => <>{kinds[c.kind] ?? c.kind}, {c.file.replaceAll("_", " ")}{c.source_key && ` ${c.source_key}`}<span className="on-phone">{typed(c)}</span></>} columns={[
            { name: "What to enter", cell: typed },
            { name: "Status", phone: true, right: true, cell: (c) => <Menu look="link" label={`${words[c.state]}, ${c.person ?? c.file}`} words={words[c.state] ?? c.state} items={[
              { name: "To enter", on: c.state === "open", do: () => settle.mutate({ c, state: "open" }) },
              ...(c.kind === "added" && c.file !== "membership_changes" ? [{ name: "Write its number there", do: () => setNumbering(c) }] : []),
              ...(byHand(c) ? [{ name: "Entered", on: c.state === "entered", do: () => settle.mutate({ c, state: "entered" }) }] : []),
              { name: "Only in Harbor", on: c.state === "harbor", do: () => settle.mutate({ c, state: "harbor" }) },
              { name: "Use the old system's value", on: c.state === "theirs", do: () => settle.mutate({ c, state: "theirs" }) },
            ]} /> },
          ]} />
        </>
      )}
      {settle.error && !numbering && <Failed error={settle.error} />}
      {numbering && (
        <Dialog title="Its number in your current system" onClose={() => setNumbering(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); settle.mutate({ c: numbering, state: "open", source_key: String(new FormData(e.currentTarget).get("number")).trim() }); }}>
            <Field label="Number" name="number" required defaultValue={numbering.source_key ?? ""} hint={`${numbering.person ?? "This"} was added in Harbor. With the number, the next export is recognised and nobody is there twice.`} error={failure(settle.error, "source_key")} />
            {other(settle.error, "source_key") !== undefined && <Failed error={settle.error} />}
            <div className="actions"><Button onClick={() => setNumbering(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={settle.isPending}>Save</Button></div>
          </form>
        </Dialog>
      )}
      {all.length > 1 && <p className="quiet">{count(all.length)} changes in all.</p>}
    </Section>
  );
}

/** What somebody still owes who does not go back with them. Only one system may collect it, and a person says which. */
function Debts({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "changes", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/changes", { params: { path: { id: m.id, turn: t.id } } })) });
  const [giving, setGiving] = useState<Change>();
  const settle = useDo(({ c, state }: { c: Change; state: string }, key) => sure(() => api.PUT("/v1/moves/{id}/changes/{change}", { params: { path: { id: m.id, change: c.id } }, headers: { ...key, ...match(c.version) }, body: { state } })), () => setGiving(undefined));
  const rows = (q.data ?? []).filter((c) => c.file === debts);
  if (!rows.length) return null;
  const about = (c: Change) => c.after as { payer: string; bill: string; amount: number; currency: string };
  const owes = (c: Change) => money(about(c).amount, about(c).currency);
  const open = rows.filter((c) => c.state === "open").length;
  return (
    <Section title="Amounts owed to Harbor">
      <p>{open ? <Problem>Say for each of these who collects it: Harbor or your current system.</Problem> : "Each of these is collected by one system."} Harbor made these bills. They are not in the list of changes above.</p>
      <List headed label="Amounts owed to Harbor" first="Payer" rows={rows} id={(c) => c.id} name={(c) => (c.person_id ? <Link to={`/members/${c.person_id}`}>{about(c).payer}</Link> : about(c).payer)} sub={(c) => `Bill ${about(c).bill}`} columns={[
        { name: "Amount", phone: true, right: true, cell: owes },
        { name: "Who collects it", phone: true, right: true, cell: (c) => (c.state === "theirs" ? <>Your current system<small>{c.settled_by}</small></> : (
          <Menu look="link" label={`Who collects from ${about(c).payer}`} words={c.state === "harbor" ? "Harbor" : "Choose who collects"} items={[
            { name: "It stays owed to Harbor", on: c.state === "harbor", do: () => settle.mutate({ c, state: "harbor" }) },
            { name: "Our current system collects it", do: () => { settle.reset(); setGiving(c); } },
          ]} />
        )) },
      ]} />
      {settle.error && !giving && <Failed error={settle.error} />}
      {giving && (
        <Dialog title={`Your current system collects ${owes(giving)}`} onClose={() => setGiving(undefined)}>
          <Effect><p>Harbor takes {owes(giving)} off bill {about(giving).bill} of {about(giving).payer} and does not ask for it again. This cannot be undone.</p><p><Problem>Nobody collects it until it is entered in your current system.</Problem></p></Effect>
          {settle.error && <Failed error={settle.error} />}
          <div className="actions"><Button onClick={() => setGiving(undefined)}>Cancel</Button><Button kind="main" busy={settle.isPending} onClick={() => settle.mutate({ c: giving, state: "theirs" })}>Give it to them</Button></div>
        </Dialog>
      )}
    </Section>
  );
}

/** What only Harbor had when a club was given back. It is not part of the memberships any more, so somebody makes it once more. */
export function Again({ move: m, turn: t }: { move: Move; turn: Turn }) {
  const q = useQuery({ queryKey: ["move", m.id, "changes", t.id], queryFn: () => ask(api.GET("/v1/moves/{id}/turns/{turn}/changes", { params: { path: { id: m.id, turn: t.id } } })) });
  const done = useDo((c: Change, key) => ask(api.PUT("/v1/moves/{id}/changes/{change}", { params: { path: { id: m.id, change: c.id } }, headers: { ...key, ...match(c.version) }, body: { state: "entered" } })));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  const rows = (q.data ?? []).filter((c) => c.file === "membership_changes" && c.state === "harbor" && (c.after as { again?: boolean }).again);
  if (!rows.length) return null;
  return (
    <Section title="Changes to repeat">
      <p>Harbor had these when it ran this club before, and your old system has no place for them. Make each again on its membership, before the first bills go out.</p>
      <List label="Changes to repeat" first="Member" rows={rows} id={(c) => c.id} name={(c) => c.person ?? "A member"} to={(c) => `/members/${c.person_id}`} columns={[
        { name: "What", cell: (c) => c.lines.filter((l) => l.field !== "person").map((l) => <span className="line" key={l.field}>{l.now}</span>) },
        { name: "Done", phone: true, right: true, cell: (c) => <TextButton onClick={() => done.mutate(c)}>I made it again<span className="hidden"> {c.person}</span></TextButton> },
      ]} />
      {done.error && <Failed error={done.error} />}
    </Section>
  );
}
