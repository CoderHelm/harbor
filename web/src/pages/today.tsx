import { queryOptions, useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClub } from "../club";
import { count, many, money, month } from "../format";
import { may, useSession } from "../session";
import { Empty, Failed, LinkButton, List, Loading, Page, Section } from "../ui";
import { Entries } from "./activity";
import { Largest, NobodyCharges } from "./billing/nobody";
import { SetUpToday, useSetup } from "./set-up";
import { FirstDayOf } from "./team";
import { known, problemOf, useOverview } from "./people";

const title = () => new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(new Date());

/** What the club stands at, who needs something, and what was done last. */
export function Today() {
  const { id } = useClub();
  const q = useOverview(id);
  const session = useSession().data;
  const setup = useSetup();
  // Asked for at once and not after the numbers, so the page fills in one go.
  const logs = may(session, ["audit.read"]);
  const log = useQuery({ ...latest, enabled: logs });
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
      {!one && <Section title="Clubs"><Clubs clubs={clubs} /></Section>}
      {!one && <Section title="Memberships started and ended"><Months months={months} /></Section>}
      {logs && <Latest q={log} />}
    </Page>
  );
}

function Attention({ needs }: { needs: Schemas["Attention"][] }) {
  const rows = needs.filter((n) => known(n.code));
  return (
    <Section title="Needs attention">
      {!rows.length ? <p className="quiet">Nothing right now.</p> : (
        <List label="Needs attention" rows={rows} id={(r) => r.code} name={(r) => problemOf(r.code, r.count)} to={(r) => `/members?standing=${r.code}`} columns={[{ name: "Open", quiet: true, right: true, phone: true, cell: () => <span className="link" aria-hidden="true">View</span> }]} />
      )}
    </Section>
  );
}

function Clubs({ clubs }: { clubs: Schemas["ClubStanding"][] }) {
  const billed = clubs.some((c) => typeof c.monthly_minor === "number");
  return (
    <>
      <table className="headed few">
        <thead><tr><th scope="col">Club</th><th scope="col" className="right">Active</th><th scope="col" className="right">Frozen</th>{billed && <th scope="col" className="right">Memberships a month</th>}</tr></thead>
        <tbody>{clubs.map((c) => <tr key={c.id}><th scope="row"><Link to={`/members?club=${c.id}`} className="plain">{c.name}</Link></th><td className="right">{count(c.active)}</td><td className="right">{count(c.frozen)}</td>{billed && <td className="right">{typeof c.monthly_minor === "number" && money(c.monthly_minor, c.currency)}</td>}</tr>)}</tbody>
      </table>
      {billed && <p className="hint">Yearly prices count as a twelfth. Frozen memberships are included.</p>}
    </>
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
