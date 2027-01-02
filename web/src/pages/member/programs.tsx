import { useQuery } from "@tanstack/react-query";
import { Link, useLocation, useNavigate, useParams } from "react-router";
import { money } from "../../format";
import { Failed } from "../../ui";
import { Clubs, useChosen, Ways } from "./classes";
import { few } from "./coming";
import { call, date, dayAt, inLine, type Relative, said, useClubs, useFamily, useVisit } from "./data";
import { Aloud, Drawn, Nothing, Part, Row, useBeside, Waits } from "./parts";
import { ages, days, kept, type Place, type Program, ProgramPage, usePlaces, usual } from "./program";

/** What a club has for sale that runs for some weeks, by its dates, and the places somebody has in it. */
export function Programs() {
  const { id } = useParams(), at = useChosen(), { key } = useLocation(), go = useNavigate(), beside = useBeside();
  const visit = useVisit().data, asked = useClubs(), club = asked.data?.find((c) => c.id === (at.club ?? visit?.club.id)), zone = club?.time_zone ?? "UTC", back = `/my/programs${at.search}`;
  const programs = useQuery({ queryKey: ["my", "programs", club?.id], enabled: Boolean(club), queryFn: () => call<Program[]>(`/programs?club_id=${club!.id}`) }), places = usePlaces();
  const one = id && (club ? <ProgramPage key={id} id={id} zone={zone} all={back} /> : <Waits rows={5} />);
  if (one && !beside) return <><button type="button" className="m-back" aria-label="Back" onClick={() => (key !== "default" ? go(-1) : go(back))}><Drawn name="back" /></button>{one}</>;

  const error = asked.error ? asked : programs.error ? programs : undefined, own = (p: Program) => places.data?.filter((x) => x.program_id === p.id && x.state !== "ended") ?? [];
  // What nobody else of the family can join stands under their places alone.
  const join = programs.data?.filter((p) => !own(p).length || p.more) ?? [], dates = [...new Set(join.map((p) => `${p.starts_on} ${p.ends_on}`))];
  const some = Boolean(places.data?.some((x) => x.state !== "ended")), search = at.search, Head = some ? "h3" : "h2";
  const all = error ? <Failed error={error.error} again={() => error.refetch()} /> : !programs.data || places.isPending ? <Waits rows={6} /> : !join.length ? <Nothing>{some ? "No other programs to join at the moment." : "No programs to join at the moment."}</Nothing>
    : dates.map((d) => <section key={d}><Head className="m-day">{days(...(d.split(" ") as [string, string]), zone)}</Head><ul>{join.filter((p) => `${p.starts_on} ${p.ends_on}` === d).map((p) => <Line key={p.id} p={p} own={own(p)} to={`/my/programs/${p.id}${search}`} on={p.id === id} />)}</ul></section>);
  const list = some ? <Part title="To join">{all}</Part> : all, mine = (some || places.error) && <Yours places={places} search={search} on={join.some((p) => p.id === id) ? undefined : id} />, ended = <Ended all={places.data} />;
  const where = club && asked.data!.length > 1 && <p><Clubs club={club} clubs={asked.data!} onChoose={(c) => at.put({ club: c === visit?.club.id ? undefined : c })} /></p>;
  return (
    <>
      <Ways on="/my/programs" />
      {/* The words above say it already, where there are some */}
      <h1 className={asked.data?.some((c) => c.programs) ? "hidden" : undefined} tabIndex={-1}>Programs</h1>
      {where}
      {one ? <div className="m-split m-open"><div>{mine}{list}{ended}</div><aside className="m-panel" aria-label="Program"><Link className="m-x" aria-label="Close" to={back}><Drawn name="close" /></Link>{one}</aside></div> : <>{mine}{list}{ended}</>}
    </>
  );
}

/** One program: when it is and for whom, and at the right who has a place, or what it costs. */
function Line({ p, own, to, on }: { p: Program; own: Place[]; to: string; on: boolean }) {
  const { people } = useFamily(), names = (all: Place[]) => few(people.filter((x) => all.some((o) => o.person_id === x.id)).map((x) => x.name)), held = own.filter((o) => o.state === "held"), line = own[0];
  const end = held.length ? <strong><Drawn name="tick" size={15} />{people.length < 2 ? "You have a place" : <><Aloud>a place for </Aloud>{names(held)}</>}</strong>
    : line ? <><small className="m-amber">{line.free ? kept(line) : "On the waitlist"}</small>{people.length > 1 && <small>{names(own)}</small>}</>
      : <><b>{p.price_minor ? money(p.price_minor, p.currency) : "Free"}</b><small className={p.state === "open" && p.places_left < 4 ? "m-red" : undefined}>{p.state === "open" ? (p.places_left === 1 ? "1 place" : `${p.places_left} places`) : p.can_wait ? "Waitlist" : "Full"}</small></>;
  return (
    <li><Link className="m-row" to={to} aria-current={on || undefined}>
      <span className="m-what m-all"><b>{p.name}</b><small><Aloud />{said(usual(p)?.replace(/ (?=[AP]M)/g, "\u00a0"), ages(p) && `ages ${ages(p)}`.replaceAll(" ", "\u00a0"))}</small></span><Aloud />
      <span className="m-end">{end}</span>
    </Link></li>
  );
}

/** What an ended place still costs, once the club has said so. */
function after({ bill: b }: Place) {
  if (!b) return undefined;
  if (b.decided === "waits") return "The club is deciding what you get back. Nothing more is charged automatically.";
  return b.off_minor > 0 ? `${money(b.off_minor, b.currency)} came off the bill.` : `The bill stays: ${money(b.total_minor, b.currency)}.`;
}

const upper = (x: string) => x.charAt(0).toUpperCase() + x.slice(1);
const whose = (p: Place, people: Relative[]) => people.length > 1 && `for ${people.find((x) => x.id === p.person_id)?.name}`;

/** The places of the member and the children, and those they wait for. */
function Yours({ places, search, on }: { places: ReturnType<typeof usePlaces>; search: string; /** The program beside the list, when it stands only here. */ on?: string }) {
  const { people } = useFamily(), now = places.data?.filter((p) => p.state !== "ended") ?? [];
  const end = (p: Place) => p.bill && (p.bill.open_minor > 0 ? <><b>{money(p.bill.open_minor, p.bill.currency)}</b><small>To pay</small></> : <small>Paid</small>);
  return <Part title="Your places" asked={places} rows={2}>{now.length ? <ul>{now.map((p) => <Row key={p.id} to={`/my/programs/${p.program_id}${search}`} on={p.program_id === on} title={p.name} text={p.state === "waiting" ? <>{whose(p, people) && `${upper(whose(p, people) as string)}, `}<span className="m-amber">{p.free ? kept(p, "a") : inLine(p)}</span></> : upper(said(whose(p, people), days(p.first_on, p.last_on, p.time_zone)))} end={end(p)} />)}</ul> : <Nothing>No places yet.</Nothing>}</Part>;
}

function Ended({ all }: { all?: Place[] }) {
  const { people } = useFamily(), ended = all?.filter((p) => p.state === "ended") ?? [];
  return ended.length > 0 && <Part title="Ended"><ul>{ended.map((p) => <Row key={p.id} to={p.bill ? `/my/bills/${p.bill.id}` : undefined} title={p.name} text={<>{upper(said(whose(p, people), `ended ${date(dayAt(p.ended_at!, p.time_zone))}`))}. {after(p)}</>} />)}</ul></Part>;
}
