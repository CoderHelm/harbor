import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import { useSearchParams } from "react-router";
import api, { ask } from "../../api";
import { useClub } from "../../club";
import { count, date, local } from "../../format";
import { may, useSession } from "../../session";
import { Button, Empty, Failed, Filters, List, Loading, Page, TextButton } from "../../ui";
import { rightToUndo, useTakeBack } from "./data";
import { because } from "./history";

const kinds: Record<string, string> = {
  freeze: "Freezes", unfreeze: "Freezes that end", cancel: "Leaving", buy_out: "Buying out", change_plan: "Changing plan", price: "Prices", transfer_club: "Moving club", transfer_person: "Going to another person", change_payer: "Changing payer",
  extend: "Last days", free_days: "Free days", add_person: "People added", remove_person: "People removed", add_addon: "Extras", end_addon: "Extras that end", start_share: "Companies that start paying", end_share: "Companies that stop paying",
};

/** Every change that was planned and has not happened yet, soonest first. */
export function Coming() {
  const { id: club, clubs } = useClub();
  const [query, setQuery] = useSearchParams();
  const kind = query.get("kind") ?? "";
  const takeBack = useTakeBack(), session = useSession().data;
  const q = useInfiniteQuery({
    queryKey: ["coming", club, kind], initialPageParam: undefined as string | undefined, placeholderData: keepPreviousData,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/membership-changes", { params: { query: { club_id: club || undefined, kind: kind || undefined, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  const all = q.data?.pages[0]?.kinds ?? [], total = all.reduce((n, k) => n + k.count, 0);
  const rows = q.data?.pages.flatMap((p) => p.changes) ?? [];
  return (
    <Page title="Scheduled changes" about={q.data && total > 0 && `${count(total)} planned${club ? ` at ${clubs.find((c) => c.id === club)?.name}` : ""}. Each takes effect by itself on its day.`}>
      {total > 0 && <Filters><select aria-label="Kind" value={kind} onChange={(e) => setQuery(e.target.value ? { kind: e.target.value } : {}, { replace: true })}><option value="">Any kind</option>{all.map((k) => <option key={k.kind} value={k.kind}>{kinds[k.kind] ?? k.kind}, {count(k.count)}</option>)}</select></Filters>}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : !rows.length ? (kind ? <Empty title="Nothing of this kind is planned" action={<Button onClick={() => setQuery({}, { replace: true })}>Show all</Button>} /> : <Empty title="Nothing is planned">A freeze, a new plan or a last day that is still ahead shows here.</Empty>) : (
        <List
          label="Scheduled changes" first="Member" rows={rows} old={q.isPlaceholderData} id={(e) => e.id} name={(e) => e.person ?? "Nobody"} sub={(e) => (club ? e.plan : `${e.plan}, ${e.club}`)} to={(e) => `/members/${e.person_id}`}
          columns={[
            { name: "Change", cell: (e) => <>{e.title}<small>{local(e.text)}</small>{e.why_not && <small>Will not happen. {local(e.why_not)}</small>}</> },
            { name: "On", phone: true, cell: (e) => <><span className="whole-name">{date(e.on)}</span><small className="only-small">{e.title}</small></> },
            { name: "By", cell: (e) => <>{e.by}<small>{because(e)}</small></> },
            { name: "Undo", quiet: true, right: true, cell: (e) => may(session, [rightToUndo(e.kind)]) && e.can_undo && <TextButton aria-label={`Undo ${e.title} for ${e.person ?? "nobody"}`} onClick={() => takeBack(e)}>Undo</TextButton> },
          ]}
          more={q.hasNextPage ? { busy: q.isFetchingNextPage, load: () => q.fetchNextPage() } : undefined}
        />
      )}
    </Page>
  );
}
