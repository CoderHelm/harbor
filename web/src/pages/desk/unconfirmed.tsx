import { useQuery, useQueryClient } from "@tanstack/react-query";
import api, { ask, type Schemas, sure } from "../../api";
import { useKept } from "../../kept";
import { Button, Failed, toast } from "../../ui";
import { can } from "../memberships/household";
import { list } from "../memberships/data";

type Right = Schemas["RightAtDesk"];

/** Whoever stands at the desk with a right that nobody has confirmed, and the way to confirm it there. */
export function Unconfirmed({ person, club, onDone }: { person: string; club: Schemas["Club"]; onDone: () => void }) {
  const q = useQuery({ queryKey: ["desk-rights", club.id, person], queryFn: () => ask(api.GET("/v1/desk/people/{id}/rights", { params: { path: { id: person }, query: { club_id: club.id } } })), refetchOnMount: "always" });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  return <>{q.data?.map((r) => <One key={`${r.id} ${r.version}`} right={r} club={club} onDone={onDone} />)}</>;
}

function One({ right: r, club, onDone }: { right: Right; club: Schemas["Club"]; onDone: () => void }) {
  const client = useQueryClient();
  const confirm = useKept(
    async (_: void, key) => {
      const people = [{ person_id: r.holder_id, emails: r.emails, rights: [{ id: r.id, version: r.version }] }];
      const done = await sure(() => api.POST("/v1/emails-to-confirm", { headers: key, body: { people, how: `At the front desk of ${club.name}` } }));
      return done.refused[0]?.detail;
    },
    (refused) => {
      for (const k of ["desk-rights", "family", "person", "audit", "emails-to-confirm"]) client.invalidateQueries({ queryKey: [k] });
      if (!refused) toast(`${r.holder} may ${can(r.rights)} for ${r.person}.`);
      onDone();
    },
  );
  return (
    <div className="desk-with">
      <p role="status">
        Nobody has confirmed that {r.holder} may {can(r.rights)} for {r.person}.
        {r.can_confirm ? r.emails.length > 0 && <small>This also confirms {list.format(r.emails)} as the email of {r.holder}.</small>
          : <small>{r.who_can.length ? `Ask ${new Intl.ListFormat(undefined, { type: "disjunction" }).format(r.who_can)} to confirm it.` : "Ask an administrator to confirm it."}</small>}
        {confirm.data && <small className="problem">{confirm.data}</small>}
      </p>
      {r.can_confirm && <Button small busy={confirm.isPending} aria-label={`Confirm that ${r.holder} may ${can(r.rights)} for ${r.person}`} onClick={() => confirm.mutate()}>Confirm</Button>}
      {confirm.error && <Failed error={confirm.error} />}
    </div>
  );
}
