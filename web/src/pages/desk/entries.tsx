import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { count } from "../../format";
import { Empty, Failed, LinkButton, List, Loading, Page, Problem, Section, Views } from "../../ui";
import { inWords } from "../schedule/data";
import { when } from "./common";

const how: Record<string, string> = { code: "Code on a phone", card: "Card", no_card: "Without a card", guest: "Guest" };

type Row = Schemas["EntryRow"];
/** The scanner told nothing, so nothing is said about whoever holds the card. */
export const unread = (e: Row) => e.reason === "not_read";
export const whose = (e: Row) => e.name ?? (unread(e) ? "Card not read" : "Nobody's card");

export const useEntries = (filter: { club_id?: string; person_id?: string; let_in?: boolean; reason?: string }) => useInfiniteQuery({
  queryKey: ["entries", filter], initialPageParam: undefined as string | undefined,
  queryFn: ({ pageParam }) => ask(api.GET("/v1/desk/entries", { params: { query: { ...filter, after: pageParam } } })),
  getNextPageParam: (last) => last.next ?? undefined, placeholderData: (before) => before,
});

export function EntryList({ query, person }: { query: ReturnType<typeof useEntries>; person?: boolean }) {
  const rows = query.data?.pages.flatMap((p) => p.entries) ?? [];
  if (query.error) return <Failed error={query.error} again={() => query.refetch()} />;
  if (!query.data) return <Loading />;
  if (!rows.length) return <Empty title={person ? "No visits yet" : "Nobody yet"} />;
  const answer = (e: Schemas["EntryRow"]) => (e.undone ? <span className="quiet">Undone</span> : <>{e.let_in ? (e.overruled ? "Let in" : "Came in") : <Problem>{unread(e) ? "Not read" : "Not let in"}</Problem>}{(e.note ?? (!e.let_in && e.words)) && <small>{e.note ?? inWords(e.words)}</small>}</>);
  return (
    <List
      label="Check-ins" rows={rows} old={query.isPlaceholderData} id={(e) => e.id} first={person ? "When" : "Name"} to={!person ? (e) => (e.person_id ? `/members/${e.person_id}` : "/entries") : undefined}
      name={(e) => (person ? when(e.happened_at, e.time_zone) : whose(e))}
      columns={[
        ...(person ? [] : [{ name: "When", cell: (e: Schemas["EntryRow"]) => when(e.happened_at, e.time_zone) }]),
        { name: "Where", cell: (e) => <>{e.point ?? "Front desk"}{e.offline && <small>Without a connection</small>}</> },
        { name: "With", cell: (e) => how[e.how] ?? e.how },
        { name: "Answer", phone: true, cell: answer },
      ]}
      more={query.hasNextPage ? { busy: query.isFetchingNextPage, load: () => query.fetchNextPage() } : undefined}
    />
  );
}

/** Which scanner fails how often. Below one scan in fifty a card was only held badly. */
function Readings({ club }: { club?: string }) {
  const q = useQuery({ queryKey: ["entries", "readings", club], queryFn: () => ask(api.GET("/v1/desk/readings", { params: { query: { club_id: club } } })) });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={3} />;
  if (!q.data.length) return null;
  const share = (r: Schemas["Reading"]) => { const text = `${count(r.not_read)} of ${count(r.scans)}`; return r.not_read * 50 > r.scans ? <Problem>{text}</Problem> : text; };
  return (
    <Section title="The last 7 days">
      <List
        label="How cards are read" headed rows={q.data} id={(r) => `${r.club_id} ${r.point_id}`} first="Where" name={(r) => r.point ?? "Front desk"}
        columns={[
          ...(club ? [] : [{ name: "Club", cell: (r: Schemas["Reading"]) => r.club }]),
          { name: "Not read", phone: true, cell: share },
          { name: "Nobody's card", cell: (r) => count(r.nobodys) },
          { name: "Last not read", cell: (r) => (r.last_not_read ? when(r.last_not_read, r.time_zone) : "") },
        ]}
      />
    </Section>
  );
}

export function Entries() {
  const [query] = useSearchParams();
  const { id: club, club: at } = useClub();
  const show = query.get("show") ?? "";
  const entries = useEntries({ club_id: club || undefined, let_in: show === "refused" ? false : undefined, reason: show === "unread" ? "not_read" : undefined });
  const inside = entries.data?.pages[0]?.in_today;
  return (
    <Page title="Check-ins" about={inside != null && at && (inside ? `${count(inside)} ${inside === 1 ? "person" : "people"} checked in at ${at.name} today.` : `No one has checked in at ${at.name} yet today.`)} actions={<LinkButton kind="main" to="/desk">Open front desk</LinkButton>}>
      <Views label="Views" items={[{ to: "/entries", name: "Everyone", on: !show }, { to: "/entries?show=refused", name: "Not let in", on: show === "refused" }, { to: "/entries?show=unread", name: "Cards not read", on: show === "unread" }]} />
      {show === "unread" && <Readings club={club || undefined} />}
      <EntryList query={entries} />
    </Page>
  );
}
