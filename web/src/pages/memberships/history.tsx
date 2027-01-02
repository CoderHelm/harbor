import { useState } from "react";
import { Link } from "react-router";
import { useClock } from "../../club";
import { date, local } from "../../format";
import { may, useMay, useSession } from "../../session";
import { Empty, Failed, Loading, Section, TextButton } from "../../ui";
import { type Entry, nameOf, rightToUndo, useTimeline } from "./data";
import { useTakeBack } from "./take-back";

/** Everything that was done for one person, by whom and why, and what is still to come. */
export function History({ person }: { person: string }) {
  const q = useTimeline(person);
  const [most, setMost] = useState(50), sees = useMay("audit.read");
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  const { ahead, past } = q.data;
  if (!ahead.length && !past.length) return <Empty title="Nothing has changed since this person was moved in" />;
  return (
    <>
      {ahead.length > 0 && <Section title="Planned"><Rows entries={ahead} when="On" /></Section>}
      <Section title="Done" aside={sees && <Link className="link" to={`/activity?person_id=${person}`}>See all activity</Link>}>
        {past.length ? <Rows entries={past.slice(0, most)} when="When" /> : <p className="quiet">Nothing yet.</p>}
        {past.length > most && <p className="more"><button type="button" className="button plain" onClick={() => setMost(most + 100)}>Show more</button></p>}
      </Section>
    </>
  );
}

/** The reason from the list, then what was written beside it. */
export const because = (e: Pick<Entry, "reason" | "reason_name">) => (e.reason_name && e.reason !== e.reason_name ? `${e.reason_name}. ${e.reason}` : e.reason);

function Rows({ entries, when }: { entries: Entry[]; when: string }) {
  const [takeBack, sure] = useTakeBack(), session = useSession().data, at = useClock();
  return (
    <>
    <table className="log headed">
      <thead><tr><th scope="col">{when}</th><th scope="col">What</th><th scope="col">By</th><th scope="col"><span className="hidden">Undo</span></th></tr></thead>
      <tbody>
        {entries.map((e) => (
          <tr key={e.id + e.kind + e.title}>
            <td>{date(e.on)}</td>
            <td>
              {e.state === "undone" ? <s>{nameOf(e)}</s> : nameOf(e)}
              {e.text && <small>{local(e.text)}</small>}
              {e.reason && <small>Reason: {because(e)}{e.waived && ". Against the terms"}</small>}
              {e.state === "undone" && <small>Undone{e.undone_by ? ` by ${e.undone_by}` : ""}</small>}
              {e.why_not && <small>{e.state === "passed_over" ? "Did not happen" : "Will not happen"}. {local(e.why_not)}</small>}
            </td>
            {/* On the same day the day is said already, and one that comes by itself has no moment. */}
            <td>{e.by}{e.by !== "Moved in" && (when === "When" || e.version != null) && at.day(e.at) !== e.on && <small>{at.moment(e.at)}</small>}</td>
            <td className="right">{may(session, [rightToUndo(e.kind)]) && e.can_undo && <TextButton aria-label={`Undo ${nameOf(e)} on ${date(e.on)}`} onClick={() => takeBack(e)}>Undo</TextButton>}</td>
          </tr>
        ))}
      </tbody>
    </table>
    {sure}
    </>
  );
}
