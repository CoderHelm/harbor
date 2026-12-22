import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { local, phone } from "../../format";
import { Button, Empty, Facts, Failed, List, Loading, Problem, Section, SidePanel, toast } from "../../ui";
import { Actions } from "./actions";
import { match, type Move, useDo } from "./use";
import { Why } from "./why";

type Member = Schemas["SampleMember"];

// As on the page of a member.
const written = (label: string, value: string) => (label === "Contact" ? phone(value) : ["Status", "Pays with"].includes(label) ? value.charAt(0).toUpperCase() + value.slice(1) : local(value));

/** Members picked for staff to hold beside the current system. */
export function Look({ move: m }: { move: Move }) {
  const q = useQuery({ queryKey: ["move", m.id, "sample"], queryFn: () => ask(api.GET("/v1/moves/{id}/sample", { params: { path: { id: m.id } } })) });
  const [open, setOpen] = useState<string>();
  const [wrong, setWrong] = useState<Member>();
  const pick = useDo((_: void, key) => ask(api.POST("/v1/moves/{id}/sample", { params: { path: { id: m.id } }, headers: key })));
  const waits = (p: Member) => p.state === "waiting" || p.changed_since;
  const mark = useDo(
    ({ p, state, note }: { p: Member; state: string; note?: string }, key) => ask(api.PUT("/v1/moves/{id}/sample/{person}", { params: { path: { id: m.id, person: p.person_id } }, headers: { ...key, ...match(p.version) }, body: { state, note } })),
    (_, { p }) => { setWrong(undefined); setOpen(q.data?.find((o) => o.person_id !== p.person_id && waits(o))?.person_id); toast(`${p.name} is done.`); },
  );
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={8} />;
  if (!q.data.length) {
    return (
      <Empty title="Nobody is picked yet" action={<Button kind="main" busy={pick.isPending} disabled={!m.club_id} onClick={() => pick.mutate()}>Pick members</Button>}>
        Harbor picks {m.sample} members of this club, with the awkward ones among them: families, frozen, ones who owe, ones somebody else pays for.{!m.club_id && " Load the club first."}
        {pick.error && <Problem> {pick.error.message}</Problem>}
      </Empty>
    );
  }
  const all = q.data, now = all.find((p) => p.person_id === open);
  const bad = all.filter((p) => p.state === "wrong"), good = all.filter((p) => p.state === "right" && !p.changed_since);
  const word = (p: Member) => (p.changed_since ? "Look again" : p.state === "right" ? "Right" : p.state === "wrong" ? <Problem>Wrong</Problem> : "To look at");
  return (
    <>
      <Actions><Button busy={pick.isPending} onClick={() => pick.mutate()}>Pick more</Button><Button kind="main" onClick={() => setOpen(all.find(waits)?.person_id ?? all[0]!.person_id)}>{all.some(waits) ? "Look at the next" : "Look again"}</Button></Actions>
      <p className="lead">{good.length} of {all.length} are right{bad.length > 0 && <>, <Problem>{bad.length} wrong</Problem></>}. Open one, find the same member in your current system, and compare line by line.</p>
      {pick.error && <Failed error={pick.error} />}
      {bad.length > 0 && (
        <Section title="To put right">
          <List headed label="To put right" first="Member" rows={bad} id={(p) => p.person_id} name={(p) => p.name} open={(p) => setOpen(p.person_id)} columns={[{ name: "What is wrong", phone: true, wraps: true, cell: (p) => p.note }, { name: "Said by", cell: (p) => p.looked_by }]} />
        </Section>
      )}
      <Section title="Picked members">
        <List
          headed label="Picked members" first="Member" rows={all} id={(p) => p.person_id} name={(p) => p.name} sub={(p) => p.old_id && `Number ${p.old_id}`} open={(p) => setOpen(p.person_id)} current={open}
          columns={[{ name: "Why", cell: (p) => p.why.join(", ") }, { name: "Looked at by", cell: (p) => p.looked_by }, { name: "Status", phone: true, right: true, cell: word }]}
        />
      </Section>
      {now && (
        <SidePanel
          title={now.name} about={[now.old_id && `Number ${now.old_id}`, now.why.join(", ")].filter(Boolean).join(". ")} to={`/members/${now.person_id}`} onClose={() => setOpen(undefined)}
          foot={<><Button onClick={() => setWrong(now)}>Wrong</Button><Button kind="main" busy={mark.isPending} onClick={() => mark.mutate({ p: now, state: "right" })}>Right</Button></>}
        >
          <Facts rows={now.facts.map((f) => [f.label, f.value.split("; ").map((v) => <span className="line" key={v}>{written(f.label, v)}</span>)])} />
          {now.changed_since && <p>Harbor's data on this member changed after somebody compared it.</p>}
          {now.note && <p><Problem>{now.note}</Problem></p>}
          {mark.error && !wrong && <Failed error={mark.error} />}
        </SidePanel>
      )}
      {wrong && <Why title={`What is wrong with ${wrong.name}`} label="What is wrong" hint="So that a colleague understands it: pays 79 there, 89 here." does="Save" busy={mark.isPending} error={mark.error} onClose={() => setWrong(undefined)} onSay={(note) => mark.mutate({ p: wrong, state: "wrong", note })} />}
    </>
  );
}
