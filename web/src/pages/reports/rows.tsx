import { useInfiniteQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { count, date, many, money } from "../../format";
import { Bone, Button, State } from "../../ui";

type Row = Schemas["ReportRow"];

/** The rows one number counts. Together they are the number, and the line below them says so. */
export function Rows({ number, day, from, by, its, scope, clubs, wide }: { number: string; day: string; /** The first day, when it is about several. */ from?: string; /** Only the classes of one row of a report. */ by?: string; its?: string; scope?: string; /** Says at which club each one is. */ clubs: boolean; /** Has the whole page, and room for all there is to say. */ wide?: boolean }) {
  const q = useInfiniteQuery({
    queryKey: ["reports", "rows", number, from, day, by, its, scope], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/reports/rows/page", { params: { query: { number, from, day, by, key: its, scope, after: pageParam, limit: 100 } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const taught = number === "taught", classes = taught || number === "attendance", leaves = number === "cancelled" || number === "left";
  if (q.error && !q.data) return <State error={q.error} again={() => q.refetch()} />;
  const rows = q.data?.pages.flatMap((p) => p.rows), total = q.data?.pages[0]?.total;
  if (rows && !rows.length) return <State title={classes ? "No classes" : "Nobody"} />;
  return (
    <>
      <table className={wide ? "report-rows roomy" : "report-rows"} aria-busy={!rows}>
        <thead><tr><th scope="col">{classes ? "Class" : "Member"}</th>{classes ? <><th scope="col" className="right">{taught ? "Hours" : "Came"}</th><th scope="col" className="right">{taught ? "Part" : "Booked"}</th>{wide && <><th scope="col" className="right wide-only">No-shows</th><th scope="col" className="right wide-only">Late cancellations</th></>}</> : <><th scope="col">Plan</th>{wide && <><th scope="col" className="right">Price</th><th scope="col" className="wide-only">Starts</th><th scope="col" className="wide-only">Sold by</th><th scope="col" className="wide-only">Came by</th></>}{leaves && <th scope="col" className="right">Last day</th>}</>}</tr></thead>
        <tbody>
          {rows ? rows.map((r) => classes ? <Class key={r.id} of={r} clubs={clubs} dated={from !== undefined && from !== day} wide={wide} taught={taught} /> : <Member key={r.id} of={r} clubs={clubs} last={leaves} wide={wide} />)
            : Array.from({ length: 12 }, (_, n) => <tr key={n}><th scope="row"><Bone width={`${10 + ((n * 5) % 7)}ch`} /></th><td className={classes ? "right" : undefined}><Bone width="6ch" /></td>{(classes || leaves) && <td className="right"><Bone width="4ch" /></td>}{classes && wide && <><td className="right wide-only"><Bone width="2ch" /></td><td className="right wide-only"><Bone width="2ch" /></td></>}{!classes && wide && ["8ch", "10ch", "10ch", "5ch"].map((w, i) => <td key={i} className={i ? "wide-only" : "right"}><Bone width={w} /></td>)}</tr>)}
        </tbody>
      </table>
      <div className="report-more">
        <span role="status">{rows && total && (rows.length < total.count ? `${count(rows.length)} of ${count(total.count)}` : classes ? `${many(total.count, "class", "classes")}, ${taught ? `${tenth.format(total.value / 60)} hours` : `${count(total.value)} came`}` : many(total.count, "membership"))}</span>
        {q.hasNextPage && <Button small busy={q.isFetchingNextPage} onClick={() => void q.fetchNextPage()}>Show more</Button>}
      </div>
    </>
  );
}

const tenth = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }), parts: Record<string, string> = { lead: "Led", assistant: "Assisted", cover: "Covered" };
const hour = new Intl.DateTimeFormat(undefined, { timeStyle: "short", timeZone: "UTC" });

function Class({ of: r, clubs, dated, wide, taught }: { of: Row; clubs: boolean; dated: boolean; wide?: boolean; taught: boolean }) {
  return (
    <tr>
      <th scope="row">{r.name}<small>{[dated && r.starts_local && date(r.starts_local.slice(0, 10)), r.starts_local && hour.format(new Date(`${r.starts_local}:00Z`)), clubs && r.club_name].filter(Boolean).join(", ")}</small></th>
      {taught ? <><td className="right">{tenth.format(r.value / 60)}</td><td className="right">{parts[r.role ?? ""] ?? r.role}</td></> : <>
        <td className="right">{r.not_marked ? <span className="quiet">Not marked</span> : count(r.value)}</td>
        <td className="right">{count(r.booked ?? 0)}<small>of {count(r.places ?? 0)}</small></td>
      </>}
      {wide && <><td className="right wide-only">{count(r.no_shows ?? 0)}</td><td className="right wide-only">{count(r.late_cancellations ?? 0)}</td></>}
    </tr>
  );
}

const often: Record<string, string> = { monthly: " a month", yearly: " a year", once: " once" };
const ways: Record<string, string> = { staff: "Desk", key: "Online", import: "Import" };

function Member({ of: r, clubs, last, wide }: { of: Row; clubs: boolean; last: boolean; wide?: boolean }) {
  return (
    <tr>
      <th scope="row">{r.person_id ? <Link to={`/members/${r.person_id}`}>{r.name}</Link> : r.name || "No name"}{clubs && <small>{r.club_name}</small>}</th>
      <td>{r.plan}{wide && r.came_by && <small className="only-small">{[ways[r.came_by], r.came_by === "staff" && r.sold_by].filter(Boolean).join(", ")}</small>}</td>
      {wide && <>
        <td className="right">{r.price_minor === null || r.price_minor === undefined || !r.currency ? <span className="quiet">Not known</span> : <>{money(r.price_minor, r.currency)}{often[r.every ?? ""]}</>}</td>
        <td className="wide-only">{r.starts_on && date(r.starts_on)}</td>
        <td className="wide-only">{r.sold_by ?? <span className="quiet">Not known</span>}</td>
        <td className="wide-only">{ways[r.came_by ?? ""] ?? <span className="quiet">Not known</span>}</td>
      </>}
      {last && <td className="right">{r.taken_back ? <span className="quiet">Taken back</span> : r.last_day ? date(r.last_day) : null}</td>}
    </tr>
  );
}
