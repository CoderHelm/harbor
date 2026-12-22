import type { ComponentType } from "react";
import { Activity } from "./pages/activity";
import { Calendar, OneRelease, Releases, Reviews } from "./pages/content/going";
import { Images } from "./pages/content/images";
import { Paperwork, Prices, Rules, Sell, Website } from "./pages/content/lists";
import { Entry } from "./pages/content/record";
import { Member } from "./pages/member";
import { Members } from "./pages/members";
import { Import, MoveData } from "./pages/move";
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
  { area: "Members", name: "Everyone", to: "/members", page: Members, inner: { ":id/*": Member }, also: "people find" },
  { area: "Plans", name: "What you sell", to: "/plans", page: Sell, inner: { ":kind": Sell, ":kind/:id/*": Entry }, also: "plans memberships packs services fees shop" },
  { area: "Plans", name: "Prices", to: "/prices", page: Prices, inner: { ":kind": Prices, ":kind/:id/*": Entry }, also: "offers discounts accounting tax" },
  { area: "Plans", name: "Rules", to: "/rules", page: Rules, inner: { ":kind": Rules, ":kind/:id/*": Entry }, also: "freeze cancel unpaid booking policy" },
  { area: "Plans", name: "Paperwork", to: "/paperwork", page: Paperwork, inner: { ":kind": Paperwork, ":kind/:id/*": Entry }, also: "documents waivers contracts forms messages signatures" },
  { area: "Plans", name: "Changes", to: "/changes", page: Reviews, inner: { releases: Releases, "releases/:id": OneRelease, calendar: Calendar }, also: "review approve publish release calendar" },
  { area: "Website", name: "Pages and news", to: "/website", page: Website, inner: { ":kind": Website, ":kind/:id/*": Entry }, also: "clubs hours content cms" },
  { area: "Website", name: "Images", to: "/images", page: Images, also: "photos pictures media library" },
  { area: "Settings", name: "Move data", to: "/move", page: MoveData, inner: { ":id": Import }, also: "import export files copy download" },
  { area: "Settings", name: "Activity", to: "/activity", page: Activity, also: "history log audit" },
  { area: "Settings", name: "Updates", to: "/updates", page: Updates, also: "version release" },
];

export const areas = order.map((name) => ({ name, pages: places.filter((p) => p.area === name) })).filter((a) => a.pages.length > 0);
/** The page an address belongs to. */
export const placeOf = (path: string) => places.find((p) => p.to === path || (p.to !== "/" && path.startsWith(`${p.to}/`)));
