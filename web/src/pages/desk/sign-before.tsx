import api, { ask, type Schemas } from "../../api";
import { useMay } from "../../session";
import { Button, Failed, toast } from "../../ui";
import { useChange } from "./common";

/** Opens what somebody has to sign before they are booked, on this screen. It comes back to the front desk. */
export function SignBefore({ person, club, before }: { person: string; club: string; before: Schemas["ForClass"] }) {
  const writes = useMay("documents.write");
  const link = useChange((_: void, key) => ask(api.POST("/v1/people/{id}/sign-links", { params: { path: { id: person } }, headers: key, body: { at_desk: true, send: false, address: window.location.origin, club_id: club, before } })), {
    done: (made) => { if (made.url) window.location.assign(made.url); else toast("There is nothing to sign."); },
  });
  return writes && <>{link.error && <Failed error={link.error} />}<p><Button busy={link.busy} onClick={() => link.go()}>Sign here</Button></p></>;
}
