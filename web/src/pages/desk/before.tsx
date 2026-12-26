import { useQueries } from "@tanstack/react-query";
import { Link } from "react-router";
import api, { ask } from "../../api";
import { useMay } from "../../session";

/** Papers and messages a club once wrote as content. The link is there only while there are any. */
export function Before({ kinds, children }: { kinds: string[]; children: string }) {
  const enabled = useMay("content.read");
  const all = useQueries({ queries: kinds.map((kind) => ({ queryKey: ["content", "before", kind], enabled, staleTime: Infinity, retry: false, queryFn: () => ask(api.GET("/v1/content", { params: { query: { kind, limit: 1 } } })) })) });
  const first = kinds.find((_, n) => all[n]?.data?.items.length);
  return first ? <p className="before"><Link className="link" to={`/kept/${first}`}>{children}</Link></p> : null;
}
