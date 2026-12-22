import createClient, { type Client } from "openapi-fetch";
import { HarborError, problemIn } from "./errors.ts";
import type { components, paths } from "./schema.d.ts";
import { SignIn, type Store } from "./sign-in.ts";
import { type Fetch, type Retry, steady } from "./steady.ts";

export { HarborError, type Problem } from "./errors.ts";
export { SignIn, memory, type Store } from "./sign-in.ts";
export type { Retry } from "./steady.ts";
export type { components, paths } from "./schema.d.ts";

/** The types of the API by name, such as `Schemas["Class"]`. */
export type Schemas = components["schemas"];

type Reply<T> = { data?: T; error?: unknown; response: Response };

/** What was asked for, or a HarborError. `await ask(harbor.api.GET("/v1/me"))` */
export async function ask<T>(reply: Promise<Reply<T>>): Promise<T> {
  const { data, error, response } = await reply;
  if (!response.ok) throw problemIn(error, response);
  return data as T;
}

type Common = {
  /** The address of your Harbor, such as `https://harbor.example.com`. */
  url: string;
  retry?: Retry;
  /** In place of the global `fetch`. */
  fetch?: typeof fetch;
};

export type HarborOptions = Common & {
  /** The app's publishable key, which begins with `hbp_`. */
  key: string;
  /** Where members come back to after signing in: one of the app's redirect addresses. */
  redirect?: string;
  /** What to ask a member for. Everything the app may ask for when left out. */
  scopes?: string[];
  /** Where to keep a member's sign-in. `localStorage` when left out. */
  store?: Store;
};

export type Harbor = {
  readonly url: string;
  readonly key: string;
  /** Every route, with its types. */
  readonly api: Client<paths>;
  readonly signIn: SignIn;
};

function base(url: string): string {
  const at = new URL(url);
  if (at.protocol !== "https:" && !["localhost", "127.0.0.1", "[::1]"].includes(at.hostname)) {
    throw new HarborError({ type: "not_https", detail: "The address of Harbor has to start with https." });
  }
  return at.origin;
}

function send(options: Common): Fetch {
  const own = options.fetch ?? ((...a: Parameters<typeof fetch>) => fetch(...a));
  return steady((request) => own(request), options.retry);
}

/** For a website or an app: what the club shows everybody, and a member who signs in. */
export function createHarbor(options: HarborOptions): Harbor {
  if (!options.key.startsWith("hbp_")) {
    throw new HarborError({ type: "wrong_key", detail: "Use the app's publishable key, which begins with hbp_. A secret key must never be in a page." });
  }
  const url = base(options.url);
  const signIn = new SignIn({ ...options, url });
  const plain = send(options);
  const own: Fetch = async (request) => {
    const path = new URL(request.url).pathname;
    if (path.startsWith("/v1/public/")) request.headers.set("x-harbor-key", options.key);
    if (path !== "/v1/me" && !path.startsWith("/v1/me/")) return plain(request);
    const token = await signIn.token();
    if (!token) throw new HarborError({ type: "signed_out", status: 401, detail: "Sign in first." });
    const again = request.clone();
    // The same key both times, so a change that did get through is not made again.
    if (request.method !== "GET" && !request.headers.has("idempotency-key")) {
      const key = crypto.randomUUID();
      request.headers.set("idempotency-key", key);
      again.headers.set("idempotency-key", key);
    }
    request.headers.set("authorization", `Bearer ${token}`);
    const response = await plain(request);
    if (response.status !== 401) return response;
    const next = await signIn.token(token);
    if (!next) return response;
    again.headers.set("authorization", `Bearer ${next}`);
    return plain(again);
  };
  return { url, key: options.key, signIn, api: createClient<paths>({ baseUrl: url, fetch: own, credentials: "omit" }) };
}

export type HarborServerOptions = Common & {
  /** A secret key from Harbor, under Settings. Keep it on the server. */
  secretKey: string;
};

/** For a server, with a secret key. It refuses to run in a browser. */
export function createHarborServer(options: HarborServerOptions): { readonly url: string; readonly api: Client<paths> } {
  if (typeof window !== "undefined" && typeof window.document !== "undefined") {
    throw new HarborError({ type: "secret_in_browser", detail: "A secret key must never be in a page. Use createHarbor with the publishable key." });
  }
  const url = base(options.url);
  return { url, api: createClient<paths>({ baseUrl: url, fetch: send(options), headers: { "x-api-key": options.secretKey } }) };
}

/**
 * What `HarborProvider` takes as `initial`: the clubs, and one club's plans and week, read on your server
 * so the first page already shows them. Everything in it is public.
 */
export async function loadPublic(harbor: Harbor, what: { clubId?: string; plans?: boolean; schedule?: boolean } = {}): Promise<Record<string, unknown>> {
  const clubs = await ask(harbor.api.GET("/v1/public/clubs"));
  const club_id = what.clubId ?? clubs[0]?.id;
  const all: Record<string, unknown> = { clubs };
  if (club_id && what.plans) all[`plans:${club_id}`] = await ask(harbor.api.GET("/v1/public/plans", { params: { query: { club_id } } }));
  if (club_id && what.schedule) all[`schedule:${club_id}::`] = await ask(harbor.api.GET("/v1/public/schedule", { params: { query: { club_id } } }));
  return all;
}
