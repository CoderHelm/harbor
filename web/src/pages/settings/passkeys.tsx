import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, Failure, sure, type Schemas } from "../../api";
import type { Session } from "../../session";
import { Button, Dialog, Empty, Failed, LinkButton, List, Loading, Page, Section, TextButton, toast } from "../../ui";
import { moment } from "../../format";
import { useKept } from "../../kept";
import { when } from "./parts";

type Passkey = Schemas["StaffPasskey"];
type Known = { id: string };
const read = (text: string) => Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
const write = (bytes: ArrayBuffer) => btoa(String.fromCharCode(...new Uint8Array(bytes))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=/g, "");
const known = (list?: Known[]) => (list ?? []).map((one) => ({ ...one, id: read(one.id) }));

/** Whether this browser has passkeys, at an address that can have them. */
export const hasPasskeys = () => "PublicKeyCredential" in window && !/^[\d.]+$|^\[/.test(window.location.hostname);

/** What the browser gives back, in the way the server reads it. */
const sent = (found: PublicKeyCredential, response: Record<string, unknown>) =>
  ({ address: window.location.origin, answer: JSON.stringify({ id: found.id, rawId: write(found.rawId), type: found.type, extensions: {}, response: { clientDataJSON: write(found.response.clientDataJSON), ...response } }) });

/** Whoever can show who they are does that before they add one, and then it counts at once. */
async function question(purpose: "add" | "prove") {
  const request = () => api.POST("/v1/session/passkeys/ask", { body: { purpose, address: window.location.origin } });
  const { options } = await (purpose === "add" ? sure(request) : ask(request()));
  const o = options as { challenge: string; user?: Known; excludeCredentials?: Known[]; allowCredentials?: Known[] };
  return { ...o, challenge: read(o.challenge), user: o.user && { ...o.user, id: read(o.user.id) }, excludeCredentials: known(o.excludeCredentials), allowCredentials: known(o.allowCredentials) };
}

/** A person who closes the browser's window has not made a mistake, and there may be no passkey on this device. */
async function fromBrowser(what: Promise<Credential | null>): Promise<PublicKeyCredential> {
  const found = await what.catch((e: unknown) => { throw new Failure(e instanceof DOMException && e.name === "InvalidStateError" ? "This device already has a passkey for Harbor." : "The passkey wasn't used. Try again.", 0); });
  if (!found) throw new Failure("The passkey wasn't used. Try again.", 0);
  return found as PublicKeyCredential;
}

async function addPasskey(): Promise<Passkey> {
  const publicKey = await question("add") as unknown as PublicKeyCredentialCreationOptions;
  const found = await fromBrowser(navigator.credentials.create({ publicKey }));
  const made = found.response as AuthenticatorAttestationResponse;
  return ask(api.POST("/v1/session/passkeys", { body: sent(found, { attestationObject: write(made.attestationObject), transports: made.getTransports?.() ?? [] }) }));
}

export async function showPasskey(): Promise<void> {
  const publicKey = await question("prove") as unknown as PublicKeyCredentialRequestOptions;
  const found = await fromBrowser(navigator.credentials.get({ publicKey }));
  const used = found.response as AuthenticatorAssertionResponse;
  await ask(api.POST("/v1/session/passkeys/prove", { body: sent(found, { authenticatorData: write(used.authenticatorData), signature: write(used.signature), userHandle: used.userHandle ? write(used.userHandle) : null }) }));
}

export function useAddPasskey() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: addPasskey,
    onSuccess: (k) => { toast(k.counts ? "Passkey added." : `Passkey added. You can use it from ${moment(k.counts_from)}.`); },
    onSettled: () => { for (const key of ["profile", "session"]) client.invalidateQueries({ queryKey: [key] }); },
  });
}

function useRemoveOwn(done?: () => void) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => sure(() => api.DELETE("/v1/session/passkeys/{id}", { params: { path: { id } } })),
    onSuccess: () => { done?.(); toast("Passkey removed."); },
    onSettled: () => { for (const key of ["profile", "session"]) client.invalidateQueries({ queryKey: [key] }); },
  });
}

const state = (k: Passkey) => (k.counts ? k.last_used_at ? `Last used: ${when(k.last_used_at)}` : "Not used yet" : `Can be used from ${moment(k.counts_from)}`);
const added = (k: Passkey) => `Added: ${when(k.added_at)}${k.allowed_by ? `, allowed by ${k.allowed_by}` : ""}`;

function Passkeys({ rows, more, end }: { rows: Passkey[]; more?: (k: Passkey) => React.ReactNode; end: (k: Passkey) => void }) {
  return (
    <List label="Passkeys" first="Device" rows={rows} id={(k) => k.id} name={(k) => k.device} sub={state}
      columns={[{ name: "Added", cell: (k) => <span className="quiet">{added(k)}</span> }, { name: "Remove", quiet: true, right: true, phone: true, cell: (k) => <>{!k.counts && more?.(k)} <TextButton aria-label={`Remove the passkey of ${k.device}`} onClick={() => end(k)}>Remove</TextButton></> }]} />
  );
}

function Removing({ k, busy, error, onClose, onYes }: { k: Passkey; busy: boolean; error: unknown; onClose: () => void; onYes: () => void }) {
  return (
    <Dialog title="Remove this passkey?" onClose={onClose}>
      <div className="stack">
        <p>The passkey added on {k.device} will stop working in Harbor. No one is signed out.</p>
        {error !== null && <Failed error={error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" busy={busy} onClick={onYes}>Remove</Button></footer>
      </div>
    </Dialog>
  );
}

/** One's own. Shown to whoever has one, or needs one because their directory does not say when it asked them. */
export function OwnPasskeys({ rows, session }: { rows: Passkey[]; session?: Session }) {
  const [ending, setEnding] = useState<Passkey>(), add = useAddPasskey();
  const end = useRemoveOwn(() => setEnding(undefined));
  const needs = Boolean(session?.way) && session?.proves_by !== undefined && !session.proves_by.includes("sign_in");
  if (!rows.length && !needs) return null;
  return (
    <Section title="Passkeys">
      <p className="quiet">Harbor asks for a passkey before serious actions, such as changing roles. You use your finger, your face or this device's PIN.</p>
      {rows.length > 0 && <Passkeys rows={rows} end={(k) => { end.reset(); setEnding(k); }} />}
      {add.error && <Failed error={add.error} />}
      {hasPasskeys() ? <p className="actions"><Button busy={add.isPending} onClick={() => add.mutate()}>Add a passkey</Button></p> : <p>This browser can't use passkeys. Open Harbor in another browser to add one.</p>}
      {ending && <Removing k={ending} busy={end.isPending} error={end.error} onClose={() => setEnding(undefined)} onYes={() => end.mutate(ending.id)} />}
    </Section>
  );
}

/** Those of somebody else, for whoever looks after staff. */
export function StaffPasskeys({ id, name, me }: { id: string; name: string; me: boolean }) {
  const client = useQueryClient(), [ending, setEnding] = useState<Passkey>(), [allowing, setAllowing] = useState<Passkey>();
  const settle = () => { client.invalidateQueries({ queryKey: ["staff-passkeys"] }); client.invalidateQueries({ queryKey: ["session"] }); };
  const at = (k: Passkey) => ({ path: { id, passkey: k.id } });
  const allow = useKept((k: Passkey, key) => sure(() => api.POST("/v1/staff/{id}/passkeys/{passkey}/allow", { params: at(k), headers: key })), () => { setAllowing(undefined); settle(); toast(`${name} can use it now.`); });
  const end = useKept((k: Passkey, key) => sure(() => api.DELETE("/v1/staff/{id}/passkeys/{passkey}", { params: at(k), headers: key })), () => { setEnding(undefined); settle(); toast("Passkey removed."); });
  const list = useQuery({ queryKey: ["staff-passkeys", id], queryFn: () => ask(api.GET("/v1/staff/{id}/passkeys", { params: { path: { id } } })) });
  if (list.error) return <Section title="Passkeys"><Failed error={list.error} again={() => list.refetch()} /></Section>;
  const rows = list.data ?? [];
  if (!rows.length) return null;
  return (
    <Section title="Passkeys">
      <Passkeys rows={rows} end={(k) => { end.reset(); setEnding(k); }} more={(k) => !me && <TextButton aria-label={`Allow the passkey of ${k.device} now`} onClick={() => { allow.reset(); setAllowing(k); }}>Allow now</TextButton>} />
      {ending && <Removing k={ending} busy={end.isPending} error={end.error} onClose={() => setEnding(undefined)} onYes={() => end.mutate(ending)} />}
      {allowing && (
        <Dialog title={`Allow this passkey of ${name} now?`} onClose={() => setAllowing(undefined)}>
          <div className="stack">
            <p>Ask {name} first, in person or by phone, whether they added this passkey on {allowing.device}. Once you allow it, they can use it for everything their role can do.</p>
            {allow.error && <Failed error={allow.error} />}
            <footer><Button onClick={() => setAllowing(undefined)}>Cancel</Button><Button kind="main" busy={allow.isPending} onClick={() => allow.mutate(allowing)}>Allow now</Button></footer>
          </div>
        </Dialog>
      )}
    </Section>
  );
}

/** What this browser was told to be right about its own passkeys. It changes nothing in Harbor. */
const KNOWN = "harbor-own-passkeys";
const mine = () => (localStorage.getItem(KNOWN) ?? "").split(",").filter(Boolean);

/** Above every page, while a passkey waits that its owner or an administrator may want to stop. */
export function PasskeysWait({ session }: { session: Session }) {
  const [right, setRight] = useState(mine), end = useRemoveOwn();
  // What this browser kept of an older session may lack them.
  const waits = session.passkeys_waiting ?? [], own = waits.filter((k) => k.own), asked = own.find((k) => !right.includes(k.id)), [other] = waits.filter((k) => !k.own);
  const others = (session.passkeys_waiting_count ?? 0) - own.length;
  if (!asked && !other) return null;
  const itWasMe = () => { const now = own.map((k) => k.id); localStorage.setItem(KNOWN, now.join(",")); setRight(now); };
  return (
    <div className="told-bar" role="region" aria-label="About a new passkey">
      {asked && (
        <div className="wide">
          <p><b>You added a passkey on {asked.device}.</b> You can use it from {moment(asked.counts_from)}. Was this you?{end.error && <> {end.error.message}</>}</p>
          <span className="actions"><Button onClick={itWasMe}>It was me</Button><Button busy={end.isPending} onClick={() => end.mutate(asked.id)}>Remove passkey</Button></span>
        </div>
      )}
      {other && (
        <div className="wide">
          {others > 1 ? <p><b>{others} new staff passkeys can't be used yet.</b></p>
            : <p><b>{other.name} added a passkey on {other.device}.</b> They can use it from {moment(other.counts_from)}. If {other.name} didn't add it, remove it.</p>}
          <span className="actions">{others > 1 ? <LinkButton to="/settings/staff/passkeys">View passkeys</LinkButton> : <LinkButton to={`/settings/staff/${other.staff_id}`}>View passkey</LinkButton>}</span>
        </div>
      )}
    </div>
  );
}

/** Everybody's that wait. */
export function NewPasskeys() {
  const list = useQuery({ queryKey: ["staff-passkeys"], queryFn: () => ask(api.GET("/v1/staff-passkeys")) });
  if (list.error) return <Page title="New passkeys"><Failed error={list.error} again={() => list.refetch()} /></Page>;
  if (!list.data) return <Page title="New passkeys"><Loading /></Page>;
  return (
    <Page title="New passkeys" about="These passkeys can't be used yet. Check with the staff member, then allow or remove theirs.">
      {list.data.length ? (
        <List label="New passkeys" rows={list.data} id={(k) => k.id} name={(k) => k.name} sub={(k) => k.device} to={(k) => `/settings/staff/${k.staff_id}`}
          columns={[{ name: "Added", cell: (k) => when(k.added_at) }, { name: "Can be used from", right: true, phone: true, cell: (k) => moment(k.counts_from) }]} />
      ) : <Empty title="No new passkeys" action={<LinkButton to="/settings/staff">See all staff</LinkButton>} />}
    </Page>
  );
}
