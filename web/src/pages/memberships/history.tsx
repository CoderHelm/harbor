import { Link } from "react-router";
import { date, dayIn, local, moment } from "../../format";
import { useMay } from "../../session";
import { Failed, Loading, Section, TextButton } from "../../ui";
import { History, useClock } from "../history";
import { type Entry, useTakeBack, useTimeline } from "./data";

/** Everything that was done for one person, by whom and why, and what is still to come. */
export function PersonHistory({ person }: { person: string }) {
  const q = useTimeline(person), takeBack = useTakeBack(), clock = useClock();
  const writes = useMay("memberships.write"), asks = useMay("audit.read");
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  const { ahead, past } = q.data;
  const undo = (e?: Entry) => writes && e?.can_undo && <TextButton aria-label={`Undo ${e.title} on ${date(e.on)}`} onClick={() => takeBack(e)}>Undo</TextButton>;
  const before = past.filter((e) => e.kind === "start");
  return (
    <>
      {ahead.length > 0 && (
        <Section title="Planned">
          <div className="lines"><table className="log">
            <thead><tr><th scope="col">On</th><th scope="col">What</th><th scope="col">By</th></tr></thead>
            <tbody>
              {ahead.map((e) => (
                <tr key={e.id + e.kind + e.title}>
                  <td>{date(e.on)}</td>
                  <td>
                    {e.title}
                    {e.text && <small>{local(e.text)}</small>}
                    {e.reason && <small>Reason: {e.reason}{e.waived && ". Against the terms"}</small>}
                    {e.why_not && <small>{e.state === "passed_over" ? "Did not happen" : "Will not happen"}. {local(e.why_not)}</small>}
                    <small className="by">By {e.by}</small>
                    {undo(e)}
                  </td>
                  {/* One that comes by itself has no moment. */}
                  <td>{e.by}{e.version != null && dayIn(e.at, clock) !== e.on && <small>{moment(e.at, clock)}</small>}</td>
                </tr>
              ))}
            </tbody>
          </table></div>
        </Section>
      )}
      <Section title="Done" aside={asks && <Link to={`/activity?person_id=${person}`}>Search in it</Link>}>
        <History find={{ person_id: person }} here={person} action={(line) => undo(past.find((e) => e.id === (line.after as { change_id?: string } | null)?.change_id))} />
      </Section>
      {before.length > 0 && (
        <Section title="From your former system">
          <div className="lines"><table className="log"><thead><tr><th scope="col">On</th><th scope="col">What</th><th scope="col">By</th></tr></thead>
            <tbody>{before.map((e) => <tr key={e.id}><td>{date(e.on)}</td><td>{e.title}: {local(e.text)}</td><td>Your former system</td></tr>)}</tbody>
          </table></div>
        </Section>
      )}
    </>
  );
}
