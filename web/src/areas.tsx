import type { ComponentType } from "react";
import { Activity } from "./pages/activity";
import { Member } from "./pages/member";
import { Members } from "./pages/members";
import { Import, MoveData } from "./pages/move";
import { Plans } from "./pages/plans";
import { Keys, NewKey } from "./pages/settings/keys";
import { Check, RolePage, Roles } from "./pages/settings/roles";
import { Invite, User, Users } from "./pages/settings/users";
import { Way, Ways } from "./pages/settings/ways";
import { Today } from "./pages/today";
import { Updates } from "./pages/updates";
import { may, type Session } from "./session";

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
export const places: Place[] = [
  { area: "Today", name: "Today", to: "/", page: Today, needs: ["people.read"], also: "overview home start" },
  { area: "Members", name: "Everyone", to: "/members", page: Members, needs: ["people.read"], inner: { ":id/*": Member }, also: "people find" },
  { area: "Plans", name: "Plans", to: "/plans", page: Plans, needs: ["people.read"], also: "prices memberships" },
  { area: "Settings", name: "Users", to: "/settings/staff", page: Users, needs: ["staff.manage"], inner: { invite: Invite, ":id": User }, also: "staff people invite" },
  { area: "Settings", name: "Roles", to: "/settings/roles", page: Roles, needs: ["staff.manage"], inner: { new: RolePage, check: Check, ":id": RolePage }, also: "permissions rights" },
  { area: "Settings", name: "Sign-in", to: "/settings/sign-in", page: Ways, needs: ["settings.manage"], inner: { "new/:kind": Way, ":id": Way }, also: "microsoft okta google openid two step" },
  { area: "Settings", name: "API keys", to: "/settings/keys", page: Keys, needs: ["settings.manage"], inner: { new: NewKey }, also: "programs developers" },
  { area: "Settings", name: "Move data", to: "/move", page: MoveData, needs: ["imports.run", "export.read"], inner: { ":id": Import }, also: "import export files copy download" },
  { area: "Settings", name: "Activity", to: "/activity", page: Activity, needs: ["audit.read"], also: "history log audit" },
  { area: "Settings", name: "Updates", to: "/updates", page: Updates, needs: ["settings.manage"], also: "version release" },
];

/** The areas and pages somebody may use. */
export const areasFor = (session?: Session) => order.map((name) => ({ name, pages: places.filter((p) => p.area === name && may(session, p.needs)) })).filter((a) => a.pages.length > 0);
/** The page an address belongs to. */
export const placeOf = (path: string) => places.find((p) => p.to === path || (p.to !== "/" && path.startsWith(`${p.to}/`)));
