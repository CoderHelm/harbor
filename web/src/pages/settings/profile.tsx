import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import api, { ask } from "../../api";
import { useKept } from "../../kept";
import { Button, Facts, Failed, List, Loading, Page, Section, TextButton, toast } from "../../ui";
import { Language } from "../desk/message-text";
import { Email } from "./email";
import { OwnPasskeys } from "./passkeys";
import { openTrip, useArrival } from "./door";
import { useClubs, useOptions, when } from "./parts";
import { useSession } from "../../session";
import { clubNames } from "./rights";

/** One's own account. */
export function Profile() {
  const client = useQueryClient();
  const [options, clubs, session] = [useOptions(), useClubs(), useSession()];
  const me = useQuery({ queryKey: ["profile"], queryFn: () => ask(api.GET("/v1/session/profile")), refetchOnMount: "always" });
  const settle = () => client.invalidateQueries({ queryKey: ["profile"] });
  useArrival(settle);
  const shown = () => client.invalidateQueries({ queryKey: ["own-language"] });
  const reads = useQuery({ queryKey: ["own-language"], queryFn: () => ask(api.GET("/v1/session/language")) });
  const read = useKept((language: string, key) => ask(api.PUT("/v1/session/language", { headers: key, body: { language: language || undefined } })), () => { toast("Saved."); return shown(); }, shown);
  const end = useMutation({ mutationFn: (id: string) => ask(api.DELETE("/v1/session/open/{id}", { params: { path: { id } } })), onSuccess: () => toast("Signed out there."), onSettled: settle });
  if (me.error) return <Page title="Your account"><Failed error={me.error} again={() => me.refetch()} /></Page>;
  if (!me.data) return <Page title="Your account"><Loading /></Page>;
  const p = me.data;
  const more = options.data?.ways.filter((w) => !p.ways.some((o) => (o.provider_id ?? "password") === w.id)) ?? [];
  return (
    <Page title={p.name} about={<Email at={p.email} />} initials={p.name}>
      <div className="narrow tidy">
        <Section title="Role"><Facts rows={p.roles.map((r) => [r.name, <>{clubNames(r.clubs, clubs.data ?? [])}<small>{r.about}{r.group && ` From the group ${r.group}.`}</small></>])} /></Section>
        <Section title="How you sign in">
          <Facts rows={p.ways.length ? p.ways.map((w) => [w.name, <>{w.email && <Email at={w.email} />}<small>Last used: {when(w.last_sign_in_at)}</small></>]) : [["One time link", "Made where Harbor is running"]]} />
          {(p.add_passkey_url || more.length > 0) && (
            <p className="actions">
              {p.add_passkey_url && <a className="button plain" href={p.add_passkey_url}>Add a passkey</a>}
              {more.map((w) => <Button key={w.id} onClick={() => openTrip("link", w.id)}>Also sign in with {w.kind === "password" ? "a password" : w.name}</Button>)}
            </p>
          )}
        </Section>
        <OwnPasskeys rows={p.passkeys ?? []} session={session.data} />
        {reads.data && (
          <Section title="Messages to you">
            <Language label="Language" value={reads.data.language ?? ""} onChange={(l) => read.mutate(l)} empty="The language of your club" />
            {read.error && <Failed error={read.error} />}
          </Section>
        )}
        <Section title="Where you are signed in">
          <List label="Where you are signed in" first="Device" rows={p.sessions} id={(s) => s.id} name={(s) => s.device} sub={(s) => `Last used: ${when(s.last_seen_at)}${s.locked ? ", locked now" : ""}`}
            columns={[{ name: "Signed in", cell: (s) => <span className="quiet">Signed in: {when(s.started_at)}</span> }, { name: "Sign out", quiet: true, right: true, phone: true, cell: (s) => s.here ? <span className="quiet">This one</span> : <TextButton disabled={end.isPending} aria-label={`Sign out ${s.device}`} onClick={() => end.mutate(s.id)}>Sign out</TextButton> }]} />
          {end.error && <Failed error={end.error} />}
        </Section>
      </div>
    </Page>
  );
}
