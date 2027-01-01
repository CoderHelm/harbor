import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, onceFor, type Schemas } from "../../api";
import { useClub, useToday } from "../../club";
import { date } from "../../format";
import { among } from "../../lists";
import { everywhere, may, useSession } from "../../session";
import { Button, Choose, DateField, Dialog, Failed, Field, Now, PickerField, Tick } from "../../ui";
import { addMonths } from "../../ui/dates";
import { list, seen, useFamily } from "./data";
import { Ask, useSave, wrongIn } from "./saving";

type Block = Schemas["Block"];
const scopes: [string, string][] = [["enter", "Coming in"], ["book", "Booking"], ["buy", "Buying"], ["sign_in", "Signing in online"]];
const lift = (b: Block) => ask(api.POST("/v1/blocks/{id}/lift", { params: seen(b.id, b.version), headers: onceFor(b.id, b.version) }));

export function BlockDialog({ person, name, onClose }: { person: string; name: string; onClose: () => void }) {
  const { clubs, id } = useClub();
  const [scope, setScope] = useState(["enter", "book"]);
  const [reason, setReason] = useState("");
  const all = everywhere(useSession().data, "people.write");
  const [club, setClub] = useState(id || (all ? "" : clubs[0]?.id ?? ""));
  const [until, setUntil] = useState<string | null>(null);
  const [ends, setEnds] = useState(false), today = useToday(club);
  const save = useSave((key) => ask(api.POST("/v1/people/{id}/blocks", { params: { path: { id: person } }, headers: key, body: { scope, reason, club_id: club || null, ends_on: ends ? until : null } })), onClose, () => `${name} is blocked.`, lift);
  const wrong = wrongIn(save);
  return (
    <Ask title={`Block ${name}`} button="Block" save={save} ready={scope.length > 0 && (!ends || until !== null)} onClose={onClose} fields={["reason", "scope", "ends_on", "club_id"]}>
      <fieldset><legend>From</legend>{scopes.map(([code, word]) => <Tick key={code} label={word} checked={scope.includes(code)} onChange={(e) => setScope((s) => (e.target.checked ? [...s, code] : s.filter((x) => x !== code)))} />)}{wrong("scope") && <p className="wrong">{wrong("scope")}</p>}</fieldset>
      <Field label="Reason" value={reason} onChange={(e) => setReason(e.target.value)} error={wrong("reason")} autoComplete="off" />
      {clubs.length > 8 ? <PickerField label="Where" empty={all ? "All clubs" : "Choose"} find={among("clubs", clubs.map((c) => ({ id: c.id, name: c.name })))} value={club ? [club] : []} onChange={([to]) => setClub(to ?? (all ? "" : club))} error={wrong("club_id")} /> : clubs.length > 1 && <Choose label="Where" value={club} onChange={(e) => setClub(e.target.value)} error={wrong("club_id")}>{all && <option value="">All clubs</option>}{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
      <Tick label="Ends by itself" checked={ends} onChange={(e) => setEnds(e.target.checked)} />
      {ends && <DateField label="Last day" value={until} onChange={setUntil} from={today} min={today} quick={[1, 3, 6].map((n) => ({ name: n === 1 ? "1 month" : `${n} months`, day: addMonths(today, n) }))} error={wrong("ends_on")} />}
    </Ask>
  );
}

/** What stops this person today, at the top of their page. */
export function Blocked({ person }: { person: string }) {
  const blocks = useFamily(person).data?.blocks ?? [];
  return <>{blocks.map((b) => <One key={b.id} block={b} person={person} />)}</>;
}
function One({ block: b, person }: { block: Block; person: string }) {
  const path = { params: { path: { id: person } } };
  const online = b.scope.includes("sign_in");
  // The ones from before the block. They wait behind it, and work again without it.
  const old = useQuery({ queryKey: ["sign-ins", person], queryFn: () => ask(api.GET("/v1/people/{id}/sign-ins", path)), enabled: online }).data?.length ?? 0;
  const [asking, setAsking] = useState(false);
  const save = useSave<unknown, boolean>(async (key, out) => {
    if (out) await ask(api.DELETE("/v1/people/{id}/sign-ins", { ...path, headers: key }));
    return lift(b);
  }, undefined, () => "The block is lifted.");
  const session = useSession().data;
  const mine = b.club_id ? may(session, ["people.write"]) : everywhere(session, "people.write");
  const from = list.format(b.scope.map((s) => (scopes.find(([code]) => code === s)?.[1] ?? s).toLowerCase()));
  return (
    <Now problem title={`Blocked from ${from}`} label="Blocked" action={mine && <Button busy={save.isPending} onClick={() => (online && old ? setAsking(true) : save.mutate(false))}>Lift the block</Button>}>
      <p>{b.reason}</p>
      <p>{[b.club ?? "All clubs", b.ends_on ? `until ${date(b.ends_on)}` : "no end date", `by ${b.by} on ${date(b.starts_on)}`].join(", ")}</p>
      {save.error && !asking && <p className="problem" role="alert">{save.error.message}</p>}
      {asking && (
        <Dialog title="Lift the block?" onClose={() => setAsking(false)}>
          <div className="stack">
            <p>{old === 1 ? "A website or app they were signed in on before the block lets" : `${old} websites and apps they were signed in on before the block let`} them in again without asking. If somebody else may have been using them, sign out everywhere first.</p>
            {save.error && <Failed error={save.error} />}
            <footer><Button disabled={save.isPending} onClick={() => save.mutate(false)}>Lift it</Button><Button kind="main" busy={save.isPending} onClick={() => save.mutate(true)}>Sign out everywhere and lift it</Button></footer>
          </div>
        </Dialog>
      )}
    </Now>
  );
}
