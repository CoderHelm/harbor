import { useSyncExternalStore } from "react";

/**
 * The demo can show the staff's side and a member's phone next to each other. Only a wide window has room for both.
 * Nothing outside the demo turns it on, since only the bar of the demo has the button and the bar stands there.
 */
const KEY = "harbor-beside";
const wide = window.matchMedia("(min-width: 1280px)");
let on = "demo" in document.documentElement.dataset && sessionStorage.getItem(KEY) === "yes", staff = false;
const told = new Set<() => void>();
const tell = () => { for (const f of told) f(); };
wide.addEventListener("change", tell);

const hear = (f: () => void) => { told.add(f); return () => { told.delete(f); }; };
const now = () => on && staff && wide.matches;
/** Whether both sides are on the screen. */
export const useBeside = () => useSyncExternalStore(hear, now);

export function putBeside(to: boolean) {
  on = to;
  if (to) sessionStorage.setItem(KEY, "yes"); else sessionStorage.removeItem(KEY);
  tell();
}

/** The phone stands beside a page of the staff, and not beside the door or a page that is on its way. */
export function staffShown() {
  staff = true;
  tell();
  return () => { staff = false; tell(); };
}

/** The page of the member that was open last, so the phone and the whole page go on where the other was left, and the door code while the phone shows it. The page is kept for this window,
 *  so the phone stays where it is when the staff's page is loaded again. The code is never kept. */
const AT = "harbor-phone";
export const phone: { at: string; code?: string } = {
  get at() { return sessionStorage.getItem(AT) ?? "/my"; },
  set at(to) { sessionStorage.setItem(AT, to); },
};

/** Whether somebody pressed on the other side than the one this stands on. What is open here is not meant by that, and stays. */
export function acrossFrom(own: Element, x: number) {
  const edge = now() ? document.querySelector(".m-phone")?.getBoundingClientRect().left : undefined;
  return edge !== undefined && x >= edge !== (own.closest(".m-phone") !== null);
}
