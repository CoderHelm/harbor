import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import api, { Failure, type Schemas } from "../../../api";
import { count, many } from "../../../format";
import { useKeptEach } from "../../../kept";
import { Button, Dialog, Effect, Failed, Loading, Problem, Tick, toast } from "../../../ui";
import { ask, fresh, inWords } from "../data";
import { clockOf, dayOf, type Session } from "../plan";
import { nearDay } from "./plans";
import { byStart } from "./view";

type Part = Pick<Schemas["Publishing"], "from" | "to" | "space_id" | "group_id" | "instructor_id">;
const fits = (s: Session, p: Part) => { const day = dayOf(s.starts_local); return day >= p.from && day <= p.to && (!p.space_id || s.space_id === p.space_id) && (!p.group_id || s.group_id === p.group_id) && (!p.instructor_id || s.staff.some((x) => x.instructor_id === p.instructor_id)); };

/**
 * Harbor publishes by days, room, class type and coach. This finds the fewest of those that hold the chosen classes and no other.
 * Two planned classes that are alike in all of it cannot be told apart, so one without the other is left out.
 */
export function partsOf(chosen: Session[], planned: Session[]): { parts: { part: Part; ids: string[] }[]; alone: Map<string, Session> } {
  const ids = new Set(chosen.map((s) => s.id)), parts: { part: Part; ids: string[] }[] = [], done = new Set<string>(), alone = new Map<string, Session>();
  const days = chosen.map((s) => dayOf(s.starts_local)).sort(), whole = { from: days[0]!, to: days.at(-1)! };
  for (const s of chosen) {
    if (done.has(s.id)) continue;
    const day = { from: dayOf(s.starts_local), to: dayOf(s.starts_local) }, room = s.space_id ? { space_id: s.space_id } : {}, kind = { group_id: s.group_id }, coach = s.staff[0] ? { instructor_id: s.staff[0].instructor_id } : {};
    let near: Session | undefined;
    const part = [whole, day, { ...whole, ...room }, { ...day, ...room }, { ...day, ...room, ...kind }, { ...day, ...room, ...coach }, { ...day, ...room, ...kind, ...coach }].find((p) => { near = planned.find((x) => fits(x, p) && !ids.has(x.id)); return !near; });
    if (!part) { alone.set(s.id, near!); continue; }
    const its = planned.filter((x) => fits(x, part) && !done.has(x.id)).map((x) => x.id);
    for (const x of its) done.add(x);
    parts.push({ part, ids: its });
  }
  for (const x of done) alone.delete(x);
  return { parts, alone };
}

/** Makes the chosen classes public, after a look at what is not ready about each. */
export function PublishChosen({ club, its, sessions, now, onClose, onDone }: { club: string; its: Session[]; sessions: Session[]; now: string; onClose: () => void; onDone: () => void }) {
  const client = useQueryClient(), each = useKeptEach(), [out, setOut] = useState(new Set<string>()), [saved, setSaved] = useState<number>(), [error, setError] = useState<unknown>();
  const planned = useMemo(() => sessions.filter((s) => s.state === "planned" && s.starts_local > now), [sessions, now]), could = useMemo(() => its.filter((s) => s.state === "planned" && s.starts_local > now).toSorted(byStart), [its, now]);
  const { parts, alone } = useMemo(() => partsOf(could.filter((s) => !out.has(s.id)), planned), [could, planned, out]);
  const look = useQuery({
    queryKey: ["schedule", "review-chosen", club, parts], staleTime: 0, retry: false, placeholderData: (was) => was,
    queryFn: () => Promise.all(parts.map(async (p) => ({ ...p, seen: await ask(api.POST("/v1/schedule/publish", { body: { club_id: club, ...p.part, dry_run: true } })) }))),
  });
  // Harbor's own answer counts. A part that holds something else by now is not sent.
  const same = (look.data ?? []).every((p) => p.seen.items.length === p.ids.length && p.seen.items.every((i) => p.ids.includes(i.session.id)));
  const about = new Map((look.data ?? []).flatMap((p) => p.seen.items.map((i) => [i.session.id, i.concerns] as const))), can = parts.reduce((n, p) => n + p.ids.length, 0), busy = saved !== undefined, today = dayOf(now);
  const save = async () => {
    let n = 0;
    setError(undefined); setSaved(0);
    try {
      for (const p of look.data!) { await each(p.ids.join(), (key) => ask(api.POST("/v1/schedule/publish", { headers: key, body: { club_id: club, ...p.part, seen: p.seen.seen, dry_run: false } }))); n += p.ids.length; setSaved(n); }
      toast(`${many(n, "class is", "classes are")} public.`);
      onDone();
    } catch (e) { setError(n ? new Failure(`${many(n, "class is", "classes are")} public. ${e instanceof Failure ? e.message : "The others could not be published."}`, 409) : e); }
    setSaved(undefined);
    fresh(client);
  };
  return (
    <Dialog title={`Publish ${many(its.length, "class", "classes")}`} wide onClose={() => { if (!busy) onClose(); }}>
      <form onSubmit={(e) => { e.preventDefault(); if (!busy && can && same && look.data && !look.isPlaceholderData) void save(); }}>
        {error || look.error ? <Failed error={error ?? look.error} again={() => { setError(undefined); void look.refetch(); }} /> : !same && !look.isPlaceholderData ? <Failed error={new Failure("The schedule has changed. Close this and check it again.", 412)} /> : null}
        <Effect title="Before you save"><p><b>{count(can)} of {many(its.length, "class", "classes")}</b> can be published. Members can see and book them right away.</p>{its.length > could.length && <p>{many(its.length - could.length, "class is", "classes are")} public already, cancelled or over.</p>}</Effect>
        {could.length > 0 && !look.data && !look.error ? <Loading rows={4} /> : could.length > 0 && <div className="cal-many" tabIndex={0} role="region" aria-label="Classes"><table>
          <thead><tr><th scope="col">Class</th><th scope="col">When</th><th scope="col">Room</th><th scope="col">Check first</th></tr></thead>
          <tbody>{could.toSorted((a, b) => Number(Boolean(about.get(b.id)?.length)) - Number(Boolean(about.get(a.id)?.length))).map((s) => {
            const near = alone.get(s.id), says = near ? [`Can only be published together with ${near.name}, ${clockOf(near.starts_local)}`] : (about.get(s.id) ?? []).map(inWords);
            return (
              <tr key={s.id}>
                <td><Tick label={s.name} checked={!out.has(s.id)} disabled={busy} onChange={(e) => { const on = e.target.checked; setOut((was) => { const next = new Set(was); if (on) next.delete(s.id); else next.add(s.id); return next; }); }} /></td>
                <td>{nearDay(dayOf(s.starts_local), today)}, {clockOf(s.starts_local)}</td><td>{s.space ?? "No room"}</td><td>{says.length > 0 && <Problem>{says.join(". ")}</Problem>}</td>
              </tr>
            );
          })}</tbody>
        </table></div>}
        <footer><Button onClick={onClose} disabled={busy}>Cancel</Button><Button type="submit" kind="main" busy={busy} disabled={!can || !same || !look.data || look.isPlaceholderData}>{busy ? `${count(saved!)} of ${count(can)}` : `Publish ${many(can, "class", "classes")}`}</Button></footer>
      </form>
    </Dialog>
  );
}
