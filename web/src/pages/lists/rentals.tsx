import type { Schemas } from "../../api";
import { count, date, many } from "../../format";
import { useMay } from "../../session";
import { type Col, type FilterField, LinkButton, ListPage, Panel, type View } from "../../ui";
import { clockOf, dayOf } from "../schedule/plan";
import { heldUntil, rentalWords } from "../schedule/rental";
import { useRequests } from "../schedule/requests";
import { club, Facts, options, useColumns } from "./shared";

type Rental = Schemas["RentalAgreementRow"];
const next = (r: Rental) => (r.next_local ? `${date(dayOf(r.next_local))}, ${clockOf(r.next_local)}` : <span className="quiet">None</span>);
const state = (r: Rental) => (r.state === "held" && r.held_until_local ? <span className="stands">Held until {heldUntil(r.held_until_local)}</span> : r.state === "confirmed" && !r.left ? <span className="quiet">Past</span> : rentalWords[r.state]);
const all: Col<Rental>[] = [
  { key: "renter", name: "Rented by", width: 210, cell: (r) => r.renter, phone: "below" },
  { key: "state", name: "Status", width: 210, cell: state, phone: "below" },
  { key: "next", name: "Next date", width: 200, sort: "next", cell: next, phone: "right" },
  { key: "space", name: "Room", width: 170, spare: 2, cell: (r) => r.next_space },
  { key: "left", name: "Dates left", width: 120, right: true, spare: 3, cell: (r) => count(r.left) },
  { key: "pays", name: "Payment", width: 180, spare: 1, cell: () => "Paid outside Harbor" },
  { key: "club", name: "Club", width: 190, cell: (r) => r.club },
  { key: "number", name: "Number", width: 110, off: true, sort: "number", cell: (r) => count(r.number) },
];
const views: View[] = [
  { id: "coming", name: "Coming", where: ["next:empty:no"] },
  { id: "held", name: "Held", where: ["state:any:held"], sort: "held_until" },
  { id: "confirmed", name: "Confirmed", where: ["state:any:confirmed", "next:empty:no"] },
  { id: "past", name: "Past", where: ["next:empty:yes"], sort: "-number" },
];
const fields: FilterField[] = [club, { key: "state", name: "Status", kind: "choice", options: options(rentalWords) }, { key: "next", name: "Next date", kind: "day" }, { key: "held_until", name: "Held until", kind: "day" }];

/** Who rents a room, on one date or on many. */
export function Rentals() {
  const columns = useColumns(all), books = useMay("bookings.write");
  const waits = useRequests().data?.filter((r) => r.state === "asked").length;
  const add = books && <LinkButton kind="main" to="/rentals/new">New rental</LinkButton>;
  return (
    <ListPage<Rental>
      list="rental-agreements" title="Rentals" noun={["rental", "rentals"]} hint="Name, number or what for" sort="next" first={{ name: "What for", width: 230, sort: "title", cell: (r) => r.title }} columns={columns} views={views} fields={fields} actions={add}
      besides={[{ name: "Requests", to: "/rentals/requests", waits }]} to={(r) => `/rentals/${r.id}`}
      empty={{ title: "No rentals yet", children: "Keep a room for a school, a company or a person, on one date or on many.", action: add }}
      panel={(r, close) => (
        <Panel key={r.id} title={r.title} about={`Rental ${count(r.number)}`} to={`/rentals/${r.id}`} follows onClose={close}>
          <Facts rows={[["Rented by", r.renter], ["Status", state(r)], ["Next date", r.next_local && next(r)], ["Room", r.next_space], ["Dates left", r.left > 0 && many(r.left, "date")], ["People", r.people && count(r.people)], ["Payment", "Paid outside Harbor"]]} />
        </Panel>
      )}
    />
  );
}
