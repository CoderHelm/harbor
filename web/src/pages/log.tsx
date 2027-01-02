import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { useClock, useClub } from "../club";
import { clockIn, count, dayIn, local, momentIn, todayIn, zoneName } from "../format";
import { may, type Session, useMay, useSession } from "../session";
import { Addresses, Failed, Loading, More, Section, TextButton } from "../ui";
import { useAddress } from "./content/data";
import "./activity.css";

export type AuditEntry = Schemas["AuditEntry"];
type Asked = Schemas["AuditFind"];
export type Find = { [K in keyof Asked]: Exclude<Asked[K], null> };

/** The page of each thing a line can name, and what opens it. */
const pages: Record<string, [to: (id: string) => string, needs: string]> = {
  person: [(id) => `/members/${id}`, "people.read"],
  staff_user: [(id) => `/settings/staff/${id}`, "staff.manage"],
  role: [(id) => `/settings/roles/${id}`, "staff.manage"],
  company: [(id) => `/companies/${id}`, "people.read"],
  instructor: [(id) => `/coaches/${id}`, "schedule.read"],
  offering: [(id) => `/programs/${id}`, "schedule.read"],
  release: [(id) => `/changes/releases/${id}`, "content.read"],
  image: [() => "/images", "content.read"],
};
/** These have a page and no name of their own. */
const views: typeof pages = {
  import: [(id) => `/move/${id}`, "imports.run"],
  price_increase: [(id) => `/price-increases/${id}`, "memberships.read"],
  invoice: [(id) => `/invoices/${id}`, "billing.read"],
};
const pageOf = (all: typeof pages, kind: string, id: string, session?: Session) => {
  const page = all[kind];
  return page && may(session, [page[1]]) ? page[0](id) : undefined;
};

/** The sentence, with the names in it as links. What the page is about is no link. */
function Title({ entry: e, here }: { entry: AuditEntry; here?: string }) {
  const session = useSession().data;
  const kind = e.subject_type === "content" ? String(((e.after ?? e.before) as { kind?: string } | null)?.kind ?? "") : "";
  const reads = Boolean(kind) && may(session, ["content.read"]), record = useAddress(reads);
  let parts: ReactNode[] = [e.title];
  for (const l of e.links) {
    const to = l.id !== here && (l.kind === "content" ? reads && record(kind, l.id) : pageOf(pages, l.kind, l.id, session));
    if (!to) continue;
    parts = parts.flatMap((p): ReactNode[] => {
      const at = typeof p === "string" ? p.indexOf(l.text) : -1;
      return typeof p === "string" && at >= 0 ? [p.slice(0, at), <Link key={l.id} className="link" to={to}><Addresses text={l.text} /></Link>, p.slice(at + l.text.length)] : [p];
    });
  }
  const view = e.subject_id !== here && pageOf(views, e.subject_type, e.subject_id, session);
  return <>{parts.map((p, n) => (typeof p === "string" ? <Addresses key={n} text={local(p)} /> : p))}{view && <> <Link className="link" to={view} aria-label={`View: ${e.title}`}>View</Link></>}</>;
}

/** One clock for a list over clubs: that of the club it is narrowed to or that they share, and with clubs in several time zones that of the reader. */
export function useListClock(club_id?: string) {
  const { club, clubs } = useClub(), several = useSeveral(), one = clubs.find((c) => c.id === club_id) ?? club;
  return one?.time_zone ?? (several ? Intl.DateTimeFormat().resolvedOptions().timeZone : clubs[0]?.time_zone);
}
const useSeveral = () => new Set(useClub().clubs.map((c) => c.time_zone)).size > 1;
const zoneNow = (zone: string) => zoneName(new Date().toISOString(), zone);

function Line({ entry: e, here, clock, inner }: { entry: AuditEntry; here?: string; clock?: string; /** One of the lines that another one stands for. */ inner?: boolean }) {
  const [open, setOpen] = useState(false), own = useClock(), several = useSeveral();
  // Without a clock for the whole list a line goes by that of its club, and says which one that is.
  const at = e.occurred_at, zone = clock ?? e.time_zone ?? own.zone(at), said = zoneName(at, zone);
  return (
    <>
      <tr className={inner ? "inner" : undefined}>
        <td><time dateTime={at}>{dayIn(at, zone) === todayIn(zone) ? clockIn(at, zone) : momentIn(at, zone)}</time>{several && !(clock && said === zoneNow(clock)) && <small>{said}</small>}</td>
        <td>
          <Title entry={e} here={here} />
          {e.details.map((d) => <small key={d}><Addresses text={local(d)} /></small>)}
          {e.reason && <small>Reason: <Addresses text={e.reason} /></small>}
          {e.times && e.times > 1 && <small>{count(e.times)} times within an hour</small>}
          {e.club && several && !e.title.includes(e.club) && <small>{e.club}</small>}
          <small className="by">By <Addresses text={e.by} /></small>
          {e.count && e.part_of && !inner && <TextButton aria-expanded={open} onClick={() => setOpen(!open)}>{open ? "Close" : `Show all ${count(e.count)}`}</TextButton>}
        </td>
        <td><Addresses text={e.by} /></td>
      </tr>
      {open && <Inner part={e.part_of!} clock={clock} />}
    </>
  );
}

function useLines(find: Find, clock?: string) {
  const chosen = useClub().club?.time_zone, time_zone = clock ?? chosen;
  return useInfiniteQuery({
    queryKey: ["audit", find, time_zone], initialPageParam: undefined as string | undefined, placeholderData: keepPreviousData,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/audit-log", { params: { query: { ...find, time_zone, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
}

function Inner({ part, clock }: { part: string; clock?: string }) {
  const q = useLines({ part_of: part }, clock);
  return (
    <>
      {q.data?.pages.flatMap((p) => p.entries).map((e) => <Line key={e.id} entry={e} clock={clock} inner />)}
      {(!q.data || q.hasNextPage) && <tr className="inner whole-row"><td colSpan={3}>{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={1} /> : <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}</td></tr>}
    </>
  );
}

/** What was done, as sentences: for everything, one person or one thing. */
export function Log({ find, clock, here, empty, first }: { find: Find; /** The time zone of every line. Left out on the page of one thing, which has the clock of its club. */ clock?: string; /** The id of what the page is about. */ here?: string; empty: ReactNode; /** Only the newest. */ first?: boolean }) {
  const q = useLines(find, clock), several = useSeveral();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={find.limit ?? 8} />;
  const entries = q.data.pages.flatMap((p) => p.entries);
  if (!entries.length) return empty;
  return (
    <>
      <table className={q.isPlaceholderData ? "log old" : "log"}>
        <thead><tr><th scope="col">When{clock && several && `, ${zoneNow(clock)}`}</th><th scope="col">What</th><th scope="col">By</th></tr></thead>
        <tbody>{entries.map((e) => <Line key={e.id} entry={e} here={here} clock={clock} />)}</tbody>
      </table>
      {q.hasNextPage && !first && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
    </>
  );
}

/** The newest lines about one thing on its own page, for those who can see Activity. */
export function Recorded({ id }: { id: string }) {
  const sees = useMay("audit.read");
  if (!sees) return null;
  return <Section title="History" aside={<Link className="link" to={`/activity?subject_id=${id}`}>See all</Link>}><Log find={{ subject_id: id, limit: 5 }} here={id} first empty={<p className="quiet">No changes to show.</p>} /></Section>;
}
