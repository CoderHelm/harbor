import { queryOptions, useQuery } from "@tanstack/react-query";
import { Link, Navigate } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClub } from "../club";
import { count, many, month } from "../format";
import { useClubAsked } from "../scope";
import { may, useSession } from "../session";
import { Empty, Failed, LinkButton, Loading, Page, Section } from "../ui";
import { Entries } from "./activity";
import { Balances } from "./balances";
import { Largest, NobodyCharges } from "./billing/nobody";
import { SetUpToday, useSetup } from "./set-up";
import { FirstDayOf } from "./team";
import { known, problemOf, useOverview } from "./people";

const title = () => new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(new Date());

/** What the club stands at, who needs something, and what was done last. */
export function Today() {
  const { id } = useClub(), asked = useClubAsked();
  const q = useOverview(id);
  const session = useSession().data;
  const setup = useSetup();
  // Asked for at once and not after the numbers, so the page fills in one go.
  const logs = may(session, ["audit.read"]);
  const log = useQuery({ ...latest, enabled: logs });
  if (asked) return <Navigate to="/" replace />;
  if (q.error) return <Page title={title()}><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data || setup.isLoading || (logs && log.isPending)) return <Page title={title()} about={<span className="soon" aria-hidden="true" />}><Section title="Needs attention"><Loading rows={5} low /></Section></Page>;
  const { totals, clubs, months } = q.data;
  if (setup.data?.next && (!clubs.length || !totals.people)) return <FirstDayOf clubs={clubs.length} />;
  if (!clubs.length) {
    return (
      <Page title={title()}>
        <SetUpToday />
        <Empty title="Nothing here yet" action={<div className="actions"><LinkButton kind="main" to="/move">Move your data in</LinkButton>{may(session, ["settings.manage"]) && <LinkButton to="/settings/clubs/new">Add a club</LinkButton>}</div>}>Bring your clubs, people and memberships from your old system. Nothing is saved until you have checked it. Or start with an empty club.</Empty>
      </Page>
    );
  }
  const one = clubs.find((c) => c.id === id);
  const now = one ?? totals;
  return (
    <Page title={title()} about={`${count(now.active)} active and ${count(now.frozen)} frozen memberships ${one ? `at ${one.name}` : `in ${many(clubs.length, "club")}`}.`}>
      <Largest clubs={q.data.nobody_charges.filter((n) => !id || n.club_id === id)} size={(n) => n.memberships} most={1} each={(n) => <NobodyCharges key={n.club_id} of={n} />} />
      <SetUpToday />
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

/** The list that shows them. While Harbor is updated, the server of before says less. */
function found({ list, filters, filter }: Partial<Schemas["Attention"]>) {
  if (list === "unpaid") return `/owed${filters?.length ? `?${where(filters)}` : ""}`;
  return filters || filter ? `/members?${where(filters ?? [filter!])}` : undefined;
}
const where = (all: string[]) => ["own=1", ...all.map((f) => `where=${f}`)].join("&");

function Attention({ needs }: { needs: Schemas["Attention"][] }) {
  const rows = needs.filter((n) => known(n.code));
  return (
    <Section title="Needs attention">
      {!rows.length ? <p className="quiet">Nothing right now.</p> : (
        <ul className="needs" aria-label="Needs attention">{rows.map((r) => { const { count: n, what } = problemOf(r.code, r.count); const says = <><b>{n}</b> <span>{what}</span></>;
          const to = found(r);
          return <li key={r.code}>{to ? <Link to={to}>{says}</Link> : says}</li>; })}</ul>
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
