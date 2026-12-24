import { queryOptions, useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClub } from "../club";
import { count, many, money, month } from "../format";
import { HOSTED } from "../hosting";
import { may, useMay, useSession } from "../session";
import { type Col, Empty, Failed, LinkButton, ListPart, Loading, Page, Section } from "../ui";
import { Entries } from "./activity";
import { Largest, NobodyCharges } from "./billing/nobody";
import { FirstSteps } from "./team";
import { known, problemOf, useOverview } from "./people";

const title = () => new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(new Date());

/** What the club stands at, who needs something, and what was done last. */
export function Today() {
  const { id } = useClub();
  const q = useOverview(id);
  const session = useSession().data;
  // Asked for at once and not after the numbers, so the page fills in one go.
  const logs = may(session, ["audit.read"]);
  const log = useQuery({ ...latest, enabled: logs });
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
      {one ? logs && <Latest q={log} /> : (
        <div className="with-clubs">
          <Clubs />
          <div><Section title="Memberships started and ended"><Months months={months} /></Section>{logs && <Latest q={log} />}</div>
        </div>
      )}
    </Page>
  );
}

function Attention({ needs }: { needs: Schemas["Attention"][] }) {
  const rows = needs.filter((n) => known(n.code));
  return (
    <Section title="Needs attention">
      {!rows.length ? <p className="quiet">Nothing right now.</p> : (
        <ul className="needs" aria-label="Needs attention">{rows.map((r) => { const { count: n, what } = problemOf(r.code, r.count); return <li key={r.code}><Link to={`/members?standing=${r.code}`}><b>{n}</b> <span>{what}</span></Link></li>; })}</ul>
      )}
    </Section>
  );
}

type Club = Schemas["ClubRow"];
const number = (n?: number | null) => (n ? count(n) : <span className="quiet">{n === 0 ? "0" : ""}</span>);
const waits: Col<Club>[] = [
  { key: "owing", name: "Owe money", width: 130, right: true, sort: "owing", cell: (c) => number(c.owing), phone: "right", small: (c) => (c.owing ? `${count(c.owing)} owe` : null) },
  { key: "no_way_to_pay", name: "No way to pay", width: 140, right: true, sort: "no_way_to_pay", cell: (c) => number(c.no_way_to_pay) },
];
const members: Col<Club>[] = [
  { key: "active", name: "Active", width: 110, right: true, sort: "active", cell: (c) => number(c.active), phone: "below", small: (c) => `${count(c.active ?? 0)} active` },
  { key: "frozen", name: "Frozen", width: 110, right: true, sort: "frozen", cell: (c) => number(c.frozen), phone: "below", small: (c) => `${count(c.frozen ?? 0)} frozen` },
];
const billed: Col<Club>[] = [{ key: "monthly", name: "Memberships a month", width: 190, right: true, cell: (c) => typeof c.monthly_minor === "number" && money(c.monthly_minor, c.currency) }];
const withMoney = [...waits, ...members, ...billed];

/** The clubs, first those with the most to do. */
function Clubs() {
  const bills = useMay("billing.read");
  return (
    <Section title="Clubs">
      <ListPart<Club> list="clubs" title="Clubs" noun={["club", "clubs"]} hint="Name of a club" first={{ name: "Club", width: 300, sort: "name", cell: (c) => c.name }} columns={bills ? withMoney : members} always={open} sort={bills ? "-owing" : "-active"} to={(c) => `/members?club=${c.id}`} />
      {bills && <p className="hint">A yearly price counts as a twelfth. Frozen memberships are not in the amount.</p>}
    </Section>
  );
}
const open = ["state:none:closed"];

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
