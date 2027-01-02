import { useEffect, useState } from "react";
import { useLocation, useNavigate } from "react-router";
import api from "../api";
import { Icon, Menu } from "../ui";
import { holdUp, type Sample, samples } from "./desk/sample";

/** What a visitor of the demo can try as somebody. It is done once Harbor took such a change. */
type Thing = { name: string; note: string; to: string; done: RegExp };
const things: Record<string, Thing[]> = {
  "front-desk": [
    { name: "Scan a member", note: "Press Scan a sample card", to: "/desk", done: /^POST \/v1\/desk\/scan$/ },
    { name: "Sell a drink", note: "Look for it under Sell and take cash", to: "/desk", done: /^POST \/v1\/desk\/sales$/ },
    { name: "Add a new member", note: "Press New member", to: "/desk", done: /^POST \/v1\/people$/ },
    { name: "Book a class for a member", note: "Open a member and press Book", to: "/desk", done: /^POST \/v1\/bookings$/ },
    { name: "Freeze a membership", note: "Open a member and press Freeze", to: "/desk", done: /^POST \/v1\/memberships\/[^/]+\/changes$/ },
  ],
};
const KEPT = "harbor-demo-tried";
const kept = () => (sessionStorage.getItem(KEPT) ?? "").split("|").filter(Boolean);

export function TryThis({ as }: { as: string }) {
  const go = useNavigate(), { pathname } = useLocation(), [tried, setTried] = useState(kept), all = things[as];
  useEffect(() => {
    const hears = { onResponse: ({ request, response }: { request: Request; response: Response }) => {
      const did = response.ok && all?.find((t) => t.done.test(`${request.method} ${new URL(request.url).pathname}`));
      if (!did || kept().includes(did.name)) return;
      sessionStorage.setItem(KEPT, [...kept(), did.name].join("|"));
      setTried(kept());
    } };
    api.use(hears);
    return () => api.eject(hears);
  }, [all]);
  // Nobody here has a card to scan.
  if (pathname === "/desk/scan") return <Menu look="as" label="Try this" words={<>Try this<Icon name="down" size={14} /></>} end={false} items={Object.entries(samples).map(([what, s]) => ({ ...s, do: () => holdUp(what as Sample) }))} />;
  if (!all) return null;
  const left = all.filter((t) => !tried.includes(t.name)).length;
  return <Menu look="as" label={left ? `Try this, ${left} left` : "Try this, all done"} words={<>Try this<Icon name="down" size={14} /></>} end={false} items={all.map((t) => ({ name: t.name, note: tried.includes(t.name) ? "Done" : t.note, do: () => go(t.to) }))} />;
}
