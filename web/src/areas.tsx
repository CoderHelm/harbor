import type { ComponentType } from "react";
import { Activity } from "./pages/activity";
import { Member } from "./pages/member";
import { Members } from "./pages/members";
import { Import, MoveData } from "./pages/move";
import { MoveOf } from "./pages/moving";
import { MovingPayments } from "./pages/moving-payments";
import { Plans } from "./pages/plans";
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
  { area: "Members", name: "Everyone", to: "/members", page: Members, inner: { ":id/*": Member }, also: "people find" },
  { area: "Plans", name: "Plans", to: "/plans", page: Plans, also: "prices memberships" },
  { area: "Settings", name: "Move data", to: "/move", page: MoveData, inner: { ":id": Import, "club/:id/*": MoveOf }, also: "import export files copy download" },
  { area: "Settings", name: "Moving payments", to: "/moving-payments", page: MovingPayments, inner: { ":view": MovingPayments }, also: "cards switch provider old system charge import" },
  { area: "Settings", name: "Activity", to: "/activity", page: Activity, also: "history log audit" },
  { area: "Settings", name: "Updates", to: "/updates", page: Updates, also: "version release" },
];

export const areas = order.map((name) => ({ name, pages: places.filter((p) => p.area === name) })).filter((a) => a.pages.length > 0);
/** The page an address belongs to. */
export const placeOf = (path: string) => places.find((p) => p.to === path || (p.to !== "/" && path.startsWith(`${p.to}/`)));
