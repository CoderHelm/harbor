import api, { ask, type Schemas, sure } from "../../api";
import { ago } from "../../format";
import { may, useSession } from "../../session";
import { Button, Failed, LinkButton, Now, Problem } from "../../ui";
import { type Move, type Turn, underWay, useDo, wait } from "./use";

/** A switch or a way back that is not at its end yet. One button goes on with it when it stands still. `lost` is while Harbor cannot read how far it is. */
export function UnderWay({ move: m, turn: t, label, name, lost }: { move: Move; turn: Turn; label: string; name?: string; lost?: boolean }) {
  const params = { path: { id: m.id, turn: t.id } };
  const go = useDo((_: void, key) => sure(() => api.POST("/v1/moves/{id}/turns/{turn}/go-on", { params, headers: key })));
  const stop = useDo((_: void, key) => ask(api.POST("/v1/moves/{id}/turns/{turn}/stop", { params, headers: key })));
  const forward = t.state === "switching", error = go.error ?? stop.error, still = t.stands_still && !lost, words = underWay(t.state, lost) ?? "";
  return (
    <>
      <Now label={label} title={name ? `${name}: ${words.replace(/^./, (c) => c.toLowerCase())}` : words} problem={still} action={<>
        {forward && <Button busy={stop.isPending} onClick={() => stop.mutate()}>Stop</Button>}
        {still && <Button kind="blue" busy={go.isPending} onClick={() => go.mutate()}>Go on</Button>}
      </>}>
        <p role="status">{!still ? wait(lost) : t.failure ? <Problem>{t.failure}</Problem> : <Problem>This takes longer than it should. Harbor begins it again by itself, or you press Go on.</Problem>}</p>
        <p>{forward ? "Until it is done nothing has changed, and your current system goes on." : t.what === "classes" ? "Until it is done nobody can change these classes in Harbor. Nothing is lost." : "Until it is done Harbor charges nobody. Nothing is lost."}</p>
      </Now>
      {error && <Failed error={error} />}
    </>
  );
}

/** For the page staff look at first. */
export function StandsStill({ of: s }: { of: Schemas["StandsStill"] }) {
  const session = useSession().data;
  return (
    <Now problem title={s.rehearsal ? `The rehearsal at ${s.club} stands still` : s.state === "switching" ? `The switch of ${s.club} stands still` : `Going back stands still at ${s.club}`} action={may(session, ["imports.run"]) && <LinkButton to={`/move/club/${s.move_id}/switch/${s.turn_id}`}>Open it</LinkButton>}>
      <p>{s.failure ?? `Harbor began it ${ago(s.since)} and has not come to the end.`}</p>
    </Now>
  );
}
