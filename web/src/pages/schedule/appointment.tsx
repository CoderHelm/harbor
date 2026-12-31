import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api from "../../api";
import { useToday } from "../../club";
import { Button, Choose, Dialog, Failed, Field, Loading } from "../../ui";
import { ask, longDay, loose, useChange, useLists, useFirstClub, wrong } from "./data";
import { clockOf, dayOf, shift } from "./plan";

/** Time with a coach: what for, then the first two weeks of free times. */
export function AppointmentForm({ person, onClose }: { person: { id: string; first_name: string }; onClose: () => void }) {
  const { clubs, id: first } = useFirstClub();
  const [other, setClub] = useState<string>();
  const club = other ?? first;
  const lists = useLists(club);
  const kinds = new Set(lists.setup?.activity_kinds.filter((k) => k.books === "time").map((k) => k.code));
  const offered = lists.activities.filter((a) => kinds.has(a.kind));
  const [picked, setPicked] = useState("");
  const what = offered.some((a) => a.id === picked) ? picked : offered[0]?.id ?? "";
  const [coach, setCoach] = useState("");
  const [at, setAt] = useState("");
  const [reason, setReason] = useState("");
  const from = useToday(club);
  const q = useQuery({ queryKey: ["schedule", "openings", club, what], enabled: Boolean(club && what), queryFn: () => ask(api.GET("/v1/appointments/openings", { params: { query: { club_id: club, activity_id: what, from, to: shift(from, 13) } } })) });
  const coaches = [...new Map((q.data ?? []).map((o) => [o.instructor_id, o.instructor]))];
  const times = (q.data ?? []).filter((o) => !coach || o.instructor_id === coach);
  const days = [...new Set(times.map((o) => dayOf(o.starts_local)))];
  const [local, who] = at.split(" ");
  const save = useChange((_: void, key) => ask(api.POST("/v1/appointments", { headers: key, body: { activity_id: what, club_id: club, instructor_id: who!, person_id: person.id, starts_local: local!, reason: reason || null } })), () => { onClose(); return `${person.first_name} is booked for ${longDay(dayOf(local!))}, ${clockOf(local!)}.`; });
  const refused = wrong(save.error, "person_id");
  const again = () => { setAt(""); save.reset(); };
  return (
    <Dialog title={`Time with a coach for ${person.first_name}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        {loose(save.error, "person_id") && <Failed error={save.error} />}
        {clubs.length > 1 && <Choose label="Club" value={club} onChange={(e) => { setClub(e.target.value); setCoach(""); again(); }}>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
        {lists.ready && !offered.length ? <p>This club has nothing to book by appointment yet. Add it in Settings, under Schedule and booking.</p> : (
          <div className="two">
            <Choose label="Appointment type" value={what} onChange={(e) => { setPicked(e.target.value); setCoach(""); again(); }}>{offered.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</Choose>
            <Choose label="Coach" value={coach} onChange={(e) => { setCoach(e.target.value); again(); }}><option value="">Anyone</option>{coaches.map(([id, name]) => <option key={id} value={id}>{name}</option>)}</Choose>
          </div>
        )}
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : what && !q.data ? <Loading rows={2} /> : what && (days.length ? (
          <Choose label="When" value={at} onChange={(e) => { setAt(e.target.value); save.reset(); }}>
            <option value="">Choose a time</option>
            {days.map((d) => <optgroup key={d} label={longDay(d)}>{times.filter((o) => dayOf(o.starts_local) === d).map((o) => <option key={o.starts_at + o.instructor_id} value={`${o.starts_local} ${o.instructor_id}`}>{clockOf(o.starts_local)}, {o.instructor}</option>)}</optgroup>)}
          </Choose>
        ) : <p>No free time in the next two weeks. Set bookable hours on the coach's page.</p>)}
        {(refused || reason) && <><p className="problem">{refused}</p><Field label="Reason to book anyway" value={reason} onChange={(e) => setReason(e.target.value)} /></>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!at}>Book</Button></footer>
      </form>
    </Dialog>
  );
}
