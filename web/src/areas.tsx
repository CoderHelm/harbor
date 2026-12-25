import type { ComponentType } from "react";
import { HOSTED } from "./hosting";
import { Activity } from "./pages/activity";
import { PretendPage, PretendToPay, Stored } from "./pages/billing/account";
import { Calendar, OneRelease, Releases, Reviews } from "./pages/content/going";
import { Images } from "./pages/content/images";
import { NewMembers } from "./pages/content/new-members";
import { ClubHours } from "./pages/lists/club-hours";
import { Prices } from "./pages/lists/prices";
import { Discounts, Messages as Texts, Paperwork, Rules, Sell, TaxCodes } from "./pages/lists/records";
import { Entry } from "./pages/content/record";
import { InvoicePage } from "./pages/billing/invoices";
import { Matching, PayoutPage } from "./pages/billing/matching";
import { Payments } from "./pages/billing/payments";
import { RunPage } from "./pages/billing/run";
import { SharePage } from "./pages/billing/share";
import { Runs } from "./pages/billing/runs";
import { Setup } from "./pages/billing/setup";
import { Access } from "./pages/desk/access";
import { Documents } from "./pages/desk/documents";
import { Entries } from "./pages/desk/entries";
import { FrontDesk } from "./pages/desk/front";
import { Messages } from "./pages/desk/messages";
import { Sales } from "./pages/desk/sales";
import { Stock } from "./pages/desk/stock";
import { Webhook, Webhooks } from "./pages/desk/webhooks";
import { DeveloperApp, Developers } from "./pages/developers";
import { Member } from "./pages/member";
import { Members } from "./pages/lists/members";
import { Companies } from "./pages/lists/companies";
import { Invoices } from "./pages/lists/invoices";
import { Unpaid } from "./pages/lists/unpaid";
import { Coming } from "./pages/memberships/coming";
import { CompanyPage } from "./pages/memberships/companies";
import { Increase, Increases } from "./pages/memberships/increases";
import { Join } from "./pages/memberships/join";
import { Import, MoveData } from "./pages/move";
import { MoveOf } from "./pages/moving";
import { MovingPayments } from "./pages/moving-payments";
import { Classes } from "./pages/schedule/classes";
import { Closures } from "./pages/schedule/closures";
import { Coach } from "./pages/schedule/coach";
import { CoverBoard, MyDay, Payroll } from "./pages/schedule/coaches";
import { Program } from "./pages/schedule/program";
import { Programs } from "./pages/schedule/programs";
import { Rooms } from "./pages/schedule/rooms";
import { ScheduleSetup } from "./pages/schedule/setup";
import { Weekly } from "./pages/schedule/weekly";
import { Clubs, NewClub } from "./pages/settings/clubs";
import { Help } from "./pages/settings/help";
import { Keys, NewKey } from "./pages/settings/keys";
import { ChangedEmails, MemberWay, MemberWays } from "./pages/settings/member-ways";
import { Check, Compare, RolePage, Roles } from "./pages/settings/roles";
import { Invite, User } from "./pages/settings/users";
import { CoachList } from "./pages/lists/coaches";
import { StaffList } from "./pages/lists/staff";
import { Way, Ways } from "./pages/settings/ways";
import { YourTeam } from "./pages/team";
import { Today } from "./pages/today";
import { Updates } from "./pages/updates";
import { may, type Session } from "./session";

/** This Harbor does not answer a club's own site or app, so it does not offer to let one in. */
const NO_APPS = "noApps" in document.documentElement.dataset;

/** The areas of the menu, in this order. One without a page is not shown. */
const order = ["Overview", "Front desk", "Calendar", "Members", "Billing", "Products", "Reports", "Settings"] as const;
/** The parts of the settings, in this order. */
export const parts = ["Organization", "People", "Rules", "Money", "Connections and data"] as const;

export type Place = {
  area: (typeof order)[number]; /** Of a setting. */ part?: (typeof parts)[number]; name: string; to: string; page: ComponentType;
  /** Shown to people who may do any of these. */
  needs: string[];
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
  /** Other words people look for it with. */
  also?: string;
};

/** The bills of one member open for whoever may see them, and the lists only for whoever sees the billing of the club. */
const oneMember = ["accounts.read"];

/** Every page of Harbor. A new one adds its line here: the menu, the settings, the search and the address all read this list. */
const all: Place[] = [
  { area: "Overview", name: "Overview", to: "/", page: Today, needs: ["people.read"], menu: ["billing.read"], also: "overview home start today" },
  { area: "Overview", name: "My day", to: "/my-day", page: MyDay, needs: ["schedule.own", "schedule.read"], when: (s) => s?.coach === true, also: "coach teach own classes" },
  { area: "Front desk", name: "Front desk", to: "/desk", page: FrontDesk, needs: ["desk.use"], alone: true, also: "check in scan sell guest" },
  { area: "Front desk", name: "Entries", to: "/entries", page: Entries, needs: ["desk.use"], also: "visits door log" },
  { area: "Front desk", name: "Desk sales", to: "/sales", page: Sales, needs: ["desk.use"], also: "receipts returns cash drawer" },
  { area: "Front desk", name: "Stock", to: "/stock", page: Stock, needs: ["desk.use"], also: "items barcode prices shop" },
  { area: "Calendar", name: "Calendar", to: "/schedule", page: Classes, needs: ["schedule.read"], also: "timetable calendar week check in classes" },
  { area: "Calendar", name: "Edit the usual week", to: "/weekly", page: Weekly, needs: ["schedule.write"], also: "pattern repeat series" },
  { area: "Calendar", name: "Programs", to: "/programs", page: Programs, needs: ["schedule.read"], menu: ["schedule.write"], inner: { ":id": Program }, also: "seasons camps leagues lessons teams" },
  { area: "Calendar", name: "Coaches", to: "/coaches", page: CoachList, needs: ["schedule.read"], menu: ["schedule.write"], inner: { cover: CoverBoard, pay: Payroll, ":id": Coach }, also: "instructors teachers cover payroll hours" },
  { area: "Calendar", name: "Room bookings", to: "/rooms", page: Rooms, needs: ["schedule.read"], menu: ["schedule.write"], also: "rooms studios spaces courts pools" },
  { area: "Calendar", name: "Closures", to: "/closures", page: Closures, needs: ["schedule.read"], inner: { "*": Closures }, also: "holds rent rental requests", linked: true },
  { area: "Members", name: "Members", to: "/members", page: Members, needs: ["people.read"], inner: { join: Join, ":id/*": Member }, also: "people find everyone" },
  { area: "Members", name: "Companies", to: "/companies", page: Companies, needs: ["memberships.write", "billing.read"], inner: { ":id": CompanyPage }, also: "corporate employer agreements" },
  { area: "Members", name: "Scheduled changes", to: "/coming", page: Coming, needs: ["memberships.write", "billing.read"], also: "planned freezes leaving upcoming" },
  { area: "Members", name: "Documents", to: "/documents", page: Documents, needs: ["documents.read"], inner: { "*": Documents }, also: "waiver contract sign letters texts" },
  { area: "Members", name: "Changed emails", to: "/changed-emails", page: ChangedEmails, needs: ["audit.read"], also: "account taken over not me" },
  { area: "Billing", name: "Billing runs", to: "/billing", page: Runs, needs: ["billing.read"], inner: { ":id": RunPage, "share/:id": SharePage, "stored/:id": Stored, "pretend/:id": PretendPage, "pretend-pay/:id": PretendToPay }, below: { "share/:id": oneMember, "stored/:id": oneMember, "pretend/:id": oneMember, "pretend-pay/:id": oneMember }, also: "bill month charge" },
  { area: "Billing", name: "Unpaid", to: "/owed", page: Unpaid, needs: ["billing.read"], also: "debt late failed payments declined" },
  { area: "Billing", name: "Invoices", to: "/invoices", page: Invoices, needs: ["billing.read"], inner: { ":id": InvoicePage }, below: { ":id": oneMember }, also: "bills credit notes" },
  { area: "Billing", name: "Payments", to: "/payments", page: Payments, needs: ["billing.read"], also: "charges refunds money" },
  { area: "Billing", name: "Payouts", to: "/matching", page: Matching, needs: ["billing.read"], inner: { ":id": PayoutPage }, also: "bank matching unmatched checks cash" },
  { area: "Products", name: "Products", to: "/plans", page: Sell, needs: ["content.read"], inner: { ":kind": Sell, ":kind/:id/*": Entry }, also: "plans memberships packs services fees shop what you sell" },
  { area: "Products", name: "Discounts", to: "/discounts", page: Discounts, needs: ["content.read"], inner: { ":kind": Discounts, ":kind/:id/*": Entry }, also: "offers codes promotions price rules" },
  { area: "Products", name: "Prices", to: "/prices", page: Prices, needs: ["content.read"], inner: { "new-members": NewMembers, ":kind": Prices, ":kind/:id/*": Entry }, also: "price list cost" },
  { area: "Products", name: "Policies", to: "/rules", page: Rules, needs: ["content.read"], inner: { ":kind": Rules, ":kind/:id/*": Entry }, also: "freeze cancel unpaid booking policy signature rules agreements" },
  { area: "Products", name: "Paperwork", to: "/paperwork", page: Paperwork, needs: ["content.read"], inner: { ":kind": Paperwork, ":kind/:id/*": Entry }, also: "documents waivers contracts forms signatures" },
  { area: "Products", name: "Images", to: "/images", page: Images, needs: ["content.read"], menu: ["content.write"], also: "photos pictures media library" },
  { area: "Products", name: "Price changes", to: "/price-increases", page: Increases, needs: ["memberships.write", "billing.read"], inner: { ":id": Increase } },
  { area: "Products", name: "Approvals", to: "/changes", page: Reviews, needs: ["content.read"], inner: { releases: Releases, "releases/:id": OneRelease, calendar: Calendar }, also: "review approve publish release calendar changes yes second person", linked: true },
  { area: "Settings", part: "Organization", name: "Clubs", to: "/settings/clubs", page: Clubs, needs: ["settings.manage"], inner: { new: NewClub }, also: "locations sites time zone currency" },
  { area: "Settings", part: "Organization", name: "Club hours", to: "/settings/club-hours", page: ClubHours, needs: ["content.read"], inner: { ":kind": ClubHours, ":kind/:id/*": Entry }, also: "opening hours holidays closed address contact" },
  ...(HOSTED ? [{ area: "Settings" as const, part: "Organization" as const, name: "Your organization", to: "/settings/team", page: YourTeam, needs: ["settings.manage"], also: "address delete close leave" }] : []),
  // Whoever runs a server with many teams updates it, and may be let in to help.
  HOSTED ? { area: "Settings", part: "Organization", name: "Support", to: "/settings/support", page: Help, needs: ["settings.manage"], also: "help let in" }
    : { area: "Settings", part: "Organization", name: "Updates", to: "/updates", page: Updates, needs: ["settings.manage"], also: "version release" },
  { area: "Settings", part: "People", name: "Staff", to: "/settings/staff", page: StaffList, needs: ["staff.manage"], inner: { invite: Invite, ":id": User }, also: "staff people invite users" },
  { area: "Settings", part: "People", name: "Roles", to: "/settings/roles", page: Roles, needs: ["staff.manage"], inner: { new: RolePage, check: Check, compare: Compare, ":id": RolePage }, also: "permissions rights" },
  { area: "Settings", part: "People", name: "Sign in", to: "/settings/sign-in", page: Ways, needs: ["settings.manage"], inner: { "new/:kind": Way, ":id": Way }, also: "microsoft okta google openid two step" },
  { area: "Settings", part: "People", name: "How members sign in", to: "/settings/member-sign-in", page: MemberWays, needs: ["settings.manage"], inner: { ":id": MemberWay }, also: "passkeys passwords address" },
  { area: "Settings", part: "People", name: "Activity", to: "/activity", page: Activity, needs: ["audit.read"], also: "history log audit" },
  { area: "Settings", part: "Rules", name: "Schedule and booking", to: "/schedule-setup", page: ScheduleSetup, needs: ["schedule.write"], inner: { "*": ScheduleSetup }, also: "activities booking rules levels qualifications set up" },
  { area: "Settings", part: "Rules", name: "Doors and entry", to: "/access", page: Access, needs: ["access.manage"], inner: { "*": Access }, also: "access machines cards rules" },
  { area: "Settings", part: "Rules", name: "Sent messages", to: "/messages", page: Messages, needs: ["messages.send"], inner: { "*": Messages }, also: "email text quiet hours sender" },
  { area: "Settings", part: "Rules", name: "Automatic messages", to: "/settings/messages", page: Texts, needs: ["content.read"], inner: { ":kind": Texts, ":kind/:id/*": Entry }, also: "email text templates reminders" },
  { area: "Settings", part: "Money", name: "Tax and account codes", to: "/settings/tax-codes", page: TaxCodes, needs: ["content.read"], inner: { ":kind": TaxCodes, ":kind/:id/*": Entry }, also: "accounting revenue ledger category" },
  { area: "Settings", part: "Money", name: "Billing setup", to: "/billing-setup", page: Setup, needs: ["billing.read"], inner: { "*": Setup }, also: "provider tax accounts journal export settings income accounts" },
  { area: "Settings", part: "Connections and data", name: "API keys", to: "/settings/keys", page: Keys, needs: ["settings.manage"], inner: { new: NewKey }, also: "programs developers" },
  { area: "Settings", part: "Connections and data", name: "Websites and apps", to: "/developers", page: Developers, needs: ["settings.manage"], inner: { ":id": DeveloperApp }, also: "api website app keys react developers" },
  { area: "Settings", part: "Connections and data", name: "Webhooks", to: "/webhooks", page: Webhooks, needs: ["webhooks.manage"], inner: { ":id": Webhook }, also: "events deliveries secret" },
  { area: "Settings", part: "Connections and data", name: "Move data", to: "/move", page: MoveData, needs: ["imports.run", "export.read"], inner: { ":id": Import, "club/:id/*": MoveOf }, also: "import export files copy download" },
  { area: "Settings", part: "Connections and data", name: "Moving payments", to: "/moving-payments", page: MovingPayments, needs: ["billing.read"], inner: { ":view": MovingPayments }, also: "cards switch provider old system charge import" },
];

export const places = all.filter((p) => !(NO_APPS && ["/developers", "/settings/member-sign-in"].includes(p.to)));

/** All that the emergency administrator can use. */
const inAnEmergency = ["/settings/sign-in", "/settings/staff", "/settings/roles", "/activity"];
/** The areas and pages somebody may use. */
export const areasFor = (session?: Session) => order.map((name) => ({ name, pages: places.filter((p) => p.area === name && !p.linked && may(session, p.needs) && may(session, p.menu) && (!p.when || p.when(session)) && (!session?.emergency || inAnEmergency.includes(p.to))) })).filter((a) => a.pages.length > 0);
/** The page Harbor opens with: how the clubs stand for whoever runs them, and for everybody else the first page of their work. */
export function firstOf(session?: Session) {
  const all = areasFor(session).flatMap((a) => a.pages).map((p) => p.to);
  const work = ["/", "/my-day", "/desk", ...(may(session, ["schedule.write"]) ? ["/schedule"] : []), "/members"];
  return work.find((to) => all.includes(to)) ?? all[0];
}
/** The page an address belongs to. */
export const placeOf = (path: string) => places.find((p) => p.to === path || (p.to !== "/" && path.startsWith(`${p.to}/`)));
