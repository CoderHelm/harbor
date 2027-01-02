import { useQuery } from "@tanstack/react-query";
import { type CSSProperties, useDeferredValue, useId, useState } from "react";
import { Link } from "react-router";
import api, { Failure, type Schemas } from "../../api";
import { many } from "../../format";
import { Button, Choose, Dialog, Effect, Failed, Field, IconButton, Menu } from "../../ui";
import { ask, loose, longDay, match, type Setup, useChange } from "./data";
import { clockOf, dayOf } from "./plan";

type Space = Setup["spaces"][number];
type Blocked = Schemas["BlockedBy"];
/** The key is the id of a room there is, or a number for a new one. */
type Part = { key: string; id?: string; name: string; holds: string; cells: number[] };
type Drawn = { rows: number; across: number; parts: Part[] };

const DOWN = 12, ACROSS = 24, MOST = 40;
const digits = (text: string) => text.replace(/\D/g, "");
const common = (a: number, b: number): number => (b ? common(b, a % b) : a);
/** Each way to divide a floor evenly: how many rows and columns, and what one of them is called. */
const ways: [name: string, rows: number, across: number, one: string][] = [["Two halves", 1, 2, "half"], ["Three thirds", 1, 3, "third"], ["Four quarters in a row", 1, 4, "quarter"], ["Four quarters in a square", 2, 2, "quarter"]];

/** The same picture with other squares. A square that is not there any more is left out. */
const redrawn = (d: Drawn, rows: number, across: number, to: (row: number, col: number) => [number, number][]): Drawn => ({
  rows, across,
  parts: d.parts.map((p) => ({ ...p, cells: [...new Set(p.cells.flatMap((c) => to(Math.floor((c - 1) / d.across), (c - 1) % d.across)).filter(([r, c]) => r < rows && c < across).map(([r, c]) => r * across + c + 1))].sort((a, b) => a - b) })),
});

/** Adds even parts over what is there. The picture gets as many squares as both need, or nothing when that is more than fit. */
export function evenly(d: Drawn, rows: number, across: number, names: string[]): Drawn | null {
  const down = (d.rows * rows) / common(d.rows, rows), wide = (d.across * across) / common(d.across, across), tall = down / d.rows, broad = wide / d.across;
  if (down > DOWN || wide > ACROSS || d.parts.length + rows * across > MOST) return null;
  const finer = redrawn(d, down, wide, (r, c) => Array.from({ length: tall * broad }, (_, n) => [r * tall + Math.floor(n / broad), c * broad + (n % broad)]));
  const its = Array.from({ length: rows * across }, (_, n): Part => ({
    key: crypto.randomUUID(), name: names[n]!, holds: "",
    cells: Array.from({ length: down * wide }, (_, i) => i + 1).filter((c) => Math.floor(((Math.floor((c - 1) / wide)) * rows) / down) * across + Math.floor((((c - 1) % wide) * across) / wide) === n),
  }));
  return { ...finer, parts: [...finer.parts, ...its] };
}

/** Names nobody has yet, such as Field 1 half A. */
function newNames(room: string, one: string, count: number, taken: Set<string>) {
  const out: string[] = [];
  for (let n = 0; out.length < count; n++) { const name = `${room} ${one} ${n < 26 ? String.fromCharCode(65 + n) : n + 1}`; if (!taken.has(name.toLowerCase())) out.push(name); }
  return out;
}

/** Which parts a room has, drawn on a picture of its floor. */
export function PartsForm({ r, spaces, onClose }: { r: Space; spaces: Space[]; onClose: () => void }) {
  const was = spaces.filter((s) => s.floor_id === r.id), picture = useId();
  const [d, setD] = useState<Drawn>({ rows: r.rows ?? 1, across: r.across ?? 1, parts: was.map((s) => ({ key: s.id, id: s.id, name: s.name, holds: "", cells: s.cells })) });
  const [on, setOn] = useState<string | undefined>(was[0]?.id), [go, setGo] = useState<Record<string, "close" | "keep">>({});
  const one = d.parts.find((p) => p.key === on), gone = was.filter((s) => !d.parts.some((p) => p.id === s.id)), set = (key: string, change: Partial<Part>) => setD({ ...d, parts: d.parts.map((p) => (p.key === key ? { ...p, ...change } : p)) });
  const free = spaces.filter((s) => s.id !== r.id && s.state === "open" && !s.floor_id && !s.rows && !d.parts.some((p) => p.id === s.id)), taken = new Set([...spaces.map((s) => s.name.toLowerCase()), ...d.parts.map((p) => p.name.trim().toLowerCase())]);
  const add = (part: Part) => { setD({ ...d, parts: [...d.parts, part] }); setOn(part.key); };
  const size = (rows: number, across: number) => setD(redrawn(d, rows, across, (a, b) => [[a, b]]));
  const ready = d.parts.every((p) => p.cells.length > 0 && p.name.trim()) && gone.every((s) => go[s.id]);
  const body = {
    rows: d.rows, across: d.across, parts: d.parts.map((p) => ({ id: p.id ?? null, name: p.id ? null : p.name.trim(), holds: Number(p.holds) || null, cells: p.cells })),
    close: gone.filter((s) => go[s.id] === "close").map((s) => s.id), let_go: gone.filter((s) => go[s.id] === "keep").map((s) => s.id),
  };
  const send = (dry_run: boolean, key?: { "idempotency-key": string }) => ask(api.PUT("/v1/spaces/{id}/parts", { params: { path: { id: r.id }, header: match(r.version) }, headers: key, body: { ...body, dry_run } }));
  const asked = useDeferredValue(JSON.stringify(body)), now = asked === JSON.stringify(body);
  const look = useQuery({ queryKey: ["schedule", "parts-look", r.id, r.version, asked], enabled: ready && now && (d.parts.length > 0 || gone.length > 0), queryFn: () => send(true), retry: false });
  const save = useChange<void, unknown>((_, key) => send(false, key), () => { onClose(); return d.parts.length ? `${r.name} has ${many(d.parts.length, "part")}.` : `${r.name} is one room again.`; });
  const error = save.error ?? look.error, meets = look.data?.in_the_way ?? [];
  return (
    <Dialog title={`Parts of ${r.name}`} wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate(); }} noValidate>
        <p>When all of {r.name} is in use, no part of it can be booked. When a part is in use, {r.name} and every part that overlaps it cannot be booked.</p>
        <div className="parts-of">
          <div>
            <div className="parts-floor" role="group" aria-labelledby={picture} style={{ gridTemplateColumns: `repeat(${d.across}, 1fr)`, aspectRatio: `${Math.max(d.across, d.rows * 1.2)} / ${d.rows}` } as CSSProperties}>
              {Array.from({ length: d.rows * d.across }, (_, n) => <input key={n} type="checkbox" disabled={!one} aria-label={`Square ${n + 1}`} checked={one?.cells.includes(n + 1) ?? false} className={d.parts.some((p) => p.cells.includes(n + 1)) ? "in-part" : undefined} onChange={(e) => one && set(one.key, { cells: e.target.checked ? [...one.cells, n + 1].sort((a, b) => a - b) : one.cells.filter((c) => c !== n + 1) })} />)}
            </div>
            <p className="hint" id={picture}>{one ? `The squares of ${one.name.trim() || "this part"}` : `The floor of ${r.name}`}</p>
            <div className="two"><Field label="Squares across" inputMode="numeric" value={d.across} onChange={(e) => { const n = Number(digits(e.target.value)); if (n >= 1 && n <= ACROSS) size(d.rows, n); }} onFocus={(e) => e.target.select()} /><Field label="Squares down" inputMode="numeric" value={d.rows} onChange={(e) => { const n = Number(digits(e.target.value)); if (n >= 1 && n <= DOWN) size(n, d.across); }} onFocus={(e) => e.target.select()} /></div>
          </div>
          <div>
            {d.parts.length > 0 && <ul className="parts-list" aria-label="Parts">{d.parts.map((p) => (
              <li key={p.key} className={p.key === on ? "on" : undefined} onFocus={() => setOn(p.key)} onClick={() => setOn(p.key)}>
                {p.id ? <button type="button" aria-pressed={p.key === on}>{p.name}</button> : <><Field label="Name" quiet value={p.name} onChange={(e) => set(p.key, { name: e.target.value })} /><Field label={`How many people fit in ${p.name}`} quiet inputMode="numeric" placeholder="People" value={p.holds} onChange={(e) => set(p.key, { holds: digits(e.target.value) })} /></>}
                <IconButton icon="close" label={`Remove ${p.name}`} onClick={(e) => { e.stopPropagation(); setD({ ...d, parts: d.parts.filter((x) => x.key !== p.key) }); }} />
                {!p.cells.length && <p className="wrong">Choose its squares in the picture.</p>}
              </li>
            ))}</ul>}
            <Menu words="Add parts" look="button plain" end={false} items={[
              ...ways.flatMap(([name, rows, across, what]) => { const next = evenly(d, rows, across, newNames(r.name, what, rows * across, taken)); return next ? [{ name, do: () => { setD(next); setOn(next.parts.at(-rows * across)!.key); } }] : []; }),
              { name: "One part", line: true, do: () => add({ key: crypto.randomUUID(), name: newNames(r.name, "part", 1, taken)[0]!, holds: "", cells: [] }) },
            ]} />
            {free.length > 0 && <Choose label="Add a room you have" value="" onChange={(e) => { const s = free.find((x) => x.id === e.target.value); if (s) add({ key: s.id, id: s.id, name: s.name, holds: "", cells: [] }); }}><option value="">Choose a room</option>{free.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</Choose>}
          </div>
        </div>
        {gone.map((s) => <Choose key={s.id} label={`What becomes of ${s.name}`} hint={go[s.id] === "keep" ? `${s.name} and ${r.name} can then be booked at the same time.` : undefined} value={go[s.id] ?? ""} onChange={(e) => setGo({ ...go, [s.id]: e.target.value as "close" })}><option value="">Choose</option><option value="close">Close it for good</option><option value="keep">Keep it as a room of its own</option></Choose>)}
        {meets.length > 0 && (
          <Effect title="Booked at the same time">
            <p>Move or cancel one of each two, and then save.</p>
            <ul className="plain-rows">{meets.slice(0, 6).map((m) => <li key={m.one.id + m.other.id}><span><There b={m.one} /> and <There b={m.other} /></span></li>)}</ul>
            {look.data!.in_the_way_count > 6 && <p className="quiet">And {look.data!.in_the_way_count - 6} more.</p>}
          </Effect>
        )}
        {loose(error) && !meets.length && <><Failed error={error} /><Blocker error={error} /></>}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready || !now || !look.data || meets.length > 0}>Save parts</Button></footer>
      </form>
    </Dialog>
  );
}

const toIt = (b: Blocked) => (b.kind === "hold" ? `/rooms?day=${dayOf(b.starts_local)}` : `/schedule?view=day&by=room&day=${dayOf(b.starts_local)}&class=${b.id}`);
const There = ({ b }: { b: Blocked }) => <><Link className="link" to={toIt(b)}>{b.name}</Link> on {b.space}, {longDay(dayOf(b.starts_local))} at {clockOf(b.starts_local)}</>;

/** The way to what fills a room, when that is why something was refused. */
export function Blocker({ error }: { error: unknown }) {
  const b = error instanceof Failure ? error.blocked : undefined;
  return b ? <p><Link className="link" to={toIt(b)}>Open {b.name}</Link></p> : null;
}

/** In the form of a room: which parts it has, or what it is part of. */
export function PartsLine({ r, spaces, onOpen }: { r: Space; spaces: Space[]; onOpen: (id: string) => void }) {
  // The server of before, which answers during an update, divides nothing.
  if (!(r as Partial<Space>).touches) return null;
  const floor = spaces.find((s) => s.id === r.floor_id), parts = spaces.filter((s) => s.floor_id === r.id);
  if (floor) return <p>Part of {floor.name}. <button type="button" className="link" onClick={() => onOpen(floor.id)}>Change the parts of {floor.name}</button></p>;
  return <p>{parts.length ? <>{many(parts.length, "part")}: {parts.map((s) => s.name).join(", ")}. </> : null}<button type="button" className="link" onClick={() => onOpen(r.id)}>{parts.length ? "Change the parts" : "Divide it into parts"}</button></p>;
}
