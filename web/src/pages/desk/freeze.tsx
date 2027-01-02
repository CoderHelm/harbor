import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { Fragment, useState } from "react";
import api, { ask } from "../../api";
import { date, local } from "../../format";
import { useOpen } from "../../kept";
import { Button, DateField, Dialog, Empty, Failed, Loading, Problem, Tick, toast } from "../../ui";
import { addDays, addMonths } from "../../ui/dates";
import { ByTheRules, WhoMay } from "../memberships/ask";
import { Unfreeze } from "../memberships/changes";
import { type Held, seen, useChoices, useHeld, useSettled, useUndo } from "../memberships/data";
import { WhatChanges } from "../memberships/effect";
import { useChange } from "./common";

/** A freeze for whoever stands at the desk: as soon as the rules allow and for a month, unless they say otherwise. */
export function FreezeNow({ person, club, onClose, onDone }: { person: { id: string; first_name: string }; club: string; onClose: () => void; onDone: () => void }) {
  const held = useHeld(person.id);
  const running = held.data?.filter((m) => m.state === "active" && !m.void) ?? [];
  const m = running.find((x) => x.club_id === club) ?? running[0];
  if (m) return <Form held={m} person={person} onClose={onClose} onDone={onDone} />;
  return (
    <Dialog title={`Freeze for ${person.first_name}`} onClose={onClose}>
      {held.error ? <Failed error={held.error} again={() => held.refetch()} /> : !held.data ? <Loading rows={3} /> : <Empty title="No membership to freeze">Only an active membership can be frozen.</Empty>}
    </Dialog>
  );
}

type FormOf = { held: Held; person: { id: string; first_name: string }; onClose: () => void; onDone: () => void };

function Form({ held, person, onClose, onDone }: FormOf) {
  const [chosen, setFrom] = useState<string | null>();
  const [code, setCode] = useState<string>(), [day, setDay] = useState<string>(), [why, setWhy] = useState<string>(), [shown, setSeen] = useState(false);
  const open = useOpen(), title = `Freeze ${held.plan} for ${person.first_name}`;
  // What the published rules allow here, and why not.
  const ways = useQuery({
    queryKey: ["preview", held.id, "freezes", chosen ?? null], placeholderData: keepPreviousData,
    queryFn: () => ask(api.GET("/v1/memberships/{id}/freezes", { params: { path: { id: held.id }, query: { on: chosen ?? undefined } } })),
  });
  const choices = useChoices(), reasons = choices?.reasons.filter((r) => r.for_freezing) ?? [], reason = reasons.find((r) => r.id === why);
  const kinds = ways.data, kind = kinds?.find((k) => k.code === code && !k.no) ?? kinds?.find((k) => !k.no);
  const from = chosen === undefined ? kind?.first_day : chosen;
  const months = kind && from ? [1, 2, 3].map((n) => ({ name: n === 1 ? "1 month" : `${n} months`, day: addDays(addMonths(from, n), -1) })).filter((m) => m.day >= kind.shortest && (!kind.longest || m.day <= kind.longest)) : [];
  const lengths = months.length || !kind ? months : [{ name: `To ${date(kind.longest ?? kind.shortest)}`, day: kind.longest ?? kind.shortest }];
  const until = (lengths.find((l) => l.day === day) ?? lengths[0])?.day;
  const wish = kind && from && until ? JSON.stringify({ on: from, kind: "freeze", freeze_kind: kind.code, until, fee_minor: null, paper_seen: shown }) : null;
  const settled = useSettled(wish);
  const undo = useUndo();
  const effect = useQuery({
    queryKey: ["preview", held.id, settled], enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0,
    queryFn: () => ask(api.POST("/v1/memberships/{id}/changes/preview", { params: { path: { id: held.id } }, body: JSON.parse(settled!) })),
  });
  const e = effect.error ? undefined : effect.data, ready = e && wish === settled && !effect.isPlaceholderData && choices && (!reasons.length || reason);
  const save = useChange((_: null, key) => ask(api.POST("/v1/memberships/{id}/changes", { params: seen(held.id, e!.version), headers: key, body: { ...JSON.parse(wish!), reason: reason ? "" : kind!.name, reason_id: reason?.id ?? null, waive: false } })), {
    fresh: ["held", "person", "people", "timeline", "coming", "floor", "preview"],
    done: (made) => { toast(`${person.first_name}'s membership is frozen to ${date(until!)}.`, () => undo(made)); if (open()) onClose(); onDone(); },
  });
  if (!kinds) return <Dialog title={title} onClose={onClose}>{ways.error ? <Failed error={ways.error} again={() => void ways.refetch()} /> : <Loading rows={3} />}</Dialog>;
  if (!kind) return <Dialog title={title} onClose={onClose}><Empty title="No freeze is possible now">{kinds.length ? kinds.map((k) => <Fragment key={k.code}>{k.name}: {local(k.no!)}<br /></Fragment>) : `No kind of freeze is offered for ${held.plan}.`}</Empty></Dialog>;
  const failed = save.error ?? effect.error;
  return (
    <Dialog title={title} onClose={onClose}>
      <form noValidate onSubmit={(ev) => { ev.preventDefault(); if (ready && !e.needs_waiver) save.go(null); }}>
        {kinds.length > 1 && <fieldset className="ways"><legend>Kind</legend>{kinds.map((k) => <label key={k.code}><input type="radio" name="kind" checked={k.code === kind.code} disabled={Boolean(k.no)} onChange={() => { setCode(k.code); setSeen(false); }} />{k.no ? `${k.name}: ${local(k.no)}` : k.name}</label>)}</fieldset>}
        <DateField label="First day" value={from ?? null} onChange={setFrom} from={held.today} min={kind.first_day} error={save.wrong("on")} why={(d) => (kind.begins_with_month && !d.endsWith("-01") ? "It begins on the first day of a month." : undefined)} />
        <fieldset className="ways"><legend>For how long</legend>{lengths.map((l) => <label key={l.name}><input type="radio" name="months" checked={l.day === until} onChange={() => setDay(l.day)} />{l.name}</label>)}</fieldset>
        {reasons.length > 0 && <fieldset className="ways"><legend>Reason</legend>{reasons.map((r) => <label key={r.id}><input type="radio" name="reason" checked={r.id === why} onChange={() => setWhy(r.id)} />{r.name}</label>)}</fieldset>}
        {kind.paper && <Tick label={`${kind.paper}: I have seen it`} checked={shown} onChange={(ev) => setSeen(ev.target.checked)} />}
        <div aria-busy={wish !== null && !e && !failed}>{e ? <WhatChanges effect={e} /> : wish && !failed && <Loading rows={3} />}{failed && <p role="alert"><Problem>{local((failed as Error).message)}</Problem></p>}</div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy} disabled={!ready || Boolean(e?.needs_waiver)}>{until ? `Freeze to ${date(until)}` : "Freeze"}</Button></footer>
        {e?.needs_waiver && !(kind.paper && !shown) && <WhoMay held={held} />}
      </form>
    </Dialog>
  );
}

/** Ends the freeze of whoever stands at the desk. */
export function EndFreeze({ person, onClose, onDone }: { person: { id: string; first_name: string }; onClose: () => void; onDone: () => void }) {
  const held = useHeld(person.id), frozen = held.data?.find((m) => m.state === "frozen" && !m.void);
  if (frozen) return <ByTheRules onDone={onDone}><Unfreeze held={frozen} onClose={onClose} /></ByTheRules>;
  return <Dialog title={`End the freeze of ${person.first_name}`} onClose={onClose}>{held.error ? <Failed error={held.error} again={() => held.refetch()} /> : !held.data ? <Loading rows={3} /> : <p>Nothing is frozen any more.</p>}</Dialog>;
}
