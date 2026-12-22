import { QueryClient } from "@tanstack/react-query";
import createClient from "openapi-fetch";
import type { components, paths } from "./schema";

export type Schemas = components["schemas"];

const client = createClient<paths>({ baseUrl: window.location.origin, headers: { "x-harbor-request": "1" } });
export default client;

/** A failure in words a person can act on. */
export class Failure extends Error {
  constructor(message: string, readonly status: number, readonly field?: string | null) {
    super(message);
  }
}

type Reply<T> = { data?: T; error?: unknown; response: Response };

/** The answer, or a Failure. */
export async function ask<T>(request: Promise<Reply<T>>): Promise<T> {
  let reply: Reply<T>;
  try {
    reply = await request;
  } catch {
    throw new Failure("Harbor could not be reached. Check your connection and try again.", 0);
  }
  if (reply.response.ok) return reply.data as T;
  const problem = (reply.error ?? {}) as Partial<Schemas["Problem"]>;
  throw new Failure(problem.detail ?? "Something went wrong. Try again.", reply.response.status, problem.field);
}

/** One key for one intention, so pressing twice or a retry never does it twice. */
export const once = () => ({ "idempotency-key": crypto.randomUUID() });

export const queries = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 15_000,
      retry: (count, error) => count < 2 && !(error instanceof Failure && error.status >= 400 && error.status < 500),
    },
  },
});
