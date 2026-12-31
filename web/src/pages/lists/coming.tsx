import type { Schemas } from "../../api";
import { dayAt, useClub } from "../../club";
import { date, local } from "../../format";
import { find } from "../../lists";
import { may, useSession } from "../../session";
import { Button, type Col, type FilterField, ListPage, Panel, type View } from "../../ui";
import { changeNames, nameOf, rightToUndo } from "../memberships/data";
import { because } from "../memberships/history";
import { useTakeBack } from "../memberships/take-back";
import { club, Facts, options, useColumns } from "./shared";

type Change = Schemas["Upcoming"];
/** A sentence in a cell has no full stop. */
const said = (text: string) => local(text).replace(/\.$/, "");

/** The club a member moves away from stands in a column of its own. */
const short = (e: Change) => said(e.text.replace(`From ${e.club} to `, "To "));

const all: Col<Change>[] = [
  { key: "club", name: "Club", width: 165, sort: "club", spare: 4, cell: (e) => e.club, phone: "below" },
  { key: "kind", name: "Change", width: 150, cell: nameOf, phone: "below" },
  { key: "text", name: "Details", width: 190, spare: 3, cell: (e) => <span title={said(e.text)}>{short(e)}</span> },
  { key: "on", name: "On", width: 120, sort: "on", cell: (e) => (e.why_not ? <span className="late">Will not happen</span> : date(e.on)), phone: "right" },
  { key: "by", name: "By", width: 140, spare: 2, cell: (e) => e.by },
  { key: "reason", name: "Reason", width: 180, spare: 1, cell: because },
  { key: "plan", name: "Membership", width: 160, off: true, cell: (e) => e.plan },
];
const views: View[] = [
  { id: "all", name: "All" }, { id: "leaving", name: "Leaving", where: ["kind:any:cancel,buy_out"] }, { id: "freezes", name: "Freezes", where: ["kind:any:freeze,unfreeze"] },
  { id: "plans", name: "Plan changes", where: ["kind:any:change_plan"] }, { id: "prices", name: "Price changes", where: ["kind:any:price"], later: true },
];
const fields: FilterField[] = [{ key: "kind", name: "Change", kind: "choice", options: options(changeNames) }, club, { key: "on", name: "On", kind: "day" }, { key: "person_id", name: "Member", kind: "pick", find: find("people") }];

/** Every change that was planned and has not happened yet, soonest first. */
export function Coming() {
  const session = useSession().data, [takeBack, sure] = useTakeBack(), columns = useColumns(all), { clubs } = useClub();
  const undoes = (e: Change) => e.can_undo && may(session, [rightToUndo(e.kind)]), page = (e: Change) => (e.person_id ? `/members/${e.person_id}` : "/coming");
  return (
    <>
    <ListPage<Change>
      list="membership-changes" title="Scheduled changes" noun={["change", "changes"]} hint="Name, number, phone or email" sort="on" first={{ name: "Member", width: 200, sort: "name", cell: (e) => e.person ?? "Nobody" }} columns={columns} views={views} fields={fields} to={page}
      menu={(e) => [...(e.person_id ? [{ name: "Open the member", to: page(e) }] : []), ...(undoes(e) ? [{ name: "Undo this change", do: () => takeBack(e) }] : [])]}
      empty={{ title: "Nothing is planned", children: "A freeze, a new plan or a last day that is still ahead shows here." }}
      panel={(e, close) => (
        <Panel key={e.id} title={e.person ?? "Nobody"} about={[e.plan, e.club].filter(Boolean).join(", ")} to={e.person_id ? page(e) : undefined} follows onClose={close} foot={undoes(e) && <Button onClick={() => takeBack(e, close)}>Undo this change</Button>}>
          <Facts rows={[["Change", nameOf(e)], ["Details", said(e.text)], ["On", date(e.on)], ["Will not happen", e.why_not && <span className="late">{said(e.why_not)}</span>], ["By", `${e.by}, ${date(dayAt(e.at, clubs, clubs.find((c) => c.id === e.club_id)))}`], ["Reason", because(e)]]} />
        </Panel>
      )}
    />
    {sure}
    </>
  );
}
