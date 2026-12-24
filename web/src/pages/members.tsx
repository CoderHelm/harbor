import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { useNavigate } from "react-router";
import api, { ask, Failure, once } from "../api";
import { Button, Choose, DateField, Dialog, Failed, Field } from "../ui";

/** `onAdded` takes the person somewhere else than to their page, and `typed` is the name looked for before. */
export function AddPerson({ onClose, clubs, club, typed = "", onAdded }: { onClose: () => void; clubs: { id: string; name: string }[]; club: string; typed?: string; onAdded?: (person: { id: string; name: string }) => void }) {
  const [first = "", ...last] = typed.split(/\s+/);
  const go = useNavigate();
  const client = useQueryClient();
  const [key] = useState(once);
  const add = useMutation({
    mutationFn: (form: FormData) => {
      const get = (name: string) => String(form.get(name) ?? "").trim() || null;
      return ask(api.POST("/v1/people", { headers: key, body: { first_name: get("first_name") ?? "", last_name: get("last_name") ?? "", birth_date: get("birth_date"), email: get("email"), phone: get("phone"), home_club_id: get("home_club_id") } }));
    },
    onSuccess: (p) => { client.invalidateQueries({ queryKey: ["people"] }); client.invalidateQueries({ queryKey: ["list", "people"] }); client.invalidateQueries({ queryKey: ["overview"] }); if (onAdded) onAdded({ id: p.id, name: `${p.first_name} ${p.last_name}` }); else go(`/members/${p.id}`); },
    // Something was put right, so the next press is a new request.
    onError: () => Object.assign(key, once()),
  });
  const wrong = (field: string) => (add.error instanceof Failure && add.error.field === field ? add.error.message : undefined);
  const placed = add.error instanceof Failure && ["first_name", "last_name", "birth_date", "email", "phone"].includes(add.error.field ?? "");
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (!add.isPending) add.mutate(new FormData(e.currentTarget)); };
  return (
    <Dialog title="Add a member" onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {add.error && !placed && <Failed error={add.error} />}
        <div className="two"><Field label="First name" name="first_name" defaultValue={first} error={wrong("first_name")} autoComplete="off" /><Field label="Last name" name="last_name" defaultValue={last.join(" ")} error={wrong("last_name")} autoComplete="off" /></div>
        <div className="two">
          <DateField label="Birth date" optional known name="birth_date" error={wrong("birth_date")} />
          <Choose label="Home club" name="home_club_id" defaultValue={club}><option value="">Not chosen</option>{clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>
        </div>
        <Field label="Email" optional name="email" type="email" error={wrong("email")} autoComplete="off" />
        <Field label="Phone" optional name="phone" type="tel" error={wrong("phone")} autoComplete="off" />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={add.isPending}>Add member</Button></footer>
      </form>
    </Dialog>
  );
}
