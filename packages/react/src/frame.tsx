import type { Schemas } from "@harborforclubs/client";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { useInside } from "./provider.tsx";

export type ElementProps = {
  /** Your own class on the outside. */
  className?: string;
};

/** The outside of every element. All the styles start here, so none reach the rest of the page. */
export function Frame({ className, inline, children }: ElementProps & { inline?: boolean; children: ReactNode }) {
  const { p } = useInside();
  const root = p("root");
  const all = [root.className, inline ? "" : "hb-wide", className].filter(Boolean).join(" ");
  return inline ? <span className={all} part="root">{children}</span> : <div className={all} part="root">{children}</div>;
}

export function Field(props: { label: string; type?: string; value: string; onChange: (v: string) => void; min?: string; max?: string; required?: boolean; autoComplete?: string; help?: string }) {
  const { p } = useInside();
  const id = useId();
  const { label, onChange, help, ...rest } = props;
  return (
    <div {...p("field")}>
      <label {...p("label")} htmlFor={id}>{label}</label>
      <input {...p("input")} {...rest} id={id} aria-describedby={help ? `${id}h` : undefined} onChange={(e) => onChange(e.currentTarget.value)} />
      {help && <span {...p("quiet")} id={`${id}h`}>{help}</span>}
    </div>
  );
}

/** What opens under a row. It takes the focus when it opens, since the button that opened it asked for it. */
export function Panel({ label, onClose, children }: { label: string; onClose: () => void; children: ReactNode }) {
  const { p } = useInside();
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => ref.current?.focus(), []);
  return (
    <div {...p("panel")} ref={ref} role="group" aria-label={label} tabIndex={-1} onKeyDown={(e) => e.key === "Escape" && onClose()}>
      {children}
    </div>
  );
}

/** Lets people choose a club, when there is more than one to choose from. */
export function ClubChoice({ clubs, value, choose }: { clubs: Schemas["PublicClub"][]; value: string; choose: (id: string) => void }) {
  const { p, words } = useInside();
  return (
    <select {...p("input", "choice")} aria-label={words.club} value={value} onChange={(e) => choose(e.currentTarget.value)}>
      {clubs.map((c) => (
        <option key={c.id} value={c.id}>{c.name}</option>
      ))}
    </select>
  );
}

/** Reads something the sign-in page carried back in the address, after the first paint so server and browser agree. */
export function useCarried(name: string): [string | null, () => void] {
  const [value, set] = useState<string | null>(null);
  useEffect(() => {
    const here = new URL(window.location.href);
    const found = here.searchParams.get(name);
    if (found === null) return;
    set(found);
    here.searchParams.delete(name);
    window.history.replaceState(window.history.state, "", here.href);
  }, [name]);
  return [value, () => set(null)];
}

/** This page's address with something to come back to. */
export function carry(name: string, value: string): string {
  const here = new URL(window.location.href);
  here.searchParams.set(name, value);
  return here.href;
}
