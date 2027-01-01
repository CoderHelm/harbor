import { useState } from "react";
import { date, month } from "../../format";
import { Button, TextButton } from "../../ui";
import { Face, todayThere } from "./common";

type Of = { person_id: string; age?: number | null; photo?: number | null; photo_from?: string | null; photo_declined?: boolean; child?: boolean; born?: string | null };

/** A face changes: after a year for a child, after five for an adult. */
export const isOldPhoto = ({ age, photo, photo_from: from }: Of, zone: string) => {
  if (!photo || !from) return false;
  const [year, ...rest] = todayThere(zone).split("-");
  return from < [Number(year) - (age != null && age < 18 ? 1 : 5), ...rest].join("-");
};

/** The face to compare, always at the same place beside the answer. Without a photo the place asks for one until it is put off, and asks again at the next visit. */
export function Portrait({ of, name, onTake }: { of: Of; name: string; /** Not given when the answer itself asks for the photo. */ onTake?: () => void }) {
  const [later, setLater] = useState(false);
  if (of.photo) return <Face id={of.person_id} name={name} photo={of.photo} large />;
  if (of.photo_declined) return <div className="face large no-photo by-choice"><span>{of.child ? "No photo, parent’s choice" : "Chose not to have a photo"}</span><strong>{!of.child ? "Check their ID" : of.born ? "Ask for their birth date" : "Ask a parent"}</strong>{of.child && of.born && <span>{date(of.born)}</span>}</div>;
  return (
    <div className="face large no-photo" role="group" aria-label="No photo yet">
      <span>No photo yet</span>
      {onTake && !later && <><Button small onClick={onTake}>Take a photo</Button><TextButton onClick={() => setLater(true)}>Later</TextButton></>}
    </div>
  );
}

export const OldPhoto = ({ of, zone, onTake }: { of: Of; zone: string; onTake: () => void }) => (isOldPhoto(of, zone) ? <p className="old-photo">Photo added {month(of.photo_from!, true)} <TextButton onClick={onTake}>Take a new one</TextButton></p> : null);
