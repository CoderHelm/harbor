import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useRef, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import api, { ask, Failure, once, type Schemas } from "../../api";
import { useClub, useToday } from "../../club";
import { ago, date, local, many, month, moment, weekdayDate } from "../../format";
import { useMay } from "../../session";
import { Button, DateField, Dialog, Effect, Empty, Failed, Field, IconButton, LinkButton, List, Loading, type Option, Options, Page, Section, TextButton, toast, Views } from "../../ui";
import { addDays, addMonths, weekdayOf } from "../../ui/dates";
import { clubNames, draftWord, inside, listed, useAddress, useKinds, useTop } from "./data";
import { Found, keeps, Sure } from "./dialogs";
import { Changes } from "./record";
import "../content.css";

type Release = Schemas["ContentRelease"];
const useKindName = () => { const kinds = useKinds().data; return (code: string) => kinds?.find((k) => k.code === code)?.name ?? ""; };

function Frame({ actions, children }: { actions?: ReactNode; children: ReactNode }) {
  const waiting = useQuery({ queryKey: ["content", "reviews"], queryFn: () => ask(api.GET("/v1/content/reviews")) });
  return (
    <Page title="Approvals" about="What waits for a second person, and what goes out when." actions={actions}>
      <Views label="Approvals" items={[{ to: "/changes", name: "Waiting for review", waits: { count: waiting.data?.length ?? 0, words: "to approve" }, end: true }, { to: "/changes/releases", name: "Releases", end: true }, { to: "/changes/calendar", name: "Calendar", end: true }]} />
      {children}
    </Page>
  );
}

export function Reviews() {
  const address = useAddress(), kindName = useKindName();
  const q = useQuery({ queryKey: ["content", "reviews"], queryFn: () => ask(api.GET("/v1/content/reviews")) });
  return (
    <Frame>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : !q.data.length ? <Empty title="Nothing waits for a review">Changes to prices, rules and legal texts come here before they go out.</Empty> : (
        <List label="Waiting for review" first="Change" rows={q.data} id={(w) => w.id} to={(w) => address(w.kind, w.id, w.draft.changes.length ? "changes" : "")} name={(w) => w.title} sub={(w) => kindName(w.kind)} columns={[
          { name: "What they say", cell: (w) => w.draft.asked?.note ?? <span className="quiet">Nothing</span> },
          { name: "Changed", cell: (w) => w.draft.retires ? "Not offered any more" : w.draft.changes.length ? w.draft.changes.slice(0, 2).map((c, n) => (n ? inside(c.label) : c.label)).join(", ") + (w.draft.changes.length > 2 ? ` and ${w.draft.changes.length - 2} more` : "") : "New" },
          { name: "Asked by", phone: true, cell: (w) => <><span className="whole-name">{w.draft.asked?.by.name}</span><small>{w.draft.asked && ago(w.draft.asked.at)}</small></> },
          { name: "For you", cell: (w) => w.not_approve ? <span className="quiet">{w.not_approve}</span> : <LinkButton small to={address(w.kind, w.id, w.draft.changes.length ? "changes" : "")} aria-label={`Review ${w.title}`}>Review</LinkButton> },
        ]} />
      )}
    </Frame>
  );
}

/** The name and the day of a release, new or not. */
function Named({ release, onClose, onDone }: { release?: Release; onClose: () => void; onDone: (release: Release) => void }) {
  const [name, setName] = useState(release?.name ?? "");
  const [on, setOn] = useState<string | null>(release?.starts_on ?? null);
  const save = useMutation({
    mutationFn: () => release
      ? ask(api.PATCH("/v1/content/releases/{id}", { params: { path: { id: release.id }, header: { "If-Match": `"${release.version}"` } }, body: { name, starts_on: on ?? "" } }))
      : ask(api.POST("/v1/content/releases", { headers: once(), body: { name, starts_on: on ?? undefined } })),
    onSuccess: (r) => { onDone(r); onClose(); },
  });
  const now = useToday();
  return (
    <Dialog title={release ? "Name and day" : "New release"} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
        <Field label="Name" required maxLength={120} placeholder="Such as Spring prices" value={name} onChange={(e) => setName(e.target.value)} />
        <DateField label="Day it goes out" optional value={on} min={now} onChange={setOn} hint="It starts at midnight at each club. Empty is the moment it is published." />
        {save.error && <p className="wrong" role="alert">{save.error.message}</p>}
        <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" type="submit" busy={save.isPending}>{release ? "Save" : "Start a release"}</Button></footer>
      </form>
    </Dialog>
  );
}

export function Releases() {
  const [adding, setAdding] = useState(false);
  const go = useNavigate(), client = useQueryClient();
  const q = useQuery({ queryKey: ["content", "releases"], queryFn: () => ask(api.GET("/v1/content/releases")) });
  const add = useMay("content.write") && <Button kind="main" onClick={() => setAdding(true)}>New release</Button>;
  return (
    <Frame actions={q.data && q.data.length > 0 && add}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={4} /> : !q.data.length ? <Empty title="No releases yet" action={add}>Put changes that belong together in a release, and they go out at the same moment.</Empty> : (
        <List label="Releases" rows={q.data} id={(r) => r.id} to={(r) => `/changes/releases/${r.id}`} name={(r) => r.name} sub={(r) => many(r.items, "change")} columns={[
          { name: "Goes out", phone: true, cell: (r) => r.starts_on ? date(r.starts_on) : r.published_at ? moment(r.published_at) : "When it is published" },
          { name: "Status", cell: (r) => r.published_at ? "Published" : "Being prepared" },
        ]} />
      )}
      {adding && <Named onClose={() => setAdding(false)} onDone={(r) => { void client.invalidateQueries({ queryKey: ["content", "releases"] }); void go(`/changes/releases/${r.id}`); }} />}
    </Frame>
  );
}

export function OneRelease() {
  const { id = "" } = useParams();
  const client = useQueryClient(), address = useAddress(), kindName = useKindName();
  const key = ["content", "release", id];
  const q = useQuery({ queryKey: key, queryFn: () => ask(api.GET("/v1/content/releases/{id}", { params: { path: { id } } })) });
  const [open, setOpen] = useState<"name" | "publish">();
  useTop(Boolean(q.data));
  const [adding, setAdding] = useState(false);
  const button = useRef<HTMLSpanElement>(null);
  const writes = useMay("content.write"), publishes = useMay("content.publish");
  const drafts = useQuery({ queryKey: ["content", "list", "drafts"], queryFn: () => ask(api.GET("/v1/content", { params: { query: { state: "draft", limit: 500 } } })) });
  const keep = (r: Release) => { client.setQueryData(key, r); void client.invalidateQueries({ queryKey: ["content"] }); };
  const change = useMutation({
    mutationFn: (body: { add?: string[]; remove?: string[] }) => ask(api.PATCH("/v1/content/releases/{id}", { params: { path: { id }, header: { "If-Match": `"${q.data!.version}"` } }, body })),
    onSuccess: keep, onError: () => void q.refetch(),
  });
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="There is no such release" action={<LinkButton to="/changes/releases">Go to releases</LinkButton>} /></Page>;
  if (q.error) return <Page title="Release"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title={"\u00a0"}><Loading rows={5} /></Page>;
  const r = q.data, out = Boolean(r.published_at);
  const options: Option[] = (drafts.data?.items ?? []).filter((i) => !r.items.some((x) => x.id === i.id)).map((i) => ({ value: i.id, name: i.title || "Unnamed", note: kindName(i.kind) }));
  const stops = r.found.filter((f) => f.stops), notes = r.found.filter((f) => !f.stops);
  // A reason stands at its change. Some are about a record that is not in the release.
  const elsewhere = stops.filter((f) => !r.items.some((i) => i.id === f.id));
  const add = <span ref={button}><TextButton aria-haspopup="listbox" aria-expanded={adding} onClick={() => setAdding(!adding)}>Add a change</TextButton></span>;
  return (
    <Page title={r.name} about={out ? `Release, published ${moment(r.published_at!)} by ${r.published_by?.name ?? "Harbor"}.${r.starts_on ? ` In effect from ${date(r.starts_on)}.` : ""}` : `Release, goes out ${r.starts_on ? `on ${date(r.starts_on)}` : "the moment it is published"}.`} actions={!out && <>{writes && <Button onClick={() => setOpen("name")}>Name and day</Button>}{publishes && r.items.length > 0 && <Button kind="main" disabled={!r.ready} onClick={() => setOpen("publish")}>Publish</Button>}</>}>
      {change.error && <p className="wrong" role="alert">{change.error.message}</p>}
      {elsewhere.length > 0 && !out && r.items.length > 0 && <Section title="Put right first"><Found found={elsewhere} /></Section>}
      <Section title={many(r.items.length, "change")} aside={!out && writes && options.length > 0 && add}>
        {r.items.length ? (
          <ul className="inside">
            {r.items.map((i) => {
              const why = out ? [] : stops.filter((f) => f.id === i.id), field = why.find((f) => f.field)?.field;
              return <li key={i.id}>
                <div>
                  <h3><Link to={`${address(i.kind, i.id)}${field ? `#${field}` : ""}`}>{i.title || "Unnamed"}</Link></h3>
                  <small>{listed([kindName(i.kind), ...i.summary.map(local)])}</small>
                  {why.map((f) => <p key={`${f.code}${f.field}`} className="problem">{local(f.message)}</p>)}
                  {i.retires ? <p>Not offered any more.</p> : i.changes.length > 0 && <Changes changes={i.changes} as="h4" />}
                </div>
                {!out && <p>{!why.length && <span>{draftWord(i.status ?? "")}</span>}{writes && <TextButton aria-label={`Take out ${i.title}`} disabled={change.isPending} onClick={() => change.mutate({ remove: [i.id] }, { onSuccess: () => toast(`${i.title} is out of the release. Its draft stays.`, () => ask(api.GET("/v1/content/releases/{id}", { params: { path: { id } } })).then((now) => ask(api.PATCH("/v1/content/releases/{id}", { params: { path: { id }, header: { "If-Match": `"${now.version}"` } }, body: { add: [i.id] } }))).then(keep)) })}>Take out</TextButton>}</p>}
              </li>;
            })}
          </ul>
        ) : <p className="quiet">{options.length ? "Nothing in it yet. Add a change that has a draft." : "Nothing in it yet. Change something first, then put its draft in here."}</p>}
      </Section>
      {adding && <Options at={button} end label="Add a change" options={options} onChoose={(x) => change.mutate({ add: [x] })} onClose={() => { setAdding(false); button.current?.querySelector("button")?.focus(); }} />}
      {open === "name" && <Named release={r} onClose={() => setOpen(undefined)} onDone={keep} />}
      {open === "publish" && (
        <Sure title={`Publish ${r.name}`} button={r.starts_on ? `Set for ${date(r.starts_on)}` : "Publish now"} onClose={() => setOpen(undefined)} run={async () => { keep(await ask(api.POST("/v1/content/releases/{id}/publish", { params: { path: { id }, header: { "If-Match": `"${r.version}"` } }, headers: once() }))); toast(r.starts_on ? `Set for ${date(r.starts_on)}.` : "Published."); }}>
          {many(r.items.length, "change")} {r.items.length === 1 ? "goes" : "go"} out {r.starts_on ? `on ${date(r.starts_on)}` : "now"}, all of them or none.{r.memberships > 0 && ` ${keeps(r.memberships)}`}
        </Sure>
      )}
      {notes.length > 0 && !out && <Effect title="Worth knowing"><Found found={notes} /></Effect>}
    </Page>
  );
}

const whats: { [what: string]: string } = { starts: "starts", goes: "is taken away", ends: "last day", planned: "Release, not published yet" };

export function Calendar() {
  const [params, setParams] = useSearchParams();
  const address = useAddress(), kindName = useKindName();
  const { clubs, id: club } = useClub();
  const now = useToday(club), asked = params.get("month") ?? "";
  const first = /^\d{4}-(0[1-9]|1[0-2])$/.test(asked) ? `${asked}-01` : `${now.slice(0, 8)}01`;
  const begin = addDays(first, -weekdayOf(first)), end = addDays(addMonths(first, 1), -1);
  const q = useQuery({ queryKey: ["content", "calendar", first], placeholderData: keepPreviousData, queryFn: () => ask(api.GET("/v1/content/calendar", { params: { query: { from: first, to: end } } })) });
  // What is published twice for one day is one thing to somebody who reads the month.
  const all = [...new Map((q.data ?? []).filter((c) => !club || !c.clubs.length || c.clubs.includes(club)).map((c) => [`${c.on}${c.id}${c.what}`, c])).values()];
  const to = (by: number) => setParams({ month: addMonths(first, by).slice(0, 7) }, { replace: true });
  const days = Array.from({ length: 42 }, (_, n) => addDays(begin, n));
  const weeks = [0, 7, 14, 21, 28, 35].map((n) => days.slice(n, n + 7)).filter((w) => w.some((d) => d >= first && d <= end));
  const one = (c: Schemas["ContentComing"]) => <Link to={c.what === "planned" ? `/changes/releases/${c.id}` : address(c.kind ?? "", c.id)}><b>{c.title}</b><small>{[c.kind && kindName(c.kind), whats[c.what], c.clubs.length && clubNames(c.clubs, clubs)].filter(Boolean).join(", ")}</small></Link>;
  const names = Array.from({ length: 7 }, (_, n) => new Intl.DateTimeFormat(undefined, { weekday: "short", timeZone: "UTC" }).format(Date.UTC(1970, 0, 4 + n)));
  const dated = [...new Set(all.map((c) => c.on))].sort();
  return (
    <Frame>
      <div className="month-head"><IconButton icon="back" label="The month before" onClick={() => to(-1)} /><IconButton icon="next" label="The month after" onClick={() => to(1)} /><h2 aria-live="polite">{month(first, true)}</h2>{first.slice(0, 7) !== now.slice(0, 7) && <TextButton onClick={() => setParams({}, { replace: true })}>This month</TextButton>}</div>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={5} /> : (
        <>
          <table className="month" aria-label={month(first, true)}>
            <thead><tr>{names.map((n) => <th key={n} scope="col">{n}</th>)}</tr></thead>
            <tbody>{weeks.map((w) => <tr key={w[0]}>{w.map((d) => <td key={d} className={d < first || d > end ? "outside" : undefined} aria-current={d === now ? "date" : undefined}><span className="day">{Number(d.slice(8))}</span>{all.filter((c) => c.on === d).map((c) => <div key={`${c.id}${c.what}`}>{one(c)}</div>)}</td>)}</tr>)}</tbody>
          </table>
          <div className="by-day">
            {dated.map((d) => <Section key={d} title={weekdayDate(d)}><ul>{all.filter((c) => c.on === d).map((c) => <li key={`${c.id}${c.what}`}>{one(c)}</li>)}</ul></Section>)}
          </div>
          {!all.length && <Empty title={`Nothing changes in ${month(first, true)}`} />}
        </>
      )}
    </Frame>
  );
}
