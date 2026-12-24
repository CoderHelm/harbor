import { useQueries, useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClub } from "../club";
import { count, many, money, month } from "../format";
import { HOSTED } from "../hosting";
import { may, useSession } from "../session";
import { Empty, Failed, LinkButton, List, Loading, Page, Section } from "../ui";
import { Entries } from "./activity";
import { NobodyCharges } from "./billing/nobody";
import { StandsStill } from "./moving/under-way";
import { WhoCharges } from "./who-charges";
import { FirstSteps } from "./team";
import { attention, counting, problemOf, useOverview } from "./people";

const title = () => new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(new Date());

/** What the club stands at, who needs something, and what was done last. */
export function Today() {
  const q = useOverview();
  const { id, club } = useClub();
  const session = useSession().data;
  if (q.error) return <Page title={title()}><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title={title()}><Loading rows={8} /></Page>;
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
      {q.data.stands_still.map((s) => <StandsStill key={s.turn_id} of={s} />)}
      {q.data.nobody_charges.filter((n) => !id || n.club_id === id).map((n) => <NobodyCharges key={n.club_id} of={n} />)}
      <WhoCharges alarms />
      <Attention club={club?.id ?? ""} />
      {!one && <Section title="Clubs"><Clubs clubs={clubs} /></Section>}
      {!one && <Section title="Memberships started and ended"><Months months={months} /></Section>}
      {may(session, ["audit.read"]) && <Latest />}
    </Page>
  );
}

function Attention({ club }: { club: string }) {
  const all = useQueries({ queries: attention.map((standing) => counting(standing, club)) });
  const failed = all.find((q) => q.error);
  const rows = attention.map((standing, n) => ({ standing, n: all[n]?.data ?? 0 })).filter((r) => r.n > 0);
  return (
    <Section title="Needs attention">
      {failed ? <Failed error={failed.error} again={() => all.forEach((q) => q.refetch())} /> : all.some((q) => q.isPending) ? <Loading rows={4} /> : !rows.length ? <p className="quiet">Nothing right now.</p> : (
        <List label="Needs attention" rows={rows} id={(r) => r.standing} name={(r) => problemOf(r.standing, r.n)} to={(r) => `/members?standing=${r.standing}`} columns={[{ name: "Open", quiet: true, right: true, phone: true, cell: () => <span className="link" aria-hidden="true">View</span> }]} />
      )}
    </Section>
  );
}

function Clubs({ clubs }: { clubs: Schemas["ClubStanding"][] }) {
  return (
    <table className="headed">
      <thead><tr><th scope="col">Club</th><th scope="col" className="right">Active</th><th scope="col" className="right">Frozen</th><th scope="col" className="right">Billed monthly</th></tr></thead>
      <tbody>{clubs.map((c) => <tr key={c.id}><th scope="row"><Link to={`/members?club=${c.id}`} className="plain">{c.name}</Link></th><td className="right">{count(c.active)}</td><td className="right">{count(c.frozen)}</td><td className="right">{money(c.monthly_minor, c.currency)}</td></tr>)}</tbody>
    </table>
  );
}

function Months({ months }: { months: Schemas["Month"][] }) {
  return (
    <table className="headed">
      <thead><tr><th scope="col">Month</th><th scope="col" className="right">Started</th><th scope="col" className="right">Ended</th></tr></thead>
      <tbody>{months.slice(-6).toReversed().map((m) => <tr key={m.month}><th scope="row">{month(m.month, true)}</th><td className="right">{count(m.started)}</td><td className="right">{count(m.ended)}</td></tr>)}</tbody>
    </table>
  );
}

function Latest() {
  const q = useQuery({ queryKey: ["audit", "latest"], queryFn: () => ask(api.GET("/v1/audit-log", { params: { query: { limit: 5 } } })) });
  return (
    <Section title="Latest changes" aside={<Link to="/activity">All activity</Link>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : !q.data.entries.length ? <p className="quiet">None yet.</p> : <Entries entries={q.data.entries} />}
    </Section>
  );
}
