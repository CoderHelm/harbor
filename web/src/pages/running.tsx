import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import api, { read, sure } from "../api";
import { ago, count, many } from "../format";
import { going, lookAgain, useWork, type Work } from "../jobs";
import { useKept } from "../kept";
import { Button, Empty, Failed, List, Loading, Page, TextButton, toast } from "../ui";

const DAY = 24 * 60 * 60 * 1000;

function Far({ of: w }: { of: Work }) {
  if (w.state === "failed") return <><span className="problem">{w.problem}</span>{w.kind === "bulk" && w.total !== null && <small>{`${count(w.done)} of ${many(w.total, "row")} done before that`}</small>}</>;
  if (w.state === "waiting") return <span className="quiet">Waiting to start</span>;
  if (w.kind === "bulk" && w.state === "done") return <>{`${count(w.done)} done`}{w.failed > 0 && <Not of={w} />}</>;
  if (w.state === "done") return <>{many(w.done, "row")}{w.clubs_left_out > 0 && <small>{many(w.clubs_left_out, "club")} left out, because your role doesn't include exports there</small>}</>;
  // The number of all rows can be an estimate, so it is never less than what is done.
  const past = w.done + w.failed, all = Math.max(w.total ?? 0, past);
  return <><progress value={past} max={all || 1} aria-label={w.name} /><small>{all ? `${count(past)} of ${w.kind === "export" ? "about " : ""}${many(all, "row")}` : many(past, "row")}</small></>;
}

/** The rows it was not done to, each with why. */
function Not({ of: w }: { of: Work }) {
  const [open, setOpen] = useState(false);
  const q = useQuery({ queryKey: ["jobs", w.id, "problems"], queryFn: () => read<{ id: string; name: string; why: string }[]>(`/v1/jobs/${w.id}/problems`), enabled: open });
  return (
    <>
      <small className="problem">{count(w.failed)} failed</small>
      <TextButton aria-expanded={open} onClick={() => setOpen(!open)}>{open ? "Hide them" : "Show which"}</TextButton>
      {open && (q.error ? <small className="problem">{q.error.message}</small> : q.data ? <ul className="not-done">{q.data.map((r) => <li key={r.id}><b>{r.name}</b> {r.why}</li>)}{w.failed > q.data.length && <li>The first {count(q.data.length)} of {count(w.failed)}.</li>}</ul> : <small>One moment</small>)}
    </>
  );
}

function Act({ of: w }: { of: Work }) {
  const client = useQueryClient();
  const remove = useKept((_: void, key) => read(`/v1/jobs/${w.id}`, {}, {}, "DELETE", key), () => lookAgain(client), (e) => toast(e.message));
  // The address is asked for at the moment it is needed, because Harbor may want a fresh sign in first.
  const get = useMutation({
    mutationFn: () => sure(() => api.GET("/v1/jobs/{id}/link", { params: { path: { id: w.id } } })),
    onSuccess: ({ url }) => { window.location.assign(url); setTimeout(() => lookAgain(client), 2000); },
    onError: (e) => toast(e.message),
  });
  if (going(w)) return null;
  return (
    <span className="actions">
      {w.file && <Button small busy={get.isPending} aria-label={`Get the file ${w.name}`} onClick={() => get.mutate()}>{w.fetched ? "Get it again" : "Get the file"}</Button>}
      <Button small busy={remove.isPending} aria-label={`Remove ${w.name}`} onClick={() => remove.mutate()}>Remove</Button>
    </span>
  );
}

const until = (w: Work) => {
  const hours = Math.max(1, Math.ceil((new Date(w.finished_at!).getTime() + DAY - Date.now()) / 3_600_000));
  return `The file is here for ${many(hours, "more hour", "more hours")}`;
};

/** What takes longer than a moment and goes on by itself. Everybody sees what they asked for. */
export function Running() {
  const q = useWork();
  return (
    <Page title="Running work" about="Exports and other work that takes a while. You can close this page, and the work continues.">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : !q.work.length ? <Empty title="Nothing is running">Lists you export appear here, and each file stays for a day. Changes to many rows at once appear here too.</Empty> : (
        <List label="Running work" rows={q.work} id={(w) => w.id} name={(w) => w.name} sub={(w) => (w.file ? until(w) : `Asked for ${ago(w.created_at)}`)} columns={[
          { name: "Progress", wraps: true, cell: (w) => <Far of={w} /> },
          { name: "Actions", quiet: true, phone: true, cell: (w) => <Act of={w} /> },
        ]} />
      )}
    </Page>
  );
}
