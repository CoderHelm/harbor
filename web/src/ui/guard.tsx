import { Component, type ReactNode, useState } from "react";
import { queries } from "../api";
import { quiet } from "../release";
import { Button } from "./button";

const NOT_SHOWN = "This page could not be shown.";
export const PART_NOT_SHOWN = "This could not be shown.";

/** Keeps a part that cannot be drawn from taking the rest with it. With another `turn` it tries again by itself. */
export class Guard extends Component<{ turn?: string; broken: (again: () => void) => ReactNode; children: ReactNode }, { failed: boolean; turn?: string }> {
  state = { failed: false, turn: this.props.turn };
  static getDerivedStateFromError = () => ({ failed: true });
  static getDerivedStateFromProps = ({ turn }: { turn?: string }, was: { turn?: string }) => (turn === was.turn ? null : { failed: false, turn });
  // What it was drawn from is asked for again, or the same answer would break it once more. It is let go a moment after this.
  componentDidCatch() { setTimeout(() => queries.removeQueries({ type: "inactive" }), 0); }
  render() { return this.state.failed ? this.props.broken(() => this.setState({ failed: false })) : this.props.children; }
}

/** Waits for what is being sent first, so nothing is broken off. */
function LoadAgain({ load }: { load: () => unknown }) {
  const [busy, setBusy] = useState(false);
  const press = async () => { setBusy(true); try { await quiet(); await load(); } finally { setBusy(false); } };
  return <Button kind="main" busy={busy} onClick={press}>Load again</Button>;
}

/** In the place of a whole page. */
export const PageBroken = () => <div className="state" role="alert"><h1 tabIndex={-1}>{NOT_SHOWN}</h1><LoadAgain load={() => window.location.reload()} /></div>;

/** In a panel. What is behind it may hold something that is not saved, so only this part is drawn anew, from fresh answers. */
export function PartBroken({ again }: { again: () => void }) {
  // The page behind gets the answers a moment later, and hands them on.
  const load = async () => { await queries.invalidateQueries(); await new Promise((done) => setTimeout(done, 0)); again(); };
  return <div className="part-broken" role="alert"><span className="hidden">{PART_NOT_SHOWN}</span><LoadAgain load={load} /></div>;
}
