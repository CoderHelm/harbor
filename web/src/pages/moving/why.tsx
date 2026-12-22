import { type FormEvent, type ReactNode, useState } from "react";
import { Area, Button, Dialog, Failed } from "../../ui";
import { failure, other } from "./use";

/** Asks for a reason before something that others will want to understand later. */
export function Why({ title, label = "Why", hint, does, busy, error, blue, wide, ready = true, onClose, onSay, children }: {
  title: string; label?: string; hint?: ReactNode; does: string; busy: boolean; error: unknown; blue?: boolean; wide?: boolean; ready?: boolean; onClose: () => void; onSay: (reason: string) => void; children?: ReactNode;
}) {
  const [reason, setReason] = useState("");
  const say = (e: FormEvent) => { e.preventDefault(); onSay(reason.trim()); };
  return (
    <Dialog title={title} wide={wide} onClose={onClose}>
      <form onSubmit={say}>
        {children}
        <Area label={label} hint={hint ?? "It is kept with your name."} required maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} error={failure(error, "reason")} />
        {other(error, "reason") !== undefined && <Failed error={error} />}
        <div className="actions"><Button onClick={onClose}>Cancel</Button><Button type="submit" kind={blue ? "blue" : "main"} busy={busy} disabled={!ready || !reason.trim()}>{does}</Button></div>
      </form>
    </Dialog>
  );
}
