import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import api, { Failure, once, type Schemas, sure } from "../api";
import { useMay } from "../session";
import { Button, Choose, Dialog, Failed, Field, TextButton, toast } from "../ui";

type Who = Pick<Schemas["Person"], "id" | "first_name" | "adult" | "adult_said">;

/** For a record without a birth date: how the person counts, and the way to say it. */
export function AdultOrNot({ person: p }: { person: Who }) {
  const writes = useMay("people.write");
  const [asking, setAsking] = useState(false);
  return (
    <>
      No birth date
      <small>{p.adult ? "Counts as an adult" : "Counts as a child"}{p.adult_said != null && ", as staff said"}</small>
      {writes && <TextButton onClick={() => setAsking(true)}>{p.adult_said == null ? "Adult or child?" : "Change"}</TextButton>}
      {asking && <Say person={p} onClose={() => setAsking(false)} />}
    </>
  );
}

function Say({ person: p, onClose }: { person: Who; onClose: () => void }) {
  const client = useQueryClient();
  const [key] = useState(once);
  const say = useMutation({
    mutationFn: (form: FormData) => {
      const said = form.get("adult");
      return sure(() => api.PUT("/v1/people/{id}/adult", { params: { path: { id: p.id } }, headers: key, body: { adult: said === "" ? null : said === "yes", how: String(form.get("how") ?? "") } }));
    },
    onSuccess: () => { for (const k of ["person", "people", "audit", "sign-ins"]) client.invalidateQueries({ queryKey: [k] }); toast("Saved."); onClose(); },
    onError: () => Object.assign(key, once()),
  });
  const wrong = say.error instanceof Failure && say.error.field === "how" ? say.error.message : undefined;
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (!say.isPending) say.mutate(new FormData(e.currentTarget)); };
  return (
    <Dialog title={`Is ${p.first_name} an adult?`} onClose={onClose}>
      <form onSubmit={submit} noValidate>
        {say.error && !wrong && <Failed error={say.error} />}
        <p>If you know the birth date, write that instead, under Edit details. Your answer holds at every club, and says whether they can sign in themselves.</p>
        <Choose label="Answer" name="adult" defaultValue={p.adult_said == null ? (p.adult ? "yes" : "no") : p.adult_said ? "yes" : "no"}>
          <option value="yes">Yes, 18 or older</option>
          <option value="no">No, a child</option>
          {p.adult_said != null && <option value="">Not known</option>}
        </Choose>
        <Field label="How do you know?" name="how" hint="Such as: saw an identity card." maxLength={200} autoComplete="off" error={wrong} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={say.isPending}>Save</Button></footer>
      </form>
    </Dialog>
  );
}
