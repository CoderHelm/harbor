import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { money } from "../../format";
import { Area, Button, Dialog, Effect, Failed, Loading, MoneyField, Problem, Sum, toast } from "../../ui";
import { useChange, when } from "./common";

type Club = Schemas["Club"];
export const useDrawers = (club?: string) => useQuery({ queryKey: ["drawers", club], enabled: Boolean(club), queryFn: () => ask(api.GET("/v1/desk/drawers", { params: { query: { club_id: club! } } })) });

/** Opens the drawer of a desk, or counts the one that is open. */
export function DrawerDialog({ club, point, onClose }: { club: Club; point?: { id: string; name: string }; onClose: () => void }) {
  const drawers = useDrawers(club.id);
  const open = drawers.data?.find((d) => d.point_id === point?.id && !d.closed_at);
  if (!point) return <Dialog title="Cash drawer" onClose={onClose}><p>Add a desk under Settings, Access first.</p></Dialog>;
  return (
    <Dialog key={open?.id ?? "none"} title={open ? "Count the drawer" : "Open the drawer"} onClose={onClose}>
      {drawers.error ? <Failed error={drawers.error} again={() => drawers.refetch()} /> : !drawers.data ? <Loading rows={2} /> : open ? <Count drawer={open} zone={club.time_zone} onClose={onClose} /> : <Open club={club} point={point} onClose={onClose} />}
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

function Count({ drawer: d, zone, onClose }: { drawer: Schemas["Drawer"]; zone: string; onClose: () => void }) {
  const [counted, setCounted] = useState<number | null>(null);
  const [note, setNote] = useState("");
  const should = d.float_minor + d.taken_minor, off = counted === null ? 0 : counted - should;
  const count = useChange((counted_minor: number, key) => ask(api.POST("/v1/desk/drawers/{id}/count", { params: { path: { id: d.id } }, headers: key, body: { counted_minor, note: note.trim() || undefined } })), { fresh: ["drawers"], done: () => { toast("The drawer is counted and closed."); onClose(); } });
  return (
    <form onSubmit={(e) => { e.preventDefault(); if (counted !== null) count.go(counted); }} noValidate>
      <p className="quiet">Opened {when(d.opened_at, zone)}{d.opened_by && ` by ${d.opened_by}`}.</p>
      <MoneyField label="Total cash in the drawer" currency={d.currency} value={counted} onChange={setCounted} />
      {/* What it should be is shown after the count, so that the count is a real one. */}
      {counted !== null && (
        <Effect title="Compared with sales">
          <Sum lines={[["Starting cash", money(d.float_minor, d.currency)], ["Cash taken since", money(d.taken_minor, d.currency)], ["Counted", money(counted, d.currency)]]} total={[off === 0 ? "It matches" : off < 0 ? "Short" : "Over", off === 0 ? money(0, d.currency) : <Problem>{money(Math.abs(off), d.currency)}</Problem>]} />
        </Effect>
      )}
      {off !== 0 && <Area label="What happened" rows={2} value={note} onChange={(e) => setNote(e.target.value)} error={count.wrong("note")} hint="Saved in the accounts with the difference." />}
      {count.error && !count.wrong("note") && <Failed error={count.error} />}
      <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={counted === null} busy={count.busy}>Close drawer</Button></footer>
    </form>
  );
}
