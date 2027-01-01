import { useEffect, useRef, useState } from "react";

/**
 * What stands in a search field, handed to `keep` once it has been still for a moment. By then a row may have been opened, so it is
 * the newest `keep` that gets it: one of before would put the address of before back. Whoever has gone to another page by then stays
 * there: the page they left can still be on the screen for a moment, and nothing of it may be written any more.
 */
export function useTyped(search: string, keep: (text: string) => void, view?: string) {
  const [typed, setTyped] = useState(search), newest = useRef(keep);
  useEffect(() => { newest.current = keep; });
  useEffect(() => setTyped(search), [view, search]);
  useEffect(() => { if (typed.trim() === search) return; const at = window.location.pathname, t = setTimeout(() => { if (window.location.pathname === at) newest.current(typed.trim()); }, 180); return () => clearTimeout(t); }, [typed]);
  return [typed, setTyped] as const;
}
