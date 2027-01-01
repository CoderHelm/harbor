import { useCoachPhoto } from "./data";
import { Face } from "./parts";

/** The coach of a class, with the photo and the words the coach agreed to. */
export const CoachWords = ({ name, text, src }: { name: string; text?: string | null; src?: string }) => (
  <section className="m-coach">{src ? <img src={src} alt="" /> : <Face who={{ name, color: "m-p0" }} />}<div><b>{name}</b><small>Coach</small>{text && <p>{text}</p>}</div></section>
);

/** Nothing when the coach or the club shows no more than the name, which then stands among the facts. */
export function CoachOf({ of }: { of: { coach?: string | null; coach_text?: string | null; coach_photo?: string | null } }) {
  const photo = useCoachPhoto(of.coach_photo);
  return of.coach && showsCoach(of) ? <CoachWords name={of.coach} text={of.coach_text} src={photo.data} /> : null;
}
export const showsCoach = (of: { coach_text?: string | null; coach_photo?: string | null }) => Boolean(of.coach_text || of.coach_photo);
