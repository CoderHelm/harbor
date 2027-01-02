import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, type Schemas } from "../../api";
import { useToday } from "../../club";
import { Button, Dialog, Failed, List, Loading, Menu, Problem, Section, toast } from "../../ui";
import { Actions } from "./actions";
import { type Move, useDo } from "./use";
import { Why } from "./why";

type Asked = Schemas["AskNow"];

/** What to ask the present providers for, and the letter that asks for what is missing. */
export function Ask({ move: m }: { move: Move }) {
  const today = useToday(m.club_id ?? "");
  const q = useQuery({ queryKey: ["move", m.id, "asks"], queryFn: () => ask(api.GET("/v1/moves/{id}/asks", { params: { path: { id: m.id } } })) });
  const [without, setWithout] = useState<Asked>();
  const [reading, setReading] = useState(false);
  const save = useDo(({ kind, state, note }: { kind: string; state: string; note?: string }, key) => ask(api.PUT("/v1/moves/{id}/asks/{kind}", { params: { path: { id: m.id, kind } }, headers: key, body: { state, note } })), () => setWithout(undefined));
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={10} />;
  const { asks, letter, cannot_move } = q.data;
  const due = m.dates.find((d) => d.key === "collect")?.to, late = m.state === "preparing" && due !== undefined && due < today;
  const word = (a: Asked) => (a.state === "here" ? "Here" : a.state === "asked" ? "Asked" : a.state === "none" ? "Doing without" : a.needed ? (late ? <Problem>Still needed</Problem> : "Needed") : a.later ? "Keep for later" : "If you have it");
  const copy = async () => { try { await navigator.clipboard.writeText(letter); toast("The letter is copied."); } catch { setReading(true); } };
  return (
    <>
      <Actions><Button onClick={() => setReading(true)}>Read the letter</Button><Button kind="main" onClick={copy}>Copy the letter</Button></Actions>
      <p className="lead">Ask first for whatever takes longest, which is nearly always the payment references. The letter asks for everything that is not here yet.</p>
      <Section title="Data to request">
        <List
          headed label="Data to request" first="Kind of data" rows={asks} id={(a) => a.key} name={(a) => a.label} sub={(a) => a.holds}
          columns={[
            { name: "Why", cell: (a) => <>{a.why}<small>Usually called {a.called}{a.from_payments && ". From your payment provider"}</small></> },
            { name: "Status", phone: true, cell: (a) => (
              <>
                {word(a)}{a.note && <small>{a.note}</small>}{a.measured && <small>Seen in your files</small>}
                {!a.measured && m.state === "preparing" && (
                  <span className="line"><Menu words="Change" look="link" label={`Change ${a.label}`} items={[
                    { name: "Asked for", on: a.state === "asked", do: () => save.mutate({ kind: a.key, state: "asked" }) },
                    { name: "It is here", on: a.state === "here", do: () => save.mutate({ kind: a.key, state: "here" }) },
                    { name: "Skip", on: a.state === "none", do: () => setWithout(a) },
                  ]} /></span>
                )}
              </>
            ) },
          ]}
        />
        {save.error && !without && <Failed error={save.error} />}
      </Section>
      <Section title="What cannot be moved">
        <dl className="told">{cannot_move.map(([what, why]) => <div key={String(what)}><dt>{String(what)}</dt><dd>{String(why)}</dd></div>)}</dl>
      </Section>
      {reading && <Dialog title="Request letter" onClose={() => setReading(false)} wide><pre className="letter" tabIndex={0}>{letter}</pre><div className="actions"><Button kind="main" onClick={copy}>Copy</Button></div></Dialog>}
      {without && (
        <Why title={`Skip: ${without.label}`} does="Skip" busy={save.isPending} error={save.error} onClose={() => setWithout(undefined)} onSay={(note) => save.mutate({ kind: without.key, state: "none", note })}>
          <p>{without.why}</p>
        </Why>
      )}
    </>
  );
}
