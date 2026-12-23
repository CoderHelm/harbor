import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask, once, type Schemas, sure } from "../api";
import { date, phone as written } from "../format";
import { Button, Choose, Dialog, Failed, Field, Loading, TextButton, Tick } from "../ui";
import { list, seen } from "./memberships/data";
import { Ask, useSave, wrongIn } from "./memberships/saving";

type Person = Schemas["Person"];
type Contact = Person["contacts"][number];
type Kept = Schemas["ContactKept"];
type Call = Schemas["EmergencyContact"];
type Doing = { person: Person; onClose: () => void };

const ways: Record<string, string> = { email: "Email", phone: "Phone call", text: "Text message" };
export const wayOf = (way: string) => ways[way] ?? way;
/** An address on its lines. */
export const linesOf = (c: Pick<Contact, "line1" | "line2" | "city" | "region" | "postal_code">) => [c.line1, c.line2, [c.city, c.region, c.postal_code].filter(Boolean).join(" ")].filter((l): l is string => Boolean(l));

/** `old` is the one it takes the place of. */
export function PhoneChange({ person: p, old, onClose }: Doing & { old?: Contact }) {
  const [phone, setPhone] = useState(old?.value ?? "");
  const [label, setLabel] = useState(old?.label ?? "");
  const [reason, setReason] = useState("");
  const save = useSave(
    (key) => sure(() => api.PUT("/v1/people/{id}/phone", { params: seen(p.id, p.version), headers: key, body: { phone: phone.trim() || null, label: label.trim() || null, instead_of: old?.id, add: !old, reason: reason.trim() || null } })),
    onClose, () => (phone.trim() ? "Phone saved." : "Phone taken away."),
  );
  const wrong = wrongIn(save);
  return (
    <Ask title={`Phone of ${p.first_name} ${p.last_name}`} button="Save" ready={Boolean(old ? phone.trim() !== old.value || label.trim() !== (old.label ?? "") : phone.trim())} save={save} onClose={onClose} fields={["phone", "label", "reason"]}>
      <div className="two">
        <Field label="Phone" type="tel" value={phone} onChange={(e) => setPhone(e.target.value)} hint={old && "Empty takes it away."} error={wrong("phone")} autoComplete="off" />
        <Field label="Kind" optional value={label} onChange={(e) => setLabel(e.target.value)} hint="Such as mobile or work." maxLength={100} error={wrong("label")} autoComplete="off" />
      </div>
      {old && <Field label="Reason" optional value={reason} onChange={(e) => setReason(e.target.value)} maxLength={200} error={wrong("reason")} autoComplete="off" />}
    </Ask>
  );
}

export function AddressChange({ person: p, old, onClose }: Doing & { old?: Contact }) {
  const [to, setTo] = useState({ line1: old?.line1 ?? "", line2: old?.line2 ?? "", city: old?.city ?? "", region: old?.region ?? "", postal_code: old?.postal_code ?? "", country: old?.country ?? "" });
  const [reason, setReason] = useState("");
  const [also, setAlso] = useState<string[]>([]);
  const [failed, setFailed] = useState<string[]>([]);
  const others = p.household.filter((h, n, all) => h.person_id !== p.id && all.findIndex((o) => o.person_id === h.person_id) === n);
  const empty = !Object.values(to).some((v) => v.trim());
  const send = (id: string, version: number, key: ReturnType<typeof once>, instead?: string) =>
    sure(() => api.PUT("/v1/people/{id}/address", { params: seen(id, version), headers: key, body: { address: empty ? null : to, instead_of: instead, add: id === p.id && !old, reason: reason.trim() || null } }));
  const save = useSave(async (key) => {
    const made = await send(p.id, p.version, key, old?.id);
    const not: string[] = [];
    for (const o of others.filter((o) => also.includes(o.person_id))) {
      try {
        const { version } = await ask(api.GET("/v1/people/{id}", { params: { path: { id: o.person_id } } }));
        await send(o.person_id, version, once());
      } catch { not.push(o.first_name); }
    }
    setFailed(not);
    if (!not.length) onClose();
    return made;
  }, undefined, () => (empty ? "Address taken away." : "Address saved."));
  const wrong = wrongIn(save);
  const field = (name: keyof typeof to) => ({ value: to[name], onChange: (e: { target: { value: string } }) => setTo({ ...to, [name]: e.target.value }), error: wrong(name), autoComplete: "off", maxLength: 200 });
  if (failed.length) return (
    <Dialog title="Not saved for everybody" onClose={onClose}>
      <p>The address of {p.first_name} is saved. It could not be saved for {list.format(failed)}. Open their page and change it there.</p>
      <footer><Button kind="main" onClick={onClose}>Close</Button></footer>
    </Dialog>
  );
  return (
    <Ask title={`Address of ${p.first_name} ${p.last_name}`} button="Save" ready={old ? empty || linesOf(to).join() !== linesOf(old).join() || to.country !== (old.country ?? "") || also.length > 0 : !empty} save={save} onClose={onClose} fields={["line1", "city", "country", "reason"]}>
      <Field label="Street and number" {...field("line1")} hint={old && "Empty every line to take it away."} />
      <Field label="Apartment or floor" optional {...field("line2")} />
      <div className="two"><Field label="Town" {...field("city")} /><Field label="Postal code" optional {...field("postal_code")} /></div>
      <div className="two"><Field label="State or region" optional {...field("region")} /><Field label="Country" optional {...field("country")} maxLength={2} hint="Two letters, such as US." /></div>
      {old && <Field label="Reason" optional value={reason} onChange={(e) => setReason(e.target.value)} maxLength={200} error={wrong("reason")} autoComplete="off" />}
      {!empty && others.length > 0 && (
        <fieldset className="which">
          <legend>Also for</legend>
          {others.map((o) => <Tick key={o.person_id} label={`${o.first_name} ${o.last_name}`} checked={also.includes(o.person_id)} onChange={(e) => setAlso(e.target.checked ? [...also, o.person_id] : also.filter((a) => a !== o.person_id))} />)}
        </fieldset>
      )}
    </Ask>
  );
}

export function WayChange({ person: p, onClose }: Doing) {
  const [way, setWay] = useState(p.contact_by ?? "");
  const save = useSave((key) => sure(() => api.PUT("/v1/people/{id}/contact-way", { params: seen(p.id, p.version), headers: key, body: { contact_by: way || null } })), onClose, () => "Saved.");
  return (
    <Ask title={`How to reach ${p.first_name}`} button="Save" ready={way !== (p.contact_by ?? "")} save={save} onClose={onClose}>
      <Choose label="Likes to be reached by" value={way} onChange={(e) => setWay(e.target.value)} hint="This is for you and your colleagues. Messages from Harbor go by email.">
        <option value="">Not asked</option>{Object.entries(ways).map(([k, name]) => <option key={k} value={k}>{name}</option>)}
      </Choose>
    </Ask>
  );
}

const nobody: Call = { name: "", relation: "", phone: "" };
export function EmergencyChange({ person: p, onClose }: Doing) {
  const [all, setAll] = useState<Call[]>(p.emergency_contacts?.length ? p.emergency_contacts : [nobody]);
  const filled = all.filter((c) => c.name.trim() || c.phone.trim());
  const save = useSave(
    (key) => sure(() => api.PUT("/v1/people/{id}/emergency-contacts", { params: seen(p.id, p.version), headers: key, body: { contacts: filled.map((c) => ({ ...c, relation: c.relation?.trim() || null })) } })),
    onClose, () => "Emergency contacts saved.",
  );
  const set = (n: number, change: Partial<Call>) => setAll(all.map((c, i) => (i === n ? { ...c, ...change } : c)));
  return (
    <Ask title={`In an emergency, for ${p.first_name}`} button="Save" ready={filled.length > 0 || Boolean(p.emergency_contacts?.length)} save={save} onClose={onClose}>
      <p>Write down only whom to call. Harbor never writes to them.</p>
      {all.map((c, n) => (
        <fieldset key={n} className="which">
          <legend>{n ? "If they do not answer" : "Call first"}</legend>
          <Field label="Name" value={c.name} onChange={(e) => set(n, { name: e.target.value })} maxLength={200} autoComplete="off" />
          <div className="two">
            <Field label="Phone" type="tel" value={c.phone} onChange={(e) => set(n, { phone: e.target.value })} autoComplete="off" />
            <Field label="Who they are" optional value={c.relation ?? ""} onChange={(e) => set(n, { relation: e.target.value })} hint="Such as mother or neighbor." maxLength={100} autoComplete="off" />
          </div>
          <TextButton onClick={() => setAll(all.length > 1 ? all.filter((_, i) => i !== n) : [nobody])}>Remove</TextButton>
        </fieldset>
      ))}
      {all.length < 2 && <TextButton onClick={() => setAll([...all, nobody])}>Add another</TextButton>}
    </Ask>
  );
}

const at = (club?: string | null) => (club ? ` at ${club}` : "");
const by = (who?: string | null, key?: boolean) => (who ? ` by ${key ? `the key ${who}` : who}` : "");

/** What is over, who changed it, and the way back. */
export function Earlier({ person: p, writes, onClose }: Doing & { writes: boolean }) {
  const q = useQuery({ queryKey: ["person", p.id, "contacts"], queryFn: () => ask(api.GET("/v1/people/{id}/contacts", { params: { path: { id: p.id } } })) });
  const back = useSave((key, c: Kept) => sure(() => api.POST("/v1/people/{id}/contacts/{contact}/put-back", { params: { path: { id: p.id, contact: c.id }, header: { "If-Match": `"${p.version}"` } }, headers: key, body: {} })), onClose, () => "Put back.");
  const over = q.data?.filter((c) => c.ended_at) ?? [];
  return (
    <Dialog title={`Earlier contacts of ${p.first_name}`} onClose={onClose}>
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={3} /> : !over.length && <p>Nothing was changed yet.</p>}
      {back.error && <Failed error={back.error} />}
      <ul className="earlier">
        {over.map((c) => (
          <li key={c.id}>
            {c.kind === "address" ? <address>{linesOf(c).map((l) => <span key={l}>{l}</span>)}</address> : c.kind === "phone" ? written(c.value ?? "") : c.value}
            <small>Until {date(c.ended_at!.slice(0, 10))}, changed{by(c.ended_by, c.ended_by_key)}{at(c.ended_at_club)}</small>
            {c.reason && <small>{c.reason}</small>}
            {writes && c.kind !== "email" && <div><TextButton disabled={back.isPending} aria-label={`Put back ${c.value ?? c.line1}`} onClick={() => back.mutate(c)}>Put back</TextButton></div>}
          </li>
        ))}
      </ul>
      {over.some((c) => c.kind === "email") && <p className="quiet">An email signs them in, so change it with Change beside the email.</p>}
      <footer><Button onClick={onClose}>Close</Button></footer>
    </Dialog>
  );
}
