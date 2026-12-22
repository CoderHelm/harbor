import { type ButtonHTMLAttributes, type InputHTMLAttributes, type ReactNode, useEffect, useId, useRef } from "react";
import { Link, type LinkProps } from "react-router";
import { Failure } from "./api";

const paths = {
  overview: "M4 13h6V4H4zM14 20h6V11h-6zM4 20h6v-3H4zM14 7h6V4h-6z",
  members: "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7ZM2.5 20c.4-3.6 3-5.5 6.500-5.500s6.100 1.900 6.500 5.500M16 4.300a3.500 3.500 0 0 1 0 6.400M18 14.800c2 .7 3.200 2.400 3.500 5.200",
  plans: "M4 7.500 12 4l8 3.500-8 3.500zM4 12l8 3.500 8-3.500M4 16.500 12 20l8-3.500",
  move: "M4 8h13M13 4l4 4-4 4M20 16H7M11 12l-4 4 4 4",
  activity: "M12 7v5l3.500 2M20.500 12a8.500 8.500 0 1 1-17 0 8.500 8.500 0 0 1 17 0Z",
  updates: "M20 12a8 8 0 1 1-2.300-5.700M20 4v4.500h-4.500",
  search: "M10.500 17a6.500 6.500 0 1 0 0-13 6.500 6.500 0 0 0 0 13ZM20 20l-4.800-4.800",
  plus: "M12 5v14M5 12h14",
  close: "M6 6l12 12M18 6 6 18",
  menu: "M4 7h16M4 12h16M4 17h16",
  check: "M5 12.500 10 17.500 19 7",
  alert: "M12 8.500v4.500M12 16.500v.01M10.300 4.300 2.800 17.200A2 2 0 0 0 4.500 20.200h15a2 2 0 0 0 1.700-3L13.700 4.300a2 2 0 0 0-3.400 0Z",
  info: "M12 11v5.500M12 7.500v.01M20.500 12a8.500 8.500 0 1 1-17 0 8.500 8.500 0 0 1 17 0Z",
  stop: "M8 12h8M20.500 12a8.500 8.500 0 1 1-17 0 8.500 8.500 0 0 1 17 0Z",
  chevron: "M9.500 6l6 6-6 6",
  back: "M14.500 6l-6 6 6 6",
  file: "M13.500 3.500H7a1.500 1.500 0 0 0-1.500 1.500v14A1.500 1.500 0 0 0 7 20.500h10a1.500 1.500 0 0 0 1.500-1.500V8.500zM13.500 3.500v5h5",
  down: "M12 4v11M7 10.500l5 5 5-5M5 20h14",
  up: "M12 16V5M7 9.500l5-5 5 5M5 20h14",
  mail: "M4 6.500h16v11H4zM4 7l8 6 8-6",
  phone: "M6 4h3l1.500 4-2 1.500a11 11 0 0 0 6 6l1.500-2 4 1.500v3a1.500 1.500 0 0 1-1.600 1.500C10.700 19 5 13.300 4.500 5.600A1.500 1.500 0 0 1 6 4Z",
  home: "M4 11l8-7 8 7v8.500h-5.500V14h-5v5.500H4z",
  theme: "M12 3.500a8.500 8.500 0 1 0 0 17zM12 3.500a8.500 8.500 0 0 1 0 17",
  out: "M14 4h5.500v16H14M10 8l-4 4 4 4M6.500 12H15",
} as const;
export type IconName = keyof typeof paths;

export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return (
    <svg className="icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={paths[name]} />
    </svg>
  );
}

export function Mark({ size = 28 }: { size?: number }) {
  return <img src="/mark.svg" width={size} height={size} alt="" className="mark" />;
}

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & { kind?: "main" | "plain" | "quiet"; icon?: IconName; busy?: boolean };
export function Button({ kind = "plain", icon, busy, children, className = "", ...rest }: ButtonProps) {
  return (
    <button type="button" {...rest} className={`button ${kind} ${className}`} aria-disabled={busy || undefined} onClick={busy ? (e) => e.preventDefault() : rest.onClick}>
      {busy ? <span className="spinner" aria-hidden="true" /> : icon && <Icon name={icon} />}
      {children}
    </button>
  );
}

export function LinkButton({ kind = "plain", icon, children, ...rest }: LinkProps & { kind?: "main" | "plain" | "quiet"; icon?: IconName }) {
  return (
    <Link {...rest} className={`button ${kind}`}>
      {icon && <Icon name={icon} />}
      {children}
    </Link>
  );
}

const states: Record<string, [string, string]> = {
  active: ["good", "Active"],
  frozen: ["cool", "Frozen"],
  pending: ["wait", "Starts soon"],
  ended: ["off", "Ended"],
};
/** A shape and a word, so state is never told by color alone. */
export function State({ of }: { of: string }) {
  const [tone, word] = states[of] ?? ["off", of];
  return <span className={`state ${tone}`}>{word}</span>;
}

export function Field({ label, hint, error, ...rest }: InputHTMLAttributes<HTMLInputElement> & { label: string; hint?: string; error?: string }) {
  const id = useId();
  const about = error ? `${id}-error` : hint ? `${id}-hint` : undefined;
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input id={id} {...rest} aria-invalid={error ? true : undefined} aria-describedby={about} />
      {error ? <p id={`${id}-error`} className="wrong">{error}</p> : hint && <p id={`${id}-hint`} className="hint">{hint}</p>}
    </div>
  );
}

export function Dialog({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const box = useRef<HTMLDialogElement>(null);
  const id = useId();
  useEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  return (
    <dialog ref={box} aria-labelledby={id} onCancel={(e) => { e.preventDefault(); onClose(); }} onMouseDown={(e) => e.target === box.current && onClose()}>
      <div className="dialog">
        <header>
          <h2 id={id}>{title}</h2>
          <button type="button" className="icon-button" aria-label="Close" onClick={onClose}><Icon name="close" /></button>
        </header>
        {children}
      </div>
    </dialog>
  );
}

export function Page({ title, about, actions, children }: { title: string; about?: ReactNode; actions?: ReactNode; children: ReactNode }) {
  useEffect(() => { document.title = `${title} · Harbor`; }, [title]);
  return (
    <>
      <header className="page-head">
        <div>
          <h1 tabIndex={-1}>{title}</h1>
          {about && <p>{about}</p>}
        </div>
        {actions && <div className="actions">{actions}</div>}
      </header>
      {children}
    </>
  );
}

export function Panel({ title, aside, children, className = "" }: { title?: string; aside?: ReactNode; children: ReactNode; className?: string }) {
  const id = useId();
  return (
    <section className={`panel ${className}`} aria-labelledby={title ? id : undefined}>
      {title && <header><h2 id={id}>{title}</h2>{aside}</header>}
      {children}
    </section>
  );
}

export function Empty({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty">
      <svg width="88" height="44" viewBox="0 0 88 44" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
        <path d="M22 34V24a18 18 0 0 1 12-17M66 34V24A18 18 0 0 0 54 7" /><path d="M6 41q6-4 12 0t12 0 12 0 12 0 12 0 12 0" opacity=".5" /><circle cx="44" cy="24" r="4" className="light" />
      </svg>
      <h2>{title}</h2>
      {children && <p>{children}</p>}
      {action}
    </div>
  );
}

export function Failed({ error, again }: { error: unknown; again?: () => void }) {
  return (
    <div className="notice stop" role="alert">
      <Icon name="alert" />
      <div><p>{error instanceof Failure ? error.message : "Something went wrong. Try again."}</p></div>
      {again && <Button onClick={again}>Try again</Button>}
    </div>
  );
}

/** Holds the place of what is coming, at about its size, so nothing jumps. */
export function Loading({ rows = 6, label = "Loading" }: { rows?: number; label?: string }) {
  return (
    <div className="loading" role="status" aria-label={label}>
      {Array.from({ length: rows }, (_, n) => <span key={n} className={`bone w${n % 4}`} />)}
    </div>
  );
}
