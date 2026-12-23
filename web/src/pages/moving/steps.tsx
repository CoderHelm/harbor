import { useState } from "react";
import { useNavigate } from "react-router";
import api, { ask } from "../../api";
import { date, local, span } from "../../format";
import { Aside, Columns, Facts, LinkButton, List, Now, Problem, Section, TextButton } from "../../ui";
import { type Move, stateWords, useDo, viewOf } from "./use";
import { Why } from "./why";

/** Where the club is, what is next and what is in the way. Harbor reads all of it from its own data. */
export function Steps({ move: m, onEdit }: { move: Move; onEdit: () => void }) {
  const go = useNavigate();
  const [dropping, setDropping] = useState(false);
  const drop = useDo((reason: string, key) => ask(api.POST("/v1/moves/{id}/drop", { params: { path: { id: m.id } }, headers: key, body: { reason } })), () => go("/move"));
  const next = m.steps.find((s) => s.key === m.next);
  const at = m.steps.findIndex((s) => s.key === m.next);
  const planned = (key: string) => m.dates.find((d) => d.key === key);
  const begins = m.dates[0]?.from.slice(0, 4) ?? "";
  const words = { done: "Done", doing: "Next", waiting: "Later" } as Record<string, string>;
  return (
    <>
      {next && (
        <Now label="What is next" title={`Step ${at + 1} of ${m.steps.length}: ${next.title}`} action={<LinkButton kind="main" to={next.in_the_way[0]?.import_id ? `/move/${next.in_the_way[0].import_id}` : viewOf(m.id, next.in_the_way[0]?.step ?? next.key)}>Go to it</LinkButton>}>
          <p>{next.todo}</p>
          {next.in_the_way.map((w) => <p key={w.message}><Problem>{local(w.message)}</Problem></p>)}
        </Now>
      )}
      <Columns aside={(
        <>
          <Aside title="This move">
            <Facts rows={[["Status", stateWords[m.state] ?? m.state], ["Switch", date(m.switch_on)], ["Bills on day", m.billing_day], ["From", m.source], ["Run by", m.lead]]} />
            {m.state === "preparing" && <p className="links"><TextButton onClick={onEdit}>Change</TextButton><TextButton onClick={() => setDropping(true)}>Give up this move</TextButton></p>}
          </Aside>
          <Aside title="The plan">
            <p className="links"><a href={`/v1/moves/${m.id}/plan.csv`} download>Download</a><TextButton onClick={() => window.print()}>Print</TextButton></p>
            {m.notes.map((n) => <p key={n}>{local(n)}</p>)}
          </Aside>
        </>
      )}>
        <Section title="The ten steps">
          <List
            label="The ten steps" first="Step" rows={m.steps} id={(s) => s.key} name={(s) => `${m.steps.indexOf(s) + 1}. ${s.title}`} to={(s) => viewOf(m.id, s.key)} sub={(s) => local(s.evidence)}
            columns={[
              { name: "Who", cell: (s) => s.who },
              { name: "When", cell: (s) => { const p = planned(s.key); return p && span(p.from, p.to, begins); } },
              { name: "Status", phone: true, right: true, cell: (s) => (s.in_the_way.length && s.state !== "waiting" ? <Problem>{words[s.state]}</Problem> : words[s.state] ?? s.state) },
            ]}
          />
        </Section>
      </Columns>
      {dropping && (
        <Why title="Give up this move" does="Give it up" busy={drop.isPending} error={drop.error} onClose={() => setDropping(false)} onSay={(r) => drop.mutate(r)}>
          <p>Nothing that was loaded is taken out. Your current system goes on running the club, and you can start again later.</p>
        </Why>
      )}
    </>
  );
}
