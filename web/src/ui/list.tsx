import { Children, isValidElement, type ReactNode, useId, useRef, useState } from "react";
import { Link } from "react-router";
import { Button } from "./button";
import { useKeys } from "./keys";
import { parted } from "./words";

export type Column<T> = {
  name: string; cell: (row: T) => ReactNode;
  /** Money and counts stand at the right. */ right?: boolean;
  /** On a phone a row has the name at the left and one thing at the right: the column that says `phone`. */ phone?: boolean;
  /** Words that take more than one line on a phone. */ wraps?: boolean;
  /** Said and not shown, for a column of buttons. */ quiet?: boolean;
};

/**
 * Plain rows. The first column is what people know a thing by: a bold line, and a quiet second one.
 * Press a row to open it. With the keyboard, j and k or the arrows go through the rows and Enter opens.
 */
export function List<T>({ label, rows, id, name, sub, to, open, current, first = "Name", columns, more, old, headed, short }: {
  label: string; rows: T[]; id: (row: T) => string; name: (row: T) => ReactNode; sub?: (row: T) => ReactNode;
  /** Opens a page, or something beside the list. */ to?: (row: T) => string; open?: (row: T) => void; /** The one that is open beside the list. */ current?: string;
  first?: string; columns: Column<T>[]; more?: { busy: boolean; load: () => void }; /** Dimmed while newer ones are on their way. */ old?: boolean;
  /** Shows the names of the columns right under the heading of a section. */ headed?: boolean; /** What a phone must not leave out, such as Refused: under the name, only there. */ short?: (row: T) => ReactNode;
}) {
  const table = useRef<HTMLTableElement>(null);
  const step = (by: number) => {
    const all = [...(table.current?.querySelectorAll<HTMLElement>(".opens") ?? [])];
    const at = all.findIndex((n) => n.closest("tr")!.contains(document.activeElement)), open = rows.findIndex((r) => id(r) === current);
    const from = at >= 0 ? at : open >= 0 ? open : by > 0 ? -1 : all.length;
    const next = all[Math.max(0, Math.min(from + by, all.length - 1))];
    next?.focus();
    // With a panel open beside the list, going to a row shows it.
    if (current !== undefined) next?.click();
  };
  useKeys([{ key: "j", says: "Next row", run: () => step(1) }, { key: "k", says: "Previous row", run: () => step(-1) }]);
  const at = (c: Column<T>) => [c.right && "right", c.phone && "phone", c.wraps && "wraps"].filter(Boolean).join(" ") || undefined;
  return (
    <>
      <table className={["list", old && "old", headed && "headed", columns.length > 0 && columns.length < 4 && "few"].filter(Boolean).join(" ")} aria-label={label} ref={table} onKeyDown={(e) => { const by = { ArrowDown: 1, ArrowUp: -1 }[e.key]; if (by && (e.target as Element).matches(".opens")) { e.preventDefault(); step(by); } }}>
        <thead><tr><th scope="col">{first}</th>{columns.map((c) => <th key={c.name} scope="col" className={at(c)}>{c.quiet ? <span className="hidden">{c.name}</span> : c.name}</th>)}</tr></thead>
        <tbody>
          {rows.map((r) => (
            <tr key={id(r)} aria-current={current === id(r) || undefined}>
              <th scope="row">{to ? <Link to={to(r)} className="opens">{parted(name(r))}</Link> : open ? <button type="button" className="opens" onClick={() => open(r)}>{parted(name(r))}</button> : parted(name(r))}{sub && <small>{parted(sub(r))}</small>}{short?.(r) && <small className="only-small">{parted(short(r))}</small>}</th>
              {columns.map((c) => <td key={c.name} className={at(c)}><div className="cell">{parted(c.cell(r))}</div></td>)}
            </tr>
          ))}
        </tbody>
      </table>
      {more && <More {...more} />}
    </>
  );
}

export const More = ({ busy, load }: { busy: boolean; load: () => void }) => <p className="more"><Button busy={busy} onClick={load}>Show more</Button></p>;

/**
 * The row directly above a list: selects that read as what they show, such as Any status, and how many were found.
 * On a phone the selects wait behind one button that says how many are on. `first` always shows.
 */
export function Filters({ first, results, children, role }: { first?: ReactNode; results?: ReactNode; children?: ReactNode; role?: "search" }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const on = Children.toArray(children).filter((c) => isValidElement<{ value?: unknown }>(c) && c.props.value).length;
  const any = Children.toArray(children).length > 0;
  return (
    <div className="search" role={role}>
      {first}
      {any && <button type="button" className="button filter" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>Filter{on > 0 && ` ${on}`}</button>}
      {any && <div className="filters" id={id} data-open={open || undefined}>{children}</div>}
      {results && <p className="results">{results}</p>}
    </div>
  );
}

/** The same row with a field to search in. */
export function Search({ label, hint, value, onChange, results, children }: { label: string; hint: string; value: string; onChange: (value: string) => void; results?: ReactNode; children?: ReactNode }) {
  const field = useRef<HTMLInputElement>(null);
  useKeys([{ key: "/", says: "Search this list", run: () => field.current?.focus() }]);
  return <Filters role="search" results={results} first={<input ref={field} type="search" aria-label={label} placeholder={hint} value={value} onChange={(e) => onChange(e.target.value)} autoComplete="off" spellCheck={false} />}>{children}</Filters>;
}
