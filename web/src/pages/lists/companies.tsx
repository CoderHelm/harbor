import { useState } from "react";
import { useNavigate } from "react-router";
import type { Schemas } from "../../api";
import { count, date } from "../../format";
import { everywhere, useSession } from "../../session";
import { Button, type Col, type FilterField, ListPage, type View } from "../../ui";
import { Details } from "../memberships/companies";
import { options } from "./shared";

type Company = Schemas["ListedCompany"];
const agreements: Record<string, string> = { current: "Agreed", ends_soon: "Ends soon", starts: "Starts later", none: "None" };

function Agreement({ row: c }: { row: Company }) {
  if (c.agreement === "none") return <span className="quiet">None</span>;
  if (c.agreement === "starts") return <>From {c.starts_on && date(c.starts_on)}</>;
  return c.until ? <span className={c.agreement === "ends_soon" ? "stands" : undefined}>Until {date(c.until)}</span> : <>No end</>;
}
const all: Col<Company>[] = [
  { key: "until", name: "Agreement", width: 190, sort: "until", cell: (c) => <Agreement row={c} />, phone: "below" },
  { key: "contact", name: "Contact", width: 200, spare: 2, cell: (c) => c.contact_name },
  { key: "email", name: "Email", width: 260, spare: 1, cell: (c) => c.contact_email },
  { key: "people", name: "People", width: 110, right: true, sort: "people", cell: (c) => count(c.people) },
  { key: "memberships", name: "Memberships paid for", width: 180, right: true, sort: "memberships", cell: (c) => count(c.memberships), phone: "right" },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "current", name: "Agreed", where: ["agreement:any:current,ends_soon"] },
  { id: "soon", name: "Ends soon", where: ["agreement:any:ends_soon"], sort: "until" }, { id: "none", name: "No agreement", where: ["agreement:any:none"] },
];
const fields: FilterField[] = [
  { key: "agreement", name: "Agreement", kind: "choice", options: options(agreements) }, { key: "until", name: "Agreement until", kind: "day" },
  { key: "people", name: "People", kind: "number" }, { key: "memberships", name: "Memberships paid for", kind: "number" },
];

/** Companies that pay a part for their people. */
export function Companies() {
  const [adding, setAdding] = useState(false), go = useNavigate();
  const session = useSession().data, writes = everywhere(session, "people.write") && everywhere(session, "memberships.write");
  return (
    <>
      <ListPage<Company>
        list="companies" title="Companies" noun={["company", "companies"]} hint="Name or contact" sort="name" first={{ name: "Company", width: 260, sort: "name", cell: (c) => c.name }} columns={all} views={views} fields={fields} to={(c) => `/companies/${c.id}`}
        actions={writes && <Button kind="main" onClick={() => setAdding(true)}>Add a company</Button>} empty={{ title: "No companies yet", children: "A company here pays a part of the membership of its people." }}
      />
      {adding && <Details onClose={() => setAdding(false)} onDone={(c) => go(`/companies/${c.id}`)} />}
    </>
  );
}
