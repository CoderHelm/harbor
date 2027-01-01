import { useState } from "react";
import { Failure, type Schemas } from "../../api";
import { count } from "../../format";
import { useMay } from "../../session";
import { Dialog, Icon, LinkButton, TextButton } from "../../ui";
import { when } from "./common";
import { useFloor } from "./line";

type Club = Schemas["Club"];
/** One answer that is lost is no news. After so long, two have been missed. */
const SILENT = 15_000;

/** Since when Harbor does not answer this desk. A refusal is an answer. */
function useSilent(club: string) {
  const { error, dataUpdatedAt: last } = useFloor(club);
  const lost = error instanceof Failure && (error.status === 0 || error.status >= 500);
  return lost && last > 0 && Date.now() - last >= SILENT ? new Date(last).toISOString() : undefined;
}

const words = (w: Schemas["NotWorking"], zone: string) => (w.why === "broken" || !w.last_seen_at ? `${w.name} is not working.` : `${w.name} has not responded since ${when(w.last_seen_at, zone)}.`);

/** In the bar, when every machine of the club works. A club without any sees nothing. */
export function AllWorks({ club }: { club: Club }) {
  const floor = useFloor(club.id), silent = useSilent(club.id);
  if (silent || !floor.data?.machines || floor.data.not_working.length) return null;
  return <span className="desk-works" title="Doors and machines are working"><Icon name="check" size={16} /><span className="hidden">Doors and machines are working</span></span>;
}

/** One line under the bar, only while something does not work. */
export function NotWorking({ club }: { club: Club }) {
  const floor = useFloor(club.id), silent = useSilent(club.id), sets = useMay("access.manage");
  const [open, setOpen] = useState(false);
  const wrong = floor.data?.not_working ?? [], [first] = wrong;
  return (
    <div className="desk-wrong" role="status">
      {silent ? <p><Icon name="stop" size={16} />No connection to Harbor since {when(silent, club.time_zone)}.</p> : first && (
        <p><Icon name="stop" size={16} />{words(first, club.time_zone)}{wrong.length > 1 && <TextButton onClick={() => setOpen(true)}>{count(wrong.length - 1)} more</TextButton>}</p>
      )}
      {open && wrong.length > 0 && (
        <Dialog title="Not working" onClose={() => setOpen(false)}>
          <ul className="lines">{wrong.map((w) => <li key={w.machine_id + w.name}>{words(w, club.time_zone)}</li>)}</ul>
          {sets && <footer><LinkButton to="/access">Open doors and machines</LinkButton></footer>}
        </Dialog>
      )}
    </div>
  );
}
