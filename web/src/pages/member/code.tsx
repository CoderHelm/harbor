import { useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import type { Schemas } from "../../api";
import { phone } from "../../beside";
import { Failed } from "../../ui";
import { call, said, useMe, useMemberships } from "./data";
import { Waits } from "./parts";

const states: Record<string, string> = { active: "active", frozen: "frozen", pending: "not started yet" };

/** The code for the door. A new one is there before the old one ends, and none is kept once the page is left. */
export function Code() {
  const me = useMe().data, plans = useMemberships().data?.filter((m) => m.state !== "ended") ?? [];
  const code = useQuery({
    queryKey: ["my", "code"], queryFn: () => call<Schemas["EntryCode"]>("/entry-code"), gcTime: 0, staleTime: 0, refetchOnWindowFocus: "always",
    refetchInterval: (q) => (q.state.data ? Math.max(1_000, Date.parse(q.state.data.good_until) - Date.now() - 5_000) : false),
  });
  useAwake();
  const shown = code.data?.code;
  useEffect(() => { phone.code = shown; return () => { phone.code = undefined; }; }, [shown]);
  const old = code.data && Date.parse(code.data.good_until) < Date.now();
  return (
    <div className="m-code">
      <h1 tabIndex={-1}>Door code</h1>
      {code.error && (!code.data || old) ? <Failed error={code.error} again={() => code.refetch()} />
        : code.data ? <img src={`data:image/svg+xml,${encodeURIComponent(code.data.picture)}`} alt="A square code. Hold it in front of the reader at the door." /> : <Waits rows={1} tall />}
      {me && <p><b>{me.preferred_name || me.first_name} {me.last_name}</b><span className="quiet">{plans.map((m) => said(m.plan, states[m.state])).join("; ")}</span></p>}
    </div>
  );
}

/** The screen stays on while the code is held to a reader. Where the browser cannot do that, nothing is lost. */
function useAwake() {
  useEffect(() => {
    let lock: WakeLockSentinel | undefined, gone = false;
    const hold = () => { if (document.visibilityState === "visible") void navigator.wakeLock?.request("screen").then((l) => { if (gone) void l.release(); else lock = l; }, () => undefined); };
    hold();
    document.addEventListener("visibilitychange", hold);
    return () => { gone = true; document.removeEventListener("visibilitychange", hold); void lock?.release(); };
  }, []);
}
