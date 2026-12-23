import { HarborError, problemIn } from "./errors.ts";

/** Where tokens are kept. The browser's `localStorage` fits, and so does anything with these three. */
export type Store = {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
};

export type SignInOptions = {
  url: string;
  key: string;
  /** Where Harbor sends the member back to. One of the app's redirect addresses, letter by letter. */
  redirect?: string;
  /** What to ask the member for. Everything the app may ask for when left out. */
  scopes?: string[];
  /** `localStorage` when left out, or memory where there is none. */
  store?: Store;
  fetch?: typeof fetch;
};

type Tokens = { access: string; refresh: string; until: number; scopes: string[]; visit: string };
type Attempt = { verifier: string; state: string; from: string; redirect: string };

/** Keeps things until the page goes. */
export function memory(): Store {
  const all = new Map<string, string>();
  return { getItem: (k) => all.get(k) ?? null, setItem: (k, v) => void all.set(k, v), removeItem: (k) => void all.delete(k) };
}

/** The browser's own store, or memory where it is missing or switched off. */
function browser(name: "localStorage" | "sessionStorage"): Store {
  try {
    const store = globalThis[name];
    store.setItem("harbor", "1");
    store.removeItem("harbor");
    return store;
  } catch {
    return memory();
  }
}

const url64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const random = () => url64(crypto.getRandomValues(new Uint8Array(32)));

/** Signing a member in on Harbor's own page: OAuth 2.1 with PKCE. No password or code is ever typed in the app. */
export class SignIn {
  readonly #options: SignInOptions;
  readonly #store: Store;
  readonly #name: string;
  readonly #told = new Set<() => void>();
  #refreshing: Promise<string | null> | null = null;

  constructor(options: SignInOptions) {
    this.#options = options;
    this.#store = options.store ?? browser("localStorage");
    this.#name = `harbor.${options.key}`;
    // Signing out in one tab signs out the others.
    if (typeof window !== "undefined" && !options.store) {
      window.addEventListener("storage", (e) => {
        if (e.key === this.#name || e.key === null) this.#tell();
      });
    }
  }

  get signedIn(): boolean {
    return this.#read() !== null;
  }

  /** Changes with every new sign-in, and stays through the tokens of one. Null when nobody is signed in. */
  get visit(): string | null {
    return this.#read()?.visit ?? null;
  }

  /** What the member said yes to. */
  get scopes(): string[] {
    return this.#read()?.scopes ?? [];
  }

  /** Calls you when somebody signs in or out. Gives back a function that stops it. */
  watch(tell: () => void): () => void {
    this.#told.add(tell);
    return () => void this.#told.delete(tell);
  }

  /** The address of the sign-in page for one attempt, which `finish` completes. */
  /** Where members come back to, as it was set. */
  get redirect(): string | undefined {
    return this.#options.redirect;
  }

  async address(options: { redirect?: string; from?: string } = {}): Promise<string> {
    const redirect = options.redirect ?? this.#options.redirect;
    if (!redirect) throw new HarborError({ type: "no_redirect", detail: "Set `redirect` to one of the app's redirect addresses." });
    const attempt: Attempt = { verifier: random(), state: random(), from: options.from ?? "", redirect };
    browser("sessionStorage").setItem(`${this.#name}.attempt`, JSON.stringify(attempt));
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(attempt.verifier)));
    const to = new URL("/v1/oauth/authorize", this.#options.url);
    const all = { response_type: "code", client_id: this.#options.key, redirect_uri: redirect, code_challenge: url64(hash), code_challenge_method: "S256", state: attempt.state };
    for (const [name, value] of Object.entries(all)) to.searchParams.set(name, value);
    if (this.#options.scopes) to.searchParams.set("scope", this.#options.scopes.join(" "));
    return to.href;
  }

  /** Sends the browser to the sign-in page. `finish` gives back `from`, or the page they are on now. */
  async start(options: { redirect?: string; from?: string } = {}): Promise<void> {
    window.location.assign(await this.address({ from: window.location.href, ...options }));
  }

  /**
   * Finishes a sign-in when the page was opened by coming back from one. Gives back the page the member
   * was on before, or null when this was an ordinary visit. Run it once when the page loads.
   */
  async finish(address: string = window.location.href): Promise<string | null> {
    const here = new URL(address);
    const state = here.searchParams.get("state");
    const tab = browser("sessionStorage");
    const kept = tab.getItem(`${this.#name}.attempt`);
    if (!state || !kept) return null;
    const attempt = JSON.parse(kept) as Attempt;
    // Not the answer to what this browser asked, so it is not looked at.
    if (attempt.state !== state) return null;
    tab.removeItem(`${this.#name}.attempt`);
    if (typeof window !== "undefined" && window.location.href === address) {
      for (const name of ["code", "state", "error", "error_description"]) here.searchParams.delete(name);
      window.history.replaceState(window.history.state, "", here.href);
    }
    const error = new URL(address).searchParams.get("error");
    if (error) throw new HarborError({ type: error, detail: new URL(address).searchParams.get("error_description") ?? "Signing in did not work. Try again." });
    const code = new URL(address).searchParams.get("code") ?? "";
    this.#keep(await this.#ask({ grant_type: "authorization_code", code, redirect_uri: attempt.redirect, code_verifier: attempt.verifier }, random()));
    return attempt.from || here.href;
  }

  /** An access token that still works, or null when nobody is signed in. `stale` is one that was just refused. */
  async token(stale?: string): Promise<string | null> {
    const now = this.#read();
    if (!now) return null;
    if (now.access !== stale && now.until > Date.now() + 20_000) return now.access;
    this.#refreshing ??= this.#refresh(now.refresh).finally(() => (this.#refreshing = null));
    return this.#refreshing;
  }

  async signOut(): Promise<void> {
    const now = this.#read();
    this.#forget();
    if (!now) return;
    // Out here whatever the network says. Harbor ends the sign-in by itself in time.
    await this.#post("/v1/oauth/revoke", { token: now.refresh }).catch(() => {});
  }

  async #refresh(refresh: string): Promise<string | null> {
    const once = async () => {
      // Another tab may have been first, and a refresh token must never be used twice.
      const now = this.#read();
      if (!now) return null;
      if (now.refresh !== refresh) return now.access;
      try {
        const made = await this.#ask({ grant_type: "refresh_token", refresh_token: refresh }, now.visit);
        this.#keep(made);
        return made.access;
      } catch (error) {
        if (error instanceof HarborError && (error.status === 400 || error.status === 401)) {
          this.#forget();
          return null;
        }
        throw error;
      }
    };
    const locks = typeof navigator === "undefined" ? undefined : navigator.locks;
    return locks ? await locks.request(this.#name, once) : await once();
  }

  async #ask(fields: Record<string, string>, visit: string): Promise<Tokens> {
    let response: Response;
    try {
      // Sent once: a repeat of a code or a refresh token looks like a thief to Harbor.
      response = await this.#post("/v1/oauth/token", fields);
    } catch {
      throw new HarborError({ type: "offline", detail: "Harbor could not be reached. Check your connection and try again." });
    }
    const body = (await response.json().catch(() => null)) as Record<string, unknown> | null;
    if (!response.ok || !body) throw problemIn(body, response);
    return {
      access: String(body.access_token),
      refresh: String(body.refresh_token),
      until: Date.now() + Number(body.expires_in) * 1000,
      scopes: String(body.scope).split(" ").filter(Boolean),
      visit,
    };
  }

  #post(path: string, fields: Record<string, string>): Promise<Response> {
    const body = new URLSearchParams({ client_id: this.#options.key, ...fields });
    return (this.#options.fetch ?? fetch)(new URL(path, this.#options.url), { method: "POST", body, credentials: "omit" });
  }

  #read(): Tokens | null {
    try {
      return JSON.parse(this.#store.getItem(this.#name) ?? "null") as Tokens | null;
    } catch {
      return null;
    }
  }

  #keep(tokens: Tokens): void {
    this.#store.setItem(this.#name, JSON.stringify(tokens));
    this.#tell();
  }

  #forget(): void {
    this.#store.removeItem(this.#name);
    this.#tell();
  }

  #tell(): void {
    for (const tell of this.#told) tell();
  }
}
