import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Navigate, useParams } from "react-router";
import { read } from "../../api";
import { ago, hour, phone, soon } from "../../format";
import type { Answer } from "../../lists";
import { useScope } from "../../scope";
import { useMay } from "../../session";
import { type Bulk, Button, type Chosen, type Col, DateField, Field, type FilterField, LinkButton, ListPage, Many, Panel, Segments, type View } from "../../ui";
import { useAddress, useKinds } from "../content/data";
import { New } from "../content/dialogs";

/** One club, with its hours when somebody wrote them. */
type Hours = { opens: string; closes: string };
type Club = { id: string; name: string; item_id: string | null; live: boolean; draft: boolean; today: Hours[]; next: { on: string; hours: Hours | null; why: string | null } | null; phone: string | null; changed_at: string | null; changed_by: string | null };
const from = (h: Hours) => `${hour(h.opens)} to ${hour(h.closes)}`;
const now = (r: Club) => (!r.item_id ? <span className="problem">Not set</span> : !r.live ? "Not published" : r.today.map(from).join(", ") || "Closed");
const next = (r: Club) => r.next && `${soon(r.next.on)}, ${r.next.hours ? from(r.next.hours) : "closed"}`;
const columns: Col<Club>[] = [
  { key: "today", name: "Open today", width: 190, cell: now, phone: "right" },
  { key: "next_on", name: "Next different day", width: 220, sort: "next_on", cell: next, phone: "below" },
  { key: "why", name: "Why", width: 150, cell: (r) => r.next?.why },
  { key: "phone", name: "Phone", width: 150, cell: (r) => r.phone && phone(r.phone) },
  { key: "changed_at", name: "Last change", width: 130, sort: "changed_at", cell: (r) => r.changed_at && ago(r.changed_at) },
  { key: "changed_by", name: "Changed by", width: 160, off: true, cell: (r) => r.changed_by },
];
const views: View[] = [{ id: "all", name: "All" }, { id: "different", name: "Different days ahead", where: ["next_on:empty:no"], sort: "next_on" }, { id: "missing", name: "Not set", where: ["set:is:no"] }];
const fields: FilterField[] = [{ key: "next_on", name: "Next different day", kind: "day" }, { key: "set", name: "Hours set", kind: "yes" }];

/** When every club is open. */
export function ClubHours() {
  const { kind: code } = useParams(), kind = useKinds().data?.find((k) => k.code === "club_details"), address = useAddress(), writes = useMay("content.write"), scope = useScope();
  const [adding, setAdding] = useState<string[]>(), [doing, setDoing] = useState<Chosen<Club>>();
  const missing = useQuery({ queryKey: ["list", "club-hours", "missing", scope.param], queryFn: () => read<Answer<Club>>("/v1/club-hours/page", { scope: scope.param, where: ["set:is:no"], limit: 1 }), enabled: writes }).data?.rows[0];
  if (code) return <Navigate to="/settings/club-hours" replace />;
  const bulk: Bulk<Club>[] = writes ? [{ name: "Set a different day", action: "club-hours.day", key: "d", run: setDoing }] : [];
  return (
    <>
      <ListPage<Club>
        list="club-hours" title="Club hours" noun={["club", "clubs"]} hint="Name of a club" sort="name" first={{ name: "Club", width: 260, sort: "name", cell: (r) => r.name }} columns={columns} views={views} fields={fields} bulk={bulk}
        to={(r) => (r.item_id ? address("club_details", r.item_id) : `/settings/club-hours?open=${r.id}`)} actions={missing && writes && <Button kind="main" onClick={() => setAdding([missing.id])}>New club hours</Button>}
        empty={{ title: "No clubs here" }}
        panel={(r, close) => (
          <Panel key={r.id} title={r.name} about={r.draft ? "Has a draft" : undefined} to={r.item_id ? address("club_details", r.item_id) : undefined} follows onClose={close} foot={r.item_id ? <LinkButton to={address("club_details", r.item_id)}>{writes ? "Edit hours" : "Open"}</LinkButton> : writes ? <Button kind="main" onClick={() => setAdding([r.id])}>Set the hours</Button> : undefined}>
            <dl className="sheet-facts">{([["Open today", now(r)], ["Next different day", next(r)], ["Why", r.next?.why], ["Phone", r.phone && phone(r.phone)], ["Last change", r.changed_at && `${ago(r.changed_at)}${r.changed_by ? `, ${r.changed_by}` : ""}`]] as const).filter(([, v]) => v).map(([name, v]) => <div key={name}><dt>{name}</dt><dd>{v}</dd></div>)}</dl>
          </Panel>
        )}
      />
      {adding && kind && <New kind={kind} start={{ clubs: adding }} onClose={() => setAdding(undefined)} />}
      {doing && <Different what={doing} onClose={() => setDoing(undefined)} />}
    </>
  );
}

/** One day on which all chosen clubs keep other hours, such as a holiday. */
function Different({ what, onClose }: { what: Chosen<Club>; onClose: () => void }) {
  const [on, setOn] = useState<string | null>(null), [open, setOpen] = useState(false), [from, setFrom] = useState(""), [to, setTo] = useState(""), [why, setWhy] = useState("");
  return (
    <Many title="Set a different day" list="club-hours" action="club-hours.day" set={open ? { on, opens: from, closes: to, why: why.trim() || null } : { on, closed: true, why: why.trim() || null }} what={what} noun={["club", "clubs"]} ready={on !== null && (!open || (from !== "" && to !== ""))} button={(n) => (n ? `Set for ${n === 1 ? "1 club" : `${n} clubs`}` : "Set")} done="Set." onClose={onClose}>
      <DateField label="Day" value={on} onChange={setOn} />
      <Segments label="That day" value={open ? "open" : "closed"} options={[{ value: "closed", name: "Closed" }, { value: "open", name: "Open at other hours" }]} onChange={(v) => setOpen(v === "open")} />
      {open && <div className="two"><Field label="Opens" type="time" value={from} onChange={(e) => setFrom(e.target.value)} /><Field label="Closes" type="time" value={to} onChange={(e) => setTo(e.target.value)} /></div>}
      <Field label="Why" optional maxLength={60} value={why} placeholder="Christmas Day" onChange={(e) => setWhy(e.target.value)} />
    </Many>
  );
}
