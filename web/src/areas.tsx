import type { ComponentType } from "react";
import { Activity } from "./pages/activity";
import { PretendPage, PretendToPay, Stored } from "./pages/billing/account";
import { InvoicePage, Invoices } from "./pages/billing/invoices";
import { Matching, PayoutPage } from "./pages/billing/matching";
import { Owed } from "./pages/billing/owed";
import { Payments } from "./pages/billing/payments";
import { RunPage } from "./pages/billing/run";
import { Runs } from "./pages/billing/runs";
import { Setup } from "./pages/billing/setup";
import { Member } from "./pages/member";
import { Members } from "./pages/members";
import { Coming } from "./pages/memberships/coming";
import { Companies, CompanyPage } from "./pages/memberships/companies";
import { Increase, Increases } from "./pages/memberships/increases";
import { Join } from "./pages/memberships/join";
import { Import, MoveData } from "./pages/move";
import { MoveOf } from "./pages/moving";
import { MovingPayments } from "./pages/moving-payments";
import { Plans } from "./pages/plans";
import { Classes } from "./pages/schedule/classes";
import { Closures } from "./pages/schedule/closures";
import { Coach } from "./pages/schedule/coach";
import { Coaches, CoverBoard, MyDay, Payroll } from "./pages/schedule/coaches";
import { Program } from "./pages/schedule/program";
import { Programs } from "./pages/schedule/programs";
import { Rooms } from "./pages/schedule/rooms";
import { ScheduleSetup } from "./pages/schedule/setup";
import { Weekly } from "./pages/schedule/weekly";
import { Today } from "./pages/today";
import { Updates } from "./pages/updates";

/** The words of the black bar, in this order. One without a page is not shown. */
const order = ["Today", "Schedule", "Members", "Billing", "Plans", "Website", "Settings"] as const;

export type Place = {
  area: (typeof order)[number]; name: string; to: string; page: ComponentType;
  /** Pages below it, such as ":id". A page with views of its own ends in "/*". */
  inner?: Record<string, ComponentType>;
  /** Fills the screen, without the bars. */
  alone?: boolean;
  /** Other words people look for it with. */
  also?: string;
};

/** Every page of Harbor. A new one adds its line here: the two bars, the menu of a phone, the search and the address all read this list. */
export const places: Place[] = [
  { area: "Today", name: "Today", to: "/", page: Today, also: "overview home start" },
  { area: "Today", name: "My day", to: "/my-day", page: MyDay, also: "coach teach own classes" },
  { area: "Schedule", name: "Classes", to: "/schedule", page: Classes, also: "timetable calendar week check in" },
  { area: "Schedule", name: "Weekly plan", to: "/weekly", page: Weekly, also: "pattern repeat series" },
  { area: "Schedule", name: "Programs", to: "/programs", page: Programs, inner: { ":id": Program }, also: "seasons camps leagues lessons teams" },
  { area: "Schedule", name: "Courts and pools", to: "/rooms", page: Rooms, also: "rooms studios spaces" },
  { area: "Schedule", name: "Coaches", to: "/coaches", page: Coaches, inner: { cover: CoverBoard, pay: Payroll, ":id": Coach }, also: "instructors teachers cover payroll hours" },
  { area: "Schedule", name: "Closures", to: "/closures", page: Closures, inner: { "*": Closures }, also: "holds rent rental requests" },
  { area: "Schedule", name: "Set up", to: "/schedule-setup", page: ScheduleSetup, inner: { "*": ScheduleSetup }, also: "activities booking rules levels qualifications" },
  { area: "Members", name: "Everyone", to: "/members", page: Members, inner: { join: Join, ":id/*": Member }, also: "people find" },
  { area: "Members", name: "Coming changes", to: "/coming", page: Coming, also: "planned freezes leaving upcoming" },
  { area: "Members", name: "Companies", to: "/companies", page: Companies, inner: { ":id": CompanyPage }, also: "corporate employer agreements" },
  { area: "Billing", name: "Runs", to: "/billing", page: Runs, inner: { ":id": RunPage, "stored/:id": Stored, "pretend/:id": PretendPage, "pretend-pay/:id": PretendToPay }, also: "bill month charge" },
  { area: "Billing", name: "Owed", to: "/owed", page: Owed, also: "debt late failed payments declined" },
  { area: "Billing", name: "Invoices", to: "/invoices", page: Invoices, inner: { ":id": InvoicePage }, also: "bills credit notes" },
  { area: "Billing", name: "Payments", to: "/payments", page: Payments, also: "charges refunds money" },
  { area: "Billing", name: "Matching", to: "/matching", page: Matching, inner: { ":id": PayoutPage }, also: "bank payouts deposits checks cash" },
  { area: "Billing", name: "Setup", to: "/billing-setup", page: Setup, inner: { "*": Setup }, also: "provider tax accounts journal export settings" },
  { area: "Plans", name: "Plans", to: "/plans", page: Plans, also: "prices memberships" },
  { area: "Plans", name: "Price increases", to: "/price-increases", page: Increases, inner: { ":id": Increase } },
  { area: "Settings", name: "Move data", to: "/move", page: MoveData, inner: { ":id": Import, "club/:id/*": MoveOf }, also: "import export files copy download" },
  { area: "Settings", name: "Moving payments", to: "/moving-payments", page: MovingPayments, inner: { ":view": MovingPayments }, also: "cards switch provider old system charge import" },
  { area: "Settings", name: "Activity", to: "/activity", page: Activity, also: "history log audit" },
  { area: "Settings", name: "Updates", to: "/updates", page: Updates, also: "version release" },
];

export const areas = order.map((name) => ({ name, pages: places.filter((p) => p.area === name) })).filter((a) => a.pages.length > 0);
/** The page an address belongs to. */
export const placeOf = (path: string) => places.find((p) => p.to === path || (p.to !== "/" && path.startsWith(`${p.to}/`)));
