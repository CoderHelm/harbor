import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { type FormEvent, useDeferredValue, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useToday } from "../../club";
import { date } from "../../format";
import { Area, Button, Choose, DateField, Dialog, Empty, Facts, Failed, Field, List, Loading, PersonField, Problem, Search, SidePanel, type Someone, Tick, toast } from "../../ui";
import { useChange } from "../desk/common";
import { type Ask, kinds, nameOf, states, ways } from "./words";

const fresh = ["privacy-requests", "person-privacy"];
/** As many as the server sends at a time. */
const PAGE = 100;
const version = (r: Ask) => ({ "If-Match": `"${r.version}"` });
const due = (r: Ask) => (r.state !== "open" ? "" : r.due_on ? (r.late ? <Problem>{`Overdue since ${date(r.due_on)}`}</Problem> : date(r.due_on)) : "Waiting for proof of identity");

export function Requests({ closed }: { closed: boolean }) {
  const [text, setText] = useState(""), [kind, setKind] = useState("");
  const search = useDeferredValue(text.trim());
  const all = useInfiniteQuery({
    queryKey: ["privacy-requests", closed, search, kind],
    initialPageParam: 0,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/privacy-requests", { params: { query: { state: closed ? "closed" : "open", search: search || undefined, kind: kind || undefined, skip: pageParam } } })),
    getNextPageParam: (last, pages) => (last.length === PAGE ? pages.length * PAGE : undefined),
    placeholderData: (before) => before,
  });
  const [open, setOpen] = useState<string>();
  const rows = all.data?.pages.flat(), one = rows?.find((r) => r.id === open), looking = Boolean(search || kind);
  return (
    <>
      <Search label="Search privacy requests" hint="Search by name" value={text} onChange={setText}>
        <select aria-label="Request" value={kind} onChange={(e) => setKind(e.target.value)}><option value="">Any request</option>{Object.entries(kinds).map(([k, w]) => <option key={k} value={k}>{w}</option>)}</select>
      </Search>
      {all.error ? <Failed error={all.error} again={() => all.refetch()} /> : !rows ? <Loading /> : !rows.length && looking ? <Empty title="No request matches" /> : !rows.length ? <Empty title={closed ? "Nothing answered yet" : "No open requests"}>{!closed && "Add a request here when someone asks for their data by email, by phone or at the desk. It has to be answered within a month."}</Empty> : (
        <List label="Privacy requests" rows={rows} old={all.isPlaceholderData} more={all.hasNextPage ? { busy: all.isFetchingNextPage, load: () => void all.fetchNextPage() } : undefined} id={(r) => r.id} name={nameOf} sub={(r) => kinds[r.kind]} open={(r) => setOpen(r.id)} current={open} columns={[
          { name: "Received", cell: (r) => date(r.came_in) },
          { name: "Assigned to", cell: (r) => r.handled_by ?? "No one yet" },
          closed ? { name: "Answer", phone: true, cell: (r) => <>{states[r.state]}{r.answered_on && <small>{date(r.answered_on)}</small>}</> } : { name: "Due", phone: true, wraps: true, cell: due },
        ]} />
      )}
      {one && <OneRequest key={`${one.id} ${one.version}`} of={one} onClose={() => setOpen(undefined)} />}
    </>
  );
}

/** A request that came by email, by phone, by letter or at the desk. */
export function NewRequest({ person, onClose }: { person?: Someone; onClose: () => void }) {
  const today = useToday();
  const [who, setWho] = useState<Someone | null>(person ?? null);
  const [unknown, setUnknown] = useState(false);
  const add = useChange((body: Schemas["NewPrivacyRequest"], key) => ask(api.POST("/v1/privacy-requests", { headers: key, body })), { fresh, done: () => { toast("Request added."); onClose(); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim();
    add.go({ person_id: unknown ? undefined : who?.id, asker: unknown ? get("asker") : undefined, kind: get("kind"), what: get("what"), came_by: get("came_by"), came_in: get("came_in") || today, no_news: form.has("no_news") });
  };
  return (
    <Dialog title="Add a privacy request" wide onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {!person && (unknown ? <Field label="Who is asking" name="asker" hint="Such as a name and an email address" error={add.wrong("asker")} autoComplete="off" /> : <PersonField label="Who is asking" value={who} onChange={setWho} error={who ? undefined : add.wrong("asker") ?? add.wrong("person_id")} />)}
        {!person && <Tick label="They are not in Harbor" checked={unknown} onChange={(e) => setUnknown(e.target.checked)} />}
        <Choose label="Request" name="kind" defaultValue="" error={add.wrong("kind")}><option value="" disabled>Choose one</option>{Object.entries(kinds).map(([k, w]) => <option key={k} value={k}>{w}</option>)}</Choose>
        <Area label="In their words" name="what" error={add.wrong("what")} />
        <Choose label="Received by" name="came_by" defaultValue="email" error={add.wrong("came_by")}>{Object.entries(ways).filter(([k]) => k !== "own_page").map(([k, w]) => <option key={k} value={k}>{w}</option>)}</Choose>
        <DateField label="Received on" name="came_in" start={today} max={today} hint="The day it reached the club, even if it was read later" error={add.wrong("came_in")} />
        {!unknown && <Tick label="Stop news and offers now" name="no_news" />}
        {add.error && !["asker", "person_id", "kind", "what", "came_by", "came_in"].some(add.wrong) && <Failed error={add.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.busy}>Add request</Button></footer>
      </form>
    </Dialog>
  );
}

function OneRequest({ of: r, onClose }: { of: Ask; onClose: () => void }) {
  const [doing, setDoing] = useState<"details" | "longer" | "answer">();
  const close = () => setDoing(undefined);
  return (
    <SidePanel title={kinds[r.kind] ?? r.kind} about={nameOf(r)} onClose={onClose}>
      <Facts rows={[
        ["Person", r.person_id && <Link className="link" to={`/members/${r.person_id}/privacy`}>{r.person}</Link>], ["Asked by", r.asked_by], ["Request", <span key="what" className="said">{r.what}</span>],
        ["Received", `${date(r.came_in)}. ${ways[r.came_by]}`], ["Due", due(r)], ["Extended", r.longer_told_on && `They were told on ${date(r.longer_told_on)}. ${r.longer_why}`],
        ["Identity", r.proven_on ? `${r.proven_how}. ${date(r.proven_on)}` : r.proof_asked_on ? `Proof requested on ${date(r.proof_asked_on)}` : r.came_by === "own_page" ? "They were signed in" : "Not checked yet"],
        ["Assigned to", r.handled_by ?? "No one yet"], ["Status", r.state !== "open" && states[r.state]], ["Answer", r.answer && <span key="a" className="said">{r.answer}</span>], ["Answered", r.answered_on && date(r.answered_on)],
      ]} />
      {r.runs_there && <p className="hint">Your current system still runs this person. Do the same there too. The due date does not move.</p>}
      {r.state === "open" && <div className="actions after-facts"><Button kind="main" onClick={() => setDoing("answer")}>Record the answer</Button><Button onClick={() => setDoing("details")}>Edit details</Button>{r.kind !== "complaint" && !r.longer_told_on && r.due_on && !r.late && <Button onClick={() => setDoing("longer")}>Extend</Button>}</div>}
      {doing === "details" && <Details of={r} onClose={close} />}
      {doing === "longer" && <Extend of={r} onClose={close} />}
      {doing === "answer" && <Answer of={r} onClose={close} />}
    </SidePanel>
  );
}

function Details({ of: r, onClose }: { of: Ask; onClose: () => void }) {
  const today = useToday();
  const staff = useQuery({ queryKey: ["staff"], queryFn: () => ask(api.GET("/v1/staff")), retry: false });
  const [who, setWho] = useState<Someone | null>(null);
  const save = useChange((body: Schemas["RequestChange"], key) => ask(api.PUT("/v1/privacy-requests/{id}", { params: { path: { id: r.id }, header: version(r) }, headers: key, body })), { fresh, done: () => { toast("Changes saved."); onClose(); } });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = new FormData(e.currentTarget), get = (n: string) => String(form.get(n) ?? "").trim() || undefined;
    save.go({ proof_asked_on: get("proof_asked_on"), proven_on: get("proven_on"), proven_how: get("proven_how"), handled_by_id: get("handled_by_id") ?? (staff.data ? undefined : r.handled_by_id), person_id: who?.id ?? r.person_id });
  };
  const fields = ["proof_asked_on", "proven_on", "proven_how", "handled_by_id", "person_id"];
  return (
    <Dialog title="Edit the request" wide onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {!r.person_id && <PersonField label="Person in Harbor" optional value={who} onChange={setWho} error={save.wrong("person_id")} />}
        {staff.data && <Choose label="Assigned to" optional name="handled_by_id" defaultValue={r.handled_by_id ?? ""} error={save.wrong("handled_by_id")}><option value="">No one yet</option>{staff.data.filter((s) => s.state !== "off").map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</Choose>}
        <DateField label="Proof of identity requested on" optional name="proof_asked_on" start={r.proof_asked_on} min={r.came_in} max={today} hint="Only when you have a real doubt. The due date waits until the proof arrives" error={save.wrong("proof_asked_on")} />
        <DateField label="Identity checked on" optional name="proven_on" start={r.proven_on} min={r.came_in} max={today} error={save.wrong("proven_on")} />
        <Field label="How it was checked" optional name="proven_how" defaultValue={r.proven_how ?? ""} hint="Such as Showed an ID at the desk. Do not keep a copy of it" error={save.wrong("proven_how")} autoComplete="off" />
        {save.error && !fields.some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Save changes</Button></footer>
      </form>
    </Dialog>
  );
}

function Extend({ of: r, onClose }: { of: Ask; onClose: () => void }) {
  const today = useToday();
  const save = useChange((form: FormData, key) => ask(api.POST("/v1/privacy-requests/{id}/longer", { params: { path: { id: r.id }, header: version(r) }, headers: key, body: { why: String(form.get("why") ?? "").trim(), told_on: String(form.get("told_on") || today) } })), { fresh, done: () => { toast("The request has two more months."); onClose(); } });
  return (
    <Dialog title="Extend by two months" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); save.go(new FormData(e.currentTarget)); }} noValidate>
        <p>Only for a complex request, or many requests from the same person. Tell them the reason within the first month.</p>
        <Area label="Reason you gave them" name="why" error={save.wrong("why")} />
        <DateField label="They were told on" name="told_on" start={today} min={r.came_in} max={today} error={save.wrong("told_on")} />
        {save.error && !["why", "told_on"].some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Extend</Button></footer>
      </form>
    </Dialog>
  );
}

function Answer({ of: r, onClose }: { of: Ask; onClose: () => void }) {
  const today = useToday();
  const [state, setState] = useState("done");
  const save = useChange((form: FormData, key) => ask(api.POST("/v1/privacy-requests/{id}/answer", { params: { path: { id: r.id }, header: version(r) }, headers: key, body: { state, answer: String(form.get("answer") ?? "").trim(), answered_on: String(form.get("answered_on") || today) } })), { fresh, done: () => { toast("Answer recorded."); onClose(); } });
  return (
    <Dialog title="Record the answer" wide onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); save.go(new FormData(e.currentTarget)); }} noValidate>
        <fieldset className="ways"><legend>Outcome</legend>{[["done", "Done"], ["refused", "Refused"]].map(([v, w]) => <label key={v}><input type="radio" name="state" checked={state === v} onChange={() => setState(v!)} />{w}</label>)}</fieldset>
        <Area label="What you told them" name="answer" rows={5} hint={state === "refused" ? "Give the reason, and say that they can complain to the authority or go to court" : "Harbor does not send this. Write to them yourself"} error={save.wrong("answer")} />
        <DateField label="They were told on" name="answered_on" start={today} min={r.came_in} max={today} error={save.wrong("answered_on")} />
        {save.error && !["answer", "answered_on"].some(save.wrong) && <Failed error={save.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.busy}>Record answer</Button></footer>
      </form>
    </Dialog>
  );
}
