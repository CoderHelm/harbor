import { type ReactNode, useState } from "react";
import { Button, Dialog, Failed, Field } from "../../ui";

/** A question that needs a reason. The usual ones are a press away, and none is chosen, so that nothing happens by a stray Enter. */
export function Reasons({ title, does, choices, busy, error, onDo, onClose, children }: { title: string; does: string; choices: string[]; busy: boolean; error?: unknown; onDo: (reason: string) => void; onClose: () => void; children?: ReactNode }) {
  const [chosen, setChosen] = useState<string>();
  const [own, setOwn] = useState("");
  const reason = chosen === "" ? own.trim() : chosen;
  return (
    <Dialog title={title} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (reason && !busy) onDo(reason); }} noValidate>
        {children}
        <fieldset className="reasons">
          <legend>Reason</legend>
          {choices.map((c) => <label key={c}><input type="radio" name="reason" checked={chosen === c} onChange={() => setChosen(c)} />{c}</label>)}
          <label><input type="radio" name="reason" checked={chosen === ""} onChange={() => setChosen("")} />Something else</label>
          {chosen === "" && <Field label="In a few words" value={own} maxLength={300} autoFocus autoComplete="off" onChange={(e) => setOwn(e.target.value)} />}
        </fieldset>
        {Boolean(error) && <Failed error={error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={busy} disabled={!reason}>{does}</Button></footer>
      </form>
    </Dialog>
  );
}
