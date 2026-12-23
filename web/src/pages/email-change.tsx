import { useState } from "react";
import api, { type Schemas, sure } from "../api";
import { Field } from "../ui";
import { seen } from "./memberships/data";
import { Ask, useSave, wrongIn } from "./memberships/saving";

type Person = Schemas["Person"];

/** Puts an email right by hand. `old` is the one it takes the place of. */
export function EmailChange({ person: p, old, onClose }: { person: Person; old?: Person["contacts"][number]; onClose: () => void }) {
  const [email, setEmail] = useState(old?.value ?? "");
  const [how, setHow] = useState("");
  const save = useSave(
    (key) => sure(() => api.PUT("/v1/people/{id}/email", { params: seen(p.id, p.version), headers: key, body: { email: email.trim() || null, instead_of: old?.id, how } })),
    onClose, () => "Email saved.",
  );
  const wrong = wrongIn(save);
  const same = email.trim() === (old?.value ?? "");
  return (
    <Ask title={`Email of ${p.first_name} ${p.last_name}`} button="Save" ready={!same || old?.decided === false} save={save} onClose={onClose} fields={["email", "how"]}>
      {old?.decided === false && same && <p>No person has decided yet that this is the email of {p.first_name}. Save it as it is to say so. Nothing else changes, and nobody is told.</p>}
      {old && !(same && old.decided === false) && <p>We tell {old.value} that it changed, and whoever reads it can say that it was not them. Websites and apps signed in with it are signed out, and nothing can be paid online until {p.first_name} signs in with the new one.</p>}
      <Field label="Email" type="email" value={email} onChange={(e) => setEmail(e.target.value)} hint={old && "Empty takes it away."} error={wrong("email")} autoComplete="off" />
      <Field label="How do you know it is theirs?" value={how} onChange={(e) => setHow(e.target.value)} hint="Such as: came to the desk with a passport." maxLength={200} error={wrong("how")} autoComplete="off" />
    </Ask>
  );
}
