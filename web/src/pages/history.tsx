import { useInfiniteQuery } from "@tanstack/react-query";
import { Fragment, type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../api";
import { count, dayIn, dayWord, local, stamp } from "../format";
import { may, type Session, useSession } from "../session";
import { Failed, Loading, More, TextButton } from "../ui";
import { Addresses } from "./settings/email";
import "./activity.css";

export type AuditEntry = Schemas["AuditEntry"];
type Asked = Schemas["AuditFind"];
export type Find = { [K in keyof Asked]: Exclude<Asked[K], null> };

/** The page of each thing a line can name, and what someone needs to open it. */
const pages: Record<string, [to: (id: string) => string, needs: string]> = {
  person: [(id) => `/members/${id}`, "people.read"],
  staff_user: [(id) => `/settings/staff/${id}`, "staff.manage"],
  role: [(id) => `/settings/roles/${id}`, "staff.manage"],
  company: [(id) => `/companies/${id}`, "people.read"],
  instructor: [(id) => `/coaches/${id}`, "schedule.read"],
  offering: [(id) => `/programs/${id}`, "schedule.read"],
  move: [(id) => `/move/club/${id}`, "imports.run"],
};
/** These have a page and no name of their own. */
const views: typeof pages = {
  import: [(id) => `/move/${id}`, "imports.run"],
  price_increase: [(id) => `/price-increases/${id}`, "memberships.read"],
  billing_run: [(id) => `/billing/${id}`, "billing.read"],
  invoice: [(id) => `/invoices/${id}`, "billing.read"],
};
const address = (all: typeof pages, kind: string, id: string, session?: Session) => {
  const page = all[kind];
  return page && may(session, [page[1]]) ? page[0](id) : undefined;
};

/** The sentence, with the names in it as links. What the page is about is no link. */
function Title({ entry: e, here }: { entry: AuditEntry; here?: string }) {
  const session = useSession().data;
  let parts: ReactNode[] = [e.title];
  for (const l of e.links) {
    const to = l.id !== here && address(pages, l.kind, l.id, session);
    if (!to) continue;
    parts = parts.flatMap((p): ReactNode[] => {
      const at = typeof p === "string" ? p.indexOf(l.text) : -1;
      return typeof p === "string" && at >= 0 ? [p.slice(0, at), <Link key={l.id} className="link" to={to}><Addresses text={l.text} /></Link>, p.slice(at + l.text.length)] : [p];
    });
  }
  const view = e.subject_id !== here && address(views, e.subject_type, e.subject_id, session);
  return <>{parts.map((p, n) => (typeof p === "string" ? <Addresses key={n} text={local(p)} /> : p))}{view && <> <Link className="link" to={view} aria-label={`View: ${e.title}`}>View</Link></>}</>;
}

type Shown = { /** The id of what the page is about. */ here?: string; /** What can be done about a line, such as undoing it. */ action?: (entry: AuditEntry) => ReactNode };

function Line({ entry: e, here, action, inner, under }: { entry: AuditEntry; inner?: boolean; /** The day it stands under, which need not be said again. */ under?: string } & Shown) {
  const [open, setOpen] = useState(false);
  const by = <><Addresses text={e.by} />{e.from && `, ${e.from}`}</>;
  return (
    <>
      <tr className={inner ? "inner" : undefined}>
        <td><time dateTime={e.occurred_at}>{stamp(e.occurred_at, e.time_zone, under)}</time></td>
        <td>
          <Title entry={e} here={here} />
          {e.details.map((d) => <small key={d}><Addresses text={local(d)} /></small>)}
          {e.reason && <small>Reason: <Addresses text={e.reason} /></small>}
          {e.times && <small>{count(e.times)} times within the hour</small>}
          <small className="by">By {by}</small>
          {e.count && e.part_of && !inner && <TextButton aria-expanded={open} onClick={() => setOpen(!open)}>{open ? "Close" : `Show all ${count(e.count)}`}</TextButton>}
          {action?.(e)}
        </td>
        <td><Addresses text={e.by} />{e.from && <small>{e.from}</small>}</td>
      </tr>
      {open && <Inner part={e.part_of!} under={under} />}
    </>
  );
}

export function useLines(find: Find, enabled = true) {
  return useInfiniteQuery({
    enabled,
    queryKey: ["audit", find], initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/audit-log", { params: { query: { ...find, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
}

/** The lines one line stands for, under it. */
function Inner({ part, under }: { part: string; under?: string }) {
  const q = useLines({ part_of: part });
  return (
    <>
      {q.data?.pages.flatMap((p) => p.entries).map((e) => <Line key={e.id} entry={e} inner under={under} />)}
      {(!q.data || q.hasNextPage) && <tr className="inner"><td colSpan={3}>{q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={1} /> : <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}</td></tr>}
    </>
  );
}

/** Lines of the history as sentences: when, what and by whom. With `days` each day has a heading. */
export function Lines({ entries, days, ...shown }: { entries: AuditEntry[]; days?: boolean } & Shown) {
  // One clock for the headings, or lines of clubs in two time zones would go back and forth between two days.
  const zone = entries[0]?.time_zone;
  return (
    <table className={days ? "log days" : "log"}>
      <thead><tr><th scope="col">When</th><th scope="col">What</th><th scope="col">By</th></tr></thead>
      <tbody>{entries.map((e, n) => {
        const under = days ? dayIn(e.occurred_at, zone) : undefined;
        const first = under && (n === 0 || dayIn(entries[n - 1]!.occurred_at, zone) !== under);
        return <Fragment key={e.id}>{first && <tr className="group"><th colSpan={3} scope="rowgroup">{dayWord(under, zone)}</th></tr>}<Line entry={e} under={under} {...shown} /></Fragment>;
      })}</tbody>
    </table>
  );
}

/** What was done, for one person, one thing, or whatever is asked for. The same everywhere in Harbor. */
export function History({ find, empty = "Nothing has changed yet.", most, days, ...shown }: { find: Find; empty?: ReactNode; /** Only the first page. */ most?: boolean; days?: boolean } & Shown) {
  const q = useLines(find);
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={find.limit ?? 6} />;
  const entries = q.data.pages.flatMap((p) => p.entries);
  if (!entries.length) return typeof empty === "string" ? <p className="quiet">{empty}</p> : empty;
  return <><Lines entries={entries} days={days} {...shown} />{q.hasNextPage && !most && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}</>;
}
