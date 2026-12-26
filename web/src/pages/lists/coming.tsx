import type { Schemas } from "../../api";
import { date, local } from "../../format";
import { find } from "../../lists";
import { may, useSession } from "../../session";
import { Button, type Col, type FilterField, ListPage, Panel, type View } from "../../ui";
import { nameOf, rightToUndo } from "../memberships/data";
import { because } from "../memberships/history";
import { useTakeBack } from "../memberships/take-back";
import { club, Facts, options, useColumns } from "./shared";

type Change = Schemas["Upcoming"];
const kinds: Record<string, string> = {
  freeze: "Freeze", unfreeze: "End of freeze", cancel: "Leaving", buy_out: "Leaving early", change_plan: "Change plan", price: "Price", transfer_club: "Move club", transfer_person: "Transfer to another person", change_payer: "Change payer",
  extend: "Extend", free_days: "Free days", add_person: "Add a person", remove_person: "Remove a person", add_addon: "Add an extra", end_addon: "End an extra", start_share: "Company pays", end_share: "Company stops paying",
};
/** A sentence in a cell has no full stop. */
const said = (text: string) => local(text).replace(/\.$/, "");

const all: Col<Change>[] = [
  { key: "club", name: "Club", width: 165, sort: "club", spare: 4, cell: (e) => e.club, phone: "below" },
  { key: "kind", name: "Change", width: 150, cell: nameOf, phone: "below" },
  { key: "text", name: "Details", width: 190, spare: 3, cell: (e) => <span title={said(e.text)}>{said(e.text)}</span> },
  { key: "on", name: "On", width: 120, sort: "on", cell: (e) => (e.why_not ? <span className="late">Will not happen</span> : date(e.on)), phone: "right" },
  { key: "by", name: "By", width: 140, spare: 2, cell: (e) => e.by },
  { key: "reason", name: "Reason", width: 180, spare: 1, cell: because },
  { key: "plan", name: "Membership", width: 160, off: true, cell: (e) => e.plan },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "leaving", name: "Leaving", where: ["kind:any:cancel,buy_out"] }, { id: "freezes", name: "Freezes", where: ["kind:any:freeze,unfreeze"] },
  { id: "plans", name: "Change plan", where: ["kind:any:change_plan"] }, { id: "prices", name: "Prices", where: ["kind:any:price"], later: true },
];
const fields: FilterField[] = [{ key: "kind", name: "Change", kind: "choice", options: options(kinds) }, club, { key: "on", name: "On", kind: "day" }, { key: "person_id", name: "Member", kind: "pick", find: find("people") }];

/** Every change that was planned and has not happened yet, soonest first. */
export function Coming() {
  const session = useSession().data, [takeBack, sure] = useTakeBack(), columns = useColumns(all);
  const undoes = (e: Change) => e.can_undo && may(session, [rightToUndo(e.kind)]), page = (e: Change) => (e.person_id ? `/members/${e.person_id}` : "/coming");
  return (
    <>
    <ListPage<Change>
      list="membership-changes" title="Scheduled changes" noun={["change", "changes"]} hint="Name, number, phone or email" sort="on" first={{ name: "Member", width: 200, sort: "name", cell: (e) => e.person ?? "Nobody" }} columns={columns} views={views} fields={fields} to={page}
      menu={(e) => [...(e.person_id ? [{ name: "Open the member", to: page(e) }] : []), ...(undoes(e) ? [{ name: "Undo this change", do: () => takeBack(e) }] : [])]}
      empty={{ title: "Nothing is planned", children: "A freeze, a new plan or a last day that is still ahead shows here." }}
      panel={(e, close) => (
        <Panel key={e.id} title={e.person ?? "Nobody"} about={[e.plan, e.club].filter(Boolean).join(", ")} to={e.person_id ? page(e) : undefined} follows onClose={close} foot={undoes(e) && <Button onClick={() => takeBack(e, close)}>Undo this change</Button>}>
          <Facts rows={[["Change", nameOf(e)], ["Details", said(e.text)], ["On", date(e.on)], ["Will not happen", e.why_not && <span className="late">{said(e.why_not)}</span>], ["By", `${e.by}, ${date(e.at.slice(0, 10))}`], ["Reason", because(e)]]} />
        </Panel>
      )}
    />
    {sure}
    </>
  );
}
