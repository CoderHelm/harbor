import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import api, { ask } from "../api";
import { ago } from "../format";
import { Button, Failed, Icon, Loading, Page, Panel } from "../ui";

export function Updates() {
  const client = useQueryClient();
  const q = useQuery({
    queryKey: ["updates"], queryFn: () => ask(api.GET("/v1/updates")),
    refetchInterval: (query) => (query.state.data?.state === "updating" ? 10_000 : false),
  });
  const start = useMutation({ mutationFn: (version: string) => ask(api.POST("/v1/updates", { body: { version } })), onSuccess: () => client.setQueryData(["updates"], { ...q.data, state: "updating", target: q.data?.latest?.version }) });
  const u = q.data;
  const newer = u?.can_update && u.latest && u.latest.version !== u.running;
  return (
    <Page title="Updates" about={u && <>Harbor {u.running}{u.checked_at && `, last checked ${ago(u.checked_at)}`}</>}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !u ? <Loading rows={4} /> : (
        <div className="narrow stack">
          {start.error && <Failed error={start.error} />}
          {u.detail && u.state !== "updating" && <div className="notice warn" role="status"><Icon name="alert" /><div><p>{u.detail}</p></div></div>}
          {!u.can_update ? <Panel title="This copy is updated by hand"><p>It is running outside AWS. Get a newer release and start it again. Your data stays where it is.</p></Panel>
            : u.state === "updating" ? <Panel title={`Updating to ${u.target}`}><p className="working" role="status"><span className="spinner" aria-hidden="true" />Keep working. It takes about fifteen minutes, and it is taken back by itself if anything goes wrong.</p></Panel>
            : newer ? (
              <Panel title={`${u.latest!.version} is ready`}>
                {u.latest!.notes && <pre className="release">{u.latest!.notes}</pre>}
                <p className="sub">Harbor keeps running while it updates, and watches itself for ten minutes after. If requests start to fail, the update is taken back.</p>
                <Button kind="main" busy={start.isPending} onClick={() => start.mutate(u.latest!.version)}>Update to {u.latest!.version}</Button>
              </Panel>
            ) : <p className="standing good"><Icon name="check" /><span><strong>Up to date.</strong> Harbor looks for a new release every hour.</span></p>}
        </div>
      )}
    </Page>
  );
}
