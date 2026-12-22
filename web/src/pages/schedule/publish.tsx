import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { Failure } from "../../api";
import { many } from "../../format";
import { Button, Choose, DateField, Dialog, Failed, Loading } from "../../ui";
import { ask, inWords, longDay, useChange, useLists } from "./data";
import { clockOf, dayOf, shift } from "./plan";

/** Everything that would become public, read before it does. */
export function Publish({ club, from: first, onClose }: { club: { id: string; name: string }; from: string; onClose: () => void }) {
  const lists = useLists(club.id);
  const [from, setFrom] = useState<string | null>(first);
  const [to, setTo] = useState<string | null>(shift(first, 27));
  const [group, setGroup] = useState("");
  const body = { club_id: club.id, from: from ?? "", to: to ?? "", group_id: group || null };
  const look = useQuery({ queryKey: ["schedule", "review", body], enabled: Boolean(from && to), queryFn: () => ask(api.POST("/v1/schedule/publish", { body: { ...body, dry_run: true } })), placeholderData: (before) => before, retry: false, staleTime: 0 });
  const items = look.data?.items ?? [];
  const worries = items.filter((i) => i.concerns.length > 0);
  const send = useChange((_: void, key) => ask(api.POST("/v1/schedule/publish", { headers: key, body: { ...body, seen: look.data!.seen, dry_run: false } })), (r) => { onClose(); return `${many(r.items.length, "class is", "classes are")} public.`; });
  const stale = send.error instanceof Failure && send.error.status === 412;
  const fine = items.filter((i) => !i.concerns.length);
  const days = [...new Set(fine.map((i) => dayOf(i.session.starts_local)))];
  const row = (i: (typeof items)[number], day?: boolean) => (
    <li key={i.session.id}><b>{day && `${longDay(dayOf(i.session.starts_local))}, `}{clockOf(i.session.starts_local)} {i.session.name}</b><small>{[i.session.space, i.session.staff.map((x) => x.name).join(", ")].filter(Boolean).join(", ")}</small>{i.concerns.map((c) => <p key={c} className="problem">{inWords(c)}</p>)}</li>
  );
  return (
    <Dialog title={`Publish at ${club.name}`} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!send.isPending) send.mutate(); }}>
        {send.error && <Failed error={send.error} again={stale ? () => { send.reset(); void look.refetch(); } : undefined} />}
        <div className="two"><DateField label="From" value={from} onChange={setFrom} /><DateField label="To" value={to} min={from ?? undefined} onChange={setTo} /></div>
        <Choose label="What" value={group} onChange={(e) => setGroup(e.target.value)}><option value="">Everything planned</option>{[...lists.groups].map(([id, name]) => <option key={id} value={id}>{name}</option>)}</Choose>
        {look.error ? <Failed error={look.error} again={() => look.refetch()} /> : !look.data ? <Loading rows={3} /> : !items.length ? <p>Nothing is planned in these days.</p> : (
          <div className="review" tabIndex={0} role="region" aria-label="What becomes public">
            {worries.length > 0 && <><h3>Look at these first</h3><ul>{worries.map((i) => row(i, true))}</ul></>}
            {days.map((day) => <section key={day}><h3>{longDay(day)}</h3><ul>{fine.filter((i) => dayOf(i.session.starts_local) === day).map((i) => row(i))}</ul></section>)}
          </div>
        )}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={send.isPending} disabled={!items.length || look.isPlaceholderData}>{items.length ? `Publish ${many(items.length, "class", "classes")}` : "Publish"}</Button></footer>
      </form>
    </Dialog>
  );
}
