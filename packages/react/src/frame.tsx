import type { HarborError, Schemas } from "@harborforclubs/client";
import { COLORS, type Theme, useAge } from "@harborforclubs/hooks";
import { type ReactNode, type RefObject, useEffect, useId, useRef } from "react";
import { useInside } from "./provider.tsx";

export type ElementProps = {
  /** Your own class on the outside. */
  className?: string;
};

const dashed = (name: string) => name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);

/** Sets the colors of a theme as the variables of our styles. By script, since a strict content policy refuses style attributes. */
function useTheme(theme: Theme) {
  const at = useRef<HTMLElement>(null);
  useEffect(() => {
    const style = at.current?.style;
    if (!style) return;
    const all: [string, string | undefined][] = [
      ...COLORS.flatMap((c): [string, string | undefined][] => [[`--harbor-${dashed(c)}`, theme[c]], [`--harbor-dark-${dashed(c)}`, theme.dark?.[c]]]),
      ["--harbor-font", theme.font],
      ["--harbor-round", theme.round === undefined ? undefined : `${theme.round}px`],
      ["--harbor-corner", theme.corner === undefined ? undefined : `${theme.corner}px`],
    ];
    for (const [name, value] of all) if (value !== undefined) style.setProperty(name, value);
    return () => all.forEach(([name]) => style.removeProperty(name));
  }, [theme]);
  return at;
}

/** The outside of every element. All the styles start here, so none reach the rest of the page. `state` says what it shows. */
export function Frame({ className, inline, state, children }: ElementProps & { inline?: boolean; state?: string; children: ReactNode }) {
  const { p, theme, direction, locale } = useInside();
  const at = useTheme(theme);
  const all = [p("root").className, inline ? "" : "hb-wide", className].filter(Boolean).join(" ");
  const rest = { className: all, part: "root", dir: direction, lang: locale, "data-theme": theme.mode ?? "light", "data-state": state };
  return inline ? <span ref={at} {...rest}>{children}</span> : <div ref={at as RefObject<HTMLDivElement | null>} {...rest}>{children}</div>;
}

/** Said above something that is a copy from a while ago, or that could not be asked for again. */
export function Age({ of }: { of: { asOf?: string; error?: HarborError; reload?: () => void } }) {
  const { p, words, parts } = useInside();
  const said = useAge(of);
  return (
    <div {...p("age")} role="status">
      {said && <span>{said}</span>}
      {said && of.error && of.reload && <parts.Button kind="link" onClick={of.reload}>{words.tryAgain}</parts.Button>}
    </div>
  );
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
