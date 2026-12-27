import { useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";
import api, { ask } from "../../api";
import { clock, count, many, month } from "../../format";
import { useScope } from "../../scope";
import { Bone, Page, Slow, State } from "../../ui";
import { share } from "./numbers";
import "./reports.css";

/** Under this many a share says more than there is to know. */
const FEW = 10;

/** Of those who joined in each month, how many were still there some months after their own first day. */
export function Staying({ views }: { views: ReactNode }) {
  const scope = useScope(), query = { scope: scope.param };
  // Before the clubs are known, one club would be taken for all of them.
  const q = useQuery({ queryKey: ["reports", "staying", query], queryFn: () => ask(api.GET("/v1/reports/staying", { params: { query } })), enabled: scope.all.length > 0, staleTime: 60_000 });
  const r = q.data, after = r?.after ?? [1, 3, 6, 12, 24], nobody = !r?.rows.some((x) => x.joined);
  return (
    <Page title="Memberships" fill views={views}>
      <section className="report-stay" tabIndex={0} aria-label="How long they stay">
        {!(r && nobody) && <header>
          <h2>Still members after</h2>
          <p className="quiet">Of the memberships that began in a month, the share that still went on so many months after their own first day. A dash means that day is not over for all of them.</p>
        </header>}
        {q.error && !r ? <State error={q.error} again={() => q.refetch()} /> : r && nobody ? <State title="Nobody has joined through Harbor yet">{r.brought_in > 0 && brought(r.brought_in)}</State> : (
          <>
            <table className="report-rows" aria-busy={!r}>
              <thead><tr><th scope="col">Joined in</th><th scope="col" className="right">Joined</th>{after.map((n) => <th scope="col" className="right" key={n}>{many(n, "month")}</th>)}</tr></thead>
              <tbody>
                {r ? r.rows.map((x) => (
                  <tr key={x.month}>
                    <th scope="row">{month(x.month)} {x.month.slice(0, 4)}</th><td className="right">{count(x.joined)}</td>
                    {x.stayed.map((n, i) => <td className="right" key={after[i]}>{n === null || n === undefined || !x.joined ? <span className="quiet"><span aria-hidden="true">{"\u2013"}</span><span className="hidden">{x.joined ? "Not over yet" : "Nobody joined"}</span></span> : x.joined < FEW ? <span className="quiet">{count(n)} of {count(x.joined)}</span> : <><b>{share(n / x.joined)}</b><span className="of wide-only">{count(n)}</span></>}</td>)}
                  </tr>
                )) : Array.from({ length: 26 }, (_, n) => <tr key={n}><th scope="row"><Bone width="8ch" /></th>{Array.from({ length: 6 }, (_, i) => <td className="right" key={i}><Bone width="4ch" /></td>)}</tr>)}
              </tbody>
            </table>
            <p className="quiet">{r ? <>{r.brought_in > 0 && `${brought(r.brought_in)} `}Updated {clock(r.as_of)}.</> : <Slow waits={q.isPending} />}</p>
          </>
        )}
      </section>
    </Page>
  );
}

const brought = (n: number) => `${many(n, "membership")} brought in from another system ${n === 1 ? "is" : "are"} not counted, because Harbor does not know who left before the move.`;
