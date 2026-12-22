import { useMutation } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { Failure, once } from "../../api";
import { Button, Dialog, Failed, toast } from "../../ui";
import { useFresh } from "./data";

/** Saves one thing, reads everything again and says it. One key for one intention, and a new one after something was put right. */
export function useSave<T, V = void>(send: (key: ReturnType<typeof once>, value: V) => Promise<T>, done?: (made: T) => void, says?: (made: T) => string, undo?: (made: T) => unknown) {
  const [key] = useState(once);
  const fresh = useFresh();
  return useMutation({
    mutationFn: (value: V) => send(key, value),
    onSuccess: (made) => {
      Object.assign(key, once());
      fresh();
      if (says) toast(says(made), undo && (async () => { await undo(made); fresh(); }));
      done?.(made);
    },
    onError: () => Object.assign(key, once()),
  });
}
type Save = { isPending: boolean; error: Error | null; mutate: () => void };

/** A dialog with a few fields and one button. What is wrong stands at its field, or above them all. */
export function Ask({ title, button, save, ready = true, onClose, fields = [], children }: { title: string; button: string; save: Save; ready?: boolean; onClose: () => void; /** Fields that show their own error. */ fields?: string[]; children: ReactNode }) {
  const placed = save.error instanceof Failure && fields.includes(save.error.field ?? "");
  const submit = (e: FormEvent) => { e.preventDefault(); if (ready && !save.isPending) save.mutate(); };
  return (
    <Dialog title={title} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {save.error && !placed && <Failed error={save.error} />}
        {children}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready}>{button}</Button></footer>
      </form>
    </Dialog>
  );
}
export const wrongIn = (save: { error: Error | null; variables?: unknown }, needed: string[] = []) => (field: string) => {
  if (!(save.error instanceof Failure) || !save.error.field) return undefined;
  if (save.error.field === field) return save.error.message;
  // Harbor answers with the first one. The other empty ones are marked too, so nobody finds them one by one.
  const first = needed.includes(save.error.field) && save.variables instanceof FormData && !String(save.variables.get(save.error.field) ?? "").trim();
  return first && needed.includes(field) && !String((save.variables as FormData).get(field) ?? "").trim() ? save.error.message : undefined;
};
