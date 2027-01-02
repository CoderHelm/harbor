import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import api, { ask, type Schemas } from "../api";
import { ago, count, date, hour, many } from "../format";
import { teachesThen } from "./schedule/settle";
import { Button, Facts, Failed, List, Loading, Now, Page, Section } from "../ui";

const FEW = 5;
const some = (clubs: string[]) => clubs.length > FEW + 1 ? `${clubs.slice(0, FEW).join(", ")} and ${clubs.length - FEW} other clubs` : clubs.join(", ");

/** Rounded up, so that the restart never takes longer than the page says. */
const lasts = (seconds: number) => seconds < 90 ? `about ${seconds} seconds` : `about ${Math.ceil(seconds / 60)} minutes`;
const kinds: Record<string, string> = { session: "Class", hold: "Closure", rental: "Request to rent", away: "Coach away", sign_up: "Sign up opens" };
const at = (local: string) => `${date(local.slice(0, 10))}, ${hour(local.slice(11))}`;

type Kept = Schemas["ClockMended"];
/** What is in its place, or whom it needs. */
function why(c: Kept) {
  if (c.needs_coach && c.coach && c.other) return `${teachesThen({ coach: c.coach, other: c.other }, c.club)}.`;
  if (!c.stays) return "";
  if (!c.other) return "Something else is in its place.";
  return `${c.other.name ?? "Something else"} is there at ${hour(c.other.starts_local.slice(11))}.`;
}

/** What was planned ahead when the rules of a time zone changed. There is nothing to say most of the time. */
function PutRight() {
  const q = useQuery({ queryKey: ["updates", "clocks"], queryFn: () => ask(api.GET("/v1/updates/clocks")), refetchInterval: (query) => (query.state.data?.waiting.length ? 10_000 : false) });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data || !(q.data.items.length || q.data.waiting.length)) return null;
  const { items, moved, stay, waiting } = q.data, left = waiting.reduce((n, w) => n + w.left, 0);
  return (
    <>
      {left > 0 && <Now title={`${many(left, "class or other plan is", "classes and other plans are")} still being put right`}><p role="status">The rules of a time zone changed. Until it is done, these clubs show some hours other than planned: {some(waiting.map((w) => `${w.club} (${count(w.left)})`))}. Harbor goes on by itself, the nearest days first.</p></Now>}
      {items.length > 0 && <Section title="After a time zone changed">
        <p className="quiet">{moved > 0 && `${many(moved, "class or other plan", "classes and other plans")} kept the hour ${moved === 1 ? "it was" : "they were"} planned for. `}{stay > 0 && `${many(stay, "plan")} could not be moved, because something else is there. Change ${stay === 1 ? "it" : "them"} by hand.`}</p>
        <List headed short={(c) => why(c) || undefined} label="Plans after a time zone changed" first="Plan" rows={items} id={(c) => c.id} name={(c) => c.name} sub={(c) => [kinds[c.kind] ?? c.kind, c.club].join(", ")} to={(c) => (c.kind === "session" ? `/schedule?day=${c.at_local.slice(0, 10)}&class=${c.record_id}` : "/schedule")} columns={[
          { name: "Planned for", cell: (c) => at(c.at_local) },
          { name: "Status", phone: true, cell: (c) => (c.stays ? <span className="stands">Now at {at(c.without_local)}</span> : c.needs_coach ? <span className="stands">Needs a coach</span> : "Kept its hour") },
          ...(items.some((c) => why(c)) ? [{ name: "Why", cell: why }] : []),
        ]} />
        {items.length < moved + stay && <p className="quiet">These are the newest {items.length}.</p>}
      </Section>}
    </>
  );
}

export function Updates() {
  const client = useQueryClient();
  const q = useQuery({
    queryKey: ["updates"], queryFn: () => ask(api.GET("/v1/updates")),
    refetchInterval: (query) => (query.state.data?.state === "updating" ? 10_000 : false),
  });
  const start = useMutation({ mutationFn: (version: string) => ask(api.POST("/v1/updates", { body: { version } })), onSuccess: () => client.setQueryData(["updates"], { ...q.data, state: "updating", target: q.data?.latest?.version }) });
  const u = q.data;
  const newer = u?.can_update && u.latest && u.latest.version !== u.running ? u.latest : undefined;
  const restart = u?.latest?.restart_seconds;
  // What only somebody with rights in AWS can do.
  const step = u?.state === "needs_rights" ? "releases-that-need-more-permission" : u?.state === "stuck" ? "the-stack-says-update_rollback_failed" : undefined;
  return (
    <Page title="Updates" about={u && (newer ? `Version ${newer.version} is ready.` : u.can_update ? "Harbor is up to date." : "This copy is updated by hand.")}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !u ? <Loading rows={4} /> : (
        <>
          {start.error && <Failed error={start.error} />}
          {u.state === "updating" ? <Now title={`Updating to ${u.target}`}><p role="status">You can keep working{restart ? `, except for ${lasts(restart)} while the database restarts` : ""}. The update takes about 15 minutes. If anything goes wrong, Harbor goes back to the version you had.</p></Now>
            : step ? <Now problem title={u.state === "stuck" ? "The last update couldn't be undone completely" : `${u.latest?.version ?? "The update"} needs an AWS administrator`}><p role="status">{u.detail} <a href={`https://harborforclubs.com/docs/updating/#${step}`}>See the steps</a></p></Now>
            : u.detail ? <Now problem title={u.look_failed ? "Harbor couldn't check for a new release" : "The last update didn't work"}><p role="status">{u.detail}</p></Now> : null}
          {!!u.time_zones?.unsure.length && <Now problem title="The clock is not certain everywhere"><p role="status">Harbor and its database do not agree on the time at {some(u.time_zones.unsure)}. Nothing is billed there until they do. Install the newest update. If there is none, <a href="https://github.com/CoderHelm/harbor/issues">open an issue</a>.</p></Now>}
          <Section title="Version">
            <Facts rows={[["Running", u.running], ["Newest release", u.can_update && u.latest?.signed && `${u.latest.version}, signed on ${date(u.latest.signed)}`], ["Last checked", u.checked_at && ago(u.checked_at)], ["Time zones", u.time_zones && `Rules of ${u.time_zones.release}`], ["How", u.can_update ? "Harbor looks for a new release every hour." : "It runs outside AWS. Get a newer release and start it again. Your data stays where it is."]]} />
          </Section>
          <PutRight />
          {newer && u.state !== "updating" && (
            <Section title={`New in ${newer.version}`}>
              {newer.notes && <p className="release">{newer.notes}</p>}
              {restart && <p><b>This update restarts the database. Harbor won't respond for {lasts(restart)}.</b> Choose a time when the front desk is quiet.</p>}
              <p className="quiet">{restart ? "The rest of the time Harbor keeps running." : "Harbor keeps running while it updates."} If requests start to fail within 10 minutes, Harbor goes back to the version you have now.</p>
              {!step && <p><Button kind="main" busy={start.isPending} onClick={() => start.mutate(newer.version)}>Update to {newer.version}</Button></p>}
            </Section>
          )}
        </>
      )}
    </Page>
  );
}
