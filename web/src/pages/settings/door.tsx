import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import api, { ask, provesWith } from "../../api";
import { moment } from "../../format";
import { keepSession, type Session } from "../../session";
import { unused } from "../../use";
import { Button, Dialog, Failed } from "../../ui";
import { hasPasskeys, showPasskey, useAddPasskey } from "./passkeys";

const channel = "harbor-sign-in";

/** Told by the window that came back from a sign-in page. */
export const arrived = (purpose: string) => { const c = new BroadcastChannel(channel); c.postMessage(purpose); c.close(); };

export function useArrival(done: (purpose: string) => void) {
  const latest = useRef(done);
  useEffect(() => { latest.current = done; });
  useEffect(() => {
    const c = new BroadcastChannel(channel);
    c.onmessage = (e: MessageEvent<string>) => latest.current(e.data);
    return () => c.close();
  }, []);
}

/** Opens a sign-in page beside this one, so nothing typed here is lost. */
export function openTrip(purpose: "again" | "try" | "link", way?: string) {
  const address = `/sign-in?${new URLSearchParams({ for: purpose, ...(way ? { way } : {}) })}`;
  if (!window.open(address, "harbor-sign-in", "popup,width=520,height=720")) window.location.assign(address);
}

function Again({ session }: { session?: Session }) {
  if (!session) return <Button kind="main" onClick={() => openTrip("again")}>Continue</Button>;
  if (!session.way) return <p>You signed in with a link. Make a new one where Harbor is running and open it in this browser.</p>;
  return <Button kind="main" onClick={() => openTrip("again")}>{session.way.kind === "password" ? "Enter your password" : `Continue with ${session.way.name}`}</Button>;
}

/** The same in front of a serious action, where only a real proof helps. A directory may not say when it last asked somebody. */
function Prove({ session, onDone, onClose }: { session: Session; onDone: () => void; onClose: () => void }) {
  const [busy, setBusy] = useState(false), [error, setError] = useState<unknown>(), add = useAddPasskey();
  const use = () => { setBusy(true); setError(undefined); showPasskey().then(onDone, setError).finally(() => setBusy(false)); };
  // What this browser kept of an older session may lack it.
  const by = session.proves_by ?? ["sign_in"], here = hasPasskeys();
  const none = !by.length && session.way, wait = session.passkey_from, name = session.way?.name;
  return (
    <Dialog title={none ? (wait ? "You can't use your passkey yet" : "Add a passkey to continue") : by.includes("sign_in") ? "Sign in again to continue" : "Confirm it's you"} onClose={onClose}>
      <div className="stack">
        {!none ? <p>{by.includes("sign_in") ? "This needs a sign in from the last ten minutes." : "Use your passkey. You won't be asked again for 10 minutes."}</p>
          : wait ? <p>You can use your passkey from {moment(wait)}. Another administrator can allow it sooner in Settings, Staff.</p>
            : <p>{name} doesn't tell Harbor when you last signed in, so you need a passkey for this. You use your finger, your face or this device's PIN. You can use your first passkey after a day, or as soon as another administrator allows it.</p>}
        {by.includes("passkey") && !here && <p>This browser can't use passkeys. Open Harbor on the device where you added yours.</p>}
        {(error ?? add.error) != null && <Failed error={error ?? add.error} />}
        <footer>
          <Button onClick={onClose}>{none && wait ? "Close" : "Cancel"}</Button>
          {none && !wait && here && <Button kind="main" busy={add.isPending} onClick={() => add.mutate()}>Add a passkey</Button>}
          {by.includes("passkey") && here && <Button kind={by.includes("sign_in") ? undefined : "main"} busy={busy} onClick={use}>Use a passkey</Button>}
          {(by.includes("sign_in") || !session.way) && <Again session={session} />}
        </footer>
      </div>
    </Dialog>
  );
}

/** Asks for a fresh sign in, locks a screen nobody uses, and opens it again. */
export function Door({ session }: { session: Session }) {
  const client = useQueryClient();
  const [shut, setShut] = useState<"locked" | "checking">();
  const [asking, setAsking] = useState<(ok: boolean) => void>();
  const answer = (ok: boolean) => { asking?.(ok); setAsking(undefined); };

  useEffect(() => {
    provesWith(() => new Promise((resolve) => setAsking(() => resolve)));
    return () => provesWith(undefined);
  }, []);
  useEffect(() => {
    // It may be this very question that was refused. Asked again before it has ended, it would never end, and nobody would get to the sign in.
    const who = () => client.invalidateQueries({ queryKey: ["session"] }, { cancelRefetch: false });
    const heard = async (e: Event) => {
      const kind = (e as CustomEvent<string>).detail;
      if (kind === "locked" || kind === "checking") return setShut(kind);
      const before = client.isFetching({ queryKey: ["session"] }) > 0;
      await who();
      // One that was under way may have been answered while there still was a session.
      if (before && client.getQueryState(["session"])?.status === "success") await who();
    };
    window.addEventListener("harbor-door", heard);
    return () => window.removeEventListener("harbor-door", heard);
  }, [client]);
  useArrival((purpose) => {
    if (purpose !== "again" && purpose !== "sign_in") return;
    setShut(undefined);
    client.invalidateQueries();
    // The directory may have let them through without saying when it asked them. Then the question stays, with what helps instead.
    void ask(api.GET("/v1/session")).then((now) => { if (!now.way || !now.proves_by || now.proves_by.includes("sign_in")) answer(true); }, () => answer(true));
  });
  const idle = session.idle_minutes ?? 0;
  useEffect(() => {
    if (!idle || shut === "locked") return;
    let told = Date.now();
    const timer = setInterval(() => {
      if (unused() > idle * 60_000) {
        setShut("locked");
        api.POST("/v1/session/lock").catch(() => undefined);
      } else if (unused() < 60_000 && Date.now() - told > 120_000) {
        // Someone filling in a long form is using Harbor too.
        told = Date.now();
        ask(api.GET("/v1/session")).catch(() => undefined);
      }
    }, 10_000);
    return () => clearInterval(timer);
  }, [idle, shut]);
  useEffect(() => {
    if (shut !== "checking") return;
    const look = () => ask(api.GET("/v1/session")).then(
      () => { setShut(undefined); client.invalidateQueries(); },
      // Whoever is signed out by now is heard above.
      () => undefined,
    );
    const timer = setInterval(look, 3_000);
    return () => clearInterval(timer);
  }, [shut, client]);

  if (shut) return <Shut why={shut} session={session} />;
  if (!asking) return null;
  return (
    <Prove session={session} onDone={() => { answer(true); client.invalidateQueries({ queryKey: ["session"] }); }} onClose={() => answer(false)} />
  );
}

/** The same when a page was opened on a session that is already locked. */
export function Closed({ kind }: { kind: "locked" | "checking" }) {
  const client = useQueryClient();
  useArrival(() => client.invalidateQueries());
  return <Shut why={kind} />;
}

/** Covers everything. The page stays underneath, with what was typed in it. */
function Shut({ why, session }: { why: "locked" | "checking"; session?: Session }) {
  const box = useRef<HTMLDialogElement>(null);
  const [error, setError] = useState<unknown>();
  useEffect(() => { box.current?.showModal(); }, []);
  const leave = () => ask(api.DELETE("/v1/session")).then((r) => { keepSession(); window.location.assign(r.go_to ?? "/sign-in"); }, setError);
  return (
    <dialog ref={box} className="shut" aria-labelledby="shut" onCancel={(e) => e.preventDefault()}>
      <div>
        <h1 id="shut">{why === "locked" ? "Harbor is locked" : "One moment"}</h1>
        {why === "locked" ? (
          <>
            {session && <p>{session.name} is signed in. Unsaved work is still here.</p>}
            {error !== undefined && <Failed error={error} />}
            <div className="actions"><Again session={session} /><Button onClick={leave}>Sign out</Button></div>
          </>
        ) : <p role="status">Harbor is checking with your company's directory.</p>}
      </div>
    </dialog>
  );
}
