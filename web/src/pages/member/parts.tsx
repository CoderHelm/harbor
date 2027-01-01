import type { ReactNode } from "react";
import { Failure } from "../../api";
import { Button, Failed, Icon } from "../../ui";

/** One line of a list. With `onOpen` the whole line opens it. */
export function Row({ lead, title, text, end, onOpen }: { lead?: ReactNode; title: ReactNode; text?: ReactNode; end?: ReactNode; onOpen?: () => void }) {
  const inner = <>{lead}<span className="m-what"><b>{title}</b>{text && <small>{text}</small>}</span>{end}{onOpen && <Icon name="next" />}</>;
  return <li>{onOpen ? <button type="button" className="m-row" onClick={onOpen}>{inner}</button> : <div className="m-row">{inner}</div>}</li>;
}

export const Fact = ({ name, children }: { name: string; children: ReactNode }) => <div className="m-fact"><dt>{name}</dt><dd>{children}</dd></div>;

/** A part of a page with its own heading. While it loads it holds its place, so nothing jumps. */
export function Part({ title, end, rows = 2, asked, children }: { title: string; end?: ReactNode; rows?: number; asked?: Asked; children: ReactNode }) {
  return (
    <section className="m-part">
      <header><h2>{title}</h2>{end}</header>
      {asked?.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : asked?.isPending ? <Waits rows={rows} /> : children}
    </section>
  );
}

type Asked = { isPending: boolean; error: unknown; refetch: () => unknown };
/** Of several answers a part needs, the one that went wrong, or one still on its way. */
export const both = (...asked: [Asked, ...Asked[]]) => asked.find((a) => a.error) ?? asked.find((a) => a.isPending) ?? asked[0];

export const Waits = ({ rows = 3, tall }: { rows?: number; tall?: boolean }) => (
  <div className={tall ? "m-waits tall" : "m-waits"} role="status"><span className="hidden">Loading</span>{Array.from({ length: rows }, (_, n) => <i key={n} />)}</div>
);

/** A button at the end of a line that does its work at once. What went wrong stands below it. */
export function Goes({ busy, error, go, label, children }: { busy: boolean; error: unknown; go: () => void; label?: string; children: ReactNode }) {
  return (
    <span className="m-goes">
      <Button aria-label={label} busy={busy} onClick={go}>{children}</Button>
      {Boolean(error) && <small className="problem" role="alert">{error instanceof Failure ? error.message : "Something went wrong. Try again."}</small>}
    </span>
  );
}

export const Nothing = ({ children }: { children: ReactNode }) => <p className="m-nothing">{children}</p>;
