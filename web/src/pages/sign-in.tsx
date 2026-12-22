import { type QueryClient, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, Failure } from "../api";
import { Button, Failed, Mark } from "../ui";

const text64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
const random = () => text64(crypto.getRandomValues(new Uint8Array(32)));
const here = () => `${window.location.origin}/sign-in`;

/** Sends the browser to the staff sign-in page. What comes back only works together with the secret kept here. */
async function toDirectory(authorize: string, client: string) {
  const [secret, state] = [random(), random()];
  sessionStorage.setItem("harbor-sign-in", JSON.stringify({ secret, state }));
  const proof = text64(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(secret))));
  const query = new URLSearchParams({ response_type: "code", client_id: client, redirect_uri: here(), scope: "openid email profile", state, code_challenge: proof, code_challenge_method: "S256" });
  window.location.assign(`${authorize}?${query}`);
}

async function fromDirectory(code: string, state: string | null) {
  const kept = JSON.parse(sessionStorage.getItem("harbor-sign-in") ?? "{}") as { secret?: string; state?: string };
  sessionStorage.removeItem("harbor-sign-in");
  const options = await ask(api.GET("/v1/session/options"));
  if (!kept.secret || kept.state !== state || !options.token_url || !options.client_id) throw new Failure("That sign in was not finished here. Start again.", 401);
  const reply = await fetch(options.token_url, {
    method: "POST",
    body: new URLSearchParams({ grant_type: "authorization_code", client_id: options.client_id, code, redirect_uri: here(), code_verifier: kept.secret }),
  });
  const token = (await reply.json().catch(() => ({}))) as { id_token?: string };
  if (!token.id_token) throw new Failure("That sign in has expired. Start again.", 401);
  await ask(api.POST("/v1/session/directory", { headers: { authorization: `Bearer ${token.id_token}` } }));
}

export async function signOut(client: QueryClient) {
  await api.DELETE("/v1/session").catch(() => undefined);
  const options = await ask(api.GET("/v1/session/options")).catch(() => undefined);
  client.clear();
  sessionStorage.clear();
  if (options?.sign_out_url && options.client_id) {
    window.location.assign(`${options.sign_out_url}?${new URLSearchParams({ client_id: options.client_id, logout_uri: here() })}`);
  } else window.location.assign("/sign-in");
}

export function SignIn() {
  const go = useNavigate();
  const client = useQueryClient();
  const options = useQuery({ queryKey: ["sign-in"], queryFn: () => ask(api.GET("/v1/session/options")), staleTime: Infinity });
  const [error, setError] = useState<unknown>();
  const [working, setWorking] = useState(() => window.location.hash.length > 1 || new URLSearchParams(window.location.search).has("code"));
  const tried = useRef(false);
  useEffect(() => {
    document.title = "Sign in · Harbor";
    if (tried.current) return;
    tried.current = true;
    const token = window.location.hash.slice(1);
    const query = new URLSearchParams(window.location.search);
    const code = query.get("code");
    if (!token && !code) return;
    // The code works once. It is taken out of the address so it is not left in the history.
    window.history.replaceState(null, "", "/sign-in");
    const entering = token ? ask(api.POST("/v1/session", { body: { token } })) : fromDirectory(code!, query.get("state"));
    entering.then(() => {
      client.clear();
      const after = sessionStorage.getItem("harbor-after");
      sessionStorage.removeItem("harbor-after");
      go(after?.startsWith("/") && !after.startsWith("//") ? after : "/", { replace: true });
    }).catch((e) => { setError(e); setWorking(false); });
  }, [client, go]);
  const directory = options.data?.authorize_url && options.data.client_id;
  return (
    <div className="sign-in">
      <Picture />
      <main>
        <div className="brand"><Mark size={36} /><span>Harbor</span></div>
        <h1>{working ? "Signing you in" : "Sign in"}</h1>
        {error !== undefined && <Failed error={error} />}
        {options.error && <Failed error={options.error} again={() => options.refetch()} />}
        {working ? <p role="status" className="working"><span className="spinner" aria-hidden="true" />One moment.</p> : directory ? (
          <>
            <p>Use your staff account. If this is your first time, the password is in the email you were sent.</p>
            <Button kind="main" onClick={() => toDirectory(options.data!.authorize_url!, options.data!.client_id!)}>Continue</Button>
          </>
        ) : options.data && (
          <>
            <p>This copy signs people in with a link that works once. Make one where Harbor is running:</p>
            <pre tabIndex={0}><code>harbor sign-in-link you@example.com</code></pre>
          </>
        )}
      </main>
    </div>
  );
}

/** Two breakwaters, a light and calm water. */
function Picture() {
  return (
    <div className="picture" aria-hidden="true">
      <svg viewBox="0 0 600 800" preserveAspectRatio="xMidYMax slice">
        <circle cx="300" cy="404" r="250" className="glow a" /><circle cx="300" cy="404" r="160" className="glow b" /><circle cx="300" cy="404" r="80" className="glow c" />
        <rect y="500" width="600" height="300" className="water" />
        <path d="M300 500 210 800h180z" className="shine" />
        {[540, 584, 640, 712].map((y, n) => <path key={y} d={`M${-40 + n * 24} ${y}q40 -10 80 0t80 0 80 0 80 0 80 0 80 0 80 0 80 0`} className="wave" />)}
        <path d="M0 520V430q120 0 176 34 34 20 34 56z" className="stone" /><path d="M600 520V430q-120 0-176 34-34 20-34 56z" className="stone" />
        <path d="M400 470h36l-7-86h-22zM402 384h32v-20h-32zM398 364h40l-20-18z" className="tower" /><circle cx="418" cy="374" r="5" className="lamp" />
        <circle cx="300" cy="404" r="26" className="sun" />
      </svg>
    </div>
  );
}
