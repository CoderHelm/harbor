import { type InputHTMLAttributes, type ReactNode, type SelectHTMLAttributes, type TextareaHTMLAttributes, useEffect, useId, useRef, useState } from "react";
import { decimals, plainMoney, readMoney } from "../format";

type Around = { label: ReactNode; hint?: ReactNode; error?: string; optional?: boolean; /** The label is said and not shown. */ quiet?: boolean };

/** For a form: goes to the first field that is wrong, each time the answer to a save says so. */
export function useFirstWrong(error: unknown) {
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    const first = error ? form.current?.querySelector(".wrong") : undefined;
    first?.scrollIntoView({ block: "center" });
    first?.parentElement?.querySelector<HTMLElement>(":is(input, select, textarea):enabled")?.focus({ preventScroll: true });
  }, [error]);
  return form;
}

/** The label above, help or what is wrong below. Hands the ids to the field between them. */
export function Labelled({ label, hint, error, optional, quiet, children }: Around & { children: (its: { id: string; "aria-invalid"?: true; "aria-describedby"?: string }) => ReactNode }) {
  const id = useId();
  return (
    <div className="field">
      <label htmlFor={id} className={quiet ? "hidden" : undefined}>{label}{optional && <small> optional</small>}</label>
      {children({ id, "aria-invalid": error ? true : undefined, "aria-describedby": error ? `${id}-error` : hint ? `${id}-hint` : undefined })}
      {error ? <p id={`${id}-error`} className="wrong">{error}</p> : hint && <p id={`${id}-hint`} className="hint">{hint}</p>}
    </div>
  );
}

export const Field = ({ label, hint, error, optional, quiet, ...rest }: InputHTMLAttributes<HTMLInputElement> & Around) =>
  <Labelled {...{ label, hint, error, optional, quiet }}>{(its) => <input {...its} {...rest} />}</Labelled>;

export const Area = ({ label, hint, error, optional, quiet, ...rest }: TextareaHTMLAttributes<HTMLTextAreaElement> & Around) =>
  <Labelled {...{ label, hint, error, optional, quiet }}>{(its) => <textarea rows={3} {...its} {...rest} />}</Labelled>;

/** One of a few. The children are options. */
export const Choose = ({ label, hint, error, optional, quiet, children, ...rest }: SelectHTMLAttributes<HTMLSelectElement> & Around) =>
  <Labelled {...{ label, hint, error, optional, quiet }}>{(its) => <select {...its} {...rest}>{children}</select>}</Labelled>;

export const Tick = ({ label, ...rest }: Omit<InputHTMLAttributes<HTMLInputElement>, "type"> & { label: ReactNode }) =>
  <label className="tick"><input type="checkbox" {...rest} />{label}</label>;

const signs = (currency: string) => {
  const parts = new Intl.NumberFormat(undefined, { style: "currency", currency }).formatToParts(0);
  return parts.find((p) => p.type === "currency")?.value ?? currency;
};

/** A sum in minor units. What is not a number is ignored, and the cents are filled in when leaving. */
export function MoneyField({ label, hint, error, optional, quiet, currency, value, onChange, ...rest }: Omit<InputHTMLAttributes<HTMLInputElement>, "value" | "onChange"> & Around & { currency: string; value: number | null; onChange: (minor: number | null) => void }) {
  const [text, setText] = useState(() => (value === null ? "" : plainMoney(value, currency)));
  // Set from outside, such as by "the whole sum". What is being typed is left alone.
  useEffect(() => { setText((t) => (readMoney(t, currency) === value ? t : value === null ? "" : plainMoney(value, currency))); }, [value, currency]);
  return (
    <Labelled {...{ label, hint, error, optional, quiet }}>
      {(its) => (
        <span className="money-field">
          <span aria-hidden="true">{signs(currency)}</span>
          <input
            {...its} {...rest} inputMode={decimals(currency) ? "decimal" : "numeric"} autoComplete="off" value={text}
            onChange={(e) => { const typed = e.target.value.replace(/[^\d.,\s]/g, ""); setText(typed); onChange(readMoney(typed, currency)); }}
            onBlur={(e) => { const minor = readMoney(text, currency); setText(minor === null ? "" : plainMoney(minor, currency)); rest.onBlur?.(e); }}
          />
        </span>
      )}
    </Labelled>
  );
}
