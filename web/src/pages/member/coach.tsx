import { useCoachPhoto } from "./data";

/** What a coach agreed to show besides the name, which stands among the facts of the class. */
export const CoachWords = ({ text, src }: { text?: string | null; src?: string }) => <div className="m-coach">{src && <img src={src} alt="" />}{text && <p>{text}</p>}</div>;

/** Nothing where the coach or the club shows no more than the name. */
export function CoachOf({ of }: { of: { coach?: string | null; coach_text?: string | null; coach_photo?: string | null } }) {
  const photo = useCoachPhoto(of.coach_photo);
  return of.coach && (of.coach_text || of.coach_photo) ? <><h2>About {of.coach}</h2><CoachWords text={of.coach_text} src={photo.data} /></> : null;
}
