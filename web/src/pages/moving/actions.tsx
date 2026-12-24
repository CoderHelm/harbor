import { createContext, type ReactNode, useContext } from "react";
import { createPortal } from "react-dom";

/** The place level with the heading. It belongs to the page, and each tab fills it. */
export const Place = createContext<HTMLElement | null>(null);

export function Actions({ children }: { children: ReactNode }) {
  const place = useContext(Place);
  return place && createPortal(children, place);
}
