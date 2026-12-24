import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link, useParams } from "react-router";
import { read } from "../api";
import { ago, count, date, dayOf, many } from "../format";
import { find } from "../lists";
import { useMay } from "../session";
import { Bone, Button, Choose, type Col, Dialog, type FilterField, Form, FormWait, Group, Labelled, LinkButton, ListPage, Page, Panel, PickerField, State, toast, type View } from "../ui";
import "./signature-rules.css";

type Signer = "member" | "payer" | "guardian";
type When = "joining" | "booking" | "entry";
export type SignatureRule = {
  id: string; document: string; document_id: string; kind: "document" | "form"; signer: Signer; when: When; expires_months: number | null;
  plan_ids: string[]; club_ids: string[]; /** The clubs in words. */ where: string | null;
  state: "draft" | "live" | "changed"; must_sign: number; signed: number; changed_at: string; changed_by: string; version: number;
};
type Said = Pick<SignatureRule, "document_id" | "signer" | "when" | "expires_months" | "plan_ids" | "club_ids">;

const signers: Record<Signer, string> = { member: "Each person, or their guardian", payer: "Whoever pays", guardian: "Guardians of children" };
const whens: Record<When, string> = { joining: "Before joining", booking: "Before the first booking", entry: "Before the first visit" };
const states: Record<SignatureRule["state"], string> = { draft: "Draft", live: "Live", changed: "Changed" };
const months = (n: number) => (n % 12 ? many(n, "month") : many(n / 12, "year"));
const left = (r: SignatureRule) => r.must_sign - r.signed;
const part = (r: SignatureRule) => (r.must_sign ? `${Math.floor((r.signed / r.must_sign) * 100)}%` : "");
const Standing = ({ of: r }: { of: SignatureRule }) => <span className={`status ${r.state === "live" ? "full" : r.state === "changed" ? "half" : ""}`}>{states[r.state]}</span>;

// The question people bring is who has not signed, so the numbers stand next to the name.
const columns: Col<SignatureRule>[] = [
  { key: "clubs", name: "Clubs", width: 180, cell: (r) => r.where ?? "All clubs", phone: "below" },
  { key: "missing", name: "Not signed", width: 100, right: true, cell: (r) => (left(r) ? count(left(r)) : null), phone: "right", small: (r) => (left(r) ? `${count(left(r))} not signed` : null) },
  { key: "signed", name: "Signed", width: 80, right: true, cell: part },
  { key: "must_sign", name: "Must sign", width: 100, right: true, sort: "must_sign", cell: (r) => count(r.must_sign) },
  { key: "state", name: "Not published", width: 130, sort: "state", cell: (r) => (r.state === "live" ? null : <Standing of={r} />) },
  { key: "when", name: "When", width: 180, cell: (r) => whens[r.when], phone: "below" },
  { key: "signer", name: "Who", width: 210, cell: (r) => signers[r.signer] },
  { key: "people", name: "People", width: 110, cell: (r) => (r.plan_ids.length ? many(r.plan_ids.length, "product") : "Everyone") },
  { key: "expires", name: "Expires after", width: 110, cell: (r) => (r.expires_months === null ? null : months(r.expires_months)) },
  { key: "changed", name: "Changed", width: 130, sort: "changed_at", off: true, cell: (r) => date(dayOf(r.changed_at)) },
  { key: "by", name: "Changed by", width: 160, off: true, cell: (r) => r.changed_by },
];
const choices = (words: Record<string, string>) => Object.entries(words).map(([value, name]) => ({ value, name }));
const fields: FilterField[] = [
  { key: "club_id", name: "Club", kind: "pick", find: find("clubs") }, { key: "plan_id", name: "Product", kind: "pick", find: find("plans") },
  { key: "state", name: "State", kind: "choice", options: choices(states) }, { key: "when", name: "When", kind: "choice", options: choices(whens) },
  { key: "kind", name: "Kind", kind: "choice", options: choices({ document: "Document", form: "Form" }) }, { key: "must_sign", name: "Must sign", kind: "number", unit: "people" },
];
const views: View[] = [{ id: "all", name: "All" }, { id: "open", name: "Not published", where: ["state:any:draft,changed"] }, { id: "entry", name: "Before the first visit", where: ["when:any:entry"] }];

/** Every rule about what has to be signed. The list is where one works, and a rule opens beside it. */
export function SignatureRules() {
  const write = useMay("content.write");
  return (
    <ListPage<SignatureRule>
      list="signature-rules" title="Signature rules" noun={["rule", "rules"]} hint="Document or club" sort="document" views={views} columns={columns} fields={fields} to={(r) => `/signature-rules/${r.id}`}
      first={{ name: "Document", width: 240, sort: "document", cell: (r) => r.document }}
      actions={write && <LinkButton kind="main" to="/signature-rules/new">New rule</LinkButton>}
      empty={{ title: "Nobody has to sign anything yet", children: "A rule says who signs which document, and when." }}
      panel={(r, close) => (
        <Panel title={r.document} about={r.where ?? "All clubs"} to={`/signature-rules/${r.id}`} follows onClose={close}>
          <Rule key={r.id} id={r.id} known={r} beside />
        </Panel>
      )}
    />
  );
}

export function OneSignatureRule() {
  const { id = "" } = useParams();
  return <Rule id={id} />;
}

const shape = [["Document", "Who must sign it", "When it must be signed"], ["Applies to people", "Applies to clubs", "Expires after"]];
const said = (r: SignatureRule): Said => ({ document_id: r.document_id, signer: r.signer, when: r.when, expires_months: r.expires_months, plan_ids: r.plan_ids, club_ids: r.club_ids });

/** One rule: its fields, and beside them what it does in numbers. In a panel the numbers stand on top. */
function Rule({ id, known, beside }: { id: string; known?: SignatureRule; beside?: boolean }) {
  const client = useQueryClient(), write = useMay("content.write"), publishes = useMay("content.publish");
  const key = ["signature-rule", id];
  const q = useQuery({ queryKey: key, queryFn: () => read<SignatureRule>(`/v1/signature-rules/${id}`), placeholderData: known });
  const [now, setNow] = useState<Said>(), [open, setOpen] = useState<"history" | "publish">();
  const r = q.data, its = now ?? (r && said(r)), changed = Boolean(r && now && JSON.stringify(now) !== JSON.stringify(said(r)));
  const keep = (next: SignatureRule) => { client.setQueryData(key, next); setNow(undefined); void client.invalidateQueries({ queryKey: ["list", "signature-rules"] }); };
  const save = useMutation({ mutationFn: () => read<SignatureRule>(`/v1/signature-rules/${id}`, {}, now, "PATCH", { "if-match": `"${r!.version}"` }), onSuccess: (next) => { keep(next); toast("Saved. It counts once it is published."); } });
  const set = (next: Partial<Said>) => setNow({ ...its!, ...next });
  const title = r?.document ?? "\u00a0";
  const publish = r && write && (r.state !== "live" || changed) && <Button kind={changed ? "plain" : "main"} onClick={async () => { if (changed) await save.mutateAsync(); setOpen("publish"); }}>{publishes ? "Publish" : "Send for approval"}</Button>;
  const history = <Button onClick={() => setOpen("history")}>History</Button>;

  const form = !r || !its ? (q.error ? <State error={q.error} again={() => q.refetch()} /> : <FormWait groups={shape} />) : (
    <Form changed={changed} busy={save.isPending} error={save.error} disabled={!write} onSave={() => save.mutate()} onUndo={() => { setNow(undefined); save.reset(); }} before={beside && history} after={beside && publish}>
      <Group>
        <PickerField label="Document" find={find("texts")} value={[its.document_id]} onChange={([d]) => d && set({ document_id: d })} />
        <Choose label="Who must sign it" value={its.signer} onChange={(e) => set({ signer: e.target.value as Signer })}>{choices(signers).map((o) => <option key={o.value} value={o.value}>{o.name}</option>)}</Choose>
        <Choose label="When it must be signed" value={its.when} onChange={(e) => set({ when: e.target.value as When })}>{choices(whens).map((o) => <option key={o.value} value={o.value}>{o.name}</option>)}</Choose>
      </Group>
      <Group>
        <PickerField label="Applies to people" many empty="Everyone" find={find("plans")} value={its.plan_ids} onChange={(plan_ids) => set({ plan_ids })} />
        <PickerField label="Applies to clubs" many empty="All clubs" find={find("clubs")} value={its.club_ids} onChange={(club_ids) => set({ club_ids })} />
        <Months value={its.expires_months} onChange={(expires_months) => set({ expires_months })} />
      </Group>
    </Form>
  );
  const effect = (
    <section className="does" aria-label="What this rule does">
      <dl>
        <div><dt>Must sign</dt><dd>{r ? count(r.must_sign) : <Bone width="5ch" />}</dd></div>
        <div><dt>Have not signed</dt><dd>{r ? left(r) ? <><b className="late">{count(left(r))}</b><Link className="link" to={`/documents?rule=${r.id}`}>Show them</Link></> : "Nobody" : <Bone width="4ch" />}</dd></div>
        <div><dt>State</dt><dd>{r ? <><Standing of={r} />{r.state !== "live" && <span className="hint">Not published</span>}</> : <Bone />}</dd></div>
        <div><dt>Last change</dt><dd>{r ? `${r.changed_by}, ${ago(r.changed_at)}` : <Bone width="16ch" />}</dd></div>
      </dl>
    </section>
  );
  const more = r && (
    <>
      {open === "history" && <History rule={r} onClose={() => setOpen(undefined)} />}
      {open === "publish" && <Publish rule={r} mine={publishes} onClose={() => setOpen(undefined)} onDone={keep} />}
    </>
  );
  if (beside) return <>{effect}{form}{more}</>;
  return (
    <Page title={title} about={<Link className="link" to="/signature-rules">Signature rules</Link>} actions={r && <>{history}{publish}</>}>
      <div className="with-effect">{form}{effect}</div>
      {more}
    </Page>
  );
}

/** A number of months, where nothing means that it never runs out. */
function Months({ value, onChange }: { value: number | null; onChange: (months: number | null) => void }) {
  return <Labelled label="Expires after">{(its) => <span className="with-unit"><input {...its} className="short" inputMode="numeric" placeholder="Never expires" value={value ?? ""} onChange={(e) => { const n = Number(e.target.value.replace(/\D/g, "").slice(0, 3)); onChange(n || null); }} />{value !== null && <span aria-hidden="true">{value === 1 ? "month" : "months"}</span>}</span>}</Labelled>;
}

type Version = { version: number; at: string; by: string; approved_by: string | null; changes: { name: string; before: string; after: string }[] };
/** Who changed what, the newest first. */
function History({ rule, onClose }: { rule: SignatureRule; onClose: () => void }) {
  const q = useQuery({ queryKey: ["signature-rule", rule.id, "history"], queryFn: () => read<Version[]>(`/v1/signature-rules/${rule.id}/history`) });
  return (
    <Dialog title={`History of ${rule.document}`} wide onClose={onClose}>
      {q.error ? <State error={q.error} again={() => q.refetch()} /> : (
        <ol className="versions">
          {q.data?.map((v): ReactNode => (
            <li key={v.version}>
              <p><b>{v.by}</b><span>{date(dayOf(v.at))}</span></p>
              {v.changes.length ? <dl>{v.changes.map((c) => <div key={c.name}><dt>{c.name}</dt><dd><del>{c.before}</del> <ins>{c.after}</ins></dd></div>)}</dl> : <p>Made the rule</p>}
              {v.approved_by && <p className="quiet">Approved by {v.approved_by}</p>}
            </li>
          )) ?? [1, 2, 3].map((n) => <li key={n}><p><Bone width="14ch" /></p><p><Bone width="26ch" /></p></li>)}
        </ol>
      )}
    </Dialog>
  );
}

function Publish({ rule, mine, onClose, onDone }: { rule: SignatureRule; mine: boolean; onClose: () => void; onDone: (next: SignatureRule) => void }) {
  const go = useMutation({ mutationFn: () => read<SignatureRule>(`/v1/signature-rules/${rule.id}/publish`, {}, {}, "POST", { "if-match": `"${rule.version}"` }), onSuccess: (next) => { onDone(next); onClose(); toast(mine ? "Published." : "Sent for approval."); } });
  return (
    <Dialog title={mine ? `Publish ${rule.document}` : "Send for approval"} onClose={onClose}>
      <p>{many(rule.must_sign, "person", "people")} must sign it. {left(rule) ? `${count(left(rule))} have not, and are asked ${{ joining: "when they join", booking: "at their next booking", entry: "at their next visit" }[rule.when]}.` : "Everybody has."}</p>
      {go.error && <p className="problem" role="alert">{go.error.message}</p>}
      <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" busy={go.isPending} onClick={() => go.mutate()}>{mine ? "Publish" : "Send"}</Button></footer>
    </Dialog>
  );
}
