import { type ReactNode, useEffect, useState } from "react";
import { Tick } from "../../ui";

/** A tick that is saved as soon as it is pressed. It shows what was pressed while that is on its way, and turns back when it fails. */
export function SavedTick({ label, checked, busy, save }: { label: ReactNode; checked: boolean; busy: boolean; save: (on: boolean, failed: () => void) => void }) {
  const [pressed, setPressed] = useState<boolean>();
  useEffect(() => setPressed(undefined), [checked]);
  return <Tick label={label} checked={pressed ?? checked} disabled={busy} onChange={(e) => { setPressed(e.target.checked); save(e.target.checked, () => setPressed(undefined)); }} />;
}
