import { useQuery } from "@tanstack/react-query";
import { type CSSProperties, useEffect } from "react";
import { useLocation, useNavigate } from "react-router";
import type { Schemas } from "../../api";
import { phone } from "../../beside";
import { Failed } from "../../ui";
import { call, useMe } from "./data";
import { Drawn } from "./parts";

/** The code for the door, and nothing else on the screen. A new one is there before the old one ends, and none is kept once the page is left. */
export function Code() {
  const me = useMe().data, go = useNavigate(), { key } = useLocation();
  const code = useQuery({
    queryKey: ["my", "code"], queryFn: () => call<Schemas["EntryCode"]>("/entry-code"), gcTime: 0, staleTime: 0, refetchOnWindowFocus: "always",
    refetchInterval: (q) => (q.state.data ? Math.max(1_000, Date.parse(q.state.data.good_until) - Date.now() - 5_000) : false),
  });
  useAwake();
  const shown = code.data?.code;
  useEffect(() => { phone.code = shown; return () => { phone.code = undefined; }; }, [shown]);
  // Back to where somebody came from, or to the first page when this was the first one.
  const close = () => void (key === "default" ? go("/my") : go(-1));
  const left = code.data ? Date.parse(code.data.good_until) - Date.now() : 0;
  return (
    <div className="m-code" onKeyDown={(e) => { if (e.key === "Escape") close(); }}>
      <button type="button" className="m-x" aria-label="Close" onClick={close}><Drawn name="close" /></button>
      <div className="m-square">
        {code.error && (!code.data || left < 0) ? <Failed error={code.error} again={() => code.refetch()} />
          : code.data ? <img src={`data:image/svg+xml,${encodeURIComponent(code.data.picture)}`} alt="A square code. Hold it in front of the reader at the door." /> : <span className="hidden" role="status">Loading</span>}
      </div>
      <h1 tabIndex={-1}><span className="hidden">Door code: </span>{me ? `${me.preferred_name || me.first_name} ${me.last_name}` : "\u00a0"}</h1>
      <p>Hold this up to the reader at the door</p>
      <div className="m-left" aria-hidden="true">{code.data && <i key={shown} style={{ "--left": `${Math.max(1, left - 5_000)}ms` } as CSSProperties} />}</div>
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
