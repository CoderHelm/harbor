import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { money } from "../../format";
import { Area, Button, Dialog, Failed, Loading, MoneyField, Problem, Sum, toast } from "../../ui";
import { useChange, usePoints, when } from "./common";

type Club = Schemas["Club"];
export const useDrawers = (club?: string) => useQuery({ queryKey: ["drawers", club, "all"], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/desk/drawers", { params: { query: { club_id: club! } } })) });

/** Opens the drawer of a desk, or counts the one that is open. */
export function DrawerDialog({ club, point, onClose }: { club: Club; point?: { id: string; name: string }; onClose: () => void }) {
  const drawers = useDrawers(club.id);
  const open = drawers.data?.find((d) => d.point_id === point?.id && !d.closed_at), [counted, setCounted] = useState<Schemas["Drawer"]>();
  const points = usePoints(club.id);
  if (!point) return <Dialog title="Cash drawer" onClose={onClose}>{points.error ? <Failed error={points.error} again={() => points.refetch()} /> : !points.data ? <Loading rows={2} /> : <p>First add a desk under Settings, Access and doors.</p>}</Dialog>;
  if (counted) return <Dialog key="counted" title="The drawer is closed" onClose={onClose}><Counted drawer={counted} onClose={onClose} /></Dialog>;
  return (
    <Dialog key={open?.id ?? "none"} title={open ? "Count the drawer" : "Open the drawer"} onClose={onClose}>
      {drawers.error ? <Failed error={drawers.error} again={() => drawers.refetch()} /> : !drawers.data ? <Loading rows={2} /> : open ? <Count drawer={open} zone={club.time_zone} onClose={onClose} onCounted={setCounted} /> : <Open club={club} point={point} onClose={onClose} />}
    </Dialog>
  );
}

function Open({ club, point, onClose }: { club: Club; point: { id: string; name: string }; onClose: () => void }) {
  const [start, setStart] = useState<number | null>(null);
  const open = useChange((float_minor: number, key) => ask(api.POST("/v1/desk/drawers", { headers: key, body: { point_id: point.id, float_minor } })), { fresh: ["drawers"], done: () => { toast("The drawer is open."); onClose(); } });
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (start !== null) open.go(start); }} noValidate>
      <MoneyField label="Cash in the drawer now" currency={club.currency} value={start} onChange={setStart} error={open.wrong("float_minor")} />
      {open.error && !open.wrong("float_minor") && <Failed error={open.error} />}
      <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={start === null} busy={open.busy}>Open drawer</Button></footer>
    </form>
  );
}

function Count({ drawer: d, zone, onClose, onCounted }: { drawer: Schemas["Drawer"]; zone: string; onClose: () => void; onCounted: (drawer: Schemas["Drawer"]) => void }) {
  const [counted, setCounted] = useState<number | null>(null);
  const [note, setNote] = useState("");
  const [differs, setDiffers] = useState(false);
  const count = useChange((counted_minor: number, key) => ask(api.POST("/v1/desk/drawers/{id}/count", { params: { path: { id: d.id } }, headers: key, body: { counted_minor, note: note.trim() || undefined } })), { fresh: ["drawers"], done: onCounted });
  if (count.wrong("note") && !differs) setDiffers(true);
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (counted !== null) count.go(counted); }} noValidate>
      <p className="quiet">Opened {when(d.opened_at, zone)}{d.opened_by && ` by ${d.opened_by}`}.</p>
      <MoneyField label="Total cash in the drawer" currency={d.currency} value={counted} onChange={setCounted} />
      {differs && <Area label="What happened" rows={2} value={note} onChange={(e) => setNote(e.target.value)} error={count.wrong("note")} hint="Saved in the accounts along with the difference." />}
      {count.error && !count.wrong("note") && <Failed error={count.error} />}
      <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={counted === null} busy={count.busy}>Close drawer</Button></footer>
    </form>
  );
}

/** What should have been in it is said only here, after the count, so that the count is a real one. */
function Counted({ drawer: d, onClose }: { drawer: Schemas["Drawer"]; onClose: () => void }) {
  const off = (d.counted_minor ?? 0) - (d.expected_minor ?? 0);
  return (
    <>
      <Sum lines={[["Starting cash", money(d.float_minor, d.currency)], ["Cash taken since", money(d.taken_minor ?? 0, d.currency)], ["Counted", money(d.counted_minor ?? 0, d.currency)]]} total={[off === 0 ? "It matches" : off < 0 ? "Short" : "Over", off === 0 ? money(0, d.currency) : <Problem>{money(Math.abs(off), d.currency)}</Problem>]} />
      <footer><Button data-first kind="main" onClick={onClose}>Close</Button></footer>
    </>
  );
}
