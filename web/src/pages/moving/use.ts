import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import api, { ask, Failure, type Key, type Schemas } from "../../api";
import { useKept } from "../../kept";
import { clock, moment } from "../../format";

export type Move = Schemas["Move"];
export type Turn = Schemas["Turn"];

/** Harbor reads its own data for this, so everything on the page of a move may have changed after a change. */
const touched = ["moves", "move", "imports", "feeds", "run-by", "clubs"];

/** One change of a move. When the answer was lost, pressing again sends the same key, so it never happens twice. */
export function useDo<V = void, T = unknown>(run: (value: V, key: Key) => Promise<T>, done?: (made: T, value: V) => void) {
  const client = useQueryClient();
  return useKept(run, (made: T, value: V) => {
    for (const k of touched) client.invalidateQueries({ queryKey: [k] });
    done?.(made, value);
  });
}

/** A time of today needs no date. */
export const when = (text: string) => (new Date(text).toDateString() === new Date().toDateString() ? `Today, ${clock(text)}` : moment(text));

export const match = (version: number) => ({ "if-match": `"${version}"` });

const turning = (m: Move) => m.turns.some((t) => ["switching", "returning"].includes(t.state));
export const useMoves = () => useQuery({ queryKey: ["moves"], queryFn: () => ask(api.GET("/v1/moves")), refetchInterval: (q) => (q.state.data?.some(turning) ? 2000 : false) });
/** A move, looked at more often while a switch is under way. The rest of its pages is read again once a switch has come further. */
export function useMove(id: string) {
  const client = useQueryClient();
  const q = useQuery({ queryKey: ["move", id], queryFn: () => ask(api.GET("/v1/moves/{id}", { params: { path: { id } } })), refetchInterval: (q) => (q.state.data && turning(q.state.data) ? 1500 : q.state.data && q.state.status === "error" ? 5000 : 60_000) });
  const now = q.data?.turns.map((t) => `${t.id} ${t.state}`).join();
  const before = useRef(now);
  useEffect(() => {
    if (before.current !== undefined && now !== undefined && before.current !== now) {
      client.invalidateQueries({ predicate: ({ queryKey: [first, of, part] }) => (first === "move" && of === id && part !== undefined) || first === "run-by" || first === "clubs" });
    }
    before.current = now;
  }, [client, id, now]);
  return q;
}

/** What is said while something is under way. Without news of it nobody is promised a few seconds. */
export const wait = (lost?: boolean) => (lost ? "How far it is cannot be read right now. It is done as a whole or not at all, so nothing is left half changed." : "This takes a few seconds. You can leave this page.");
export const underWay = (state: string, lost?: boolean) => (!lost ? turnWords[state] : state === "switching" ? "The switch was started" : state === "returning" ? "Going back was started" : turnWords[state]);

/** Where a step is worked on. */
const views: Record<string, string> = { collect: "/ask", match: "/files", check: "/files", trial: "/files", look: "/look", current: "/files", billing: "/billing", rehearse: "/switch", switch: "/switch", close: "/after" };
export const viewOf = (move: string, step: string) => (step === "prices" ? "/prices/new-members" : `/move/club/${move}${views[step] ?? ""}`);

export const stateWords: Record<string, string> = { preparing: "Getting ready", switched: "Run by Harbor", closed: "Moved", dropped: "Given up" };
export const turnWords: Record<string, string> = { switching: "Switching", switched: "Run by Harbor", returning: "Going back", back: "Went back", stopped: "Stopped", closed: "Moved" };
export const failure = (error: unknown, field: string) => (error instanceof Failure && error.field === field ? error.message : undefined);
/** A failure that no field of the form shows. */
export const other = (error: unknown, ...fields: string[]) => (error && !(error instanceof Failure && error.field && fields.includes(error.field)) ? error : undefined);
