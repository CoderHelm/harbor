import { queryOptions, useQuery } from "@tanstack/react-query";
import { Link, Navigate } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClub } from "../club";
import { count, many, month } from "../format";
import { HOSTED } from "../hosting";
import { useClubAsked } from "../scope";
import { may, useEverywhere, useMay, useSession } from "../session";
import { Empty, Failed, LinkButton, Loading, Page, Section } from "../ui";
import { Entries } from "./activity";
import { Balances } from "./balances";
import { Largest, NobodyCharges } from "./billing/nobody";
import { FirstSteps } from "./team";
import { known, problemOf, useOverview } from "./people";

const title = () => new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(new Date());

/** What the club stands at, who needs something, and what was done last. */
export function Today() {
  const { id } = useClub(), asked = useClubAsked();
  const q = useOverview(id);
  const session = useSession().data;
  // Asked for at once and not after the numbers, so the page fills in one go.
  const logs = may(session, ["audit.read"]);
  const log = useQuery({ ...latest, enabled: logs });
  if (asked) return <Navigate to="/" replace />;
  if (q.error) return <Page title={title()}><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data || (logs && log.isPending)) return <Page title={title()} about={<span className="soon" aria-hidden="true" />}><Section title="Needs attention"><Loading rows={5} low /></Section></Page>;
  const { totals, clubs, months } = q.data;
  if (HOSTED && (!clubs.length || (!totals.people && may(session, ["settings.manage"])))) return <FirstSteps clubs={clubs.length} />;
  if (!clubs.length) {
    return (
      <Page title={title()}>
        <Empty title="Nothing here yet" action={<div className="actions"><LinkButton kind="main" to="/move">Move your data in</LinkButton>{may(session, ["settings.manage"]) && <LinkButton to="/settings/clubs/new">Add a club</LinkButton>}</div>}>Bring your clubs, people and memberships from your old system. Nothing is saved until you have checked it. Or start with an empty club.</Empty>
      </Page>
    );
  }
  const one = clubs.find((c) => c.id === id);
  const now = one ?? totals;
  return (
    <Page title={title()} about={`${count(now.active)} active and ${count(now.frozen)} frozen memberships ${one ? `at ${one.name}` : `in ${many(clubs.length, "club")}`}.`}>
      <Largest clubs={q.data.nobody_charges.filter((n) => !id || n.club_id === id)} size={(n) => n.memberships} most={1} each={(n) => <NobodyCharges key={n.club_id} of={n} />} />
      <Attention needs={q.data.attention} />
      {one ? logs && <div className="tight"><Latest q={log} /></div> : (
        <div className="with-clubs">
          <Balances clubs={clubs} />
          <div className="tight"><Section title="Memberships started and ended"><Months months={months} /></Section>{logs && <Latest q={log} />}</div>
        </div>
      )}
    </Page>
  );
}

/** What was asked about somebody's data and is due soon, and breaches the authority has not been told about. */
function usePrivacy() {
  const manages = useEverywhere("settings.manage"), sees = useMay("audit.read");
  const requests = useQuery({ queryKey: ["privacy-requests", "today"], enabled: manages, queryFn: () => ask(api.GET("/v1/privacy-requests", { params: { query: { state: "open" } } })) });
  const breaches = useQuery({ queryKey: ["breaches"], enabled: manages && sees, queryFn: () => ask(api.GET("/v1/breaches")) });
  const soon = Date.now() + 14 * 86_400_000, due = (requests.data ?? []).filter((r) => r.due_on && new Date(r.due_on).getTime() < soon), late = due.filter((r) => r.late).length;
  const open = (breaches.data ?? []).filter((b) => !b.closed_at && !b.authority_told_at).length;
  const rows = [
    ...(open ? [{ n: open, what: `${open === 1 ? "data breach" : "data breaches"} open. The authority may have to know within 72 hours`, to: "/settings/privacy/breaches" }] : []),
    ...(due.length ? [{ n: due.length, what: `${due.length === 1 ? "privacy request" : "privacy requests"} to answer${late ? `, ${late} overdue` : " within two weeks"}`, to: "/settings/privacy" }] : []),
  ];
  return { rows, failed: [requests, breaches].find((q) => q.error) };
}

function Attention({ needs }: { needs: Schemas["Attention"][] }) {
  const rows = needs.filter((n) => known(n.code)), privacy = usePrivacy();
  return (
    <Section title="Needs attention">
      {privacy.failed && <Failed error={privacy.failed.error} again={() => privacy.failed?.refetch()} />}
      {!rows.length && !privacy.rows.length ? privacy.failed ? null : <p className="quiet">Nothing right now.</p> : (
        <ul className="needs" aria-label="Needs attention">{privacy.rows.map((r) => <li key={r.to}><Link to={r.to}><b>{r.n}</b> <span>{r.what}</span></Link></li>)}{rows.map((r) => { const { count: n, what } = problemOf(r.code, r.count); const says = <><b>{n}</b> <span>{what}</span></>;
          // The server of before an update does not say how these people are found.
          return <li key={r.code}>{r.filter ? <Link to={`/members?own=1&where=${r.filter}`}>{says}</Link> : says}</li>; })}</ul>
      )}
    </Section>
  );
}

function Months({ months }: { months: Schemas["Month"][] }) {
  return (
    <table className="headed few">
      <thead><tr><th scope="col">Month</th><th scope="col" className="right">Started</th><th scope="col" className="right">Ended</th></tr></thead>
      <tbody>{months.slice(-6).toReversed().map((m) => <tr key={m.month}><th scope="row">{month(m.month, true)}</th><td className="right">{count(m.started)}</td><td className="right">{count(m.ended)}</td></tr>)}</tbody>
    </table>
  );
}

const latest = queryOptions({ queryKey: ["audit", "latest"], queryFn: () => ask(api.GET("/v1/audit-log", { params: { query: { limit: 50 } } })),
  // Who signed in is on the activity page. One that was refused is news.
  select: (d) => d.entries.filter((e) => !e.action.startsWith("session.")).slice(0, 5),
});

function Latest({ q }: { q: { data?: Schemas["AuditEntry"][]; error: unknown; refetch: () => unknown } }) {
  return (
    <Section title="Latest changes" aside={<Link to="/activity">All activity</Link>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data?.length ? <p className="quiet">None yet.</p> : <Entries entries={q.data} />}
    </Section>
  );
}
