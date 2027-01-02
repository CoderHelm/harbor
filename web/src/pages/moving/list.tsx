import { type FormEvent, useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { dayAt, todayAt, useClub } from "../../club";
import { date, local } from "../../format";
import { useGoAfter } from "../../kept";
import { Button, Choose, DateField, Dialog, Failed, Field, List, Loading, Problem, Section, TextButton, Tick } from "../../ui";
import { addDays } from "../../ui/dates";
import { failure, match, type Move, other, stateWords, useDo, useMoves } from "./use";

/** The clubs on their way to Harbor, each with what is next for it. */
export function Moves() {
  const moves = useMoves();
  const { clubs } = useClub();
  const [starting, setStarting] = useState(false);
  const shown = moves.data?.filter((m) => m.state !== "dropped") ?? [];
  const at = (m: Move) => clubs.find((c) => c.id === m.club_id);
  const next = (m: Move) => m.steps.find((s) => s.key === m.next);
  return (
    <Section title="Clubs that are moving" aside={<><a href="/v1/moves/example.zip" download>Try it with invented files</a><TextButton onClick={() => setStarting(true)}>Start a move</TextButton></>}>
      {moves.error ? <Failed error={moves.error} again={() => moves.refetch()} /> : !moves.data ? <Loading rows={2} /> : !shown.length ? (
        <p className="quiet">None yet. A move takes a club from the system it uses today to Harbor step by step, and shows what is next.</p>
      ) : (
        <List
          headed label="Clubs that are moving" first="Club" rows={shown} id={(m) => m.id} name={(m) => m.name} to={(m) => `/move/club/${m.id}`} sub={(m) => m.source && `From ${m.source}`}
          columns={[
            { name: "Next", cell: (m) => { const s = next(m); return s ? <>{s.state === "wrong" ? <Problem>{s.title} needs you</Problem> : s.title}<small>{local(s.in_the_way[0]?.message ?? s.evidence)}</small></> : "Nothing"; } },
            { name: "Done", cell: (m) => `${m.steps.filter((s) => s.state === "done").length} of ${m.steps.length}` },
            { name: "Switch", cell: (m) => (m.state === "preparing" && m.switch_on < todayAt(clubs, at(m)) ? <Problem>{date(m.switch_on)}</Problem> : date(m.switched_at ? dayAt(m.switched_at, clubs, at(m)) : m.switch_on)) },
            { name: "Status", phone: true, right: true, cell: (m) => stateWords[m.state] ?? m.state },
          ]}
        />
      )}
      {starting && <MoveForm onClose={() => setStarting(false)} />}
    </Section>
  );
}

/** Starts a move, or changes one. */
export function MoveForm({ move, onClose }: { move?: Move; onClose: () => void }) {
  const go = useGoAfter();
  const { clubs } = useClub();
  const [day, setDay] = useState<string | null>(move?.switch_on ?? addDays(todayAt(clubs), 21));
  const [size, setSize] = useState<string>(move?.size ?? "small");
  const save = useDo(
    (body: Schemas["MoveChoice"], key) => (move
      ? ask(api.PUT("/v1/moves/{id}", { params: { path: { id: move.id } }, headers: { ...key, ...match(move.version) }, body }))
      : ask(api.POST("/v1/moves", { headers: key, body }))),
    (made) => { onClose(); if (!move) go(`/move/club/${made.id}`, "The move is started."); },
  );
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    const text = (name: string) => String(f.get(name) ?? "").trim();
    if (!day) return;
    save.mutate({
      name: text("name"), club_id: clubs.find((c) => c.name === text("name"))?.id ?? move?.club_id ?? null, source: text("source") || null, size: size as Schemas["Size"], switch_on: day,
      billing_day: Number(text("billing_day")), lead: text("lead"), sample: Number(text("sample")) || null, keep_files: f.has("keep_files"),
    });
  };
  const at = (field: string) => failure(save.error, field);
  return (
    <Dialog title={move ? "Change this move" : "Start a move"} onClose={onClose}>
      <form onSubmit={submit}>
        <Field label="Club" name="name" required maxLength={120} defaultValue={move?.name} hint="As it is called in your current system." error={at("name") ?? at("club_id")} list="clubs-known" />
        <datalist id="clubs-known">{clubs.map((c) => <option key={c.id} value={c.name} />)}</datalist>
        <Field label="Short name of the current system" name="source" optional defaultValue={move?.source ?? ""} placeholder="old-system" pattern="[a-z0-9\-]*" hint="The same name as in its imports. Small letters, digits and hyphens." error={at("source")} />
        <Choose label="How big is it" value={size} onChange={(e) => setSize(e.target.value)} hint={size === "small" ? "About two weeks to the switch." : "Three to four months to the switch."}>
          <option value="small">One location, a few hundred members</option>
          <option value="large">Several locations, thousands of members</option>
        </Choose>
        <div className="two">
          <DateField label="Day of the switch" value={day} onChange={setDay} hint="You can change it later." error={at("switch_on")} />
          <Field label="Day of the month it bills" name="billing_day" type="number" min={1} max={31} required defaultValue={move?.billing_day ?? 1} error={at("billing_day")} />
        </div>
        <div className="two">
          <Field label="Who runs the move" name="lead" optional maxLength={120} defaultValue={move?.lead} />
          <Field label="Members to compare by eye" name="sample" type="number" min={5} max={200} defaultValue={move?.sample ?? (size === "small" ? 20 : 60)} key={size} error={at("sample")} />
        </div>
        <Tick label="Keep the files of the last import after the move" name="keep_files" defaultChecked={move?.keep_files} />
        {other(save.error, "name", "club_id", "source", "switch_on", "billing_day", "sample") !== undefined && <Failed error={save.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>{move ? "Save" : "Start"}</Button></div>
      </form>
    </Dialog>
  );
}
