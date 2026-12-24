import { useInfiniteQuery } from "@tanstack/react-query";
import { useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { count } from "../../format";
import { Empty, Failed, LinkButton, List, Loading, Page, Problem, Views } from "../../ui";
import { when } from "./common";

const how: Record<string, string> = { code: "Code on a phone", card: "Card", no_card: "Without a card", guest: "Guest" };

export const useEntries = (filter: { club_id?: string; person_id?: string; let_in?: boolean }) => useInfiniteQuery({
  queryKey: ["entries", filter], initialPageParam: undefined as string | undefined,
  queryFn: ({ pageParam }) => ask(api.GET("/v1/desk/entries", { params: { query: { ...filter, after: pageParam } } })),
  getNextPageParam: (last) => last.next ?? undefined, placeholderData: (before) => before,
});

export function EntryList({ query, person }: { query: ReturnType<typeof useEntries>; person?: boolean }) {
  const rows = query.data?.pages.flatMap((p) => p.entries) ?? [];
  if (query.error) return <Failed error={query.error} again={() => query.refetch()} />;
  if (!query.data) return <Loading />;
  if (!rows.length) return <Empty title={person ? "No visits yet" : "No entries yet"} />;
  const answer = (e: Schemas["EntryRow"]) => (e.undone ? <span className="quiet">Undone</span> : <>{e.let_in ? "Came in" : <Problem>Not let in</Problem>}{(e.note ?? (!e.let_in && e.words)) && <small>{e.note ?? e.words}</small>}</>);
  return (
    <List
      label="Entries" rows={rows} old={query.isPlaceholderData} id={(e) => e.id} first={person ? "When" : "Name"} to={!person ? (e) => (e.person_id ? `/members/${e.person_id}` : "/entries") : undefined}
      name={(e) => (person ? when(e.happened_at, e.time_zone) : e.name ?? "Unknown card")}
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

export function Entries() {
  const [query] = useSearchParams();
  const { id: club, club: at } = useClub();
  const show = query.get("show") ?? "";
  const entries = useEntries({ club_id: club || undefined, let_in: show === "refused" ? false : undefined });
  const inside = entries.data?.pages[0]?.in_today;
  return (
    <Page title="Entries" about={inside != null && at && (inside ? `${count(inside)} ${inside === 1 ? "person" : "people"} checked in at ${at.name} today.` : `No one has checked in at ${at.name} yet today.`)} actions={<LinkButton kind="main" to="/desk">Open front desk</LinkButton>}>
      <Views label="Views" items={[{ to: "/entries", name: "Everyone", on: !show }, { to: "/entries?show=refused", name: "Not let in", on: show === "refused" }]} />
      <EntryList query={entries} />
    </Page>
  );
}
