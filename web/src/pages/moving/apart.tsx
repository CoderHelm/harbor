import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { date, many, money } from "../../format";
import { Failed, List, Problem, Section, TextButton } from "../../ui";
import { type Move, useDo } from "./use";
import { Why } from "./why";

type Apart = Schemas["PayersApart"];
const silent: Record<string, string> = { unclear: "not clear", unread: "could not be read", missing: "not there" };
const said = (a: Apart, side: Schemas["WhoPays"][]) => side.map((p) => `${p.payer} ${money(p.amount_minor, a.currency)}`).join(", ") || "nobody";

/** Memberships that Harbor would bill to others than the last complete import says. */
export function WhoPays({ move: m, turn }: { move: Move; turn?: string }) {
  const q = useQuery({ queryKey: ["move", m.id, "who-pays", turn], queryFn: () => ask(api.GET("/v1/moves/{id}/who-pays", { params: { path: { id: m.id }, query: { turn } } })) });
  const [right, setRight] = useState<Apart>();
  const say = useDo((reason: string, key) => ask(api.POST("/v1/moves/{id}/reasons", { params: { path: { id: m.id } }, headers: key, body: { about: "who_pays", key: right!.key, reason } })), () => setRight(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data?.length) return null;
  const open = q.data.filter((a) => !a.reason).length;
  return (
    <Section title="Who pays is not the same">
      <p>{open ? <Problem>Harbor and the last import do not agree on who pays for {many(open, "membership")}.</Problem> : "Somebody has said for each of these that Harbor is right."} {open > 0 && "Set each right in Harbor, or say why Harbor is right. Nobody is charged before that."}</p>
      <List label="Who pays is not the same" first="Membership" rows={q.data} id={(a) => a.key} name={(a) => (a.person_id ? <Link to={`/members/${a.person_id}`}>{a.payer}</Link> : a.payer)} sub={(a) => `${a.plan}, number ${a.old_id}, from ${date(a.from)}`} columns={[
        { name: "Who pays", phone: true, wraps: true, cell: (a) => (
          <>
            <span className="line">In the import: {silent[a.says] ?? said(a, a.import)}</span>
            <span className="line">In Harbor: {said(a, a.harbor)}</span>
            {a.reason ? <small>Harbor is right. {a.reason}, {a.reason_by}</small> : <TextButton onClick={() => { say.reset(); setRight(a); }}>Harbor is right<span className="hidden"> about {a.payer}</span></TextButton>}
          </>
        ) },
      ]} />
      {right && (
        <Why title="Harbor is right" does="Harbor is right" busy={say.isPending} error={say.error} hint="It is kept with your name, and counts until either side changes." onClose={() => setRight(undefined)} onSay={(reason) => say.mutate(reason, { onError: () => { q.refetch(); } })}>
          <p>Harbor will charge {said(right, right.harbor)} for {right.plan}.</p>
        </Why>
      )}
    </Section>
  );
}
