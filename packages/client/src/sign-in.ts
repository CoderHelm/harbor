import { type Crypto, type DeviceKey, browserKey, bytes, proof, thumbprint, url64, webCrypto } from "./device.ts";
import { HarborError, problemIn } from "./errors.ts";

/** Where tokens are kept. The browser's `localStorage` fits, and so does a phone's secure storage, which answers with promises. */
export type Store = {
  getItem(key: string): string | null | Promise<string | null>;
  setItem(key: string, value: string): void | Promise<void>;
  removeItem(key: string): void | Promise<void>;
};

export type SignInOptions = {
  url: string;
  /** The app's publishable key, which begins with `hbp_`. */
  key: string;
  /** Where Harbor sends the member back to. One of the app's redirect addresses, letter by letter. */
  redirect?: string;
  /** What to ask the member for. Everything the app may ask for when left out. */
  scopes?: string[];
  /** `localStorage` when left out, or memory where there is none. */
  store?: Store;
  /** Where a sign-in that has begun is kept until the member is back. `sessionStorage` when left out. */
  attempts?: Store;
  /**
   * The key tokens are tied to. In a browser one is made when left out. A phone app gives one from
   * the phone's own key store. `false` for tokens that are tied to nothing.
   */
  device?: DeviceKey | false;
  /**
   * For a phone app: opens the page in the system's sign-in browser, and answers with the address it
   * came back to, or null when the member closed it. `start` then finishes the sign-in by itself.
   */
  open?: (address: string, redirect: string) => Promise<string | null>;
  /** Where there is no `crypto.subtle`. */
  crypto?: Crypto;
  fetch?: typeof fetch;
};

type Tokens = { access: string; refresh: string; until: number; scopes: string[]; visit: string; tied?: boolean; cameOver?: number };
type Attempt = { verifier: string; state: string; from: string; redirect: string };
type Start = {
  redirect?: string;
  from?: string;
  /** Asks the member to prove who they are once more, after an answer of `prove_again`. */
  again?: boolean;
};

/** Keeps things until the page goes. */
export function memory(): Store & { getItem(key: string): string | null } {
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

/** Whether two addresses are the same Harbor. The names of this machine are all one place. */
function same(a: string, b: string): boolean {
  const plain = (address: string) => {
    const at = new URL(address);
    return ["127.0.0.1", "[::1]"].includes(at.hostname) ? at.origin.replace(at.hostname, "localhost") : at.origin;
  };
  try {
    return plain(a) === plain(b);
  } catch {
    return false;
  }
}

/** Signing a member in on Harbor's own page: OAuth 2.1 with PKCE. No password or code is ever typed in the app. */
export class SignIn {
  readonly #options: SignInOptions;
  readonly #store: Store;
  readonly #crypto: Crypto;
  readonly #name: string;
  readonly #told = new Set<() => void>();
  readonly #slow: Promise<void> | null = null;
  #kept: string | null = null;
  #attempts: Store | undefined;
  #device: Promise<DeviceKey | null> | null = null;
  #nonce: string | null = null;
  #refreshing: Promise<string | null> | null = null;
  #coming: Promise<boolean> | null = null;

  constructor(options: SignInOptions) {
    this.#options = options;
    this.#store = options.store ?? browser("localStorage");
    this.#crypto = options.crypto ?? webCrypto;
    this.#name = `harbor.${options.key}`;
    this.#attempts = options.attempts ?? (options.open ? memory() : undefined);
    const first = this.#store.getItem(this.#name);
    if (first instanceof Promise) {
      this.#slow = first.then(
        (kept) => {
          this.#kept ??= kept;
          this.#tell();
        },
        () => {},
      );
    }
    // Signing out in one tab signs out the others.
    if (typeof window !== "undefined" && typeof window.addEventListener === "function" && !options.store) {
      window.addEventListener("storage", (e) => {
        if (e.key === this.#name || e.key === null) this.#tell();
      });
    }
  }

  /** Done when it is known whether somebody is signed in. Needed only for a store that answers with promises. */
  ready(): Promise<void> {
    return this.#slow ?? Promise.resolve();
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

  /** Harbor's own page where members see and change how they sign in. In a phone app, open it in the system's browser. */
  get page(): string {
    return new URL("/v1/oauth/my-sign-in", this.#options.url).href;
  }

  /** The key this sign-in is tied to, for signing an entry code. Null when it is tied to none, or nobody is signed in. */
  async device(): Promise<DeviceKey | null> {
    await this.ready();
    return this.#read()?.tied ? this.#key() : null;
  }

  /** Calls you when somebody signs in or out. Gives back a function that stops it. */
  watch(tell: () => void): () => void {
    this.#told.add(tell);
    return () => void this.#told.delete(tell);
  }

  /** The address of the sign-in page for one attempt, which `finish` completes. */
  async address(options: Start = {}): Promise<string> {
    const redirect = options.redirect ?? this.#options.redirect;
    if (!redirect) throw new HarborError({ type: "no_redirect", detail: "Set `redirect` to one of the app's redirect addresses." });
    const attempt: Attempt = { verifier: this.#random(), state: this.#random(), from: options.from ?? "", redirect };
    await this.#tab().setItem(`${this.#name}.attempt`, JSON.stringify(attempt));
    const challenge = url64(await this.#crypto.digest(bytes(attempt.verifier)));
    const to = new URL("/v1/oauth/authorize", this.#options.url);
    const all = { response_type: "code", client_id: this.#options.key, redirect_uri: redirect, code_challenge: challenge, code_challenge_method: "S256", state: attempt.state };
    for (const [name, value] of Object.entries(all)) to.searchParams.set(name, value);
    if (this.#options.scopes) to.searchParams.set("scope", this.#options.scopes.join(" "));
    if (options.again) to.searchParams.set("prompt", "login");
    const device = await this.#key();
    if (device) to.searchParams.set("dpop_jkt", await thumbprint(device, this.#crypto));
    return to.href;
  }

  /**
   * Sends the member to the sign-in page. In a browser the page goes away, and `finish` gives back `from`
   * or the page they were on. With `open` it waits, and answers whether somebody signed in.
   */
  async start(options: Start = {}): Promise<boolean> {
    const { open } = this.#options;
    if (!open) {
      window.location.assign(await this.address({ from: window.location.href, ...options }));
      return false;
    }
    const back = await open(await this.address(options), options.redirect ?? this.#options.redirect ?? "");
    return back !== null && (await this.finish(back)) !== null;
  }

  /**
   * Finishes a sign-in when the page was opened by coming back from one. Gives back the page the member
   * was on before, or null when this was an ordinary visit. Run it once when the page loads.
   */
  async finish(address: string = window.location.href): Promise<string | null> {
    const here = new URL(address);
    const get = (name: string) => here.searchParams.get(name);
    const [state, code, error, why, from] = [get("state"), get("code"), get("error"), get("error_description"), get("iss")];
    const tab = this.#tab();
    const kept = await tab.getItem(`${this.#name}.attempt`);
    if (!state || !kept) return null;
    const attempt = JSON.parse(kept) as Attempt;
    // Not the answer to what this browser asked, so it is not looked at.
    if (attempt.state !== state) return null;
    await tab.removeItem(`${this.#name}.attempt`);
    for (const name of ["code", "state", "iss", "error", "error_description"]) here.searchParams.delete(name);
    if (typeof window !== "undefined" && window.location?.href === address) window.history.replaceState(window.history.state, "", here.href);
    if (from && !same(from, this.#options.url)) throw new HarborError({ type: "wrong_issuer", detail: "This answer came from another Harbor. Try again." });
    if (error) throw new HarborError({ type: error, detail: why ?? "Signing in did not work. Try again." });
    const visit = this.#random();
    await this.#keep(await this.#ask({ grant_type: "authorization_code", code: code ?? "", redirect_uri: attempt.redirect, code_verifier: attempt.verifier }, visit, true));
    return attempt.from || here.href;
  }

  /**
   * For the club's own app while the club still uses another system. Give what that system gave the app when the member
   * signed in there, each time the app is opened. The member types nothing, and the sign-in is good for entry and bookings.
   * Answers whether somebody is signed in. When not, `start` lets them sign in with Harbor.
   */
  comeOver(theirs: { name: string; token: string; connection?: string }): Promise<boolean> {
    return (this.#coming ??= this.#comeOver(theirs).finally(() => (this.#coming = null)));
  }

  async #comeOver(theirs: { name: string; token: string; connection?: string }): Promise<boolean> {
    await this.ready();
    const now = this.#read();
    // Once a day is enough, and whoever signed in by themselves has more than this gives.
    if (now && Date.now() - (now.cameOver ?? Infinity) < 86_400_000) return true;
    const fields: Record<string, string> = {
      grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
      subject_token_type: "urn:harbor:token-type:current-system",
      subject_name: theirs.name,
      subject_token: theirs.token,
    };
    if (theirs.connection) fields.audience = theirs.connection;
    try {
      const made = await this.#ask(fields, now?.visit ?? this.#random(), true);
      await this.#keep({ ...made, cameOver: Date.now() });
    } catch (error) {
      if (!(error instanceof HarborError)) throw error;
      // What they have goes on working until it ends.
    }
    return this.signedIn;
  }

  /** An access token that still works, or null when nobody is signed in. `stale` is one that was just refused. */
  async token(stale?: string): Promise<string | null> {
    await this.ready();
    const now = this.#read();
    if (!now) return null;
    if (now.access !== stale && now.until > Date.now() + 20_000) return now.access;
    this.#refreshing ??= this.#refresh(now.refresh).finally(() => (this.#refreshing = null));
    return this.#refreshing;
  }

  /** Sends a request as the member, with a proof when the tokens are tied to a key. */
  async send(request: Request, fetch: (request: Request) => Promise<Response>): Promise<Response> {
    let token = await this.token();
    for (let left = 2; ; left--) {
      if (!token) throw new HarborError({ type: "signed_out", status: 401, detail: "Sign in first." });
      const now = request.clone();
      const device = this.#read()?.tied ? await this.#key() : null;
      now.headers.set("authorization", `${device ? "DPoP" : "Bearer"} ${token}`);
      if (device) now.headers.set("dpop", await proof(device, this.#crypto, { method: request.method, url: request.url, token, nonce: this.#nonce }));
      const response = await fetch(now);
      this.#hear(response);
      if (response.status !== 401 || left === 0) return response;
      if (response.headers.get("www-authenticate")?.includes("use_dpop_nonce")) continue;
      token = await this.token(token);
      if (!token) return response;
    }
  }

  async signOut(): Promise<void> {
    await this.ready();
    const now = this.#read();
    await this.#forget();
    if (!now) return;
    // Out here whatever the network says. Harbor ends the sign-in by itself in time.
    await this.#post("/v1/oauth/revoke", { token: now.refresh }).catch(() => {});
  }

  async #refresh(refresh: string): Promise<string | null> {
    const once = async () => {
      // Another tab may have been first.
      const now = this.#read();
      if (!now) return null;
      if (now.refresh !== refresh) return now.access;
      try {
        const made = await this.#ask({ grant_type: "refresh_token", refresh_token: refresh }, now.visit, now.tied === true);
        await this.#keep(now.cameOver === undefined ? made : { ...made, cameOver: now.cameOver });
        return made.access;
      } catch (error) {
        if (error instanceof HarborError && (error.status === 400 || error.status === 401)) {
          await this.#forget();
          return null;
        }
        throw error;
      }
    };
    const locks = typeof navigator === "undefined" ? undefined : navigator.locks;
    return locks ? await locks.request(this.#name, once) : await once();
  }

  async #ask(fields: Record<string, string>, visit: string, tie: boolean): Promise<Tokens> {
    let response: Response;
    let body: Record<string, unknown> | null;
    for (let left = 2; ; left--) {
      const device = tie ? await this.#key() : null;
      const url = new URL("/v1/oauth/token", this.#options.url).href;
      const headers: Record<string, string> = device ? { dpop: await proof(device, this.#crypto, { method: "POST", url, nonce: this.#nonce }) } : {};
      try {
        response = await this.#post("/v1/oauth/token", fields, headers);
      } catch {
        throw new HarborError({ type: "offline", detail: "Harbor could not be reached. Check your connection and try again." });
      }
      this.#hear(response);
      body = (await response.json().catch(() => null)) as Record<string, unknown> | null;
      if (!device || left === 0) break;
      if (body?.error === "use_dpop_nonce") continue;
      // This Harbor cannot tie tokens to a key yet.
      if (body?.error === "address_needed" && fields.code !== undefined) tie = false;
      else break;
    }
    if (!response.ok || !body) throw problemIn(body, response);
    return {
      access: String(body.access_token),
      refresh: String(body.refresh_token),
      until: Date.now() + Number(body.expires_in) * 1000,
      scopes: String(body.scope).split(" ").filter(Boolean),
      visit,
      tied: body.token_type === "DPoP",
    };
  }

  #post(path: string, fields: Record<string, string>, headers: Record<string, string> = {}): Promise<Response> {
    const body = new URLSearchParams({ client_id: this.#options.key, ...fields });
    return (this.#options.fetch ?? fetch)(new URL(path, this.#options.url), { method: "POST", body, headers, credentials: "omit" });
  }

  #hear(response: Response): void {
    this.#nonce = response.headers.get("dpop-nonce") ?? this.#nonce;
  }

  #key(): Promise<DeviceKey | null> {
    const { device } = this.#options;
    this.#device ??= device === undefined ? browserKey(this.#name) : Promise.resolve(device || null);
    return this.#device;
  }

  #random(): string {
    return url64(this.#crypto.getRandomValues(new Uint8Array(32)));
  }

  #tab(): Store {
    this.#attempts ??= browser("sessionStorage");
    return this.#attempts;
  }

  #read(): Tokens | null {
    try {
      const kept = this.#slow ? this.#kept : this.#store.getItem(this.#name);
      return JSON.parse((kept as string | null) ?? "null") as Tokens | null;
    } catch {
      return null;
    }
  }

  async #keep(tokens: Tokens): Promise<void> {
    this.#kept = JSON.stringify(tokens);
    await this.#store.setItem(this.#name, this.#kept);
    this.#tell();
  }

  async #forget(): Promise<void> {
    this.#kept = null;
    await this.#store.removeItem(this.#name);
    this.#tell();
  }

  #tell(): void {
    for (const tell of this.#told) tell();
  }
}
