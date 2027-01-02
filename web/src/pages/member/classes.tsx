import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Link, useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { many } from "../../format";
import { Button, Failed } from "../../ui";
import { useRequests } from "./asked";
import { ClassPage, places } from "./class";
import { Coming, few, together } from "./coming";
import { type Booking, call, type Class, type Club, clock, dayAt, dayWord, hour, hourThere, inLine, longDay, next, type Relative, said, shortDay, useBookings, useClubs, useFamily, useFits, useNow, useVisit, weekday } from "./data";
import { Aloud, Drawn, Nothing, Row, Sheet, useBeside, useWide, Waits } from "./parts";

/** January 1 to 7, or January 29 to February 4. */
const days7 = (first: string) => { const last = next(first, 6); return `${longDay(first)} to ${last.slice(5, 7) === first.slice(5, 7) ? Number(last.slice(8)) : longDay(last)}`; };
type Own = { booking: Booking; who?: Relative }[];

const useWeek = (club: string | undefined, from: string) => useQuery({
  queryKey: ["my", "classes", club, from], enabled: Boolean(club), refetchInterval: 60_000,
  queryFn: () => call<{ classes: Class[] }>(`/classes?club_id=${club}&from=${from}&to=${next(from, 6)}`),
});

/** What is chosen stands in the address, so the way back from a class leads to the same list. */
export function useChosen() {
  const [at, setAt] = useSearchParams();
  const put = (all: Record<string, string | undefined>) => setAt((was) => { const to = new URLSearchParams(was); for (const [k, v] of Object.entries(all)) { if (v) to.set(k, v); else to.delete(k); } return to; }, { replace: true });
  return { who: at.get("for") ?? undefined, day: at.get("day") ?? undefined, kinds: at.get("kinds")?.split(",") ?? [], club: at.get("club") ?? undefined, put, search: at.size ? `?${at}` : "" };
}

/** The classes of a club: a day at a time on a phone, and a whole week by hour where there is room. Two weeks ahead, a week is asked for at a time. */
export function Classes() {
  const { id } = useParams(), wide = useWide(), beside = useBeside(), at = useChosen(), go = useNavigate(), { state, key } = useLocation() as { key: string; state?: { c?: Class; club?: Club } | null };
  const visit = useVisit().data, requests = useRequests().data, asked = useClubs(), clubs = asked.data, { people } = useFamily();
  const bookings = useBookings().data?.bookings.filter((b) => !b.cancelled_by_club) ?? [];
  const club = clubs?.find((c) => c.id === (at.club ?? visit?.club.id)), zone = club?.time_zone ?? "UTC", now = useNow(), today = dayAt(now, zone), second = next(today, 7);
  const day = at.day && at.day >= today && at.day <= next(today, 13) ? at.day : today, from = day < second ? today : second;
  const weeks = { [today]: useWeek(club?.id, today), [second]: useWeek(id || from === second ? club?.id : undefined, second) }, week = weeks[from]!;
  const person = people.find((p) => p.id === at.who), fit = useFits(person?.id, club?.id, from, next(from, 6));
  const own = (c: Class): Own => bookings.filter((b) => b.class_id === c.id).map((booking) => ({ booking, who: people.find((p) => p.id === booking.person_id) }));
  const begun = (c: Class) => (c.state !== "cancelled" && Date.parse(c.starts_at) <= now ? { ...c, state: "started" } : c);
  // What has ended leaves the page. Of somebody chosen only what they can go to stays, and what they go to.
  const theirs = (week.data?.classes ?? []).filter((c) => !person || fit.data?.class_ids.includes(c.id) || own(c).some((o) => o.who?.id === person.id));
  const kinds = [...new Set(theirs.map((c) => c.group))].sort(), all = theirs.filter((c) => (!at.kinds.length || at.kinds.includes(c.group)) && Date.parse(c.ends_at) > now).map(begun);
  const found = id ? Object.values(weeks).flatMap((w) => w.data?.classes ?? []).find((c) => c.id === id) ?? (state?.c?.id === id ? state.c : undefined) : undefined;
  const looking = Object.values(weeks).some((w) => w.isPending);
  const one = id && (found && club ? <ClassPage key={id} c={begun(found)} club={club} first={person?.id} /> : looking ? <Waits rows={5} /> : <Nothing>This class is no longer listed. <Link className="link" to={`/my/classes${at.search}`}>See all classes</Link></Nothing>);

  const sift = (k: string) => at.put({ kinds: (at.kinds.includes(k) ? at.kinds.filter((x) => x !== k) : [...at.kinds, k]).join(",") });
  const shown: Shown = { zone, all, own, open: id, search: at.search, whom: person && !person.you ? person.name : undefined, alone: people.length < 2 || Boolean(person), checking: (c) => requests?.some((r) => r.class_id === c.id) ?? false };
  // The week gets narrower beside a class, so its rows get higher. What was pressed stays where it was on the screen.
  const week_ = useRef<HTMLDivElement>(null), held = useRef<{ id: string; top: number }>(undefined), of = (c?: string) => (c ? week_.current?.querySelector(`[data-class="${c}"]`) : undefined);
  useLayoutEffect(() => {
    const was = held.current, now = was && of(was.id)?.getBoundingClientRect().top;
    if (was && now !== undefined && Math.abs(now - was.top) > 1) (week_.current!.closest(".m-phone .m-page") ?? window).scrollBy(0, now - was.top);
    held.current = undefined;
  }, [id]);
  shown.hold = (c) => { const el = of(c); if (el) held.current = { id: c, top: el.getBoundingClientRect().top }; };
  const error = asked.error ? asked : week.error ? week : fit.error ? fit : undefined, waits = !week.data || !club || (person && !fit.data);
  const its = together(bookings.filter((b) => b.club_id === club?.id && (!person || b.person_id === person.id) && Date.parse(b.ends_at) > now && dayAt(b.starts_at, b.time_zone) >= from && dayAt(b.starts_at, b.time_zone) <= next(from, 6)), people);
  // On a very wide window the place beside the week is always there, so nothing in it ever moves.
  const mine = <aside className="m-panel m-mine-week" aria-label="Booked in this week"><h2>{person && !person.you ? `Booked for ${person.name}` : "Booked in this week"}</h2>{its.length ? <Coming all={its} /> : <Nothing>Nothing yet.</Nothing>}</aside>;
  if (one && !beside) return <><button type="button" className="m-back" aria-label="Back" onClick={() => (key !== "default" ? go(-1) : go(`/my/classes${at.search}`))}><Drawn name="back" /></button>{one}</>;
  const list = error ? <Failed error={error.error} again={() => error.refetch()} /> : waits ? <Waits rows={9} />
    : wide ? <Week {...shown} days={Array.from({ length: 7 }, (_, n) => next(from, n))} today={today} />
      : <Day {...shown} day={day} today={today} now={now} />;
  return (
    <>
      <Ways on="/my/classes" />
      <header className="m-head">
        <h1 tabIndex={-1}>{people.length < 2 ? "Classes" : <Choose name={`Classes for ${person?.name ?? "everyone"}`} all={[["", "Everyone"], ...people.map((p) => [p.id, p.name] as [string, string])]} value={person?.id ?? ""} onChoose={(v) => at.put({ for: v || undefined, kinds: undefined })} />}</h1>
        {wide ? club && <><span className="m-note">{days7(from)}</span>{clubs!.length > 1 && <span><Clubs club={club} clubs={clubs!} onChoose={(c) => at.put({ club: c, kinds: undefined })} /></span>}<button type="button" className="m-tool" onClick={() => at.put({ day: from === today ? second : undefined })}>{from === today ? "Next week" : "This week"}</button></>
          : club && (kinds.length > 1 || clubs!.length > 1) && <Sift club={club} clubs={clubs!} kinds={kinds} chosen={at.kinds} sift={sift} clear={() => at.put({ kinds: undefined })} onClub={(c) => at.put({ club: c, kinds: undefined })} left={all.filter((c) => c.date === day).length} />}
      </header>
      {wide ? kinds.length > 1 && <div className="m-names m-kinds" role="group" aria-label="Kind of class"><button type="button" aria-pressed={!at.kinds.length} onClick={() => at.put({ kinds: undefined })}>Every kind</button>{kinds.map((k) => <button key={k} type="button" aria-pressed={at.kinds.includes(k)} onClick={() => sift(k)}>{k}</button>)}</div>
        : <Days today={club && today} day={day} has={(d) => bookings.some((b) => b.club_id === club?.id && (!person || b.person_id === person.id) && dayAt(b.starts_at, b.time_zone) === d)} onChoose={(d) => at.put({ day: d === today ? undefined : d })} />}
      {wide ? <div className={one ? "m-split m-open" : "m-split"}><div ref={week_}>{list}</div>{one ? <aside className="m-panel" aria-label="Class"><Link className="m-x" aria-label="Close" to={`/my/classes${at.search}`} onClick={() => shown.hold!(id!)}><Drawn name="close" /></Link>{one}</aside> : mine}</div> : list}
    </>
  );
}

/** What can be booked, in this order, and whether a club has it. */
const ways: [to: string, name: string, has: (club: NonNullable<ReturnType<typeof useClubs>["data"]>[number]) => boolean][] = [
  ["/my/classes", "Classes", () => true],
  ["/my/spaces", "Courts and fields", (c) => c.spaces],
];
/** The words on top that lead from one to the other, where a club has more than classes. Who it is for, the day and the club go along. */
export function Ways({ on }: { /** The address of the page it stands on. */ on: string }) {
  const clubs = useClubs().data ?? [], at = useChosen(), go = useNavigate(), some = ways.filter(([, , has]) => clubs.some(has));
  const to = (page: string) => { const with_ = new URLSearchParams(at.search); with_.delete("kinds"); go(`${page}${with_.size ? `?${with_}` : ""}`); };
  return some.length > 1 && <div className="m-names" role="group" aria-label="What to book">{some.map(([page, name]) => <button key={page} type="button" aria-pressed={page === on} onClick={() => to(page)}>{name}</button>)}</div>;
}

/** Words that open a short list to choose from. */
function Choose({ name, all, value, onChoose }: { name: ReactNode; all: [value: string, name: string][]; value: string; onChoose: (value: string) => void }) {
  const [open, setOpen] = useState(false), box = useRef<HTMLSpanElement>(null), id = useId();
  useEffect(() => {
    if (!open) return;
    box.current?.querySelector<HTMLElement>("[aria-pressed='true']")?.focus();
    const away = (e: Event) => { if (!box.current?.contains(e.target as Node)) setOpen(false); };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  const shut = () => { setOpen(false); box.current?.querySelector("button")?.focus(); };
  return (
    <span className="m-pop" ref={box} onKeyDown={(e) => { if (e.key === "Escape" && open) { e.stopPropagation(); shut(); } }} onBlur={(e) => { if (e.relatedTarget && !box.current?.contains(e.relatedTarget)) setOpen(false); }}>
      <button type="button" className="m-choose" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>{name}<Drawn name="down" size={18} /></button>
      {open && <span className="m-menu" id={id}>{all.map(([v, n]) => <button key={v} type="button" aria-pressed={v === value} onClick={() => { onChoose(v); shut(); }}>{n}{v === value && <Drawn name="tick" size={18} />}</button>)}</span>}
    </span>
  );
}

/** A few clubs are a short list. Among many, typing a part of the name is enough. */
export function Clubs({ club, clubs, onChoose }: { club: Club; clubs: Club[]; onChoose: (id: string) => void }) {
  const [open, setOpen] = useState(false);
  if (clubs.length < 9) return <Choose name={<><span className="hidden">Club: </span>{club.name}</>} all={clubs.map((c) => [c.id, c.name])} value={club.id} onChoose={onChoose} />;
  return <><button type="button" className="m-choose" aria-haspopup="dialog" onClick={() => setOpen(true)}><span className="hidden">Club: </span>{club.name}<Drawn name="down" size={18} /></button>{open && <FindClub clubs={clubs} onChoose={(c) => { onChoose(c); setOpen(false); }} onClose={() => setOpen(false)} />}</>;
}

function FindClub({ clubs, onChoose, onClose }: { clubs: Club[]; onChoose: (id: string) => void; onClose: () => void }) {
  const [text, setText] = useState(""), found = clubs.filter((c) => c.name.toLowerCase().includes(text.trim().toLowerCase()));
  return (
    <Sheet title="Choose a club" onClose={onClose}>
      <input className="m-search" type="search" aria-label="Find a club" placeholder="Name of the club" value={text} onChange={(e) => setText(e.target.value)} />
      <ul>{found.slice(0, 30).map((c) => <Row key={c.id} title={c.name} onOpen={() => onChoose(c.id)} />)}</ul>
      {found.length > 30 && <p className="m-note">30 of {found.length}. Keep typing.</p>}
      {found.length === 0 && <Nothing>No clubs match.</Nothing>}
    </Sheet>
  );
}

/** On a phone the kinds and the club are behind one button, with how many are chosen beside it. */
function Sift({ club, clubs, kinds, chosen, sift, clear, onClub, left }: { club: Club; clubs: Club[]; kinds: string[]; chosen: string[]; sift: (k: string) => void; clear: () => void; onClub: (id: string) => void; /** So many classes stand on the day then. */ left: number }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="m-tool" aria-label={chosen.length ? `Kinds and club, ${chosen.length} chosen` : "Kinds and club"} onClick={() => setOpen(true)}>{chosen.length > 0 && chosen.length}<Drawn name="sift" /></button>
      {open && (
        <Sheet title="Show" onClose={() => setOpen(false)}>
          {clubs.length > 1 && <><h3>Club</h3><Clubs club={club} clubs={clubs} onChoose={onClub} /></>}
          <h3>Kinds</h3>
          <ul>{kinds.map((k) => <li key={k}><label className="m-person"><b>{k}</b><input type="checkbox" checked={chosen.includes(k)} onChange={() => sift(k)} /><i className="m-box" aria-hidden="true"><Drawn name="tick" size={16} /></i></label></li>)}</ul>
          <div className="m-foot"><Button kind="main" onClick={() => setOpen(false)}>Show {many(left, "class", "classes")}</Button>{chosen.length > 0 && <button type="button" className="m-word" onClick={clear}>Clear</button>}</div>
        </Sheet>
      )}
    </>
  );
}

/** Seven days in one line. The week after comes by swiping, or with the button at its end. */
export function Days({ today, day, last, has, onChoose }: { /** Only known with the club. Until then the days keep their place and cannot be pressed. */ today?: string; day?: string; /** The last day there is something to choose. Without it there are two weeks. */ last?: string; has: (day: string) => boolean; onChoose: (day: string) => void }) {
  const box = useRef<HTMLDivElement>(null), turn = (to: number) => box.current?.scrollTo({ left: to * box.current.clientWidth }), week = (d: string) => Math.floor((Date.parse(d) - Date.parse(today!)) / 604_800_000);
  const weeks = today && last ? week(last) + 1 : 2, at = today && day ? week(day) : 0;
  useEffect(() => { turn(at); }, [at]);
  const one = (d: string) => <button key={d} type="button" className={has(d) ? "m-has" : undefined} aria-pressed={d === day} onClick={() => onChoose(d)}><span>{weekday(d)}</span><b>{Number(d.slice(8))}</b><i aria-hidden="true" />{has(d) && <span className="hidden">, something is booked</span>}</button>;
  return (
    <div className="m-days" ref={box} role="group" aria-label="Day">
      {Array.from({ length: weeks }, (_, w) => (
        <div key={w}>
          {w > 0 && <button type="button" className="m-turn" aria-label="The week before" onClick={() => turn(w - 1)}><Drawn name="back" size={18} /></button>}
          {Array.from({ length: 7 }, (_, i) => (today ? one(next(today, w * 7 + i)) : <button key={i} type="button" disabled aria-hidden="true"><span>{"\u00a0"}</span><b>{"\u00a0"}</b><i /></button>))}
          {w < weeks - 1 && <button type="button" className="m-turn" aria-label="The week after" onClick={() => turn(w + 1)}><Drawn name="next" size={18} /></button>}
        </div>
      ))}
    </div>
  );
}

/** The parts of a day, by the hour of the club. */
export const parts: [string, number, number][] = [["morning", 0, 12], ["afternoon", 12, 17], ["evening", 17, 24]];
type Shown = { zone: string; all: Class[]; own: (c: Class) => Own; /** The club has not answered yet what was asked about it. */ checking: (c: Class) => boolean; /** The class that is open beside it. */ open?: string; search: string; /** Nobody else is meant, so no names stand in the rows. */ alone: boolean; whom?: string; /** Remembers where a class stands, just before the week changes its width. */ hold?: (c: string) => void };

function Day({ day, today, now, ...shown }: Shown & { day: string; today: string; now: number }) {
  const on = (d: string) => shown.all.filter((c) => c.date === d), its = on(day), tomorrow = next(today, 1);
  // When nothing of today is still to begin, tomorrow follows on the same page.
  const over = day === today && !its.some((c) => Date.parse(c.starts_at) > now);
  const none = (d: string) => <Nothing>{d === today ? "No more classes today" : "No classes on this day"}{shown.whom && ` for ${shown.whom}`}.</Nothing>;
  const list = (d: string) => {
    const word = dayWord(d, shown.zone), when = word.includes(",") ? word : `${word}, ${longDay(d)}`, full = parts.map(([name, a, b]) => [name, on(d).filter((c) => { const h = hourThere(c.starts_at, shown.zone); return h >= a && h < b; })] as const).filter(([, l]) => l.length);
    return full.length ? full.map(([name, l], n) => <section key={name}><h2 className="m-day">{n ? name[0]!.toUpperCase() + name.slice(1) : `${when}, ${name}`}</h2><ul>{l.map((c) => <Line key={c.id} c={c} {...shown} />)}</ul></section>) : <><h2 className="m-day">{when}</h2>{none(d)}</>;
  };
  return <>{list(day)}{over && <>{its.length > 0 && none(today)}{list(tomorrow)}</>}</>;
}

const whose = (own: Own) => few(own.flatMap((o) => (o.who ? [o.who.name] : [])));
/** Everybody in it waits, so nobody has a place. */
const waits = (own: Own) => own.length > 0 && own.every((o) => o.booking.state === "waiting");

/** One class of a day. The whole line opens it, and what its button would do is said in its name. */
function Line({ c, zone, own, checking, search, alone }: Shown & { c: Class }) {
  const at = clock(c.starts_at, zone), mine = own(c), word = places(c, zone);
  const end = checking(c) ? <><small>Checking</small>{!alone && mine.length > 0 && <small>{whose(mine)}</small>}</>
    : waits(mine) ? <><small className="m-amber">{inLine(mine[0]!.booking)}</small>{!alone && <small>{whose(mine)}</small>}</>
      : mine.length ? <strong><Drawn name="tick" size={15} />{alone ? "Booked" : <><Aloud>booked for </Aloud>{whose(mine)}</>}</strong>
        : c.state === "open" ? <><u>Book</u><Aloud /><small className={c.places_left < 4 ? "m-red" : undefined}>{word}</small></>
          : c.state === "waitlist" ? <><u>Waitlist</u><Aloud /><small>Full</small></>
            : <small>{word}</small>;
  return (
    <li>
      <Link className={["started", "cancelled"].includes(c.state) && !mine.length ? "m-row m-over" : "m-row"} to={`/my/classes/${c.id}${search}`}>
        <span className="m-at">{at.time}<small><Aloud>{` ${at.half} `}</Aloud>to {clock(c.ends_at, zone).time}</small></span><Aloud />
        <span className="m-what"><b>{c.name}</b><small><Aloud />{said(c.room, c.coach)}</small></span><Aloud />
        <span className="m-end">{end}</span>
      </Link>
    </li>
  );
}

/** A whole week, by hour. Across a row it is the same hour, so a free evening is found at a glance. */
function Week({ days, today, all, zone, own, checking, open, search, alone, hold }: Shown & { days: string[]; today: string }) {
  const at = all.map((c) => ({ c, h: hourThere(c.starts_at, zone) })), hours = [...new Set(at.map((x) => x.h))].sort((a, b) => a - b);
  if (!hours.length) return <Nothing>No classes in this week.</Nothing>;
  const item = (c: Class) => {
    const mine = own(c), line = waits(mine), word = places(c, zone), on = open === c.id;
    const note = checking(c) ? "Checking" : line ? said(!alone && whose(mine), inLine(mine[0]!.booking)) : mine.length ? (alone ? "Booked" : whose(mine)) : c.state === "open" && c.places_left > 3 ? "" : word;
    return <Link key={c.id} data-class={c.id} onClick={() => hold?.(c.id)} className={`m-item${mine.length ? (line ? " m-line" : " m-mine") : c.state === "open" ? "" : " m-off"}`} aria-current={on || undefined} to={`/my/classes/${c.id}${search}`}><span>{clock(c.starts_at, zone).time}</span><Aloud /><span><b>{c.name}</b>{note && <><Aloud /> <i className={line ? "m-amber" : !mine.length && !checking(c) && c.state === "open" ? "m-red" : undefined}>{note}</i></>}</span></Link>;
  };
  return (
    <table className="m-week">
      <thead><tr><th scope="col"><span className="hidden">Hour</span></th>{days.map((d) => <th key={d} scope="col" className={d === today ? "m-now" : undefined} aria-label={shortDay(d, zone)}>{weekday(d)} <b>{Number(d.slice(8))}</b></th>)}</tr></thead>
      <tbody>{hours.map((h) => <tr key={h}><th scope="row">{hour(`2000-01-01T${String(h).padStart(2, "0")}:00:00Z`, "UTC").replace(/:00(?=\s?[AP]M)/, "")}</th>{days.map((d) => <td key={d}>{at.filter((x) => x.h === h && x.c.date === d).map((x) => item(x.c))}</td>)}</tr>)}</tbody>
    </table>
  );
}
