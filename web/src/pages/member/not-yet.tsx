import { useEffect } from "react";
import { phone } from "../../format";
import { useLook, useMe, useVisit } from "./data";
import { isolated } from "./isolated";
import { Fact, Mark } from "./parts";

/** Instead of every page, while the club still runs everything in its current system. Nothing that is pressed here would work. */
export function NotYet() {
  const club = useVisit().data?.club, look = useLook(), { refetch } = useMe();
  // The club can switch while this is open.
  useEffect(() => { const every = setInterval(() => void refetch(), 60_000); return () => clearInterval(every); }, [refetch]);
  if (!club) return null;
  return (
    <div className="m-alone">
      <p className="m-top"><span className="m-club"><Mark logo={look?.logo} /><b>{isolated(club.name)}</b></span></p>
      <h1 tabIndex={-1}>Your member pages are coming soon</h1>
      <p>Until then nothing changes for you. Keep using the app or website you use today.</p>
      {club.phone && <dl className="m-dl"><Fact name="Phone"><a href={`tel:${club.phone.replace(/[^+\d]/g, "")}`}>{phone(club.phone)}</a></Fact></dl>}
    </div>
  );
}
