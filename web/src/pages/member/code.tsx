import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import type { Schemas } from "../../api";
import { phone } from "../../beside";
import { Failed } from "../../ui";
import { ageOn, type Booking, call, dayAt, dayMonth, hour, said, shortDay, useBookings, useMe, useMemberships, useNow, useVisit } from "./data";
import { Fact, Part, Row } from "./parts";
import { usePeople } from "./who";

/** The code for the door as a pass: who, the code, and where to go next. A new one is there before the old one ends, and none is kept once the page is left. */
export function Code() {
  const me = useMe().data, zone = useVisit().data!.club.time_zone, now = useNow(), today = dayAt(now, zone), [whose, setWhose] = useState<string>();
  // A grown up shows their own.
  const people = usePeople("book_for").filter((p) => p.you || (ageOn(today, p.born) ?? 18) < 18), who = people.find((p) => p.id === whose) ?? people.find((p) => p.you);
  const bookings = useBookings().data?.bookings, next = (id?: string) => bookings?.find((b) => b.person_id === id && b.state === "booked" && !b.cancelled_by_club && Date.parse(b.ends_at) > now);
  const plan = useMemberships().data?.find((m) => who && m.covers.includes(who.name))?.plan, b = next(who?.id);
  const code = useQuery({
    queryKey: ["my", "code", who?.you ? undefined : who?.id], enabled: Boolean(who), queryFn: () => call<Schemas["MyEntryCode"]>(who!.you ? "/entry-code" : `/entry-code?person_id=${who!.id}`), gcTime: 0, staleTime: 0, refetchOnWindowFocus: "always",
    refetchInterval: (q) => (q.state.data ? Math.max(1_000, Date.parse(q.state.data.good_until) - Date.now() - 5_000) : false),
  });
  useAwake();
  // Only whose code opens a door here. Another system may not know a child.
  const may = useRef<string[]>([]);
  if (code.data) may.current = code.data.people;
  const others = people.filter((p) => p !== who && may.current.includes(p.id));
  const shown = code.data?.code, left = code.data ? Date.parse(code.data.good_until) - Date.now() : 0;
  useEffect(() => { phone.code = shown; return () => { phone.code = undefined; }; }, [shown]);
  // A class named after its day, such as "Splash, Monday", has the date beside its name and not the same day again.
  const when = (x: Booking, named = false) => {
    const day = dayAt(x.starts_at, x.time_zone), word = shortDay(day, x.time_zone);
    return said(day !== today && (named && x.name.endsWith(word) ? dayMonth(day) : word), hour(x.starts_at, x.time_zone));
  };
  return (
    <div className="m-code">
      <h1 tabIndex={-1}>Door code</h1>
      <div>
        <div className="m-pass">
          <dl><Fact name="Member">{who && me ? `${who.name} ${who.you ? me.last_name : ""}` : "\u00a0"}</Fact>{plan && <Fact name="Membership">{plan}</Fact>}</dl>
          <div className="m-square">
            {code.error && (!code.data || left < 0) ? <Failed error={code.error} again={() => code.refetch()} />
              : code.data ? <img src={`data:image/svg+xml,${encodeURIComponent(code.data.picture)}`} alt={`The door code of ${who?.name}. Hold it up to the reader.`} /> : <span className="hidden" role="status">Loading</span>}
          </div>
          <dl className="m-goal">{b ? <><Fact name="Next">{b.name}</Fact><Fact name="Time"><span className="m-at-once">{when(b)}</span></Fact>{b.room && <Fact name="Where">{b.room}</Fact>}</> : <Fact name="Next">{bookings ? "Nothing booked" : "\u00a0"}</Fact>}</dl>
        </div>
        <p className="m-hold">Hold it up to the reader. It renews by itself.</p>
      </div>
      {others.length > 0 && (
        <Part title="Show the code of">
          <ul>{others.map((p) => { const its = next(p.id); return <Row key={p.id} title={p.name} text={its ? `${its.name}, ${when(its, true)}` : "Nothing booked"} onOpen={() => { setWhose(p.id); window.scrollTo(0, 0); }} />; })}</ul>
        </Part>
      )}
    </div>
  );
}

/** The screen stays on while the code is held to a reader. Where the browser cannot do that, nothing is lost. */
function useAwake() {
  useEffect(() => {
    let lock: WakeLockSentinel | undefined, gone = false;
    const hold = () => { if (document.visibilityState === "visible") void navigator.wakeLock?.request("screen").then((l) => { if (gone) void l.release(); else lock = l; }, () => undefined); };
    hold();
    document.addEventListener("visibilitychange", hold);
    return () => { gone = true; document.removeEventListener("visibilitychange", hold); void lock?.release(); };
  }, []);
}
