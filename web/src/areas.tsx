import type { ComponentType } from "react";
import { HOSTED } from "./hosting";
import { Activity } from "./pages/activity";
import { PretendPage, PretendToPay, Stored } from "./pages/billing/account";
import { Calendar, OneRelease, Releases, Reviews } from "./pages/content/going";
import { Images } from "./pages/content/images";
import { NewMembers } from "./pages/content/new-members";
import { ClubHours } from "./pages/lists/club-hours";
import { Prices } from "./pages/lists/prices";
import { Discounts, Kept, Sell, TaxCodes } from "./pages/lists/records";
import { Rules } from "./pages/lists/rules";
import { Entry } from "./pages/content/record";
import { InvoicePage } from "./pages/billing/invoices";
import { Matching, PayoutPage } from "./pages/billing/matching";
import { SharedPayouts } from "./pages/billing/shared-payouts";
import { Payments } from "./pages/billing/payments";
import { RunPage } from "./pages/billing/run";
import { SharePage } from "./pages/billing/share";
import { Runs } from "./pages/billing/runs";
import { Unbilled } from "./pages/billing/unbilled";
import { Setup } from "./pages/billing/setup";
import { Access } from "./pages/desk/access";
import { Documents } from "./pages/desk/documents";
import { Entries } from "./pages/desk/entries";
import { FrontDesk } from "./pages/desk/front";
import { ScanMode } from "./pages/desk/scan-mode";
import { Messages } from "./pages/desk/messages";
import { Sales } from "./pages/desk/sales";
import { Stock } from "./pages/desk/stock";
import { Webhook, Webhooks } from "./pages/desk/webhooks";
import { Member } from "./pages/member";
import { Members } from "./pages/lists/members";
import { Companies } from "./pages/lists/companies";
import { Invoices } from "./pages/lists/invoices";
import { Unpaid } from "./pages/lists/unpaid";
import { Exceptions } from "./pages/memberships/exceptions";
import { Coming } from "./pages/lists/coming";
import { CompanyPage } from "./pages/memberships/companies";
import { Increases } from "./pages/lists/increases";
import { Increase } from "./pages/memberships/increases";
import { Join } from "./pages/memberships/join";
import { Import, MoveData } from "./pages/move";
import { MoveOf } from "./pages/moving";
import { MovingPayments } from "./pages/moving-payments";
import { Attendance } from "./pages/reports/attendance";
import { CoachesReport } from "./pages/reports/coaches";
import { Members as MembersReport } from "./pages/reports/members";
import { Overview } from "./pages/reports/overview";
import { Classes } from "./pages/schedule/classes";
import { MembersLook } from "./pages/screens/members-look";
import { CheckInScreens } from "./pages/screens/screens";
import { Closures } from "./pages/schedule/closures";
import { RentalPage } from "./pages/schedule/rental";
import { NewRental } from "./pages/schedule/rental-form";
import { Requests } from "./pages/schedule/requests";
import { Rentals } from "./pages/lists/rentals";
import { Coach } from "./pages/schedule/coach";
import { CoachCard, MyCard } from "./pages/schedule/coach-card";
import { CoverBoard, MyDay, Payroll } from "./pages/schedule/coaches";
import { Program } from "./pages/schedule/program";
import { Programs } from "./pages/schedule/programs";
import { Rooms } from "./pages/schedule/rooms";
import { ScheduleSetup } from "./pages/schedule/setup";
import { Weekly } from "./pages/schedule/weekly";
import { Running } from "./pages/running";
import { Clubs, NewClub } from "./pages/settings/clubs";
import { Help } from "./pages/settings/help";
import { Keys, NewKey } from "./pages/settings/keys";
import { NewPasskeys } from "./pages/settings/passkeys";
import { Check, Compare, RolePage, Roles } from "./pages/settings/roles";
import { Invite, User } from "./pages/settings/users";
import { CoachList } from "./pages/lists/coaches";
import { StaffList } from "./pages/lists/staff";
import { Way, Ways } from "./pages/settings/ways";
import { DEMO } from "./pages/demo";
import { SetUp, useLeft } from "./pages/set-up";
import { YourTeam } from "./pages/team";
import { Updates } from "./pages/updates";
import { everywhere, may, type Session, takesAll, toMembers } from "./session";

/** The areas of the menu, in this order. One without a page is not shown. */
const order = ["Overview", "Front desk", "Calendar", "Members", "Billing", "Products", "Reports", "Settings"] as const;
/** The parts of the settings, in this order. */
export const parts = ["Organization", "People", "Rules", "Money", "Connections and data"] as const;

export type Place = {
  area: (typeof order)[number]; /** Of a setting. */ part?: (typeof parts)[number]; name: string; to: string; page: ComponentType;
  /** Shown to people who may do any of these. */
  needs: string[];
  /** Opens only when this is so as well. */
  only?: (session?: Session) => boolean;
  /** And to people who may also do any of these. */
  and?: string[];
  /** In the menu only for people who may do any of these. The others reach it by a link. */
  menu?: string[];
  /** In the menu only when this is so of whoever is signed in. */
  when?: (session?: Session) => boolean;
  /** Pages below it, such as ":id". A page with views of its own ends in "/*". */
  inner?: Record<string, ComponentType>;
  /** What a page below it needs, where that is another right than the one for the list. */
  below?: Record<string, string[]>;
  /** Fills the screen, without the frame. */
  alone?: boolean;
  /** Reached by a link, and in no menu. */
  linked?: boolean;
  /** The page of the menu it belongs to, which is marked while this one is open. */
  under?: string;
  /** Other words people look for it with. */
  also?: string;
};

/** The bills of one member open for whoever may see them, and the lists only for whoever sees the billing of the club. */
const oneMember = ["accounts.read"];

/** Every page of Harbor. A new one adds its line here: the menu, the settings, the search and the address all read this list. */
export const places: Place[] = [
  { area: "Overview", name: "Overview", to: "/", page: Overview, needs: ["reports.read", "billing.read"], also: "overview home start today" },
  { area: "Overview", name: "My day", to: "/my-day", page: MyDay, inner: { members: MyCard }, needs: ["schedule.own", "schedule.read"], when: (s) => s?.coach === true, also: "coach teach own classes" },
  { area: "Overview", name: "Running work", to: "/running", page: Running, needs: ["export.read", "content.publish"], also: "jobs exports files download progress", linked: true },
  { area: "Front desk", name: "Front desk", to: "/desk", page: FrontDesk, inner: { scan: ScanMode }, needs: ["desk.use"], alone: true, also: "check in scan sell guest front desk" },
  { area: "Front desk", name: "Check-ins", to: "/entries", page: Entries, needs: ["desk.use"], also: "visits door log entries who came in not let in refused" },
  { area: "Front desk", name: "Sales", to: "/sales", page: Sales, needs: ["desk.use", "billing.read"], also: "receipts returns cash drawer desk" },
  { area: "Front desk", name: "Stock", to: "/stock", page: Stock, needs: ["desk.use"], also: "items barcode prices shop" },
  { area: "Calendar", name: "Calendar", to: "/schedule", page: Classes, needs: ["schedule.read"], also: "timetable calendar week check in classes" },
  { area: "Calendar", name: "Edit the usual week", to: "/weekly", page: Weekly, needs: ["schedule.write"], also: "pattern repeat series" },
  { area: "Calendar", name: "Programs", to: "/programs", page: Programs, needs: ["schedule.read"], menu: ["schedule.write"], inner: { ":id": Program }, also: "seasons camps leagues lessons teams" },
  { area: "Calendar", name: "Coaches", to: "/coaches", page: CoachList, needs: ["schedule.read"], menu: ["schedule.write"], inner: { cover: CoverBoard, pay: Payroll, ":id": Coach, ":id/members": CoachCard }, also: "instructors teachers cover payroll hours" },
  { area: "Calendar", name: "Room bookings", to: "/rooms", page: Rooms, needs: ["schedule.read"], menu: ["schedule.write"], also: "rooms studios spaces courts pools" },
  { area: "Calendar", name: "Rentals", to: "/rentals", page: Rentals, needs: ["schedule.read"], menu: ["schedule.write"], inner: { requests: Requests, new: NewRental, ":id": RentalPage }, also: "rent hire room bookings school hold requests" },
  { area: "Calendar", name: "Closures", to: "/closures", page: Closures, needs: ["schedule.read"], also: "holds closed rooms", linked: true },
  { area: "Members", name: "Members", to: "/members", page: Members, needs: ["people.read"], inner: { join: Join, ":id/*": Member }, also: "people find everyone" },
  { area: "Members", name: "Exceptions", to: "/exceptions", page: Exceptions, needs: ["memberships.write", "memberships.except", "billing.read"], also: "approve against rules waived second person" },
  { area: "Members", name: "Companies", to: "/companies", page: Companies, needs: ["memberships.write", "billing.read"], inner: { ":id": CompanyPage }, also: "corporate employer agreements" },
  { area: "Members", name: "Scheduled changes", to: "/coming", page: Coming, needs: ["memberships.write", "billing.read"], also: "planned freezes leaving upcoming" },
  { area: "Members", name: "Signatures", to: "/documents", page: Documents, needs: ["documents.read"], inner: { "*": Documents }, also: "waiver contract sign letters texts" },
  { area: "Members", name: "Messages", to: "/messages", page: Messages, needs: ["messages.send"], inner: { "*": Messages }, also: "email text quiet hours" },
  { area: "Members", name: "Kept to read", to: "/kept", page: Kept, needs: ["content.read"], inner: { ":kind": Kept, ":kind/:id/*": Entry }, linked: true },
  { area: "Billing", name: "Billing runs", to: "/billing", page: Runs, needs: ["billing.read"], inner: { ":id": RunPage, "share/:id": SharePage, "stored/:id": Stored, "pretend/:id": PretendPage, "pretend-pay/:id": PretendToPay }, below: { "share/:id": oneMember, "stored/:id": oneMember, "pretend/:id": oneMember, "pretend-pay/:id": oneMember }, also: "bill month charge" },
  { area: "Billing", name: "Months not billed", to: "/unbilled", page: Unbilled, needs: ["billing.read"], linked: true, under: "/billing", also: "missed left out unbilled" },
  { area: "Billing", name: "Unpaid", to: "/owed", page: Unpaid, needs: ["billing.read"], also: "debt late failed payments declined" },
  { area: "Billing", name: "Invoices", to: "/invoices", page: Invoices, needs: ["billing.read"], inner: { ":id": InvoicePage }, below: { ":id": oneMember }, also: "bills credit notes" },
  { area: "Billing", name: "Payments", to: "/payments", page: Payments, needs: ["billing.read"], also: "charges refunds money" },
  { area: "Billing", name: "Payouts", to: "/matching", page: Matching, needs: ["billing.read"], inner: { ":id": PayoutPage, shared: SharedPayouts }, also: "bank matching unmatched checks cash" },
  { area: "Products", name: "Products", to: "/plans", page: Sell, needs: ["content.read"], inner: { ":kind": Sell, ":kind/:id/*": Entry }, also: "plans memberships packs services fees shop what you sell" },
  { area: "Products", name: "Discounts", to: "/discounts", page: Discounts, needs: ["content.read"], inner: { ":kind": Discounts, ":kind/:id/*": Entry }, also: "offers codes promotions price rules" },
  { area: "Products", name: "Prices", to: "/prices", page: Prices, needs: ["content.read"], inner: { "new-members": NewMembers, ":kind": Prices, ":kind/:id/*": Entry }, also: "price list cost" },
  { area: "Products", name: "Policies", to: "/rules", page: Rules, needs: ["content.read"], inner: { ":kind": Rules, ":kind/:id/*": Entry }, also: "freeze cancel leaving reasons exceptions policy" },
  { area: "Products", name: "Images", to: "/images", page: Images, needs: ["content.read"], menu: ["content.write"], also: "photos pictures media library" },
  { area: "Products", name: "Price changes", to: "/price-increases", page: Increases, needs: ["memberships.write", "billing.read"], inner: { ":id": Increase } },
  { area: "Products", name: "Approvals", to: "/changes", page: Reviews, needs: ["content.read"], inner: { releases: Releases, "releases/:id": OneRelease, calendar: Calendar }, also: "review approve publish release calendar changes yes second person", linked: true },
  { area: "Reports", name: "Memberships", to: "/reports/members", page: MembersReport, needs: ["memberships.read"], and: ["reports.read"], also: "reports members joined left frozen growth plans" },
  { area: "Reports", name: "Attendance", to: "/reports/attendance", page: Attendance, needs: ["schedule.read"], and: ["reports.read"], also: "reports classes fill rate no-shows coaches rooms" },
  { area: "Reports", name: "Coaches' hours", to: "/reports/coaches", page: CoachesReport, needs: ["reports.read", "schedule.write"], also: "reports instructors pay payroll cover hours" },
  { area: "Settings", part: "Organization", name: "Clubs", to: "/settings/clubs", page: Clubs, needs: ["settings.manage"], inner: { new: NewClub }, also: "locations sites time zone currency" },
  { area: "Settings", part: "Organization", name: "Club hours", to: "/settings/club-hours", page: ClubHours, needs: ["content.read"], inner: { ":kind": ClubHours, ":kind/:id/*": Entry }, also: "opening hours holidays closed address contact" },
  ...(HOSTED ? [{ area: "Settings" as const, part: "Organization" as const, name: "Your organization", to: "/settings/team", page: YourTeam, needs: ["settings.manage"], also: "address delete close leave" }] : []),
  // Whoever runs a server with many teams updates it, and may be let in to help.
  HOSTED ? { area: "Settings", part: "Organization", name: "Support", to: "/settings/support", page: Help, needs: ["settings.manage"], also: "help let in" }
    : { area: "Settings", part: "Organization", name: "Updates", to: "/updates", page: Updates, needs: ["settings.manage"], also: "version release" },
  ...(DEMO ? [] : [{ area: "Settings" as const, part: "Organization" as const, name: "Set up Harbor", to: "/set-up", page: SetUp, needs: ["settings.manage"], inner: { ":step": SetUp }, also: "install guide steps begin check alarms backups address certificate" }]),
  { area: "Settings", part: "People", name: "Staff", to: "/settings/staff", page: StaffList, needs: ["staff.manage"], inner: { invite: Invite, passkeys: NewPasskeys, ":id": User }, also: "staff people invite users" },
  { area: "Settings", part: "People", name: "Roles", to: "/settings/roles", page: Roles, needs: ["staff.manage"], inner: { new: RolePage, check: Check, compare: Compare, ":id": RolePage }, also: "permissions rights" },
  { area: "Settings", part: "People", name: "Sign in", to: "/settings/sign-in", page: Ways, needs: ["settings.manage"], inner: { "new/:kind": Way, ":id": Way }, also: "microsoft okta google openid two step" },
  { area: "Settings", part: "People", name: "Activity", to: "/activity", page: Activity, needs: ["audit.read"], also: "history log audit" },
  { area: "Settings", part: "Rules", name: "Schedule and booking", to: "/schedule-setup", page: ScheduleSetup, needs: ["schedule.write"], inner: { "*": ScheduleSetup }, also: "activities booking rules levels qualifications set up" },
  { area: "Settings", part: "Rules", name: "Access and doors", to: "/access", page: Access, needs: ["access.manage"], inner: { "*": Access }, also: "doors machines cards rules" },
  { area: "Settings", part: "Rules", name: "Check-in screens", to: "/settings/check-in-screens", page: CheckInScreens, needs: ["settings.manage", "access.manage"], also: "scan mode front desk words colors sounds photos logo" },
  { area: "Settings", part: "Rules", name: "How members see the club", to: "/settings/members-look", page: MembersLook, needs: ["settings.manage"], only: toMembers, also: "color logo pictures photos brand look member app" },
  { area: "Settings", part: "Money", name: "Tax and account codes", to: "/settings/tax-codes", page: TaxCodes, needs: ["content.read"], inner: { ":kind": TaxCodes, ":kind/:id/*": Entry }, linked: true },
  { area: "Settings", part: "Money", name: "Billing setup", to: "/billing-setup", page: Setup, needs: ["billing.read"], inner: { "*": Setup }, also: "provider tax accounts journal export settings income accounts" },
  { area: "Settings", part: "Connections and data", name: "API keys", to: "/settings/keys", page: Keys, needs: ["settings.manage"], inner: { new: NewKey }, also: "programs developers" },
  { area: "Settings", part: "Connections and data", name: "Webhooks", to: "/webhooks", page: Webhooks, needs: ["webhooks.manage"], inner: { ":id": Webhook }, also: "events deliveries secret" },
  { area: "Settings", part: "Connections and data", name: "Move data", to: "/move", page: MoveData, needs: ["imports.run", "export.read"], only: (s) => everywhere(s, "imports.run") || takesAll(s), inner: { ":id": Import, "club/:id/*": MoveOf }, also: "import export files copy download" },
  { area: "Settings", part: "Connections and data", name: "Moving payments", to: "/moving-payments", page: MovingPayments, needs: ["billing.read"], inner: { ":view": MovingPayments }, also: "cards switch provider old system charge import" },
];

/** All that the emergency administrator can use. */
const inAnEmergency = ["/settings/sign-in", "/settings/staff", "/settings/roles", "/activity"];
/** Whether a page is there for somebody. */
export const opens = (session: Session | undefined, p: Place) => may(session, p.needs) && may(session, p.and) && (!p.only || p.only(session));
/** The areas and pages somebody may use. */
export const areasFor = (session?: Session) => order.map((name) => ({ name, pages: places.filter((p) => p.area === name && !p.linked && opens(session, p) && may(session, p.menu) && (!p.when || p.when(session)) && (!session?.emergency || inAnEmergency.includes(p.to))) })).filter((a) => a.pages.length > 0);
/** The page Harbor opens with: how the clubs stand for whoever runs them, and for everybody else the first page of their work. `but` is a page to leave out. */
export function firstOf(session?: Session, but?: string) {
  const all = areasFor(session).flatMap((a) => a.pages).map((p) => p.to).filter((to) => to !== but);
  const work = ["/", "/my-day", "/desk", ...(may(session, ["schedule.write"]) ? ["/schedule"] : []), "/members"];
  return work.find((to) => all.includes(to)) ?? all[0];
}
/** The page an address belongs to. */
export const placeOf = (path: string) => places.find((p) => p.to === path || (p.to !== "/" && path.startsWith(`${p.to}/`)));

/** The same for the menu, which the steps of setting up leave once all are done. */
export function useMenu(session: Session | undefined, here?: string) {
  const left = useLeft();
  const stays = here === "/set-up" || (left && !left.finished);
  return areasFor(session).map((a) => ({ ...a, pages: a.pages.filter((p) => stays || p.to !== "/set-up") }));
}
