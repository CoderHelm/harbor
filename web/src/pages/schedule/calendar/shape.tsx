import { Bone, Slow } from "../../../ui/states";

/** The calendar before its classes are there: its rows and columns, so that nothing moves when they come. Seen only when it takes a moment. */
export function Shape({ names, heads, waits = true }: { /** The rooms or hours at the side, as far as they are known. */ names: string[]; heads: string[]; waits?: boolean }) {
  const side = names.length ? names : Array.from({ length: 12 }, () => "");
  return (
    <div className="cal-shape" role="status" aria-label="Loading">
      <div>{["", ...heads].map((h, n) => <span key={n}>{h}</span>)}</div>
      {side.slice(0, 16).map((name, r) => <div key={r} aria-hidden="true"><span>{name || <Bone width="12ch" />}</span>{heads.map((_, c) => <span key={c}>{Array.from({ length: 1 + ((r * 3 + c * 5) % 3) }, (_, k) => <i key={k} className="bone" />)}</span>)}</div>)}
      <Slow waits={waits} />
    </div>
  );
}
