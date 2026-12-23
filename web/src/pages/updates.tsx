import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import api, { ask } from "../api";
import { ago } from "../format";
import { Button, Facts, Failed, Loading, Now, Page, Section } from "../ui";
import { Gaps } from "./activity";

export function Updates() {
  const client = useQueryClient();
  const q = useQuery({
    queryKey: ["updates"], queryFn: () => ask(api.GET("/v1/updates")),
    refetchInterval: (query) => (query.state.data?.state === "updating" ? 10_000 : false),
  });
  const start = useMutation({ mutationFn: (version: string) => ask(api.POST("/v1/updates", { body: { version } })), onSuccess: () => client.setQueryData(["updates"], { ...q.data, state: "updating", target: q.data?.latest?.version }) });
  const u = q.data;
  const newer = u?.can_update && u.latest && u.latest.version !== u.running ? u.latest : undefined;
  return (
    <Page title="Updates" about={u && (newer ? `Version ${newer.version} is ready.` : u.can_update ? "Harbor is up to date." : "This copy is updated by hand.")}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !u ? <Loading rows={4} /> : (
        <>
          <Gaps />
          {start.error && <Failed error={start.error} />}
          {u.state === "updating" ? <Now title={`Updating to ${u.target}`}><p role="status">You can keep working. It takes about fifteen minutes, and is taken back if anything goes wrong.</p></Now>
            : u.detail ? <Now problem title="The last update did not go through"><p role="status">{u.detail}</p></Now> : null}
          <Section title="Version">
            <Facts rows={[["Running", u.running], ["Last checked", u.checked_at && ago(u.checked_at)], ["How", u.can_update ? "Harbor looks for a new release every hour." : "It runs outside AWS. Get a newer release and start it again. Your data stays where it is."]]} />
          </Section>
          {newer && u.state !== "updating" && (
            <Section title={`New in ${newer.version}`}>
              {newer.notes && <p className="release">{newer.notes}</p>}
              <p className="quiet">Harbor keeps running while it updates. If requests start to fail in the ten minutes after, the update is taken back.</p>
              <p><Button kind="main" busy={start.isPending} onClick={() => start.mutate(newer.version)}>Update to {newer.version}</Button></p>
            </Section>
          )}
        </>
      )}
    </Page>
  );
}
