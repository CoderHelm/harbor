import { keepPreviousData, useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useDeferredValue, useState } from "react";
import { Navigate, useParams } from "react-router";
import api, { ask } from "../../api";
import { useClub } from "../../club";
import { ago, count, every, local } from "../../format";
import { useMay } from "../../session";
import { Button, type Column, Empty, Failed, List, Loading, Page, Search, Views } from "../../ui";
import { image, type Kind, listed, newOne, pageOf, range, type Row, standing, useAddress, useKinds } from "./data";
import { Differences } from "./differences";
import { New } from "./dialogs";
import "../content.css";

const states: [value: string, name: string][] = [["", "Any status"], ["live", "Live"], ["draft", "Has a draft"], ["asked", "Waits for review"], ["approved", "Approved"], ["next", "Starts later"], ["gone", "Not offered any more"]];

/** The records of every kind that belongs on this page, one view for each kind. An address from before a kind moved leads to where it is now. */
function Lists({ page, title, about }: { page: string; title: string; about?: string }) {
  const { kind: code } = useParams();
  const kinds = useKinds();
  const here = (kinds.data ?? []).filter((k) => pageOf(k) === page && !k.ended);
  const kind = code ? here.find((k) => k.code === code) : here[0];
  if (kinds.error) return <Page title={title}><Failed error={kinds.error} again={() => kinds.refetch()} /></Page>;
  if (!kinds.data) return <Page title={title}><Loading rows={8} /></Page>;
  const moved = !kind && kinds.data.find((k) => k.code === code);
  if (moved) return <Navigate to={pageOf(moved)} replace />;
  if (!kind) return <Page title="Not found"><Empty title="There is nothing at this address" /></Page>;
  return <Kinds key={kind.code} {...{ page, title, about, here, kind }} />;
}

function Kinds({ page, title, about, here, kind }: { page: string; title: string; about?: string; here: Kind[]; kind: Kind }) {
  const { id: club } = useClub();
  const [text, setText] = useState("");
  const [state, setState] = useState("");
  const [adding, setAdding] = useState(false);
  const search = useDeferredValue(text.trim());
  const address = useAddress();
  const q = useInfiniteQuery({
    queryKey: ["content", "list", kind.code, search, state, club], initialPageParam: undefined as string | undefined, placeholderData: keepPreviousData,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/content", { params: { query: { kind: kind.code, search: search || undefined, state: state || undefined, club_id: club || undefined, after: pageParam, limit: 50 } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });
  // How many hold a plan is counted by the members, not kept with the words about it.
  const held = useQuery({ queryKey: ["plans"], queryFn: () => ask(api.GET("/v1/plans")), enabled: kind.code === "plan", retry: false });
  const rows = q.data?.pages.flatMap((p) => p.items) ?? [];
  const writes = useMay("content.write"), add = writes && <Button kind="main" onClick={() => setAdding(true)}>{newOne(kind)}</Button>;
  const pictures = kind.section === "say" && rows.some((r) => r.image);
  const columns: Column<Row>[] = [
    ...(kind.sold ? [{ name: "Price", phone: true, cell: (r: Row) => { const cadence = held.data?.find((p) => p.id === r.id)?.billing_cadence; return r.prices.length ? <>{range(r.prices)}{cadence && <small>{every[cadence]}</small>}</> : <span className="quiet">None</span>; } }] : []),
    ...(pictures ? [{ name: "Image", quiet: true, cell: (r: Row) => r.image && <img src={image(r.image, 320)} alt="" loading="lazy" /> }] : []),
    ...(kind.code === "freeze_policy" ? [
      { name: "Plans", cell: (r: Row) => r.says.products ?? "All plans" },
      { name: "Clubs", cell: (r: Row) => (r.clubs.length ? r.says.clubs : "All clubs") },
      { name: "Limit", cell: (r: Row) => <>{r.says.days_a_year ? `${r.says.days_a_year} a year` : "None in a year"}{r.says.max_days && <small>{r.says.max_days} at a time</small>}</> },
      { name: "Fee", right: true, cell: (r: Row) => r.says.monthly_fee ? <>{local(r.says.monthly_fee)}<small>{r.says.fee_once === "Yes" ? "once" : "a month"}</small></> : "None" },
    ] : []),
    { name: "Status", phone: !kind.sold, cell: (r) => { const [word, coming] = standing(r); return <>{word}{coming && <small>{coming}</small>}</>; } },
    { name: "Last change", cell: (r) => <>{ago(r.updated_at)}{r.updated_by && <small>{r.updated_by}</small>}</> },
    ...(kind.code === "plan" ? [{ name: "Members", right: true, cell: (r: Row) => { const n = held.data?.find((p) => p.id === r.id)?.live; return n ? count(n) : ""; } }] : []),
  ];
  const narrowed = search || state || club;
  return (
    <Page title={title} about={about ?? kind.about} actions={(rows.length > 0 || narrowed) && add}>
      {page === "/rules" && <Differences />}
      {here.length > 1 && <Views label={title} items={here.map((k, n) => ({ to: n ? `${page}/${k.code}` : page, name: k.plural, on: k === kind }))} />}
      {(rows.length > 7 || text || state) && (
        <Search label={`Search ${kind.plural.toLowerCase()}`} hint={`Search ${kind.plural.toLowerCase()}`} value={text} onChange={setText}>
          <select aria-label="Status" value={state} onChange={(e) => setState(e.target.value)}>{states.map(([value, name]) => <option key={value} value={value}>{name}</option>)}</select>
        </Search>
      )}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={6} /> : !rows.length ? (
        narrowed ? <Empty title="Nothing matches" action={text || state ? <Button onClick={() => { setText(""); setState(""); }}>Show all</Button> : undefined}>{club && !text && !state ? "Nothing here is for the club chosen above." : "Try another word or status."}</Empty>
          : <Empty title={`No ${(kind.section === "rules" ? kind.name : kind.plural).toLowerCase()} yet`} action={add}>{kind.about}</Empty>
      ) : (
        <div className={pictures ? "with-pictures" : undefined}>
          <List
            label={kind.plural} rows={rows} old={q.isPlaceholderData} id={(r) => r.id} to={(r) => address(kind.code, r.id)}
            name={(r) => r.title || `Unnamed ${kind.name.toLowerCase()}`}
            sub={(r) => (kind.code === "freeze_policy" ? r.says.freeze_kind : listed(r.summary.map(local)))} columns={columns} more={q.hasNextPage ? { busy: q.isFetchingNextPage, load: () => void q.fetchNextPage() } : undefined}
          />
        </div>
      )}
      {adding && <New kind={kind} start={club && kind.fields.some((f) => f.name === "clubs" && f.required) ? { clubs: [club] } : undefined} onClose={() => setAdding(false)} />}
    </Page>
  );
}

export const Sell = () => <Lists page="/plans" title="Products" />;
export const Prices = () => <Lists page="/prices" title="Prices" />;
export const Discounts = () => <Lists page="/discounts" title="Discounts" />;
export const TaxCodes = () => <Lists page="/settings/tax-codes" title="Tax and account codes" />;
export const Messages = () => <Lists page="/settings/messages" title="Automatic messages" />;
export const ClubHours = () => <Lists page="/settings/club-hours" title="Club hours" />;
export const Rules = () => <Lists page="/rules" title="Policies" />;
export const Paperwork = () => <Lists page="/paperwork" title="Paperwork" />;
export const Website = () => <Lists page="/website" title="Website and news" about="What people read on your website and in your app." />;
