import { type ReactNode, useEffect, useState } from "react";
import { Failure } from "../api";
import { Button } from "./button";

/** True once something has taken three seconds. */
export function useSlow(waits: boolean) {
  const [slow, setSlow] = useState(false);
  useEffect(() => { setSlow(false); if (!waits) return; const t = setTimeout(() => setSlow(true), 3000); return () => clearTimeout(t); }, [waits]);
  return slow;
}

/**
 * What stands in the place of the content when there is none, each with the one thing to do.
 * `error` decides between offline, not allowed and failed. Without one it is "nothing there" or "nothing found".
 */
export function State({ error, again, title, children, action }: { error?: unknown; again?: () => void; title?: string; children?: ReactNode; action?: ReactNode }) {
  const offline = Boolean(error) && !navigator.onLine, refused = error instanceof Failure && error.status === 403;
  const says: [string, ReactNode, ReactNode] = offline ? ["You are offline", "It loads by itself once there is a connection.", undefined]
    : refused ? ["Your role does not include this", "An administrator can give it to you.", undefined]
    : error ? ["This did not load", error instanceof Error ? error.message : undefined, again && <Button onClick={again}>Try again</Button>]
    : [title ?? "Nothing here yet", children, action];
  useEffect(() => { if (!offline || !again) return; window.addEventListener("online", again); return () => window.removeEventListener("online", again); }, [offline, again]);
  return <div className="state" role={error ? "alert" : "status"}><h2>{says[0]}</h2>{says[1] && <p>{says[1]}</p>}{says[2]}</div>;
}

/** Said beside what waits, never in its place. */
export const Slow = ({ waits }: { waits: boolean }) => (useSlow(waits) ? <p className="slow" role="status">This takes longer than usual.</p> : null);

/** A word that is not known yet, as wide as it will be. */
export const Bone = ({ width = "8ch" }: { width?: number | string }) => <i className="bone" style={{ width }} aria-hidden="true" />;
