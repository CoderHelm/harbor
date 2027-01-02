import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useLayoutEffect } from "react";
import { MemoryRouter, useLocation } from "react-router";
import { phone, useBeside } from "../../beside";
import { changed } from "../../release";
import { Guard, PartBroken } from "../../ui";
import { MemberApp } from "./app";
import { renew } from "./data";
import "./phone.css";

/** Once is enough for most changes. A payment is settled a moment after it was asked for, so that is read again a little later. */
const AFTER = [300], PAID = [300, 2_000, 5_000];

/** The member's phone beside the staff's page. It has its own pages and its own way back, and the same copy of the club. No key pressed in it is one of the staff's. */
export function Phone() {
  return useBeside() ? <Shown /> : null;
}

function Shown() {
  useBoth();
  useLayoutEffect(() => {
    document.documentElement.dataset.beside = "";
    return () => { delete document.documentElement.dataset.beside; };
  }, []);
  return (
    <aside className="m-phone" aria-label="The member's phone" onKeyDown={(e) => e.stopPropagation()}>
      <div className="m-phone-in">
        <Guard broken={(again) => <PartBroken again={again} />}><MemoryRouter initialEntries={[phone.at]}><Kept /><MemberApp phone /></MemoryRouter></Guard>
      </div>
    </aside>
  );
}

function Kept() {
  const { pathname } = useLocation();
  useEffect(() => { phone.at = pathname; }, [pathname]);
  return null;
}

/** What is done on one side is read again on the other. Nothing is asked for while nobody does anything. */
function useBoth() {
  const client = useQueryClient();
  useEffect(() => {
    const later = { member: new Set<number>(), staff: new Set<number>() };
    const read = { member: () => renew(client), staff: () => client.invalidateQueries({ predicate: (q) => q.queryKey[0] !== "my" }) };
    const tell = (address: string) => {
      const { pathname } = new URL(address, location.origin), side = /^\/v1\/demo\/me(\/|$)/.test(pathname) ? "staff" : "member";
      if (pathname === "/v1/demo/member" || pathname.endsWith("/preview")) return;
      for (const t of later[side]) clearTimeout(t);
      later[side] = new Set((/pay|charge/.test(pathname) ? PAID : AFTER).map((wait) => window.setTimeout(() => void read[side](), wait)));
    };
    changed.add(tell);
    return () => { changed.delete(tell); for (const side of Object.values(later)) for (const t of side) clearTimeout(t); };
  }, [client]);
}
