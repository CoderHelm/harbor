import { useQuery } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../../api";
import { ago, count, local, many, moment } from "../../format";
import { HOSTED } from "../../hosting";
import { useGoAfter } from "../../kept";
import { Area, Button, Choose, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, Now, Problem, Section, TextButton } from "../../ui";
import { columnOf, plainly } from "../plainly";
import { send } from "../send";
import { Actions } from "./actions";
import { Connect } from "./connect";
import { failure, match, type Move, other, useDo, viewOf } from "./use";
import { Why } from "./why";

type Feed = Schemas["Feed"];
type Import = Schemas["Import"];
type Refused = Schemas["Refused"];
const often: [number, string][] = [[5, "Every 5 minutes"], [15, "Every 15 minutes"], [60, "Every hour"], [360, "Every 6 hours"], [1440, "Every day"], [10_080, "Every week"]];
const everyWord = (minutes: number) => often.find((o) => o[0] === minutes)?.[1] ?? `Every ${many(minutes, "minute")}`;

/** The files of the current system: how they arrive, what each delivery changed, and what was refused. */
export function Files({ move: m }: { move: Move }) {
  const feeds = useQuery({ queryKey: ["feeds"], queryFn: () => ask(api.GET("/v1/feeds")), enabled: Boolean(m.source) });
  if (!m.source) return <Empty title="Say what your current system is called">Every import needs a short name for the system it comes from. Add it to this move under Steps, Change.</Empty>;
  if (feeds.error) return <Failed error={feeds.error} again={() => feeds.refetch()} />;
  if (!feeds.data) return <Loading rows={8} />;
  return <Follow move={m} source={m.source} feed={feeds.data.find((f) => f.source === m.source)} />;
}

const late: Record<string, string> = { none_came: "None came.", not_checked: "One came, and Harbor did not come to the end of checking or loading it.", waits: "One came and needs attention." };

function Follow({ move: m, source, feed }: { move: Move; source: string; feed?: Feed }) {
  const go = useGoAfter();
  const picker = useRef<HTMLInputElement>(null);
  const [editing, setEditing] = useState(false);
  const [sending, setSending] = useState<string>();
  const [error, setError] = useState<unknown>();
  const deliver = async (files: File[]) => {
    if (!files.length) return;
    setError(undefined);
    setSending(many(files.length, "file"));
    try { go(`/move/${await send(files, () => {}, feed && !feed.stopped_at ? { source, whole: true } : undefined)}`, "Your files are in Harbor."); } catch (e) { setError(e); setSending(undefined); }
  };
  return (
    <>
      <Actions>
        <Button onClick={() => setEditing(true)}>{feed ? "Change the updates" : "Set up regular updates"}</Button>
        <Button kind="main" busy={Boolean(sending)} onClick={() => picker.current?.click()}>{sending ? `Sending ${sending}` : "Send files now"}</Button>
        <input ref={picker} type="file" multiple hidden data-testid="delivery" onChange={(e) => { deliver([...(e.target.files ?? [])]); e.target.value = ""; }} />
      </Actions>
      <p className="lead">{!feed ? "Until the switch Harbor can follow your current system by itself, so that the copy is never old." : feed.stopped_at ? <Problem>Regular updates are stopped.</Problem> : <>{feed.data_from ? <>The newest data is from {moment(feed.data_from)}, {ago(feed.data_from)}. </> : "Nothing came yet. "}{feed.late && <Problem>The next delivery is overdue. {late[feed.late_why ?? ""]} {feed.not_taken} </Problem>}{feed.full_late && <Problem>A complete delivery is overdue, so a deleted member may still be shown.</Problem>}</>}</p>
      {error !== undefined && <Failed error={error} />}
      {feed && (
        <Section title="Update schedule">
          <Facts rows={[
            ["Expected", everyWord(feed.every_minutes)],
            ["All of it", `${feed.full_every_days === 1 ? "Every day" : `Every ${many(feed.full_every_days, "day")}`}${feed.last_whole ? `, last ${ago(feed.last_whole)}` : ", none yet"}`],
            ["Held when", `More than ${feed.shrink_percent}% of a file is gone, it is older than what is here, or it has a word nobody has seen`],
            ["People included", feed.chosen ? [feed.chosen.people?.length && many(feed.chosen.people.length, "member"), feed.chosen.plans?.length && many(feed.chosen.plans.length, "plan"), feed.chosen.clubs?.length && many(feed.chosen.clubs.length, "club")].filter(Boolean).join(", ") + ", with everyone who has to come along" : "Everyone"],
            // One team of many reaches neither the server nor its storage.
            ...(HOSTED ? [] : [
              ["By command", <code key="c">harbor import deliver &lt;folder&gt; --source {source}</code>],
              ["Into storage", <code key="s">incoming/{source}/&lt;new folder&gt;/, ready.json last</code>],
            ] as [string, ReactNode][]),
            ["By a program", <a key="p" href="https://github.com/CoderHelm/harbor/blob/main/docs/moving/by-a-program.md" target="_blank" rel="noreferrer">A key and a few requests</a>],
          ]} />
        </Section>
      )}
      {!feed?.stopped_at && <Connect move={m} source={source} minutes={feed?.every_minutes} />}
      <Deliveries source={source} feed={feed} />
      <Refusals move={m} />
      {editing && <FeedForm source={source} feed={feed} onClose={() => setEditing(false)} />}
    </>
  );
}

function Deliveries({ source, feed }: { source: string; feed?: Feed }) {
  const q = useQuery({ queryKey: ["feeds", source, "deliveries"], queryFn: () => ask(api.GET("/v1/feeds/{source}/deliveries", { params: { path: { source } } })), refetchInterval: (x) => (x.state.data?.some((i) => i.loads_itself || ["checking", "loading"].includes(i.state)) ? 2000 : 60_000), enabled: Boolean(feed) });
  if (!feed) return null;
  const held = q.data?.filter((i) => i.state === "ready" && i.held_why.length > 0) ?? [];
  const sum = (i: Import, of: "created" | "updated" | "missing") => i.counts.reduce((n, c) => n + c[of], 0);
  const words: Record<string, string> = { checking: "Checking", mapping: "Has a question", loading: "Loading", done: "Loaded", failed: "Stopped", ready: "Needs attention", receiving: "Not finished" };
  return (
    <>
      {held[0] && (
        <Now problem title={held.length === 1 ? "A delivery needs attention" : `${count(held.length)} deliveries need attention`} action={<LinkButton to={`/move/${held[0].id}`}>Open it</LinkButton>}>
          {held[0].held_why.map((w) => <p key={w}>{local(w)}</p>)}
          <p>Nothing of it was loaded.</p>
        </Now>
      )}
      <Section title="Deliveries">
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : !q.data.length ? <p className="quiet">None yet.</p> : (
          <List
            headed label="Deliveries" first="When" rows={q.data} id={(i) => i.id} to={(i) => `/move/${i.id}`} name={(i) => moment(i.taken_at ?? i.created_at)} sub={(i) => (i.whole ? "All of it" : "Only what changed")}
            columns={[
              { name: "What changed", cell: (i) => (i.state !== "done" ? null : [sum(i, "created") && `${count(sum(i, "created"))} new`, sum(i, "updated") && `${count(sum(i, "updated"))} changed`, i.whole && sum(i, "missing") && `${count(sum(i, "missing"))} missing there`].filter(Boolean).join(", ") || "Nothing") },
              { name: "Refused", right: true, cell: (i) => count(i.counts.reduce((n, c) => n + c.refused, 0)) },
              { name: "Status", phone: true, right: true, cell: (i) => (i.state === "failed" ? <Problem>{words[i.state]}</Problem> : i.loads_itself ? words.checking : words[i.state] ?? i.state) },
            ]}
          />
        )}
      </Section>
    </>
  );
}

function Refusals({ move: m }: { move: Move }) {
  const q = useQuery({ queryKey: ["move", m.id, "refused"], queryFn: () => ask(api.GET("/v1/moves/{id}/refused", { params: { path: { id: m.id } } })) });
  const [about, setAbout] = useState<Refused>();
  const say = useDo((reason: string, key) => sure(() => api.POST("/v1/moves/{id}/reasons", { params: { path: { id: m.id } }, headers: key, body: { about: "refused", key: about!.key, rows: about!.rows, reason } })), () => setAbout(undefined));
  const nobody = m.steps.find((s) => s.key === "check")?.in_the_way.find((w) => w.step === "switch");
  return (
    <Section title="Refused rows">
      {nobody && <p><Problem>{nobody.message}</Problem> <Link className="link" to={viewOf(m.id, "switch")}>Go to Switch</Link></p>}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : !q.data.length ? <p className="quiet">{nobody ? "No other rows in the last complete import." : "None for this club in the last complete import."}</p> : (
        <List
          headed label="Refused rows" first="What is wrong" rows={q.data} id={(r) => `${r.file} ${r.key}`} name={(r) => plainly(r.message)} sub={(r) => [`${r.file}, line ${r.lines.join(", ")}${r.rows > r.lines.length ? " and more" : ""}`, columnOf(r.message), r.everywhere > 0 && `${many(r.everywhere, "row")} without a club, so every club waits`].filter(Boolean).join(", ")}
          columns={[
            { name: "Rows", right: true, cell: (r) => count(r.rows) },
            { name: "Reason", phone: true, wraps: true, cell: (r) => (
              <>
                {r.reason ? <>{r.reason}<small>{r.reason_by}</small></> : "None yet"}
                <span className="line"><TextButton onClick={() => setAbout(r)}>{r.reason ? "Change" : "Add reason"}<span className="hidden"> {plainly(r.message)}</span></TextButton></span>
              </>
            ) },
          ]}
        />
      )}
      {about && (
        <Why title={`Leave ${many(about.rows, "row")} out`} does="Leave out" busy={say.isPending} error={say.error} onClose={() => setAbout(undefined)} onSay={(r) => say.mutate(r)}>
          <p>{plainly(about.message)}{about.values.length > 0 && ` Such as ${about.values.slice(0, 3).join(", ")}.`}</p>
          <p>If it can be corrected, correct it in your current system and export again. A reason is for what should stay out. It counts for this club{about.everywhere > 0 && ", and for every club where a row names none"}.</p>
        </Why>
      )}
    </Section>
  );
}

const lines = (text: FormDataEntryValue | null) => String(text ?? "").split(/[\n,;]/).map((l) => l.trim()).filter(Boolean);

function FeedForm({ source, feed, onClose }: { source: string; feed?: Feed; onClose: () => void }) {
  const [some, setSome] = useState(Boolean(feed?.chosen));
  const save = useDo((body: Schemas["FeedChoice"], key) => ask(api.PUT("/v1/feeds/{source}", { params: { path: { source } }, headers: { ...key, ...(feed && match(feed.version)) }, body })), onClose);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    const chosen = { people: lines(f.get("people")), plans: lines(f.get("plans")), clubs: lines(f.get("clubs")), leave_out: lines(f.get("leave_out")) };
    save.mutate({
      every_minutes: Number(f.get("every")), full_every_days: Number(f.get("full")), shrink_percent: Number(f.get("shrink")), stopped: f.get("stopped") === "yes",
      chosen: some && chosen.people.length + chosen.plans.length + chosen.clubs.length > 0 ? chosen : null,
    });
  };
  const at = (field: string) => failure(save.error, field);
  return (
    <Dialog title={feed ? "Regular updates" : "Set up regular updates"} onClose={onClose}>
      <form onSubmit={submit}>
        <Choose label="How often a delivery comes" name="every" defaultValue={feed?.every_minutes ?? 1440} error={at("every_minutes")} hint="Harbor warns you when none came for twice this time.">
          {[...new Set([...often.map((o) => o[0]), feed?.every_minutes ?? 1440])].map((o) => <option key={o} value={o}>{everyWord(o)}</option>)}
        </Choose>
        <div className="two">
          <Field label="Days between complete ones" name="full" type="number" min={1} max={31} required defaultValue={feed?.full_every_days ?? 7} error={at("full_every_days")} />
          <Field label="Hold it when this much is gone, %" name="shrink" type="number" min={1} max={99} required defaultValue={feed?.shrink_percent ?? 10} error={at("shrink_percent")} />
        </div>
        <Choose label="People included" value={some ? "some" : "all"} onChange={(e) => setSome(e.target.value === "some")} hint={some ? "A copy to try with. They stay with your current system, and nobody is charged by Harbor." : undefined} error={at("chosen")}>
          <option value="all">Everyone in the files</option><option value="some">Only some</option>
        </Choose>
        {some && (
          <>
            <Area label="Members" name="people" optional defaultValue={feed?.chosen?.people?.join("\n")} hint="Their numbers in your current system, one on each line." />
            <Area label="Plans" name="plans" optional rows={2} defaultValue={feed?.chosen?.plans?.join("\n")} hint="Names as in the files, one on each line." />
            <Area label="Clubs" name="clubs" optional rows={2} defaultValue={feed?.chosen?.clubs?.join("\n")} />
            <Area label="Family to leave out" name="leave_out" optional rows={2} defaultValue={feed?.chosen?.leave_out?.join("\n")} hint="Never somebody who pays for one who comes." />
          </>
        )}
        {feed && <Choose label="Updates" name="stopped" defaultValue={feed.stopped_at ? "yes" : "no"}><option value="no">On</option><option value="yes">Stopped</option></Choose>}
        {other(save.error, "every_minutes", "full_every_days", "shrink_percent", "chosen") !== undefined && <Failed error={save.error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></div>
      </form>
    </Dialog>
  );
}
