import { useState } from "react";
import type { Schemas } from "../../api";
import { useToday } from "../../club";
import { useMay } from "../../session";
import { Button, Empty, Failed, List, Loading, Page } from "../../ui";
import { longDay, useOneClub, useSpan } from "./data";
import { HoldForm, NewHold } from "./hold-form";
import { dayOf, shift, span } from "./plan";
import "../schedule.css";

/** When rooms are closed or kept. */
export function Closures() {
  const { club, id } = useOneClub();
  const today = useToday(id);
  const [adding, setAdding] = useState(false);
  const writes = useMay("schedule.write");
  return (
    <Page title="Closures" about={club && `When rooms at ${club.name} are closed or kept for something else, in the next six weeks.`} actions={writes && <Button kind="main" onClick={() => setAdding(true)}>Close a room</Button>}>
      <Closed club={id} from={today} onAdd={writes ? () => setAdding(true) : undefined} />
      {adding && <NewHold club={id} local={`${today}T09:00`} onClose={() => setAdding(false)} />}
    </Page>
  );
}

function Closed({ club, from, onAdd }: { club: string; from: string; onAdd?: () => void }) {
  const q = useSpan(club, from, shift(from, 41));
  const [open, setOpen] = useState<Schemas["Hold"]>();
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={5} />;
  if (!q.data.holds.length) return <Empty title="No room is closed" action={onAdd && <Button onClick={onAdd}>Close a room</Button>}>Every room is open for the next six weeks.</Empty>;
  return (
    <>
      <List label="Closed rooms" first="What for" rows={q.data.holds} id={(h) => h.id} name={(h) => h.title} sub={(h) => <>{h.kind_name}<span className="on-phone">{h.space}</span></>} open={setOpen} columns={[
        { name: "Room", cell: (h) => h.space }, { name: "When", phone: true, cell: (h) => <>{longDay(dayOf(h.starts_local))}<small>{span(h)}</small></> },
      ]} />
      {open && <HoldForm hold={open} onClose={() => setOpen(undefined)} />}
    </>
  );
}
