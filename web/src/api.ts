import { MutationCache, QueryClient } from "@tanstack/react-query";
import createClient from "openapi-fetch";
import type { components, paths } from "./schema";
import { fetch } from "./release";
import { unused } from "./use";

export type Schemas = components["schemas"];

const client = createClient<paths>({ baseUrl: window.location.origin, fetch, headers: { "x-harbor-request": "1" } });
// A page that loads by itself does not count as someone using it, or a forgotten screen would never lock.
client.use({ onRequest: ({ request }) => { if (unused() > 60_000) request.headers.set("x-harbor-quiet", "1"); } });
export default client;

/** A failure in words a person can act on. */
export class Failure extends Error {
  constructor(message: string, readonly status: number, readonly field?: string | null, readonly kind?: string, /** Seconds until another try is worth it, when Harbor said so. */ readonly after?: number, /** What fills the room at that time. */ readonly blocked?: Schemas["BlockedBy"] | null) {
    super(message);
  }
}

/**
 * Whether the key of a change cannot be sent again. Only then, and after a success, does the next press get a new one.
 * So it is when a club still works in another system and that one said no: the same key would only bring back its no.
 * A change that Harbor refused leaves nothing behind, so its key is still good. And no other failure says whether an
 * earlier try went through: its answer may have been lost, and this one turned away before Harbor saw it.
 */
export const spent = (e: unknown) => e instanceof Failure && (e.kind === "key_reused" || (e.status === 202 && e.kind === "refused"));

/** During an update a new page can meet the server of before. It knows some addresses for another method only, and others not at all. */
export const unknown = (e: unknown) => e instanceof Failure && (e.status === 405 || (e.status === 404 && !e.kind));

/** Too much at once, in Harbor or in front of it. */
const crowded = (status: number) => status === 429 || status === 502 || status === 503 || status === 504;

export type Reply<T> = { data?: T; error?: unknown; response: Response };

/** A club may still work in another system, which was asked and has not answered. Then nobody knows yet, and it is not a no. */
function stillOpen(data: unknown) {
  // What staff asked for names what it is about, and what a member asked for names its result.
  const all = ([data].flat() as { about_id?: string; result_id?: string; state?: string; detail?: string | null }[]).filter((r) => r?.about_id ?? r?.result_id);
  const said = all.find((r) => r.state !== "done") ?? all[0];
  if (!said) return;
  // Done there is no failure either, but there is nothing here to show for it yet.
  const kind = said.state === "done" ? "done_there" : said.state === "refused" ? "refused" : "still_checking";
  throw new Failure(said.detail ?? "We are checking whether this went through. Please do not do it again yet.", 202, null, kind);
}

/** What Harbor did itself. A request to the club's current system is told as a Failure, so no page takes it for the thing it asked for. */
type Made<T> = T extends { about_id: string; not_told: boolean } ? never : T;

/** The answer, or a Failure. */
export async function ask<T>(request: Promise<Reply<T>>): Promise<Made<T>> {
  let reply: Reply<T>;
  try {
    reply = await request;
  } catch {
    throw new Failure("Harbor could not be reached. Check your connection and try again.", 0);
  }
  if (reply.response.status === 202) stillOpen(reply.data);
  if (reply.response.ok) return reply.data as Made<T>;
  const problem = (reply.error ?? {}) as Partial<Schemas["Problem"]>;
  if (problem.type === "locked" || problem.type === "signed_out" || problem.type === "checking") window.dispatchEvent(new CustomEvent("harbor-door", { detail: problem.type }));
  if (problem.type === "key_reused") problem.detail = "An earlier try went through, with other details than these. Look at what was saved before you do this too.";
  const { status, headers } = reply.response;
  // The firewall in front of Harbor answers with a page and not with words of ours.
  const why = crowded(status) ? "Harbor is busy right now. Try again in a moment." : status === 403 ? "The firewall blocked this request. If it happens again, ask your administrator to check the firewall." : "Something went wrong. Try again.";
  throw new Failure(problem.detail ?? why, status, problem.field, problem.type, Number(headers.get("retry-after")) || undefined, problem.blocked_by);
}

let prove: (() => Promise<boolean>) | undefined;
/** The part of the page that asks someone to show who they are. */
export const provesWith = (way: typeof prove) => { prove = way; };

/** For the most serious actions. Harbor may want a fresh sign in first, and then the same is sent once more. */
export async function proved<T>(send: () => Promise<T>): Promise<T> {
  try {
    return await send();
  } catch (e) {
    if (!(e instanceof Failure && e.kind === "prove_again" && prove)) throw e;
    if (!(await prove())) throw new Failure("Nothing was changed. This needs a fresh sign in.", 403);
    return send();
  }
}
/** The same for a request to an address of the schema. */
export const sure = <T>(request: () => Promise<Reply<T>>): Promise<Made<T>> => proved(() => ask(request()));

/** One key for one intention, so pressing twice or a retry never does it twice. */
export const once = (): Key => ({ "idempotency-key": crypto.randomUUID() });
/** The same without a place to keep it, for what can be done to this version of a record a single time. */
export const onceFor = (id: string, version: number): Key => ({ "idempotency-key": `${id}-${version}` });
export type Key = { "idempotency-key": string };

export const queries: QueryClient = new QueryClient({
  // Any change may finish a step of setting up Harbor. Only a page that shows the steps asks for them again.
  mutationCache: new MutationCache({ onSuccess: () => void queries.invalidateQueries({ queryKey: ["setup"] }) }),
  defaultOptions: {
    queries: {
      staleTime: 15_000,
      retry: (count, error) => (error instanceof Failure && (error.kind === "checking" || error.kind === "older") ? count < 20 : count < 2 && !(error instanceof Failure && error.status >= 400 && error.status < 500 && !(error.status === 429 && !error.kind))),
      // Not all at the same moment, or a crowd comes back as a crowd.
      retryDelay: (count, error) => ((error instanceof Failure && error.after) || 2 ** count) * 1000 * (1 + Math.random() / 2),
    },
    // A change is only ever sent again by a person.
    mutations: { retry: false },
  },
});

/** Asks an address that has no types yet, with the same failures as `ask`. */
export async function read<T>(path: string, query: Record<string, string | number | string[] | undefined> = {}, body?: unknown, method = body === undefined ? "GET" : "POST", headers: Record<string, string> = {}): Promise<T> {
  const q = new URLSearchParams();
  for (const [name, value] of Object.entries(query)) for (const v of Array.isArray(value) ? value : [value]) if (v !== undefined && v !== "") q.append(name, String(v));
  const sent = fetch(`${path}${q.size ? `?${q}` : ""}`, { method, body: body === undefined ? undefined : JSON.stringify(body), headers: { "x-harbor-request": "1", ...(body === undefined ? {} : { "content-type": "application/json" }), ...headers } });
  return ask(sent.then(async (response) => { const said = (await response.json().catch(() => undefined)) as T; return response.ok ? { data: said, response } : { error: said, response }; }));
}
