import { type Harbor, ask } from "@harborforclubs/client";
import type { Told } from "./store.ts";

export type Reply<T> = { data?: T; error?: unknown; response: Response };

/** An answer of Harbor with the time it was true. */
export async function told<T>(reply: Promise<Reply<T>>): Promise<Told<T>> {
  const it = await reply;
  return { data: await ask(Promise.resolve(it)), asOf: it.response.headers.get("harbor-as-of") ?? undefined };
}

export const listClubs = (h: Harbor) => told(h.api.GET("/v1/public/clubs"));
