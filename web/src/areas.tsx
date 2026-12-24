import type { ComponentType } from "react";
import { HOSTED } from "./hosting";
import { Activity } from "./pages/activity";
import { PretendPage, PretendToPay, Stored } from "./pages/billing/account";
import { Calendar, OneRelease, Releases, Reviews } from "./pages/content/going";
import { Images } from "./pages/content/images";
import { Paperwork, Prices, Rules, Sell, Website } from "./pages/content/lists";
import { NewMembers } from "./pages/content/new-members";
import { Entry } from "./pages/content/record";
import { InvoicePage, Invoices } from "./pages/billing/invoices";
import { Matching, PayoutPage } from "./pages/billing/matching";
import { Owed } from "./pages/billing/owed";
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
import { Members } from "./pages/members";
import { Coming } from "./pages/memberships/coming";
import { Companies, CompanyPage } from "./pages/memberships/companies";
import { Increase, Increases } from "./pages/memberships/increases";
import { Join } from "./pages/memberships/join";
import { Import, MoveData } from "./pages/move";
import { MoveOf } from "./pages/moving";
import { MovingPayments } from "./pages/moving-payments";
import { Classes } from "./pages/schedule/classes";
import { Closures } from "./pages/schedule/closures";
import { Coach } from "./pages/schedule/coach";
import { Coaches, CoverBoard, MyDay, Payroll } from "./pages/schedule/coaches";
import { Program } from "./pages/schedule/program";
import { Programs } from "./pages/schedule/programs";
import { Rooms } from "./pages/schedule/rooms";
import { ScheduleSetup } from "./pages/schedule/setup";
import { Weekly } from "./pages/schedule/weekly";
import { Clubs, NewClub } from "./pages/settings/clubs";
import { Help } from "./pages/settings/help";
import { Keys, NewKey } from "./pages/settings/keys";
import { ChangedEmails, MemberWay, MemberWays } from "./pages/settings/member-ways";
import { Check, RolePage, Roles } from "./pages/settings/roles";
import { Invite, User, Users } from "./pages/settings/users";
import { Way, Ways } from "./pages/settings/ways";
import { YourTeam } from "./pages/team";
import { Today } from "./pages/today";
import { Updates } from "./pages/updates";
import { may, type Session } from "./session";

/** This Harbor does not answer a club's own site or app, so it does not offer to let one in. */
const NO_APPS = "noApps" in document.documentElement.dataset;

/** The words of the black bar, in this order. One without a page is not shown. */
const order = ["Today", "Schedule", "Members", "Billing", "Plans", "Website", "Settings"] as const;

export type Place = {
  area: (typeof order)[number]; name: string; to: string; page: ComponentType;
  /** Shown to people who may do any of these. */
  needs: string[];
  /** Pages below it, such as ":id". A page with views of its own ends in "/*". */
  inner?: Record<string, ComponentType>;
  /** Fills the screen, without the bars. */
  alone?: boolean;
  /** Other words people look for it with. */
  also?: string;
};

/** Every page of Harbor. A new one adds its line here: the two bars, the menu of a phone, the search and the address all read this list. */
const all: Place[] = [
  { area: "Today", name: "Today", to: "/", page: Today, needs: ["people.read"], also: "overview home start" },
  { area: "Today", name: "Front desk", to: "/desk", page: FrontDesk, needs: ["desk.use"], alone: true, also: "check in scan sell guest" },
  { area: "Today", name: "Entries", to: "/entries", page: Entries, needs: ["desk.use"], also: "visits door log" },
  { area: "Today", name: "Desk sales", to: "/sales", page: Sales, needs: ["desk.use"], also: "receipts returns cash drawer" },
  { area: "Today", name: "Stock", to: "/stock", page: Stock, needs: ["desk.use"], also: "items barcode prices shop" },
  { area: "Today", name: "My day", to: "/my-day", page: MyDay, needs: ["schedule.own", "schedule.read"], also: "coach teach own classes" },
  { area: "Schedule", name: "Classes", to: "/schedule", page: Classes, needs: ["schedule.read"], also: "timetable calendar week check in" },
  { area: "Schedule", name: "Weekly plan", to: "/weekly", page: Weekly, needs: ["schedule.write"], also: "pattern repeat series" },
  { area: "Schedule", name: "Programs", to: "/programs", page: Programs, needs: ["schedule.read"], inner: { ":id": Program }, also: "seasons camps leagues lessons teams" },
  { area: "Schedule", name: "Courts and pools", to: "/rooms", page: Rooms, needs: ["schedule.read"], also: "rooms studios spaces" },
  { area: "Schedule", name: "Coaches", to: "/coaches", page: Coaches, needs: ["schedule.read"], inner: { cover: CoverBoard, pay: Payroll, ":id": Coach }, also: "instructors teachers cover payroll hours" },
  { area: "Schedule", name: "Closures", to: "/closures", page: Closures, needs: ["schedule.read"], inner: { "*": Closures }, also: "holds rent rental requests" },
  { area: "Schedule", name: "Set up", to: "/schedule-setup", page: ScheduleSetup, needs: ["schedule.write"], inner: { "*": ScheduleSetup }, also: "activities booking rules levels qualifications" },
  { area: "Members", name: "Everyone", to: "/members", page: Members, needs: ["people.read"], inner: { join: Join, ":id/*": Member }, also: "people find" },
  { area: "Members", name: "Documents", to: "/documents", page: Documents, needs: ["documents.read"], inner: { "*": Documents }, also: "waiver contract sign letters texts" },
  { area: "Members", name: "Coming changes", to: "/coming", page: Coming, needs: ["memberships.read"], also: "planned freezes leaving upcoming" },
  { area: "Members", name: "Changed emails", to: "/changed-emails", page: ChangedEmails, needs: ["audit.read"], also: "account taken over not me" },
  { area: "Members", name: "Companies", to: "/companies", page: Companies, needs: ["people.read"], inner: { ":id": CompanyPage }, also: "corporate employer agreements" },
  { area: "Billing", name: "Runs", to: "/billing", page: Runs, needs: ["billing.read"], inner: { ":id": RunPage, "share/:id": SharePage, "stored/:id": Stored, "pretend/:id": PretendPage, "pretend-pay/:id": PretendToPay }, also: "bill month charge" },
  { area: "Billing", name: "Owed", to: "/owed", page: Owed, needs: ["billing.read"], also: "debt late failed payments declined" },
  { area: "Billing", name: "Invoices", to: "/invoices", page: Invoices, needs: ["billing.read"], inner: { ":id": InvoicePage }, also: "bills credit notes" },
  { area: "Billing", name: "Payments", to: "/payments", page: Payments, needs: ["billing.read"], also: "charges refunds money" },
  { area: "Billing", name: "Matching", to: "/matching", page: Matching, needs: ["billing.read"], inner: { ":id": PayoutPage }, also: "bank payouts deposits checks cash" },
  { area: "Billing", name: "Setup", to: "/billing-setup", page: Setup, needs: ["billing.read"], inner: { "*": Setup }, also: "provider tax accounts journal export settings" },
  { area: "Plans", name: "What you sell", to: "/plans", page: Sell, needs: ["content.read"], inner: { ":kind": Sell, ":kind/:id/*": Entry }, also: "plans memberships packs services fees shop" },
  { area: "Plans", name: "Prices", to: "/prices", page: Prices, needs: ["content.read"], inner: { "new-members": NewMembers, ":kind": Prices, ":kind/:id/*": Entry }, also: "offers discounts accounting tax" },
  { area: "Plans", name: "Rules", to: "/rules", page: Rules, needs: ["content.read"], inner: { ":kind": Rules, ":kind/:id/*": Entry }, also: "freeze cancel unpaid booking policy" },
  { area: "Plans", name: "Paperwork", to: "/paperwork", page: Paperwork, needs: ["content.read"], inner: { ":kind": Paperwork, ":kind/:id/*": Entry }, also: "documents waivers contracts forms messages signatures" },
  { area: "Plans", name: "Changes", to: "/changes", page: Reviews, needs: ["content.read"], inner: { releases: Releases, "releases/:id": OneRelease, calendar: Calendar }, also: "review approve publish release calendar" },
  { area: "Plans", name: "Price increases", to: "/price-increases", page: Increases, needs: ["memberships.read"], inner: { ":id": Increase } },
  { area: "Website", name: "Pages and news", to: "/website", page: Website, needs: ["content.read"], inner: { ":kind": Website, ":kind/:id/*": Entry }, also: "clubs hours content cms" },
  { area: "Website", name: "Images", to: "/images", page: Images, needs: ["content.read"], also: "photos pictures media library" },
  { area: "Settings", name: "Clubs", to: "/settings/clubs", page: Clubs, needs: ["settings.manage"], inner: { new: NewClub }, also: "locations sites time zone currency" },
  { area: "Settings", name: "Users", to: "/settings/staff", page: Users, needs: ["staff.manage"], inner: { invite: Invite, ":id": User }, also: "staff people invite" },
  { area: "Settings", name: "Roles", to: "/settings/roles", page: Roles, needs: ["staff.manage"], inner: { new: RolePage, check: Check, ":id": RolePage }, also: "permissions rights" },
  { area: "Settings", name: "Sign-in", to: "/settings/sign-in", page: Ways, needs: ["settings.manage"], inner: { "new/:kind": Way, ":id": Way }, also: "microsoft okta google openid two step" },
  { area: "Settings", name: "Members' sign-in", to: "/settings/member-sign-in", page: MemberWays, needs: ["settings.manage"], inner: { ":id": MemberWay }, also: "passkeys passwords address" },
  { area: "Settings", name: "API keys", to: "/settings/keys", page: Keys, needs: ["settings.manage"], inner: { new: NewKey }, also: "programs developers" },
  { area: "Settings", name: "Move data", to: "/move", page: MoveData, needs: ["imports.run", "export.read"], inner: { ":id": Import, "club/:id/*": MoveOf }, also: "import export files copy download" },
  { area: "Settings", name: "Access", to: "/access", page: Access, needs: ["access.manage"], inner: { "*": Access }, also: "doors machines cards rules" },
  { area: "Settings", name: "Messages", to: "/messages", page: Messages, needs: ["messages.send"], inner: { "*": Messages }, also: "email text quiet hours" },
  { area: "Settings", name: "Webhooks", to: "/webhooks", page: Webhooks, needs: ["webhooks.manage"], inner: { ":id": Webhook }, also: "events deliveries secret" },
  { area: "Settings", name: "Developers", to: "/developers", page: Developers, needs: ["settings.manage"], inner: { ":id": DeveloperApp }, also: "api website app keys react" },
  { area: "Settings", name: "Moving payments", to: "/moving-payments", page: MovingPayments, needs: ["billing.read"], inner: { ":view": MovingPayments }, also: "cards switch provider old system charge import" },
  { area: "Settings", name: "Activity", to: "/activity", page: Activity, needs: ["audit.read"], also: "history log audit" },
  ...(HOSTED ? [{ area: "Settings" as const, name: "Your organization", to: "/settings/team", page: YourTeam, needs: ["settings.manage"], also: "address delete close leave" }] : []),
  // Whoever runs a server with many teams updates it, and may be let in to help.
  HOSTED ? { area: "Settings", name: "Support", to: "/settings/support", page: Help, needs: ["settings.manage"], also: "help let in" }
    : { area: "Settings", name: "Updates", to: "/updates", page: Updates, needs: ["settings.manage"], also: "version release" },
];

export const places = all.filter((p) => !(NO_APPS && ["/developers", "/settings/member-sign-in"].includes(p.to)));

/** The areas and pages somebody may use. */
export const areasFor = (session?: Session) => order.map((name) => ({ name, pages: places.filter((p) => p.area === name && may(session, p.needs)) })).filter((a) => a.pages.length > 0);
/** The page an address belongs to. */
export const placeOf = (path: string) => places.find((p) => p.to === path || (p.to !== "/" && path.startsWith(`${p.to}/`)));
