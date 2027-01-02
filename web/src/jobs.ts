import { type QueryClient, useQuery } from "@tanstack/react-query";
import { read } from "./api";

/** Longer work somebody asked for, as the server gives it. */
export type Work = {
  id: string; kind: string; name: string; state: "waiting" | "running" | "done" | "failed"; done: number; /** Rows it could not be done to. */ failed: number; total: number | null; problem: string | null;
  clubs_left_out: number; created_at: string; finished_at: string | null; file: string | null; fetched: boolean;
};

export const going = (w: Work) => w.state === "waiting" || w.state === "running";
/** What still needs its person: a file nobody took, or a failure nobody put away. */
export const wants = (w: Work) => w.state === "failed" || (w.state === "done" && w.failed > 0) || (Boolean(w.file) && !w.fetched);

/** One's own work. It is asked for again and again only while something is going on. */
export const useWork = () => {
  const q = useQuery({ queryKey: ["jobs"], queryFn: () => read<Work[]>("/v1/jobs"), staleTime: 60_000, retry: false, refetchInterval: (q) => (Array.isArray(q.state.data) && q.state.data.some(going) ? 2500 : false) });
  return { ...q, work: Array.isArray(q.data) ? q.data : [] };
};
export const lookAgain = (client: QueryClient) => client.invalidateQueries({ queryKey: ["jobs"] });
