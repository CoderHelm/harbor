import { useEffect } from "react";
import { phone } from "../../format";
import { useLook, useMe, useVisit } from "./data";
import { Fact, Part, Photo } from "./parts";

/** Instead of every page, while the club still runs everything in its current system. Nothing that is pressed here would work. */
export function NotYet() {
  const club = useVisit().data?.club, picture = useLook()?.picture, { refetch } = useMe();
  // The club can switch while this is open.
  useEffect(() => { const every = setInterval(() => void refetch(), 60_000); return () => clearInterval(every); }, [refetch]);
  if (!club) return null;
  return (
    <>
      <section className="m-hero" aria-label="Coming soon"><Photo id={picture} /><div><h1 tabIndex={-1}>Coming soon</h1><p>The new member pages of {club.name}</p></div></section>
      <div className="m-two">
        <Part title="Until then"><p>Nothing changes for you. Keep using the app or website you use today.</p></Part>
        <Part title="Your club"><dl className="m-says"><Fact name="Name">{club.name}</Fact>{club.phone && <Fact name="Phone"><a className="link" href={`tel:${club.phone.replace(/[^+\d]/g, "")}`}>{phone(club.phone)}</a></Fact>}</dl></Part>
      </div>
    </>
  );
}
