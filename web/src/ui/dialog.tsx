import { type ReactNode, useId, useLayoutEffect, useRef, useState } from "react";
import { acrossFrom } from "../beside";
import { Button, IconButton } from "./button";

/** One question, or up to five fields. Something typed is never thrown away by a slip of the hand. */
export function Dialog({ title, onClose, wide, children }: { title: string; onClose: () => void; wide?: boolean; children: ReactNode }) {
  const box = useRef<HTMLDialogElement>(null);
  const touched = useRef(false);
  const [leaving, setLeaving] = useState(false);
  const id = useId();
  useLayoutEffect(() => {
    const dialog = box.current!;
    dialog.showModal();
    // The first thing to answer, never the button that does it.
    (dialog.querySelector<HTMLElement>("[data-first]") ?? dialog.querySelector<HTMLElement>(".dialog-body :is(input:not([type=hidden]), select, textarea)") ?? dialog.querySelector("h2"))?.focus();
    return () => dialog.close();
  }, []);
  const leave = () => { if (touched.current && !leaving) setLeaving(true); else onClose(); };
  return (
    <dialog
      ref={box} aria-labelledby={id} className={wide ? "large" : undefined} onInput={(e) => { if ((e.target as Element).closest("form")) touched.current = true; }}
      onCancel={(e) => { if (e.target !== box.current) return; e.preventDefault(); leave(); }}
      onClose={(e) => { if (e.target === box.current && !box.current.open) onClose(); }}
      onMouseDown={(e) => { if (e.target === box.current && !acrossFrom(box.current, e.clientX)) leave(); }}
    >
      <div className="dialog">
        <header><h2 id={id} tabIndex={-1}>{title}</h2><IconButton icon="close" label="Close" onClick={leave} /></header>
        <div className="dialog-body">{children}</div>
        {leaving && (
          <div className="leaving" role="alertdialog" aria-label="Leave without saving?">
            <p>Leave without saving?</p>
            <Button autoFocus onClick={() => setLeaving(false)}>Stay</Button><Button kind="main" onClick={onClose}>Leave</Button>
          </div>
        )}
      </div>
    </dialog>
  );
}

/** What a change will do, in real dates and sums, above the button that does it. */
export function Effect({ title = "What changes", children }: { title?: string; children: ReactNode }) {
  return <section className="effect" aria-live="polite"><h3>{title}</h3>{children}</section>;
}
