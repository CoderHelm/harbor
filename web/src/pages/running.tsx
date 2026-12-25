import { useMutation, useQueryClient } from "@tanstack/react-query";
import api, { read, sure } from "../api";
import { ago, count, many } from "../format";
import { going, lookAgain, useWork, type Work } from "../jobs";
import { useKept } from "../kept";
import { Button, Empty, Failed, List, Loading, Page, toast } from "../ui";

const DAY = 24 * 60 * 60 * 1000;

function Far({ of: w }: { of: Work }) {
  if (w.state === "failed") return <span className="problem">{w.problem}</span>;
  if (w.state === "waiting") return <span className="quiet">Waiting to begin</span>;
  if (w.state === "done") return <>{many(w.done, "row")}{w.clubs_left_out > 0 && <small>Without {many(w.clubs_left_out, "club")} your role does not let you export</small>}</>;
  // The number of all rows can be an estimate, so it is never less than what is done.
  const all = Math.max(w.total ?? 0, w.done);
  return <><progress value={w.done} max={all || 1} aria-label={w.name} /><small>{all ? `${count(w.done)} of about ${many(all, "row")}` : many(w.done, "row")}</small></>;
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
    <Page title="Running work" about="What you asked for that takes a while. You can close this page, and it goes on.">
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : !q.work.length ? <Empty title="Nothing is going on">A list you export comes here, and its file stays for a day.</Empty> : (
        <List label="Running work" rows={q.work} id={(w) => w.id} name={(w) => w.name} sub={(w) => (w.file ? until(w) : `Asked for ${ago(w.created_at)}`)} columns={[
          { name: "How far", wraps: true, cell: (w) => <Far of={w} /> },
          { name: "What you can do", quiet: true, phone: true, cell: (w) => <Act of={w} /> },
        ]} />
      )}
    </Page>
  );
}
