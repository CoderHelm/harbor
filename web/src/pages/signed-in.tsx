import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask } from "../api";
import { useDay } from "../club";
import { useKept } from "../kept";
import { date } from "../format";
import { useMay } from "../session";
import { Aside, Button, Dialog, Failed, TextButton, toast } from "../ui";

/** Where a member is signed in on the club's websites and apps. Nothing is shown when that is nowhere. */
export function SignedIn({ id, name }: { id: string; name: string }) {
  const client = useQueryClient();
  const writes = useMay("people.write"), day = useDay();
  const [sure, setSure] = useState(false);
  const path = { params: { path: { id } } };
  const q = useQuery({ queryKey: ["sign-ins", id], queryFn: () => ask(api.GET("/v1/people/{id}/sign-ins", path)) });
  const end = useKept(
    (_: void, key) => ask(api.DELETE("/v1/people/{id}/sign-ins", { ...path, headers: key })),
    () => { for (const k of ["sign-ins", "audit", "apps"]) client.invalidateQueries({ queryKey: [k] }); toast("Signed out everywhere."); setSure(false); },
  );
  if (!q.data?.length) return null;
  return (
    <Aside title="Signed in on">
      <ul>{q.data.map((s) => <li key={s.id}>{s.app}<small>{s.device && `${s.device}, `}since {date(day(s.signed_in_at))}</small></li>)}</ul>
      {writes && <TextButton onClick={() => setSure(true)}>Sign out everywhere</TextButton>}
      {sure && (
        <Dialog title={`Sign ${name} out everywhere?`} onClose={() => setSure(false)}>
          {end.error && <Failed error={end.error} />}
          <p>Every website and app asks {name} to sign in again. Bookings and memberships stay as they are.</p>
          <footer><Button onClick={() => setSure(false)}>Cancel</Button><Button kind="main" busy={end.isPending} onClick={() => { if (!end.isPending) end.mutate(); }}>Sign out everywhere</Button></footer>
        </Dialog>
      )}
    </Aside>
  );
}
