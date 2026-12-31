import { type QueryClient, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, Failure, type Schemas } from "../api";
import { frontDoor, HOSTED } from "../hosting";
import { keepSession } from "../session";
import { arrived } from "./settings/door";
import { Button, Failed, Logo, TextButton } from "../ui";
import "./sign-in.css";

type Purpose = Schemas["Purpose"];
/** This window was opened for one sign in, beside the page that asked for it. */
const beside = "harbor-beside";
const lastWay = "harbor-way";

async function leave(purpose: Purpose, way?: string) {
  const trip = await ask(api.POST("/v1/session/begin", { body: { purpose, way, address: window.location.origin } }));
  window.location.assign(trip.url);
}

/** The directory may take a few seconds to answer. The first to ask waits a little, and after that the page asks again each second. */
async function comeBack(state: string, code: string | null, error: string | null) {
  for (let tries = 0; tries < 45; tries++) {
    if (tries) await new Promise((r) => setTimeout(r, 1000));
    const answer = await ask(api.POST("/v1/session/return", { body: { state, code, error } }));
    if (answer.done) return answer;
  }
  throw new Failure("Your company's directory did not answer. Try again in a minute.", 503);
}

export async function signOut(client: QueryClient) {
  const left = await ask(api.DELETE("/v1/session")).catch(() => undefined);
  keepSession();
  client.clear();
  sessionStorage.clear();
  // The company's own sign-in page may remember this browser, and is asked to forget it where it can.
  window.location.assign(left?.go_to ?? "/sign-in");
}

export function SignIn() {
  const go = useNavigate();
  const client = useQueryClient();
  const options = useQuery({ queryKey: ["sign-in"], queryFn: () => ask(api.GET("/v1/session/options")), staleTime: 60_000 });
  const [error, setError] = useState<unknown>();
  const [closing, setClosing] = useState(false);
  const [working, setWorking] = useState(() => window.location.hash.length > 1 || /[?&](state|for)=/.test(window.location.search));
  const tried = useRef(false);
  useEffect(() => {
    document.title = "Sign in · Harbor";
    if (tried.current) return;
    tried.current = true;
    const token = window.location.hash.slice(1);
    const query = new URLSearchParams(window.location.search);
    const [purpose, state] = [query.get("for") as Purpose | null, query.get("state")];
    // What came back works once. It is taken out of the address so it is not left in the history.
    if (token || state || purpose) window.history.replaceState(null, "", "/sign-in");
    const failed = (e: unknown) => { setError(e); setWorking(false); };
    const home = () => {
      client.clear();
      const after = sessionStorage.getItem("harbor-after");
      sessionStorage.removeItem("harbor-after");
      go(after?.startsWith("/") && !/^\/[/\\]/.test(after) ? after : "/", { replace: true });
    };
    const finish = (what: string) => {
      arrived(what);
      if (!sessionStorage.getItem(beside)) return home();
      sessionStorage.removeItem(beside);
      setClosing(true);
      window.close();
    };
    if (purpose && purpose !== "sign_in") {
      sessionStorage.setItem(beside, "1");
      leave(purpose, query.get("way") ?? undefined).catch(failed);
    } else if (state) comeBack(state, query.get("code"), query.get("error")).then((a) => finish(a.purpose), (e) => { if (sessionStorage.getItem(beside)) arrived("try"); failed(e); });
    else if (token) ask(api.POST("/v1/session", { body: { token } })).then(() => finish("sign_in"), failed);
  }, [client, go]);

  const start = (way: string, keep = true) => {
    if (keep) localStorage.setItem(lastWay, way);
    setWorking(true);
    setError(undefined);
    leave("sign_in", way).catch((e) => { setError(e); setWorking(false); });
  };
  const last = localStorage.getItem(lastWay);
  const ways = (options.data?.ways ?? []).toSorted((a, b) => Number(b.id === last) - Number(a.id === last));
  // During an update the server may not say it yet.
  const silent = options.data?.not_answering ?? [];
  const aside = Boolean(sessionStorage.getItem(beside));
  const content = () => {
    if (closing) return <p role="status">Done. You can close this window. <a className="link" href="/">Go to Harbor</a></p>;
    if (working) return <p role="status" className="waiting"><span className="spinner" aria-hidden="true" />One moment.</p>;
    if (aside) return <Button onClick={() => { sessionStorage.removeItem(beside); window.close(); setClosing(true); }}>Close this window</Button>;
    if (!options.data) return null;
    return (
      <>
        {ways.length > 0 && <div className="ways">{ways.map((w, n) => <Button key={w.id} kind={n === 0 ? "main" : "plain"} onClick={() => start(w.id)}>{w.kind === "password" ? "Use your email and password" : `Continue with ${w.name}`}</Button>)}</div>}
        {silent.length > 0 && <p role="status">{silent.join(" and ")} does not answer at the moment. Try again in a few minutes{options.data.emergency && ", or use the emergency sign in if you are the emergency administrator"}.</p>}
        {options.data.emergency === "password" && <p className="quiet"><TextButton onClick={() => start("password", false)}>Emergency sign in</TextButton></p>}
        {!ways.length && options.data.links && !HOSTED && (
          <>
            <p>Sign in with a one time link. Make one where Harbor is running:</p>
            <pre tabIndex={0}><code>harbor sign-in-link you@example.com</code></pre>
          </>
        )}
        {!ways.length && (HOSTED || !options.data.links) && <p>No way to sign in is turned on. Ask whoever {HOSTED ? "looks after your organization" : "installed Harbor"}.</p>}
        {HOSTED && <p><a className="link" href={frontDoor()}>Find another organization</a></p>}
      </>
    );
  };
  return (
    <div className="sign-in">
      <header className="bar"><div className="wide"><Logo /></div></header>
      <main>
        <h1>{closing ? "You are signed in" : working ? "Signing you in" : error !== undefined ? "That did not work" : options.data?.team ? `Sign in to ${options.data.team}` : "Sign in"}</h1>
        {error !== undefined && <Failed error={error} />}
        {options.error && <Failed error={options.error} again={() => options.refetch()} />}
        {content()}
      </main>
    </div>
  );
}
