import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { count, many, money, month } from "../format";
import { Empty, Failed, Icon, LinkButton, Loading, Page, Panel } from "../ui";

export const attention: Record<string, (n: number) => string> = {
  owes: (n) => `${many(n, "account has", "accounts have")} an unpaid balance`,
  no_payment_method: (n) => `${many(n, "payer has", "payers have")} no way to pay stored`,
  nobody_covered: (n) => `${many(n, "membership covers", "memberships cover")} nobody`,
  no_guardian: (n) => `${many(n, "child has", "children have")} nobody who can sign for them`,
  ending_soon: (n) => `${many(n, "membership ends", "memberships end")} in the next 30 days`,
};

export function Overview() {
  const q = useQuery({ queryKey: ["overview"], queryFn: () => ask(api.GET("/v1/overview")) });
  if (q.error) return <Page title="Overview"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Overview"><Loading rows={10} /></Page>;
  const { totals, clubs, months, attention: needs } = q.data;
  if (!clubs.length) {
    return (
      <Page title="Overview">
        <Empty title="Nothing here yet" action={<LinkButton kind="main" to="/move">Move your data in</LinkButton>}>Bring your clubs, people and memberships from your old system. You can check everything before anything is saved.</Empty>
      </Page>
    );
  }
  return (
    <Page title="Overview">
      <p className="headline">
        <strong>{count(totals.active)}</strong> active {totals.active === 1 ? "membership" : "memberships"} across {many(clubs.length, "club")}
        {totals.frozen > 0 && <>, with <Link to="/members?standing=frozen">{count(totals.frozen)} frozen</Link></>}
        {totals.pending > 0 && <> and <Link to="/members?standing=pending">{count(totals.pending)} starting soon</Link></>}.
      </p>
      <div className="grid wide-left">
        <Panel title="Memberships started and ended"><Months months={months} /></Panel>
        <Panel title="Needs attention">
          {needs.length ? (
            <ul className="todo">
              {needs.map((a) => (
                <li key={a.code}><Link to={`/members?standing=${a.code}`}><span>{(attention[a.code] ?? ((n) => `${n} ${a.code}`))(a.count)}</span><Icon name="chevron" size={16} /></Link></li>
              ))}
            </ul>
          ) : <p className="calm"><Icon name="check" />Everything is in order.</p>}
        </Panel>
      </div>
      <Panel title="Clubs"><Clubs clubs={clubs} /></Panel>
    </Page>
  );
}

function Clubs({ clubs }: { clubs: Schemas["ClubStanding"][] }) {
  const most = Math.max(1, ...clubs.map((c) => c.active + c.frozen));
  return (
    <div className="scroll">
      <table>
        <thead><tr><th scope="col">Club</th><th scope="col" className="bar-col"><span className="hidden">Share</span></th><th scope="col" className="n">Active</th><th scope="col" className="n">Frozen</th><th scope="col" className="n">Billed monthly</th></tr></thead>
        <tbody>
          {clubs.map((c) => (
            <tr key={c.id}>
              <th scope="row"><Link to={`/members?club=${c.id}`}>{c.name}</Link></th>
              <td className="bar-col" aria-hidden="true"><svg className="meter"><rect width={`${(c.active / most) * 100}%`} height="8" rx="4" /></svg></td>
              <td className="n">{count(c.active)}</td><td className="n">{count(c.frozen)}</td><td className="n">{money(c.monthly_minor, c.currency, true)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const W = 720, H = 232, LEFT = 34, TOP = 10, BOTTOM = 24;

/** Started goes up and ended goes down from one line, on one scale. */
function Months({ months }: { months: Schemas["Month"][] }) {
  const [at, setAt] = useState<number>();
  const high = Math.max(1, ...months.map((m) => m.started));
  const low = Math.max(0, ...months.map((m) => m.ended));
  const step = [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 5000, 10_000, 50_000].find((s) => (high + low) / s <= 5) ?? 100_000;
  const top = Math.ceil(high / step) * step, bottom = Math.ceil(low / step) * step;
  const y = (v: number) => TOP + ((top - v) / (top + bottom)) * (H - TOP - BOTTOM);
  const slot = (W - LEFT) / months.length, bar = Math.min(24, slot - 10);
  const ticks = Array.from({ length: (top + bottom) / step + 1 }, (_, n) => top - n * step);
  const shape = (x: number, from: number, to: number) => {
    const r = Math.min(4, Math.abs(to - from)), s = to < from ? 1 : -1;
    return `M${x} ${from}V${to + s * r}Q${x} ${to} ${x + r} ${to}H${x + bar - r}Q${x + bar} ${to} ${x + bar} ${to + s * r}V${from}Z`;
  };
  const shown = at === undefined ? undefined : months[at];
  return (
    <figure className="chart">
      <figcaption>
        <span className="key"><i className="started" />Started</span><span className="key"><i className="ended" />Ended</span>
        <span className="reading" aria-live="polite">{shown ? <>{month(shown.month, true)}: <b>{count(shown.started)}</b> started, <b>{count(shown.ended)}</b> ended</> : "The last twelve months"}</span>
      </figcaption>
      <svg viewBox={`0 0 ${W} ${H}`} aria-hidden="true" onMouseLeave={() => setAt(undefined)}>
        {ticks.map((t) => <g key={t}><line x1={LEFT} x2={W} y1={y(t)} y2={y(t)} className={t === 0 ? "base" : "rule"} /><text x={LEFT - 8} y={y(t) + 4} textAnchor="end">{count(Math.abs(t))}</text></g>)}
        {months.map((m, n) => {
          const x = LEFT + n * slot + (slot - bar) / 2;
          return (
            <g key={m.month} className={at === undefined || at === n ? "" : "dim"} onMouseEnter={() => setAt(n)}>
              <rect x={LEFT + n * slot} y={0} width={slot} height={H} fill="transparent" />
              {m.started > 0 && <path className="started" d={shape(x, y(0) - 1, y(m.started))} />}
              {m.ended > 0 && <path className="ended" d={shape(x, y(0) + 1, y(-m.ended))} />}
              <text x={x + bar / 2} y={H - 6} textAnchor="middle">{month(m.month)}</text>
            </g>
          );
        })}
      </svg>
      <details>
        <summary>See the numbers</summary>
        <div className="scroll"><table>
          <thead><tr><th scope="col">Month</th><th scope="col" className="n">Started</th><th scope="col" className="n">Ended</th></tr></thead>
          <tbody>{months.map((m) => <tr key={m.month}><th scope="row">{month(m.month, true)}</th><td className="n">{count(m.started)}</td><td className="n">{count(m.ended)}</td></tr>)}</tbody>
        </table></div>
      </details>
    </figure>
  );
}
