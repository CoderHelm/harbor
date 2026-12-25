import { useQuery } from "@tanstack/react-query";
import { Link, useSearchParams } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useClub } from "../../club";
import { count } from "../../format";
import { useScope } from "../../scope";
import { type Col, Failed, type FilterField, LinkButton, ListPage, ListPart, Loading, Page, Panel, Problem, Rows, type View, ViewLine } from "../../ui";
import { club, options, useColumns } from "../lists/shared";
import { usePoints, useTimed, useWhen, when } from "./common";
import { inColumn, shortWhy } from "./why";

type Entry = Schemas["ListedEntry"];
const ways: Record<string, string> = { code: "Code on a phone", card: "Card", no_card: "Without a card", guest: "Guest" };
const answers: Record<string, string> = { in: "Came in", anyway: "Let in anyway", refused: "Not let in", not_read: "Not read", undone: "Undone" };
const reasons = ["owes", "unsigned", "frozen", "ended", "no_membership", "other_club", "not_started", "outside_hours", "blocked", "card_ended", "code_old", "not_on_list", "turned_away", "unknown", "closed"];
/** The scanner told nothing, so nothing is said about whoever holds the card. */
const whose = (e: Pick<Entry, "name" | "answer">) => e.name ?? (e.answer === "not_read" ? "Card not read" : "Nobody's card");
const why = (e: Entry) => (e.reason === "ok" || e.answer === "not_read" ? null : shortWhy(e.reason));
const Answer = ({ of: e }: { of: Entry }) => (e.answer === "refused" || e.answer === "not_read" ? <Problem>{answers[e.answer]}</Problem> : <span className={e.answer === "anyway" ? "stands" : "quiet"}>{answers[e.answer]}</span>);

const rest: Col<Entry>[] = [
  { key: "answer", name: "Answer", width: 140, cell: (e) => <Answer of={e} />, phone: "below" },
  { key: "reason", name: "Reason", width: 190, cell: why, phone: "below" },
  { key: "note", name: "Note", width: 210, cell: (e) => e.note },
  { key: "point", name: "Where", width: 150, sort: "point", cell: (e) => e.point ?? "Front desk" },
  { key: "how", name: "With", width: 150, cell: (e) => ways[e.how] ?? e.how },
];
const all = (at: ReturnType<typeof useWhen>): Col<Entry>[] => [
  { key: "happened_at", name: "When", width: 170, sort: "happened_at", cell: (e) => at(e.happened_at, e.time_zone), phone: "right" }, ...rest,
  { key: "club", name: "Club", width: 190, cell: (e) => e.club },
  { key: "by", name: "By", width: 150, off: true, cell: (e) => e.by },
  { key: "number", name: "Number", width: 110, off: true, cell: (e) => e.number },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "refused", name: "Not let in", where: ["answer:any:refused"], without: ["answer"] }, { id: "anyway", name: "Let in anyway", where: ["answer:any:anyway"], without: ["answer"], order: ["happened_at", "reason", "note", "by"] },
  { id: "unread", name: "Cards not read", where: ["answer:any:not_read"], without: ["answer", "reason", "note"] },
];
const READERS = "/entries?show=readers";
const facts = (e: Entry, at: ReturnType<typeof useWhen>): [string, React.ReactNode][] => [
  ["Answer", answers[e.answer]], ["Reason", e.reason !== "ok" && inColumn(e.words)], ["Note", e.note], ["When", at(e.happened_at, e.time_zone)], ["Where", `${e.point ?? "Front desk"}, ${e.club}`],
  ["With", ways[e.how] ?? e.how], ["By", e.by], ["Decided", e.offline && "By the door, without a connection"],
];

/** Everybody who came in, and everybody who did not. */
export function Entries() {
  const [params] = useSearchParams(), at = useWhen(), columns = useColumns(useTimed(all)), scope = useScope(), points = usePoints(scope.kind === "club" ? scope.id : undefined).data;
  if (params.get("show") === "readers") return <Readers />;
  const fields: FilterField[] = [
    { key: "happened_at", name: "Day", kind: "day" }, { key: "answer", name: "Answer", kind: "choice", options: options(answers) }, { key: "reason", name: "Reason", kind: "choice", options: reasons.map((value) => ({ value, name: shortWhy(value) })) },
    { key: "how", name: "With", kind: "choice", options: options(ways) }, ...(points?.length ? [{ key: "point_id", name: "Where", kind: "choice" as const, options: points.map((p) => ({ value: p.id, name: p.name })) }] : []), club,
  ];
  return (
    <ListPage<Entry>
      list="desk/entries" title="Check-ins" noun={["check-in", "check-ins"]} hint="Name, number, phone or email" sort="-happened_at" first={{ name: "Name", width: 220, cell: whose }} columns={columns} views={views} fields={fields} besides={[{ name: "Card readers", to: READERS }]}
      to={(e) => (e.person_id ? `/members/${e.person_id}` : `/entries?open=${e.id}`)} empty={{ title: "Nobody yet", children: "Everybody who checks in at a desk or a door is listed here." }} actions={<LinkButton kind="main" to="/desk">Open front desk</LinkButton>}
      panel={(e, close) => (
        <Panel key={e.id} title={whose(e)} about={e.number ?? undefined} to={e.person_id ? `/members/${e.person_id}` : undefined} follows onClose={close}>
          <dl className="sheet-facts">{facts(e, at).filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>
          {e.person_id && <p className="full"><Link className="link" to={`/members/${e.person_id}`}>Open the member</Link></p>}
        </Panel>
      )}
    />
  );
}

/** The visits of one person, on their page. */
export const Visits = ({ person }: { person: string }) => {
  const at = useWhen();
  return <ListPart<Entry>
    list="desk/entries" title="Visits" noun={["visit", "visits"]} always={[`person_id:any:${person}`]} sort="-happened_at" first={{ name: "When", width: 190, sort: "happened_at", cell: (e) => at(e.happened_at, e.time_zone) }} columns={visits} to={(e) => `/entries?own=1&where=person_id:any:${person}&open=${e.id}`}
  />;
};
const visits: Col<Entry>[] = [...rest, { key: "club", name: "Club", width: 190, cell: (e) => e.club }];

type Reader = Schemas["Reading"] & { id: string };
/** Below one scan in fifty a card was only held badly. */
const fails = (r: Reader) => r.not_read * 50 > r.scans;
const readers: Col<Reader>[] = [
  { key: "club", name: "Club", width: 210, sort: "club", cell: (r) => r.club, phone: "below" },
  { key: "not_read", name: "Not read", width: 130, right: true, sort: "not_read", cell: (r) => (fails(r) ? <Problem>{count(r.not_read)}</Problem> : count(r.not_read)), phone: "right" },
  { key: "share", name: "Of 100 scans", width: 130, right: true, sort: "share", cell: (r) => ((r.not_read * 100) / r.scans).toFixed(1) },
  { key: "scans", name: "Scans", width: 120, right: true, sort: "scans", cell: (r) => count(r.scans) },
  { key: "nobodys", name: "Nobody's card", width: 140, right: true, sort: "nobodys", cell: (r) => count(r.nobodys) },
  { key: "last", name: "Last not read", width: 170, sort: "last", cell: (r) => r.last_not_read && when(r.last_not_read, r.time_zone) },
];
const order = { name: (r: Reader) => r.point ?? "Front desk", club: (r: Reader) => r.club, not_read: (r: Reader) => r.not_read, share: (r: Reader) => r.not_read / r.scans, scans: (r: Reader) => r.scans, nobodys: (r: Reader) => r.nobodys, last: (r: Reader) => r.last_not_read };

/** Which scanner fails how often. */
function Readers() {
  const { id } = useClub(), columns = useColumns(readers);
  const q = useQuery({ queryKey: ["entries", "readings", id], queryFn: () => ask(api.GET("/v1/desk/readings", { params: { query: { club_id: id || undefined } } })) });
  const rows = q.data?.map((r): Reader => ({ ...r, id: `${r.club_id} ${r.point_id}` }));
  return (
    <Page title="Check-ins" about="How cards were read in the last 7 days." views={<ViewLine views={[...views.map((v, n) => ({ key: v.id, name: v.name, to: n ? `/entries?view=${v.id}` : "/entries", on: false })), { key: READERS, name: "Card readers", to: READERS, on: true }]} />}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !rows ? <Loading rows={6} />
        : <Rows<Reader> name="readers" label="Card readers" rows={rows} first={{ name: "Where", width: 200, sort: "name", cell: (r) => r.point ?? "Front desk" }} columns={columns} by={order} sort="-share" to={(r) => `/entries?own=1&where=answer:any:not_read${r.point_id ? `&where=point_id:any:${r.point_id}` : ""}`} hint="Desk, door or club" words={(r) => `${r.point ?? "Front desk"} ${r.club}`} empty="Nothing was scanned." />}
    </Page>
  );
}
