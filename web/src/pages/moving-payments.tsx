import { keepPreviousData, useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useDeferredValue, useMemo, useRef, useState } from "react";
import { Link, Navigate, useParams, useSearchParams } from "react-router";
import api, { ask, Failure, type Key, type Schemas, sure } from "../api";
import { useKept } from "../kept";
import { useClub } from "../club";
import { useFile } from "../file";
import { ago, count, date, dayIn, many, money, month } from "../format";
import { useClubAsked } from "../scope";
import { useMay } from "../session";
import { Button, Choose, type Col, DateField, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, More, Now, Page, Problem, Rows, Search, Section, TextButton, Tick, toast, Views } from "../ui";
import { Tools } from "./provider-tools";
import "./moving-payments.css";

type Club = Schemas["Club"];
type Open = Schemas["Open"];
const at = (view = "", query = "") => `/moving-payments${view && `/${view}`}${query}`;

/** What stands in the way, and what to do about it. */
const problems: Record<string, [name: string, todo: string]> = {
  no_method: ["No way to pay on file", "Send them a link to add one"],
  no_usual: ["Several ways to pay, and none is the usual one", "Choose the usual one on the billing page of the person"],
  several_usual: ["The old system marked several as the usual one", "Choose one on the billing page of the person"],
  other_payer: ["The membership names a card of somebody else", "Correct who pays, or which card, in the old system"],
  no_provider: ["No payment provider here takes this kind", "Add a provider account for it"],
  wrong_account: ["Stored in another merchant account", "Add that merchant account, or send them a link"],
  not_here: ["A card is needed at this club", "It is stored where another club of theirs collects. Send them a link to add one"],
  unproven: ["Not looked up at the provider yet", "Look them all up"],
  expired: ["Expired", "Send them a link to add another"],
  expiring: ["Expires before the first charge", "Send them a link to add another"],
  other_last_four: ["The provider has other last four digits", "Ask the member which card is right"],
  other_reference: ["The number is not the provider's, and one there fits", "Accept the one that fits"],
  several: ["Several at the provider could be meant", "Choose the right one"],
  finished: ["No longer works, or the member took back the permission", "Send them a link to add another"],
  not_for_subscriptions: ["May not be charged without the member", "Send them a link to add another"],
  not_found: ["Not known to the provider", "Send them a link to add one"],
  no_payer: ["No reference for the payer", "Ask the provider for a report of stored cards, and read it here"],
  no_last_run: ["The old system's last run was not brought in", "Send its payments with the days they were for"],
  missed: ["Paid there, and Harbor would not charge it", "See the last run"],
  one_too_many: ["Harbor would charge it, and it was not paid there", "See the last run"],
  other_method: ["Harbor would charge another card", "See the last run"],
  other_amount: ["Harbor would charge another amount", "See the last run"],
  taken_twice: ["The old system took it twice", "Give one back in the old system"],
  open_differs: ["The open bills do not add up to the balance", "Correct one of the two in the old system"],
  days_billed_twice: ["The old system billed the same days twice", "Look at both bills"],
  old_charges_unseen: ["Harbor may not see whom the old system still charges", "Turn on what is missing at the provider, or take it on by name"],
  rows_refused: ["Rows of the last files were refused", "Correct them and send the files again"],
};
const saying = (problem: string) => problems[problem]?.[0] ?? problem.replaceAll("_", " ");
const cards = ["unproven", "expired", "finished", "expiring", "other_last_four", "other_reference", "several", "not_for_subscriptions", "not_found", "no_payer"];
const ofLastRun = ["no_last_run", "missed", "one_too_many", "other_method", "other_amount", "taken_twice"];

export function MovingPayments() {
  const { view = "" } = useParams();
  const { clubs, club } = useClub();
  const only = club ?? (clubs.length === 1 ? clubs[0] : undefined);
  const title = "Moving payments", asked = useClubAsked();
  if (asked) return <Navigate to={at(view)} replace />;
  if (!only) return <Page title={title}><Moves clubs={clubs} /></Page>;
  const Its = { cards: Cards, "last-run": LastRun, open: OpenOnes, "new-cards": NewCards, payments: OldPayments, provider: Provider }[view] ?? Overview;
  return (
    <Page title={title} about={`From the system ${only.name} used before, without charging anybody twice.`}>
      <Views label={title} items={[["", "Overview"], ["cards", "Cards on file"], ["last-run", "Last run"], ["open", "To look at"], ["new-cards", "New cards"], ["payments", "Old payments"], ["provider", "Provider"]].map(([key, name]) => ({ to: at(key), name: name!, end: !key }))} />
      <Its key={only.id} club={only} />
    </Page>
  );
}

type Moving = { id: string; name: string; state: "there" | "asks" | "here"; since: string; zone: string };
const charges: Record<Moving["state"], string> = { there: "The old system", asks: "Nobody", here: "Harbor" };
const moves: Col<Moving>[] = [
  { key: "state", name: "Who charges", width: 180, sort: "state", cell: (m) => (m.state === "asks" ? <Problem>Nobody</Problem> : m.state === "here" ? <span className="quiet">Harbor</span> : charges[m.state]), phone: "right" },
  { key: "next", name: "What is next", width: 380, cell: (m) => (m.state === "asks" ? "Confirm that the old system has stopped" : m.state === "there" ? "See what is left before the switch" : null), phone: "below" },
  { key: "since", name: "Since", width: 140, sort: "since", cell: (m) => date(dayIn(m.since, m.zone)) },
];
const order = { name: (m: Moving) => m.name, state: (m: Moving) => ["asks", "there", "here"].indexOf(m.state), since: (m: Moving) => m.since };

/** With all clubs chosen: those whose payments came or are to come from another system, first where nobody charges. */
function Moves({ clubs }: { clubs: Club[] }) {
  const q = useQuery({ queryKey: ["run-by", "payments"], queryFn: () => ask(api.GET("/v1/run-by")) });
  const rows = useMemo(() => (q.data ?? []).filter((r) => r.area === "payments" && !r.activity_id).flatMap((r): Moving[] => { const c = clubs.find((x) => x.id === r.club_id); return c ? [{ id: c.id, name: c.name, state: r.runner === "there" ? "there" : r.waits_to_charge ? "asks" : "here", since: r.since, zone: c.time_zone }] : []; }), [q.data, clubs]);
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={6} />;
  if (!rows.length) return <Empty title="Harbor charges every club">Nothing was brought in from another system. When memberships or cards are, the clubs stand here with what is left to do.</Empty>;
  return <Rows<Moving> name="moving-payments" label="Clubs that move their payments" rows={rows} first={{ name: "Club", width: 260, sort: "name", cell: (m) => m.name }} columns={moves} by={order} sort="state" to={(m) => `/moving-payments?club=${m.id}`} hint="Name of a club" words={(m) => `${m.name} ${charges[m.state]}`} />;
}

/** Everything here is read again after a change, since one thing settles another. */
function useAct<A, R>(act: (what: A, key: Key) => Promise<R>, done?: (result: R) => void) {
  const client = useQueryClient();
  return useKept(act, async (r: R) => { await client.invalidateQueries({ queryKey: ["moving"] }); done?.(r); });
}
const wrong = (error: unknown, field: string) => (error instanceof Failure && error.field === field ? error.message : undefined);

function Overview({ club }: { club: Club }) {
  const path = { path: { id: club.id } };
  const runs = useQuery({ queryKey: ["moving", "run-by", club.id], queryFn: () => ask(api.GET("/v1/run-by", { params: { query: { club_id: club.id } } })) });
  const ready = useQuery({ queryKey: ["moving", "ready", club.id], queryFn: () => ask(api.GET("/v1/clubs/{id}/moving/ready", { params: path })) });
  const error = runs.error ?? ready.error;
  if (error) return <Failed error={error} again={() => { runs.refetch(); ready.refetch(); }} />;
  if (!runs.data || !ready.data) return <Loading rows={8} />;
  const charges = runs.data.find((r) => r.area === "payments"), r = ready.data;
  const left = r.blockers.filter((b) => b.count > b.accepted).length > 0;
  if (!charges) return <Empty title="Harbor charges this club">Nothing was brought in from another system. When memberships or cards are, this page shows how to move their payments.</Empty>;
  const move = <LinkButton kind={left ? "plain" : "main"} to="/move">Go to the move</LinkButton>;
  return (
    <>
      {charges.runner === "there" ? (
        <Now title={left ? "Your old system still charges this club" : "The payments are ready for the switch"} label="Who charges" action={left ? <LinkButton kind="main" to={at("open")}>See what is left</LinkButton> : move}>
          <p>{left ? "Harbor works out what it would charge, and charges nobody." : "Harbor charges once you confirm in the club's move that the old system has stopped."}</p>
        </Now>
      ) : charges.waits_to_charge ? (
        <Now title="Nobody has confirmed that the old system stopped" label="Who charges" problem action={left ? <LinkButton kind="main" to={at("open")}>See what is left</LinkButton> : move}>
          <p>Harbor runs this club and charges nobody until then.</p>
        </Now>
      ) : (
        <Now title="Harbor charges this club" label="Who charges"><p>The first billing run has to be approved and starts with a few people.</p></Now>
      )}
      <Section title="Before the switch">
        <Facts rows={[
          ["Memberships that pay", count(r.memberships)],
          ["People who pay", count(r.payers)],
          ["Confirmed by the provider", <>{count(r.proven)} {r.proven === 1 ? "card or account" : "cards and accounts"}</>],
          ["Paid with", r.rules.filter((x) => rules[x.rule]).map((x) => `${rules[x.rule]}: ${count(x.count)}`).join(". ")],
          ["Notices about the old system's payments", !r.notices.heard ? "None in the last 31 days" : <>{count(r.notices.heard)} in the last 31 days{r.notices.still && (
            <small>
              {[r.notices.no_payer > 0 && `${count(r.notices.no_payer)} do not say who paid`, r.notices.no_how > 0 && `${count(r.notices.no_how)} do not say how`].filter(Boolean).join(", ")}.
              Turn on the shopper details and the shopper interaction in the webhook at your provider.
            </small>
          )}</>],
        ]} />
      </Section>
      <Section title="What stands in the way">
        {!r.blockers.length ? <p className="note quiet">Nothing.</p> : (
          <List
            headed label="What stands in the way" first="What" rows={r.blockers} id={(b) => b.problem} name={(b) => saying(b.problem)} sub={(b) => problems[b.problem]?.[1]}
            to={(b) => (cards.includes(b.problem) ? at("cards", `?finding=${b.problem === "unproven" ? "new" : b.problem}`) : ofLastRun.includes(b.problem) ? at("last-run") : at("open", `?problem=${b.problem}`))}
            columns={[
              { name: "Taken on by name", right: true, cell: (b) => (b.accepted ? count(b.accepted) : "") },
              { name: "Left", right: true, phone: true, cell: (b) => (b.count > b.accepted ? <Problem>{count(b.count - b.accepted)}</Problem> : "None") },
            ]}
          />
        )}
      </Section>
    </>
  );
}
const rules: Record<string, string> = { named: "The card named on the membership", usual: "The usual card of whoever pays", usual_instead: "The usual card, since the named one has ended", invoice: "An invoice" };

const findings: Record<string, string> = { matched: "Found and matched", new: "Not looked up yet", wrong_account: "In another merchant account" };
const finding = (code: string) => findings[code] ?? saying(code);
const LIMIT = 50;

function Cards({ club }: { club: Club }) {
  const [query, setQuery] = useSearchParams();
  const [text, setText] = useState("");
  const [choosing, setChoosing] = useState<Schemas["ProvedMethod"]>(), writes = useMay("billing.write");
  const [asking, setAsking] = useState(false);
  const search = useDeferredValue(text.trim()), only = query.get("finding") ?? "";
  const path = { path: { id: club.id } };
  const state = useQuery({ queryKey: ["moving", "proving", club.id], queryFn: () => ask(api.GET("/v1/clubs/{id}/proving", { params: path })), refetchInterval: (q) => (q.state.data?.last?.state === "running" ? 1500 : false) });
  const running = state.data?.last?.state === "running";
  const methods = useInfiniteQuery({
    queryKey: ["moving", "methods", club.id, only, search, state.data?.last?.id, running], initialPageParam: 0, placeholderData: keepPreviousData,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/clubs/{id}/proving/methods", { params: { ...path, query: { finding: only || undefined, search: search || undefined, offset: pageParam, limit: LIMIT } } })),
    getNextPageParam: (last, all) => (last.length === LIMIT ? all.length * LIMIT : undefined),
  });
  const file = useFile(() => api.GET("/v1/clubs/{id}/proving/methods.csv", { params: { ...path, query: { finding: only || undefined } }, parseAs: "blob" }), "stored-methods.csv");
  const act = useAct((body: Schemas["ProvingAction"], key) => ask(api.POST("/v1/clubs/{id}/proving", { params: path, headers: key, body })), () => setAsking(false));
  const fix = useAct((fixes: Schemas["Fix"][], key) => sure(() => api.POST("/v1/clubs/{id}/proving/fix", { params: path, headers: key, body: { fixes } })), (r) => { setChoosing(undefined); toast(`${many(r.fixed, "reference")} replaced.${r.left.length ? ` ${count(r.left.length)} could not be, because the card is on file for somebody else.` : ""}`); });
  if (state.error) return <Failed error={state.error} again={() => state.refetch()} />;
  if (!state.data) return <Loading rows={8} />;
  const { last, findings: counts } = state.data;
  const rows = methods.data?.pages.flat() ?? [], fits = counts.find((c) => c.finding === "other_reference")?.count ?? 0, total = counts.reduce((n, c) => n + c.count, 0);
  if (!total) return <Empty title="No cards on file" action={<LinkButton kind="main" to="/move">Bring them in</LinkButton>}>Send the old system's list of stored cards and bank accounts first. It has references, and never card numbers.</Empty>;
  return (
    <>
      <Now
        label="Looking them up" title={running ? "Looking them up" : !last ? "Look every card up before anybody is charged" : last.state === "stopped" ? "It stopped before the end" : `Looked up ${ago(last.finished_at ?? last.created_at)}`} problem={Boolean(last?.failure) && !running}
        action={!writes ? undefined : running ? <Button busy={act.isPending} onClick={() => act.mutate({ action: "stop", only_open: false })}>Stop</Button> : last?.state === "stopped"
          ? <><Button onClick={() => setAsking(true)}>Start again</Button><Button kind="main" busy={act.isPending} onClick={() => act.mutate({ action: "carry_on", only_open: false })}>Carry on</Button></>
          : <Button kind="main" onClick={() => setAsking(true)}>{last ? "Look them up again" : "Look them all up"}</Button>}
      >
        {running ? <div className="proving" role="status"><progress value={last!.done} max={last!.total || 1} aria-label="Looked up" /><p>{count(last!.done)} of {count(last!.total)}. You can leave this page.</p></div>
          : <p>{last?.failure ?? "Harbor asks the provider what it holds for each payer. That charges nothing."}</p>}
      </Now>
      {act.error && !asking && <Failed error={act.error} />}
      <Section title="What was found" aside={<TextButton disabled={file.isPending} onClick={() => file.mutate()}>Download as a spreadsheet</TextButton>}>
        {fits > 0 && !running && writes && <p className="note">{many(fits, "number is", "numbers are")} only the old system's own, and the provider holds exactly one card that fits. <TextButton disabled={fix.isPending} onClick={() => fix.mutate([])}>Use the provider's</TextButton></p>}
        {fix.error && !choosing && <Failed error={fix.error} />}
        <Search label="Search cards on file" hint="Name of the payer" value={text} onChange={setText}>
          <select aria-label="What was found" value={only} onChange={(e) => setQuery(e.target.value ? { finding: e.target.value } : {}, { replace: true })}>
            <option value="">All {count(total)}</option><option value="open">Anything to look at</option>
            {counts.map((c) => <option key={c.finding} value={c.finding}>{finding(c.finding)}: {count(c.count)}</option>)}
          </select>
        </Search>
        {methods.error ? <Failed error={methods.error} again={() => methods.refetch()} /> : !methods.data ? <Loading /> : !rows.length ? <Empty title="Nothing matches">Try another name, or look at all of them.</Empty> : (
          <List
            label="Cards on file" first="Payer" rows={rows} id={(m) => m.method_id} name={(m) => m.payer ?? "A company"} sub={(m) => m.label ?? kindWord(m.kind)} old={methods.isPlaceholderData}
            columns={[
              { name: "Reference", cell: (m) => <><span className="code">{m.token_ref}</span>{m.payer_ref && <small>{m.payer_ref}</small>}</> },
              { name: "Expires", cell: (m) => m.expires_on && month(m.expires_on, true) },
              { name: "Found", phone: true, wraps: true, right: true, cell: (m) => <>{m.finding === "matched" || m.finding === "new" ? finding(m.finding) : <Problem>{finding(m.finding)}</Problem>}{m.found_in && <small>{m.found_in}</small>}{writes && (m.finding === "several" || m.finding === "other_reference") && <small><TextButton onClick={() => setChoosing(m)}>Choose</TextButton></small>}</> },
            ]}
          />
        )}
        {methods.hasNextPage && <More busy={methods.isFetchingNextPage} load={() => methods.fetchNextPage()} />}
      </Section>
      {asking && <Start last={Boolean(last)} busy={act.isPending} error={act.error} onStart={(body) => act.mutate(body)} onClose={() => { act.reset(); setAsking(false); }} />}
      {choosing && <Which method={choosing} busy={fix.isPending} error={fix.error} onChoose={(token_ref) => fix.mutate([{ method_id: choosing.method_id, token_ref }])} onClose={() => { fix.reset(); setChoosing(undefined); }} />}
    </>
  );
}
const kindWord = (kind: string) => ({ card: "Card", bank: "Bank account", cash: "Cash", check: "Check" })[kind] ?? "Other";

function Start({ last, busy, error, onStart, onClose }: { last: boolean; busy: boolean; error: unknown; onStart: (body: Schemas["ProvingAction"]) => void; onClose: () => void }) {
  const [next, setNext] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  return (
    <Dialog title="Look the cards up" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!busy) onStart({ action: "start", next_run: next, only_open: open }); }}>
        <p>This charges nothing. It goes at a speed the provider allows, and you can stop it.</p>
        <DateField label="Day of the first charge" optional hint="Cards that expire before it are listed. The first of next month when empty." value={next} onChange={setNext} error={wrong(error, "next_run")} />
        {last && <Tick label="Only the ones that were not right the last time" checked={open} onChange={(e) => setOpen(e.target.checked)} />}
        {Boolean(error) && !wrong(error, "next_run") && <Failed error={error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={busy}>Look them up</Button></footer>
      </form>
    </Dialog>
  );
}

function Which({ method: m, busy, error, onChoose, onClose }: { method: Schemas["ProvedMethod"]; busy: boolean; error: unknown; onChoose: (token: string) => void; onClose: () => void }) {
  const all = m.holds.length ? m.holds : m.fits ? [m.fits] : [];
  const [token, setToken] = useState(m.fits?.token ?? "");
  return (
    <Dialog title={`Which one is ${m.payer ?? "theirs"}?`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!busy && token) onChoose(token); }}>
        <p>The old system calls it {m.label ?? kindWord(m.kind)}{m.expires_on && `, valid until ${month(m.expires_on, true)}`}. The provider holds:</p>
        <fieldset className="choices">
          <legend className="hidden">Stored at the provider</legend>
          {all.map((l) => <label key={l.token} className="tick"><input type="radio" name="token" checked={token === l.token} onChange={() => setToken(l.token)} /><span>{l.label}<small>{[l.expires_on && `Expires ${month(l.expires_on, true)}`, !l.recurring && "May not be charged without the member"].filter(Boolean).join(". ")}</small></span></label>)}
        </fieldset>
        {Boolean(error) && <Failed error={error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={busy} disabled={!token}>Use this one</Button></footer>
      </form>
    </Dialog>
  );
}

const differences: Record<string, string> = { other_method: "Another card", other_amount: "Another amount", only_there: "Harbor would miss it", only_here: "Only Harbor would charge it", twice_there: "Taken twice there" };

/** Why the two rightly differ, in words. */
function why(reason: NonNullable<Schemas["LastRunDifference"]["reason"]>, currency: string): string {
  if (typeof reason === "string") return "The card was changed after that run";
  const [code, its] = Object.entries(reason)[0] as [string, Record<string, never>];
  const span = `${its.from ? date(its.from) : ""}${its.to ? ` to ${date(its.to)}` : ""}`;
  const said: Record<string, () => string> = {
    free_period: () => `Free from ${span}`, frozen: () => `Frozen from ${span}`, credit_used: () => `${money(its.amount_minor!, currency)} of credit was used`, paid_at_desk: () => `${money(its.amount_minor!, currency)} was paid at the desk`,
    paid_on_joining: () => `${money(its.amount_minor!, currency)} was paid on joining`, paid_ahead: () => `Paid ahead through ${date(its.through!)}`, ended: () => `Ended on ${date(its.on!)}`, price_changed: () => `The price changed on ${date(its.on!)}`,
  };
  return said[code]?.() ?? "";
}

function LastRun({ club }: { club: Club }) {
  const [all, setAll] = useState(false);
  const q = useQuery({ queryKey: ["moving", "last-run", club.id], queryFn: () => ask(api.GET("/v1/clubs/{id}/moving/last-run", { params: { path: { id: club.id } } })) });
  if (q.error instanceof Failure && q.error.status === 404) return <Empty title="The old system's last run is not here" action={<LinkButton kind="main" to="/move">Bring it in</LinkButton>}>Send its payments with the membership, the days they were for, the card, the amount and the result. Harbor holds them against what it would have charged.</Empty>;
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  const r = q.data, shown = r.differences.filter((d) => all || !d.reason);
  return (
    <>
      <Now label="The last run" title={r.unexplained ? `${many(r.unexplained, "membership does", "memberships do")} not agree` : "Harbor would have charged the same"} problem={r.unexplained > 0}>
        <p>{month(r.month, true)}: {many(r.same, "membership")} the same, {count(r.explained)} different for a known reason.</p>
      </Now>
      <Section title="In total"><Facts rows={[["The old system took", money(r.there_minor, r.currency)], ["Harbor would have", money(r.here_minor, r.currency)]]} /></Section>
      <Section title={all ? "Every difference" : "Nobody knows why"} aside={r.explained > 0 && <TextButton onClick={() => setAll(!all)}>{all ? "Only the unexplained" : "Show the explained too"}</TextButton>}>
        {!shown.length ? <p className="note quiet">None.</p> : (
          <List
            headed label="Differences" first="Payer" rows={shown} id={(d) => `${d.account_id}${d.membership_id}${d.kind}`} name={(d) => d.payer ?? "A company"} sub={(d) => d.plan} to={(d) => (d.person_id ? `/members/${d.person_id}` : at("last-run"))}
            columns={[
              { name: "Difference", phone: true, wraps: true, cell: (d) => (d.reason ? <>{differences[d.kind]}<small>{why(d.reason, r.currency)}</small></> : <Problem>{differences[d.kind]}</Problem>) },
              { name: "The old system", right: true, cell: (d) => <>{money(d.there_minor, r.currency)}{d.there_method && <small>{d.there_method}</small>}</> },
              { name: "Harbor", right: true, cell: (d) => <>{money(d.here_minor, r.currency)}{d.here_method && <small>{d.here_method}</small>}</> },
            ]}
          />
        )}
      </Section>
    </>
  );
}

const takeOn = (n: number) => (n === 1 ? "Take this one on" : `Take these ${count(n)} on`);
const keyOf = (o: Open) => `${o.problem} ${o.account_id} ${o.membership_id}`;

function OpenOnes({ club }: { club: Club }) {
  const [query, setQuery] = useSearchParams();
  const [chosen, setChosen] = useState<Map<string, Open>>(new Map());
  const [asking, setAsking] = useState(false), decides = useMay("billing.refund");
  // People who come before their club have a list of their own.
  const turn = query.get("turn") ?? undefined;
  const only = query.get("problem") ?? "", path = { path: { id: club.id } };
  const ready = useQuery({ queryKey: ["moving", "ready", club.id, turn], queryFn: () => ask(api.GET("/v1/clubs/{id}/moving/ready", { params: { ...path, query: { turn } } })) });
  const q = useInfiniteQuery({
    queryKey: ["moving", "open", club.id, only, turn], initialPageParam: 0,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/clubs/{id}/moving/open", { params: { ...path, query: { turn, problem: only || undefined, offset: pageParam, limit: LIMIT } } })),
    getNextPageParam: (last, all) => (last.length === LIMIT ? all.length * LIMIT : undefined),
  });
  const taken = useQuery({ queryKey: ["moving", "exceptions", club.id], queryFn: () => ask(api.GET("/v1/clubs/{id}/moving/exceptions", { params: path })) });
  const back = useAct((id: string) => ask(api.DELETE("/v1/switch-exceptions/{id}", { params: { path: { id } } })), () => toast("It stands in the way again."));
  const rows = q.data?.pages.flat() ?? [];
  const pick = (o: Open, on: boolean) => { const next = new Map(chosen); if (on) next.set(keyOf(o), o); else next.delete(keyOf(o)); setChosen(next); };
  return (
    <>
      <Section title={turn ? "Of those who move before their club" : "By person"} aside={chosen.size > 0 && <TextButton onClick={() => setAsking(true)}>{takeOn(chosen.size)}</TextButton>}>
        <div className="search">
          <select aria-label="What it is" value={only} onChange={(e) => setQuery({ ...(turn && { turn }), ...(e.target.value && { problem: e.target.value }) }, { replace: true })}>
            <option value="">Everything</option>{ready.data?.blockers.map((b) => <option key={b.problem} value={b.problem}>{saying(b.problem)}: {count(b.count)}</option>)}
          </select>
        </div>
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading /> : !rows.length ? <Empty title="Nothing stands in the way" action={<LinkButton kind="main" to={at()}>Go to the overview</LinkButton>} /> : (
          <List
            label="What stands in the way" first="Who" rows={rows} id={keyOf} name={(o) => (o.person_id ? <Link to={`/members/${o.person_id}`}>{o.payer}</Link> : o.payer ?? "The whole club")} sub={(o) => o.plan}
            columns={[
              { name: "What", phone: true, wraps: true, cell: (o) => <>{o.accepted_by ? saying(o.problem) : <Problem>{saying(o.problem)}</Problem>}<small>{o.note ?? problems[o.problem]?.[1]}</small></> },
              { name: "Take on", right: true, cell: (o) => (o.accepted_by ? `Taken on by ${o.accepted_by}` : decides && <input type="checkbox" aria-label={`Take on ${o.payer ?? "the whole club"}: ${saying(o.problem)}`} checked={chosen.has(keyOf(o))} onChange={(e) => pick(o, e.target.checked)} />) },
            ]}
          />
        )}
        {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
      </Section>
      {taken.data && taken.data.length > 0 && (
        <Section title="Taken on by name">
          {back.error && <Failed error={back.error} />}
          <List label="Taken on by name" first="Who" rows={taken.data} id={(e) => e.id} name={(e) => e.payer ?? (e.covers === "people" ? e.group ?? "The next people who move first" : "The whole club")} sub={(e) => saying(e.problem)} columns={[
            { name: "Why", cell: (e) => <>{e.note}<small>{[e.accepted_by, ago(e.created_at)].filter(Boolean).join(", ")}</small></> },
            { name: "Take back", quiet: true, right: true, phone: true, cell: (e) => decides && <Button small disabled={back.isPending} onClick={() => back.mutate(e.id)}>Take back</Button> },
          ]} />
        </Section>
      )}
      {asking && <TakeOn club={club} turn={turn} chosen={[...chosen.values()]} onDone={() => { setChosen(new Map()); setAsking(false); }} onClose={() => setAsking(false)} />}
    </>
  );
}

function TakeOn({ club, turn, chosen, onDone, onClose }: { club: Club; turn?: string; chosen: Open[]; onDone: () => void; onClose: () => void }) {
  const [note, setNote] = useState(""), [first, setFirst] = useState(false);
  // What is about the whole club can be taken on for those who move first alone.
  const wide = !turn && chosen.some((o) => !o.account_id);
  const save = useAct((_: void, key) => sure(() => api.POST("/v1/clubs/{id}/moving/exceptions", { params: { path: { id: club.id } }, headers: key, body: { note, turn, covers: wide && first ? "people" : undefined, accept: chosen.map((o) => ({ problem: o.problem, account_id: o.account_id, membership_id: o.membership_id })) } })), () => { toast("Taken on."); onDone(); });
  return (
    <Dialog title={takeOn(chosen.length)} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(undefined); }}>
        <p>They no longer stop the switch. Your name and the reason stay in the activity log.</p>
        <ul className="links-made">{chosen.map((o) => <li key={keyOf(o)}>{o.payer ?? "The whole club"}: {saying(o.problem).toLowerCase()}{o.note && <small>{o.note}</small>}</li>)}</ul>
        {wide && <Tick label="Only for the next people who move before their club" checked={first} onChange={(e) => setFirst(e.target.checked)} />}
        <Field label="Why it is fine, or who takes care of it" required value={note} onChange={(e) => setNote(e.target.value)} error={wrong(save.error, "note")} />
        {save.error && !wrong(save.error, "note") && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Take on</Button></footer>
      </form>
    </Dialog>
  );
}

const linkWords: Record<string, ReactNode> = { made: "Not opened yet", opened: "Opened", done: "Card added", expired: <Problem>Expired</Problem> };

function NewCards({ club }: { club: Club }) {
  const [made, setMade] = useState<Schemas["MethodLinkMade"][]>(), writes = useMay("billing.write");
  const [asking, setAsking] = useState(false);
  const links = useQuery({ queryKey: ["moving", "links", club.id], queryFn: () => ask(api.GET("/v1/clubs/{id}/method-links", { params: { path: { id: club.id } } })) });
  const make = useAct((body: Schemas["NewLinks"], key) => ask(api.POST("/v1/clubs/{id}/method-links", { params: { path: { id: club.id } }, headers: key, body })), (all) => { setAsking(false); setMade(all); });
  return (
    <>
      {writes && <div className="both"><ToSend club={club} /><FromFile club={club} /></div>}
      <Section title="Links to add a card" aside={writes && <TextButton onClick={() => setAsking(true)}>Make links</TextButton>}>
        {links.error ? <Failed error={links.error} again={() => links.refetch()} /> : !links.data ? <Loading rows={3} /> : !links.data.length ? <p className="note quiet">For people whose card cannot be moved. Each gets a link of their own to the provider's page.</p> : (
          <List headed label="Links to add a card" first="Payer" rows={links.data} id={(l) => l.id} name={(l) => l.payer ?? "A company"} sub={(l) => kindWord(l.kind)} to={(l) => (l.person_id ? `/members/${l.person_id}` : at("new-cards"))} columns={[
            { name: "Made", cell: (l) => ago(l.created_at) }, { name: "Works until", cell: (l) => date(dayIn(l.expires_at, club.time_zone)) }, { name: "Status", right: true, phone: true, cell: (l) => linkWords[l.state] ?? l.state },
          ]} />
        )}
      </Section>
      {asking && (
        <Dialog title="Make links" onClose={() => { make.reset(); setAsking(false); }}>
          <form onSubmit={(e) => { e.preventDefault(); if (!make.isPending) make.mutate({ account_ids: [], kind: new FormData(e.currentTarget).get("kind") as string }); }}>
            <p>One for everybody who has no way to pay that works. A link made before for the same person stops working.</p>
            <Choose label="To add" name="kind"><option value="card">A card</option><option value="bank">A bank account</option></Choose>
            {make.error && <Failed error={make.error} />}
            <footer><Button onClick={() => { make.reset(); setAsking(false); }}>Cancel</Button><Button type="submit" kind="main" busy={make.isPending}>Make links</Button></footer>
          </form>
        </Dialog>
      )}
      {made && <Made links={made} onClose={() => setMade(undefined)} />}
    </>
  );
}

const cell = (text: string) => (/[",\n]|^[=+\-@]/.test(text) ? `"${text.replace(/^(?=[=+\-@])/, "'").replaceAll('"', '""')}"` : text);

function Made({ links, onClose }: { links: Schemas["MethodLinkMade"][]; onClose: () => void }) {
  const file = () => URL.createObjectURL(new Blob([["name,email,link", ...links.map((l) => [l.payer ?? "", l.email ?? "", l.url].map(cell).join(","))].join("\n")], { type: "text/csv" }));
  const save = () => { const a = document.createElement("a"); a.href = file(); a.download = "links.csv"; a.click(); URL.revokeObjectURL(a.href); };
  return (
    <Dialog title={links.length ? `${many(links.length, "link")} made` : "Nobody needs one"} onClose={onClose} wide>
      {links.length ? <p>They are shown this once. Send each to its own person: whoever has a link can add a card for them.</p> : <p>Everybody who pays has a way to pay that works.</p>}
      <ul className="links-made">{links.slice(0, 20).map((l) => <li key={l.account_id}><strong>{l.payer ?? "A company"}</strong> <code>{l.url}</code></li>)}</ul>
      {links.length > 20 && <p className="quiet">And {count(links.length - 20)} more in the file.</p>}
      <footer><Button onClick={onClose}>Close</Button>{links.length > 0 && <Button kind="main" onClick={save}>Download them</Button>}</footer>
    </Dialog>
  );
}

function ToSend({ club }: { club: Club }) {
  const file = useFile(() => api.GET("/v1/clubs/{id}/moving/to-send.csv", { params: { path: { id: club.id } }, parseAs: "blob" }), "cards-to-move.csv");
  return <Section title="Cards at another processor">
    <p>Your old processor sends the cards to the new one, encrypted, and never through Harbor. Give them this list, so that each card finds its payer again. It has references, and no names or card numbers.</p>
    <Button kind="plain" busy={file.isPending} onClick={() => file.mutate()}>Download the list to send</Button>
  </Section>;
}

function FromFile({ club }: { club: Club }) {
  const picker = useRef<HTMLInputElement>(null);
  const [file, setFile] = useState<File>();
  const providers = useQuery({ queryKey: ["moving", "providers", club.id], queryFn: () => ask(api.GET("/v1/clubs/{id}/billing", { params: { path: { id: club.id } } })) });
  const provider = providers.data?.providers.find((p) => p.provider === "adyen")?.provider ?? providers.data?.providers[0]?.provider ?? "adyen";
  const read = useAct(async ({ from, save }: { from: File; save: boolean }, key) => {
    const text = await from.text();
    return sure(() => api.POST("/v1/clubs/{id}/moving/stored-file", { params: { path: { id: club.id }, query: { provider, save } }, headers: { ...key, "content-type": "text/csv" }, body: text, bodySerializer: (b) => b as string }));
  });
  const r = read.data;
  return (
    <Section title="A file from the new provider">
      <p>The provider gives back a file with its own references. Harbor shows what it found before anything is stored.</p>
      <Button busy={read.isPending} onClick={() => picker.current?.click()}>Choose the file</Button>
      <input ref={picker} type="file" accept=".csv,.txt" hidden data-testid="stored-file" onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ""; if (f) { setFile(f); read.mutate({ from: f, save: false }); } }} />
      {read.error && <Failed error={read.error} />}
      {r && file && (
        <Dialog title={r.saved ? `${many(r.stored, "card")} stored` : `${count(r.matched)} of ${many(r.rows, "row")} matched`} onClose={() => read.reset()} wide>
          <p>{r.saved ? "Look them up next, to see that the provider really holds them." : "Nothing is stored yet."}{r.not_in_file.length > 0 && ` ${many(r.not_in_file.length, "payer is", "payers are")} not in the file.`}</p>
          {r.open.length > 0 && <List label="Rows to look at" first="Row" rows={r.open.slice(0, 100)} id={(o) => String(o.line)} name={(o) => o.payer ?? `Line ${count(o.line)}`} sub={(o) => o.label} columns={[{ name: "What", phone: true, wraps: true, cell: (o) => o.message }]} />}
          <footer><Button onClick={() => read.reset()}>Close</Button>{!r.saved && r.matched > 0 && <Button kind="main" busy={read.isPending} onClick={() => read.mutate({ from: file, save: true })}>Store {many(r.matched, "card")}</Button>}{r.saved && <LinkButton kind="main" to={at("cards")}>Look them up</LinkButton>}</footer>
        </Dialog>
      )}
    </Section>
  );
}

const results: Record<string, ReactNode> = { paid: "Paid", declined: <Problem>Refused</Problem>, pending: "On its way" };

function OldPayments({ club }: { club: Club }) {
  const [text, setText] = useState("");
  const [result, setResult] = useState("");
  const search = useDeferredValue(text.trim());
  const q = useInfiniteQuery({
    queryKey: ["moving", "payments", club.id, result, search], initialPageParam: 0, placeholderData: keepPreviousData,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/clubs/{id}/moving/payments", { params: { path: { id: club.id }, query: { result: result || undefined, search: search || undefined, offset: pageParam, limit: LIMIT } } })),
    getNextPageParam: (last, all) => (all.length * LIMIT < last.count ? all.length * LIMIT : undefined),
  });
  const first = q.data?.pages[0], rows = q.data?.pages.flatMap((p) => p.payments) ?? [];
  return (
    <Section title="Made in the old system" aside={first?.last_heard && <span className="quiet">Last heard of one {ago(first.last_heard)}</span>}>
      <p className="note quiet">Only to look at. They change nothing in Harbor.</p>
      <Search label="Search old payments" hint="Name or the provider's reference" value={text} onChange={setText}>
        <select aria-label="Result" value={result} onChange={(e) => setResult(e.target.value)}><option value="">Any result</option><option value="paid">Paid</option><option value="declined">Refused</option><option value="refunded">Given back</option><option value="disputed">Disputed</option></select>
      </Search>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !first ? <Loading rows={8} /> : !rows.length ? <Empty title={text || result ? "Nothing matches" : "None yet"}>They come with the files of the old system, or as they happen once the provider sends its notices here too.</Empty> : (
        <>
          <p className="note">{many(first.count, "payment")}, {money(first.paid_minor, club.currency)} paid{first.refunded_minor > 0 && `, ${money(first.refunded_minor, club.currency)} given back`}{first.declined > 0 && `, ${count(first.declined)} refused`}.</p>
          <List
            label="Old payments" first="Payer" rows={rows} id={(p) => p.id} name={(p) => p.payer ?? "A company"} sub={(p) => p.plan} to={(p) => (p.person_id ? `/members/${p.person_id}` : at("payments"))} old={q.isPlaceholderData}
            columns={[
              { name: "Day", cell: (p) => <>{date(p.paid_on)}{p.period_from && p.period_to && <small>For {date(p.period_from)} to {date(p.period_to)}</small>}</> },
              { name: "With", cell: (p) => <>{p.method ?? kindWord(p.kind)}{p.payment_ref && <small className="code">{p.payment_ref}</small>}</> },
              { name: "Result", cell: (p) => <>{p.dispute ? <Problem>Disputed</Problem> : results[p.result]}{p.refunded_minor > 0 && <small>{money(p.refunded_minor, p.currency)} given back</small>}</> },
              { name: "Amount", right: true, phone: true, cell: (p) => money(p.amount_minor, p.currency) },
            ]}
          />
        </>
      )}
      {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
    </Section>
  );
}

const Provider = ({ club }: { club: Club }) => <Tools club={club} />;
