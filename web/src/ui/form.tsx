import { type FormEvent, type ReactNode, useEffect, useId, useRef } from "react";
import { Button } from "./button";
import { useFirstWrong } from "./field";
import { Bone } from "./states";

/**
 * The form of every page of settings: groups with a line between, labels in a column at the left, fields at the right.
 * It is saved by Save. Until then the foot says "Unsaved changes", and leaving asks.
 */
export function Form({ children, changed, busy, error, onSave, onUndo, save = "Save", foot, disabled, before, after }: { children: ReactNode; changed: boolean; busy?: boolean; error?: unknown; onSave: () => void; onUndo: () => void; save?: string; /** What saving means here, such as "Members see it once it is published". */ foot?: ReactNode; disabled?: boolean; /** Other things to do with it, at the left and the right of the foot. */ before?: ReactNode; after?: ReactNode }) {
  const form = useFirstWrong(error), dirty = useRef(changed);
  dirty.current = changed;
  useEffect(() => { const stop = (e: BeforeUnloadEvent) => { if (dirty.current) e.preventDefault(); }; window.addEventListener("beforeunload", stop); return () => window.removeEventListener("beforeunload", stop); }, []);
  const submit = (e: FormEvent) => { e.preventDefault(); if (changed && !busy) onSave(); };
  return (
    <form ref={form} className="form" noValidate onSubmit={submit} onKeyDown={(e) => { if ((e.metaKey || e.ctrlKey) && e.key === "s") submit(e); }}>
      <fieldset disabled={disabled} className="bare">{children}</fieldset>
      {!disabled && (
        <footer>
          {before}
          <p role="status">{error ? <span className="problem">{error instanceof Error ? error.message : "Not saved."}</span> : changed ? "Unsaved changes" : foot}</p>
          {changed && <Button onClick={onUndo}>Undo</Button>}
          <Button type="submit" kind={changed ? "main" : "plain"} busy={busy} disabled={!changed}>{save}</Button>
          {after}
        </footer>
      )}
    </form>
  );
}

/** Some fields that belong together. The name is for a long form, and is left out of a short one. */
export const Group = ({ title, children }: { title?: string; children: ReactNode }) => <section className="group-of">{title && <h2>{title}</h2>}{children}</section>;

/** A fact, or something made of several parts, in the line of a form. */
export function Line({ label, children }: { label: string; children: ReactNode }) {
  const id = useId();
  return <div className="field" role="group" aria-labelledby={id}><span id={id} className="label">{label}</span><div>{children}</div></div>;
}

/** One of two to four short answers, side by side. More of them, or long ones, go into a select. */
export function Segments<V extends string>({ label, value, options, onChange, quiet }: { label: string; value: V; options: { value: V; name: string }[]; onChange: (value: V) => void; quiet?: boolean }) {
  const id = useId();
  return (
    <div className="field" role="radiogroup" aria-labelledby={id}>
      <span id={id} className={quiet ? "hidden" : "label"}>{label}</span>
      <div className="segments">{options.map((o) => <label key={o.value}><input type="radio" name={id} checked={o.value === value} onChange={() => onChange(o.value)} /><span>{o.name}</span></label>)}</div>
    </div>
  );
}

/** The shape of a form that is on its way, from its own labels. */
export const FormWait = ({ groups, above }: { groups: string[][]; /** The labels stand over the fields. */ above?: boolean }) => <div className={above ? "form above" : "form"} aria-hidden="true">{groups.map((g, n) => <section key={n} className="group-of">{g.map((l) => <div key={l} className="field"><span className="label">{l}</span><div className="shape"><Bone width="40%" /></div></div>)}</section>)}<footer /></div>;
