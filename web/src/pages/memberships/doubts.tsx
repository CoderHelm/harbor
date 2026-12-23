import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, Failure } from "../../api";
import { Failed, Tick } from "../../ui";

/** The emails of whoever gets rights that no person has decided about. Harbor asks for them once it needs them, and takes them with the next try. */
export function useDoubts(holder: string | undefined, error: Error | null) {
  const [ticked, setTicked] = useState<string[]>([]);
  const asked = error instanceof Failure && error.kind === "email_undecided";
  const q = useQuery({
    queryKey: ["person", holder], enabled: asked && holder !== undefined, refetchOnMount: "always",
    queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id: holder! } } })),
  });
  const open = q.data?.contacts.filter((c) => c.kind === "email" && c.decided === false && c.value).map((c) => c.value!) ?? [];
  // A tick is about one person. The same email can be on the record of another.
  const mine = (email: string) => `${holder} ${email}`;
  return {
    emails: open.filter((e) => ticked.includes(mine(e))),
    ask: asked && (q.error ? <Failed error={q.error} /> : (
      <>{open.map((e) => <Tick key={mine(e)} label={`${e} is the email of ${q.data!.first_name} ${q.data!.last_name}`} checked={ticked.includes(mine(e))} onChange={(on) => setTicked((all) => (on.target.checked ? [...all, mine(e)] : all.filter((x) => x !== mine(e))))} />)}</>
    )),
  };
}
