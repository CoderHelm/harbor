import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { useToday } from "../../club";
import { many } from "../../format";
import { useMay } from "../../session";
import { Button, DateField, Dialog, Empty, Failed, IconButton, LinkButton, Loading, Page, toast } from "../../ui";
import { useQueryClient } from "@tanstack/react-query";
import { ClassForm, type Start } from "./class-form";
import { changeSession, fresh, longDay, putAhead, spanKey, useLists, useOneClub, useSpan } from "./data";
import { counted, heardOf, TellCoaches } from "./tell";
import { Grid } from "./grid";
import { ClosureForm } from "./closing";
import { HoldForm } from "./hold-form";
import { clockOf, localOf, minutesOf, type Place, type Session, shift, type Timetable } from "./plan";
import { SessionPanel } from "./session";
import "../schedule.css";

/** One day, room by room, drawn to scale: what is on, what is closed, and what is free. */
export function Rooms() {
  const { club, id } = useOneClub();
  const lists = useLists(id);
  const client = useQueryClient();
  const [query, setQuery] = useSearchParams();
  const today = useToday(id);
  const day = query.get("day") ?? today, open = query.get("class") ?? undefined;
  const set = (name: string, value?: string) => setQuery((q) => { if (value) q.set(name, value); else q.delete(name); return q; }, { replace: true });
  const span = useSpan(id, day, day);
  const [adding, setAdding] = useState<Start>();
  const [choice, setChoice] = useState<Start>();
  const [closing, setClosing] = useState<Start>();
  const [hold, setHold] = useState<Timetable["holds"][number]>();
  const [asking, setAsking] = useState<{ s: Session; to: Place }>();
  const writes = useMay("schedule.write");
  const key = spanKey(id, day, day);
  const columns = useMemo(() => lists.spaces.map((r) => ({ key: r.id, day, space: r.id, label: r.name, head: <><b>{r.name}</b>{r.holds && <small>For {r.holds}</small>}</> })), [lists.spaces, day]);
  const [tell, setTell] = useState(true);
  const move = async (s: Session, to: Place, tells?: boolean) => {
    setAsking(undefined);
    const space = lists.rooms.get(to.space_id ?? "");
    putAhead(client, key, { ...s, starts_local: localOf(to.start), minutes: to.minutes, space_id: to.space_id, space });
    try {
      const now = await changeSession(s, { starts_local: localOf(to.start), minutes: to.minutes, space_id: to.space_id ?? "", tell_coaches: tells });
      fresh(client);
      toast(`${s.name} is now at ${clockOf(now.starts_local)} in ${now.space}.`, async () => { await changeSession(now, { starts_local: s.starts_local, minutes: s.minutes, space_id: s.space_id ?? "", tell_coaches: tells }); fresh(client); });
    } catch (e) {
      putAhead(client, key, s);
      fresh(client);
      toast(e instanceof Error ? e.message : "It could not be moved.");
    }
  };
  const heard = heardOf(asking?.s.staff ?? [], lists.coaches);
  const inside = span.data?.sessions.filter((s) => s.state !== "cancelled" && s.space_id) ?? [];
  const step = <div className="day-choice"><IconButton icon="back" label="Day before" onClick={() => set("day", shift(day, -1))} /><DateField label={<span className="hidden">Day</span>} value={day} onChange={(d) => d && set("day", d)} /><IconButton icon="next" label="Next day" onClick={() => set("day", shift(day, 1))} />{day !== today && <Button small onClick={() => set("day")}>Today</Button>}</div>;
  if (lists.ready && !lists.spaces.length) return <Page title="Room bookings"><Empty title="No rooms yet" action={writes && <LinkButton to="/schedule-setup/rooms">Add a room</LinkButton>}>Add the rooms, courts and pools of {club?.name}, and nothing can be planned twice in one place.</Empty></Page>;
  return (
    <Page title="Room bookings" beside={step} about={span.data ? `${longDay(day)}. ${inside.length ? `${many(inside.length, "class", "classes")} in ${many(new Set(inside.map((s) => s.space_id)).size, "room")}.` : "No classes."}` : longDay(day)} actions={<><LinkButton to="/closures">Closures</LinkButton>
      {writes && <Button onClick={() => setClosing({ local: `${day}T09:00` })}>Close a room</Button>}
      {writes && <Button kind="main" onClick={() => setAdding({ local: `${day}T09:00` })}>Add a class</Button>}
    </>}>
      {span.error || lists.error ? <Failed error={span.error ?? lists.error} again={() => { void span.refetch(); lists.again(); }} /> : !span.data || !lists.ready ? <Loading rows={8} /> : (
        <Grid columns={columns} timetable={span.data} rooms={lists.rooms} open={open} may={(s) => writes && s.state !== "cancelled" && minutesOf(s.starts_local) > minutesOf(span.data!.now_local)}
          onOpen={(s) => set("class", s.id)} onMove={(s, to) => { if (counted(s)) { setTell(true); setAsking({ s, to }); } else void move(s, to); }} onHold={setHold} onEmpty={writes ? setChoice : undefined} say={longDay} />
      )}
      {open && <SessionPanel key={open} id={open} onClose={() => set("class")} />}
      {adding && <ClassForm club={id} start={adding} onClose={() => setAdding(undefined)} />}
      {closing && <ClosureForm club={id} space={closing.space} local={closing.local} onClose={() => setClosing(undefined)} />}
      {hold && <HoldForm hold={hold} onClose={() => setHold(undefined)} />}
      {choice && (
        <Dialog title={`${lists.rooms.get(choice.space ?? "")} at ${clockOf(choice.local)}`} onClose={() => setChoice(undefined)}>
          <p>The room is free then.</p>
          <div className="dialog-foot"><Button onClick={() => { setClosing(choice); setChoice(undefined); }}>Close the room</Button><Button kind="main" onClick={() => { setAdding(choice); setChoice(undefined); }}>Add a class</Button></div>
        </Dialog>
      )}
      {asking && (
        <Dialog title={`Move ${asking.s.name}?`} onClose={() => setAsking(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); void move(asking.s, asking.to, heard.told.length ? tell : undefined); }}>
            <p>From {asking.s.space} at {clockOf(asking.s.starts_local)} to {lists.rooms.get(asking.to.space_id ?? "")} at {clockOf(localOf(asking.to.start))}.</p>
            {asking.s.taken + asking.s.waiting > 0 && <p>{many(asking.s.taken + asking.s.waiting, "person is", "people are")} booked or waiting. They keep their places.</p>}
            <TellCoaches heard={heard} checked={tell} onChange={setTell} />
            <footer><Button onClick={() => setAsking(undefined)}>Leave it</Button><Button type="submit" kind="main">Move class</Button></footer>
          </form>
        </Dialog>
      )}
    </Page>
  );
}
