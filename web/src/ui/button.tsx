import type { ButtonHTMLAttributes } from "react";
import { Link, type LinkProps } from "react-router";
import { Icon, type IconName } from "./icon";

/** `main` is black, the one action of a page. `blue` moves money as soon as it is pressed, such as Take payment, and nothing else is blue. `small` is for a row of a table. */
type Look = { kind?: "main" | "blue" | "plain"; small?: boolean };
const look = (kind = "plain", small?: boolean) => `button ${kind}${small ? " small" : ""}`;

export function Button({ kind, small, busy, children, ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & Look & { busy?: boolean }) {
  return (
    <button type="button" {...rest} className={look(kind, small)} aria-disabled={busy || undefined} onClick={busy ? (e) => e.preventDefault() : rest.onClick}>
      {busy && <span className="spinner" aria-hidden="true" />}
      {children}
    </button>
  );
}

export const LinkButton = ({ kind, small, ...rest }: LinkProps & Look) => <Link {...rest} className={look(kind, small)} />;

/** A button that reads as a link, such as Freeze beside the heading of a section. */
export const TextButton = (rest: ButtonHTMLAttributes<HTMLButtonElement>) => <button type="button" {...rest} className="link" />;

/** One of a few ways to look at the same thing, such as Day and Week. */
export const Either = ({ label, value, of, onChange }: { label: string; value: string; of: [value: string, name: string][]; onChange: (value: string) => void }) =>
  <div className="either" role="group" aria-label={label}>{of.map(([v, name]) => <button key={v} type="button" aria-pressed={v === value} onClick={() => onChange(v)}>{name}</button>)}</div>;

/** A picture alone needs its words said. */
export function IconButton({ icon, label, size, ...rest }: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children"> & { icon: IconName; label: string; size?: number }) {
  return <button type="button" title={label} {...rest} aria-label={label} className="icon-button"><Icon name={icon} size={size} /></button>;
}
