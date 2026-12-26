import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas, sure } from "../api";
import { count, date, many } from "../format";
import { useKept } from "../kept";
import { Button, Failed, Field, Loading, More, Section, toast } from "../ui";
import { can } from "./memberships/household";
import { Ask, wrongIn } from "./memberships/saving";

type Import = Schemas["ImportWithRights"];

/** Imports whose rights over others can be confirmed together. */
export function FromImports({ onDone }: { onDone: () => void }) {
  const [open, setOpen] = useState<Import>();
  const q = useQuery({ queryKey: ["emails-to-confirm", "imports"], queryFn: () => ask(api.GET("/v1/rights-to-confirm")), refetchOnMount: "always" });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data?.length && !open) return null;
  return (
    <Section title="Rights from an import">
      <ul className="plain-rows">
        {q.data?.map((i) => (
          <li key={i.id}><div className="stacked">{i.name}<small>{[i.finished_at && `Loaded on ${date(i.finished_at.slice(0, 10))}`, i.by && `by ${i.by}`].filter(Boolean).join(" ")}</small></div><Button small aria-label={`Look at the rights from ${i.name}`} onClick={() => setOpen(i)}>Look</Button></li>
        ))}
      </ul>
      {open && <Together of={open} onDone={onDone} onClose={() => setOpen(undefined)} />}
    </Section>
  );
}

function Together({ of, onDone, onClose }: { of: Import; onDone: () => void; onClose: () => void }) {
  const [how, setHow] = useState(""), [so, setSo] = useState(0);
  const path = { id: of.id };
  const q = useInfiniteQuery({
    queryKey: ["imported-rights", of.id], initialPageParam: undefined as string | undefined, gcTime: 0, staleTime: Infinity, refetchOnWindowFocus: false,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/rights-to-confirm/{id}", { params: { path, query: { after: pageParam } } })),
    getNextPageParam: (last) => (last.rights.length === 100 ? last.rights.at(-1)?.id : undefined),
  });
  // What was counted first is what is sent, however far down somebody reads.
  const shown = q.data?.pages[0];
  const confirm = useKept(
    async (_: void, key) => {
      let ready = shown!.ready, confirmed = 0;
      while (ready > 0) {
        const done = await sure(() => api.POST("/v1/rights-to-confirm/{id}", { params: { path }, headers: { "idempotency-key": `${key["idempotency-key"]}-${ready}` }, body: { ready, as_of: shown!.as_of, how } }));
        confirmed += done.confirmed;
        ready = done.left;
        setSo(confirmed);
      }
      return confirmed;
    },
    (confirmed) => { onDone(); onClose(); toast(`${many(confirmed, "right")} confirmed.`); },
    onDone,
  );
  const rows = q.data?.pages.flatMap((p) => p.rights) ?? [];
  const left = shown ? ([[shown.email_undecided, "with an email that nobody has confirmed"], [shown.other_clubs, "that another club has a say in"], [shown.too_young, "held by somebody under 18"]] as const).filter(([n]) => n > 0) : [];
  return (
    <Ask title={shown?.ready ? `Confirm ${many(shown.ready, "right")}?` : of.name} button={shown?.ready ? `Confirm ${count(shown.ready)}` : "Confirm"} ready={Boolean(shown?.ready)} save={confirm} onClose={onClose} fields={["how"]}>
      {q.error && <Failed error={q.error} again={() => q.refetch()} />}
      {!shown ? !q.error && <Loading rows={5} /> : (
        <>
          {rows.length > 0 && (
            <div className="scrolls" tabIndex={0} role="region" aria-label="What you confirm">
              <ul className="plain-rows stacked">
                {rows.map((r) => <li key={r.id}><Link className="link" to={`/members/${r.holder_id}`}>{r.holder}</Link><small>May {can(r.rights)} for {r.person}{r.ends_on ? ` until ${date(r.ends_on)}` : ""}</small></li>)}
              </ul>
              {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
            </div>
          )}
          {left.length > 0 && <p>Left out: {left.map(([n, why]) => `${count(n)} ${why}`).join(", ")}. {shown.ready ? "They stay on the list of this page." : "Look at them one by one on this page."}</p>}
          {shown.ready > 0 && <Field label="How do you know?" value={how} onChange={(e) => setHow(e.target.value)} hint="Such as: compared with the signed forms. It stays in the history of each person, with your name." maxLength={200} error={wrongIn(confirm)("how")} autoComplete="off" />}
          {confirm.isPending && so > 0 && <p role="status">{count(so)} of {count(shown.ready)} done</p>}
        </>
      )}
    </Ask>
  );
}
