import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, once } from "../../api";
import { date, local } from "../../format";
import { Button, DateField, Dialog, Empty, Failed, Loading, Problem, toast } from "../../ui";
import { addDays, addMonths } from "../../ui/dates";
import { Unfreeze } from "../memberships/changes";
import { type Held, seen, useChoices, useHeld, useSettled, useUndo } from "../memberships/data";
import { WhatChanges } from "../memberships/effect";
import { useChange } from "./common";

/** A freeze for whoever stands at the desk: from today for a month, unless they say otherwise. */
export function FreezeNow({ person, club, onClose, onDone }: { person: { id: string; first_name: string }; club: string; onClose: () => void; onDone: () => void }) {
  const held = useHeld(person.id);
  const running = held.data?.filter((m) => m.state === "active" && !m.void) ?? [];
  const m = running.find((x) => x.club_id === club) ?? running[0];
  if (m) return <Form held={m} person={person} onClose={onClose} onDone={onDone} />;
  return (
    <Dialog title={`Freeze for ${person.first_name}`} onClose={onClose}>
      {held.error ? <Failed error={held.error} again={() => held.refetch()} /> : !held.data ? <Loading rows={3} /> : <Empty title="No membership to freeze">Only one that is active now can be frozen.</Empty>}
    </Dialog>
  );
}

function Form({ held, person, onClose, onDone }: { held: Held; person: { id: string; first_name: string }; onClose: () => void; onDone: () => void }) {
  const kinds = useChoices()?.freeze_kinds ?? [];
  const start = held.today < held.starts_on ? held.starts_on : held.today;
  const [from, setFrom] = useState<string | null>(start);
  const [months, setMonths] = useState(1);
  const [code, setCode] = useState<string>();
  const kind = kinds.find((k) => k.code === code), until = from && addDays(addMonths(from, months), -1);
  // The cost is shown before the reason is chosen, for the first of them.
  const shown = kind ?? kinds[0];
  const wish = shown && from && until ? JSON.stringify({ on: from, kind: "freeze", freeze_kind: shown.code, until, fee_minor: null }) : null;
  const settled = useSettled(wish);
  const undo = useUndo();
  const effect = useQuery({
    queryKey: ["preview", held.id, settled], enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0,
    queryFn: () => ask(api.POST("/v1/memberships/{id}/changes/preview", { params: { path: { id: held.id } }, body: JSON.parse(settled!) })),
  });
  const e = effect.error ? undefined : effect.data, ready = e && kind && wish === settled && !effect.isPlaceholderData;
  const save = useChange((_: null, key) => ask(api.POST("/v1/memberships/{id}/changes", { params: seen(held.id, e!.version), headers: key ?? once(), body: { ...JSON.parse(wish!), reason: kind!.name, waive: false } })), {
    fresh: ["held", "person", "people", "timeline", "coming", "floor"],
    done: (made) => { toast(`${person.first_name}'s membership is frozen to ${date(until!)}.`, () => undo(made)); onDone(); },
  });
  const failed = save.error ?? effect.error;
  return (
    <Dialog title={`Freeze ${held.plan} for ${person.first_name}`} onClose={onClose}>
      <form noValidate onSubmit={(ev) => { ev.preventDefault(); if (ready) save.go(null); }}>
        <DateField label="First day" value={from} onChange={setFrom} from={held.today} min={start} error={save.wrong("on")} />
        <fieldset className="ways"><legend>For how long</legend>{[1, 2, 3].map((n) => <label key={n}><input type="radio" name="months" checked={months === n} onChange={() => setMonths(n)} />{n === 1 ? "1 month" : `${n} months`}</label>)}</fieldset>
        <fieldset className="ways"><legend>Reason</legend>{kinds.map((k) => <label key={k.code}><input type="radio" name="kind" checked={k.code === code} onChange={() => setCode(k.code)} />{k.name}</label>)}</fieldset>
        <div aria-busy={wish !== null && !e && !failed}>{e ? <WhatChanges effect={e} /> : !failed && <Loading rows={3} />}{failed && <p role="alert"><Problem>{local((failed as Error).message)}</Problem></p>}</div>
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy} disabled={!ready || Boolean(e?.needs_waiver)}>{until ? `Freeze to ${date(until)}` : "Freeze"}</Button></footer>
        {e?.needs_waiver && <p className="hint">The terms do not allow this. A manager can do it on the page of the member.</p>}
      </form>
    </Dialog>
  );
}

/** Ends the freeze of whoever stands at the desk. */
export function EndFreeze({ person, onClose }: { person: { id: string; first_name: string }; onClose: () => void }) {
  const held = useHeld(person.id), frozen = held.data?.find((m) => m.state === "frozen" && !m.void);
  if (frozen) return <Unfreeze held={frozen} onClose={onClose} />;
  return <Dialog title={`End the freeze of ${person.first_name}`} onClose={onClose}>{held.error ? <Failed error={held.error} again={() => held.refetch()} /> : !held.data ? <Loading rows={3} /> : <p>Nothing is frozen any more.</p>}</Dialog>;
}
