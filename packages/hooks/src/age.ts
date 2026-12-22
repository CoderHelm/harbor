import type { HarborError } from "@harborforclubs/client";
import { useInside, useOnline } from "./provider.ts";

/** Older than this is worth saying. */
const OLD = 5 * 60_000;

/** What to say above something that could not be asked for again, or that is a copy from a while ago. Null when all is well. */
export function useAge(of: { asOf?: string; error?: HarborError }): string | null {
  const { words, write, tell } = useInside();
  const online = useOnline();
  const at = of.asOf ? Date.parse(of.asOf) : undefined;
  const old = at !== undefined && Date.now() - at > OLD;
  const offline = !online || of.error?.type === "offline";
  if (!offline && !of.error && !old) return null;
  const why = offline ? words.offline : of.error ? tell(of.error) : "";
  return [why, at !== undefined && words.asItWas(write.moment(at))].filter(Boolean).join(" ");
}
