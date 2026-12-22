import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { ask, Failure, once, type Schemas, sure } from "../api";
import { moment } from "../format";
import { Area, Button, Dialog, Facts, Failed, Field, Loading, Section, TextButton, Tick, toast } from "../ui";
import { Copy } from "./settings/parts";

type App = Schemas["RegisteredApp"];

/** What only some apps need: a secret, a key for each device, a company that runs it, and a sign-in of the club's own. */
export function Proof({ app }: { app: App }) {
  const proof = useQuery({ queryKey: ["app-proof", app.id], queryFn: () => ask(api.GET("/v1/apps/{id}/proof", { params: { path: { id: app.id } } })), refetchOnMount: "always" });
  if (proof.error) return <Failed error={proof.error} again={() => proof.refetch()} />;
  if (!proof.data) return <Loading rows={3} />;
  return (
    <>
      <Secret app={app} now={proof.data} />
      <Safety key={proof.data.version} app={app} now={proof.data} />
      {proof.data.has_secret && <OwnSignIn app={app} />}
    </>
  );
}

function useSettled(app: App) {
  const client = useQueryClient();
  return () => Promise.all([["app-proof", app.id], ["own-sign-in", app.id], ["apps"], ["audit"]].map((queryKey) => client.invalidateQueries({ queryKey })));
}

function Secret({ app, now }: { app: App; now: Schemas["AppProof"] }) {
  const settled = useSettled(app);
  const [asking, setAsking] = useState(false);
  const [stop, setStop] = useState(false);
  const make = useMutation({
    mutationFn: () => sure(() => api.POST("/v1/apps/{id}/secret", { params: { path: { id: app.id } }, body: { stop_old: stop } })),
    onSuccess: () => { setAsking(false); settled(); },
  });
  const start = () => { make.reset(); setStop(false); if (now.has_secret) setAsking(true); else make.mutate(); };
  return (
    <Section title="Secret" aside={<TextButton disabled={make.isPending} onClick={start}>{now.has_secret ? "Make a new one" : "Make one"}</TextButton>}>
      <p className="quiet">For a website or app with a server of its own. Without it, nobody can use what a member's browser brings back.</p>
      {make.data ? <div><Copy label="Secret" text={make.data.secret} hint="Copy it now. It is not shown again. Keep it on the server, never in a page or a phone app." /></div>
        : <Facts rows={[["Secret", now.has_secret ? "Made, and never shown" : "None"], ["The one before", now.old_secret_until && `Works until ${moment(now.old_secret_until)}`]]} />}
      {make.error && !asking && <Failed error={make.error} />}
      {asking && (
        <Dialog title="Make a new secret?" onClose={() => setAsking(false)}>
          <div className="stack">
            <p>The one in use now works for another day, so there is time to change it on the server.</p>
            <Tick label="Stop the old one now, because somebody may have seen it" checked={stop} onChange={(e) => setStop(e.target.checked)} />
            {make.error && <Failed error={make.error} />}
            <footer><Button onClick={() => setAsking(false)}>Cancel</Button><Button kind="main" busy={make.isPending} onClick={() => make.mutate()}>Make a new one</Button></footer>
          </div>
        </Dialog>
      )}
    </Section>
  );
}

function Safety({ app, now }: { app: App; now: Schemas["AppProof"] }) {
  const settled = useSettled(app);
  const [form, setForm] = useState({ run_by: now.run_by ?? "", needs_key: now.needs_key });
  const save = useMutation({
    mutationFn: () => { const key = once(); return sure(() => api.PUT("/v1/apps/{id}/proof", { params: { path: { id: app.id }, header: { "If-Match": `"${now.version}"` } }, headers: key, body: { ...form, run_by: form.run_by || null } })); },
    onSuccess: async () => { await settled(); toast("Changes saved."); },
  });
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const other = form.run_by.trim() !== (now.run_by ?? "");
  const tighter = form.needs_key && !now.needs_key;
  return (
    <Section title="Safety">
      <form className="stack" noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
        <Field label="Run by another company" optional hint="Its name. Members see it, and agree before it gets anything of theirs." maxLength={100} value={form.run_by} error={wrong("run_by")} onChange={(e) => setForm({ ...form, run_by: e.target.value })} />
        <Tick label={<span>Tie every sign-in to the device<small>What is copied from a phone or browser then works nowhere else. Harbor's packages do this by themselves.</small></span>} checked={form.needs_key} onChange={(e) => setForm({ ...form, needs_key: e.target.checked })} />
        {wrong("needs_key") && <p className="wrong">{wrong("needs_key")}</p>}
        {(other || tighter) && app.signed_in > 0 && <p>{other ? "Everybody who is signed in with it has to sign in again." : "Members whose sign-in is not tied to a device have to sign in again."}</p>}
        {save.error && !wrong("run_by") && !wrong("needs_key") && <Failed error={save.error} />}
        {(other || form.needs_key !== now.needs_key) && <Button type="submit" kind="main" busy={save.isPending}>Save</Button>}
      </form>
    </Section>
  );
}

function OwnSignIn({ app }: { app: App }) {
  const settled = useSettled(app);
  const saved = useQuery({
    queryKey: ["own-sign-in", app.id],
    queryFn: () => ask(api.GET("/v1/apps/{id}/own-sign-in", { params: { path: { id: app.id } } })).catch((e: unknown) => { if (e instanceof Failure && e.status === 404) return null; throw e; }),
  });
  const [form, setForm] = useState<{ issuer: string; keys: string }>();
  const [removing, setRemoving] = useState(false);
  const save = useMutation({
    mutationFn: async () => {
      const key = once();
      let keys: Record<string, never>;
      try { keys = JSON.parse(form!.keys); } catch { throw new Failure("That is not JSON. Paste the whole key set.", 422, "keys"); }
      return sure(() => api.PUT("/v1/apps/{id}/own-sign-in", { params: { path: { id: app.id } }, headers: key, body: { issuer: form!.issuer, audience: saved.data?.audience ?? null, keys } }));
    },
    onSuccess: async () => { await settled(); setForm(undefined); toast("Changes saved."); },
  });
  const remove = useMutation({
    mutationFn: () => { const key = once(); return sure(() => api.DELETE("/v1/apps/{id}/own-sign-in", { params: { path: { id: app.id } }, headers: key })); },
    onSuccess: async () => { await settled(); setRemoving(false); toast("Removed."); },
  });
  if (saved.error) return <Failed error={saved.error} again={() => saved.refetch()} />;
  if (saved.data === undefined) return null;
  const now = saved.data;
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined);
  const edit = () => { save.reset(); setForm({ issuer: now?.issuer ?? "", keys: now ? JSON.stringify(now.keys, null, 2) : "" }); };
  const names = ((now?.keys as { keys?: { kid?: string }[] } | undefined)?.keys ?? []).map((k) => k.kid).join(", ");
  return (
    <Section title="A sign-in you have already" aside={!form && <TextButton onClick={edit}>{now ? "Change" : "Set it up"}</TextButton>}>
      <p className="quiet">When members sign in at your place, your server can hand Harbor a token it signed, and they are signed in here too.</p>
      {form ? (
        <form className="stack" noValidate onSubmit={(e: FormEvent) => { e.preventDefault(); if (!save.isPending) save.mutate(); }}>
          <Field label="Issuer" hint="What your tokens have in iss, such as https://login.example.com." value={form.issuer} error={wrong("issuer")} spellCheck={false} onChange={(e) => setForm({ ...form, issuer: e.target.value })} />
          <Area label="Public keys" hint="A JSON Web Key Set. Never the private half." rows={8} value={form.keys} error={wrong("keys")} spellCheck={false} onChange={(e) => setForm({ ...form, keys: e.target.value })} />
          <p>Whoever has the private key and the secret of this app can sign in as any member who linked the two.</p>
          {now && form.issuer.trim() !== now.issuer && <p>With another issuer, every member has to link the two again.</p>}
          {save.error && !wrong("issuer") && !wrong("keys") && <Failed error={save.error} />}
          <div className="actions end"><Button onClick={() => setForm(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></div>
        </form>
      ) : now && (
        <>
          <Facts rows={[["Issuer", now.issuer], ["Audience", now.audience], ["Keys", names]]} />
          <p><Button onClick={() => { remove.reset(); setRemoving(true); }}>Remove it</Button></p>
        </>
      )}
      {removing && (
        <Dialog title="Remove your own sign-in?" onClose={() => setRemoving(false)}>
          <div className="stack">
            <p>Members who came in with it are signed out. They can still sign in with Harbor.</p>
            {remove.error && <Failed error={remove.error} />}
            <footer><Button onClick={() => setRemoving(false)}>Cancel</Button><Button kind="main" busy={remove.isPending} onClick={() => remove.mutate()}>Remove it</Button></footer>
          </div>
        </Dialog>
      )}
    </Section>
  );
}
