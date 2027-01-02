import { useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useState } from "react";
import { Failure, type Schemas } from "../../api";
import { phone } from "../../format";
import { useKept } from "../../kept";
import { countries } from "../../places";
import { Button, Choose, Failed, Field, useFirstWrong } from "../../ui";
import { call, date, renew, say, useMe } from "./data";
import { Back, Fact, Part } from "./parts";

type Me = Schemas["Me"];
type Change = Schemas["MeChange"];
const lines = ["line1", "line2", "city", "region", "postal_code", "country"] as const;

/** Who the club has them as. What only the club may change stands apart from what they change here. */
export function Details() {
  const me = useMe();
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Your details</h1>
      <div className="m-children">
        <Part title="How we reach you" asked={me} rows={4}>{me.data && <Reach me={me.data} again={() => me.refetch()} />}</Part>
        <Part title="Kept by the club" asked={me} rows={3}>
          {me.data && (
            <dl className="m-dl">
              <Fact name="Name">{me.data.first_name} {me.data.last_name}</Fact>
              <Fact name="Birth date">{me.data.birth_date ? date(me.data.birth_date) : "Not given"}</Fact>
              <Fact name="Email">{me.data.email ?? "Not given"}</Fact>
            </dl>
          )}
          <p className="m-nothing">To change these, please see the front desk.</p>
        </Part>
      </div>
    </>
  );
}

function Reach({ me, again }: { me: Me; again: () => unknown }) {
  const client = useQueryClient(), had = { preferred_name: me.preferred_name ?? "", phone: phone(me.phone ?? ""), ...Object.fromEntries(lines.map((l) => [l, me.address?.[l] ?? ""])) } as Record<"preferred_name" | "phone" | (typeof lines)[number], string>;
  // What is typed stays when the club changes something in the meantime.
  const [typed, setTyped] = useState<Partial<typeof had>>({}), form = { ...had, ...typed };
  const save = useKept((what: Change, key) => call<Me>("", what, { ...key, "if-match": `"${me.version}"` }, "PATCH"), (now) => { client.setQueryData(["my", "me"], now); setTyped({}); say("Saved."); void renew(client); });
  const is = (...names: (keyof typeof had)[]) => names.some((n) => form[n].trim() !== had[n]);
  const wrong = (field: string) => (save.error instanceof Failure && save.error.field === field ? save.error.message : undefined), placed = ["preferred_name", "phone", "address"].some(wrong);
  const at = useFirstWrong(save.error);
  const text = (name: keyof typeof had) => ({ name, value: form[name], onChange: (e: { target: { value: string } }) => { setTyped({ ...typed, [name]: e.target.value }); if (save.error) save.reset(); } });
  // Only what is different is sent, so nothing else is written again.
  const send = (e: FormEvent) => {
    e.preventDefault();
    save.mutate({
      ...(is("preferred_name") && { preferred_name: form.preferred_name }), ...(is("phone") && { phone: form.phone }),
      ...(is(...lines) && { address: Object.fromEntries(lines.map((l) => [l, form[l].trim() || null])) as NonNullable<Change["address"]> }),
    });
  };
  return (
    <form ref={at} className="m-form" onSubmit={send} noValidate>
      <Field label="What we call you" optional autoComplete="nickname" error={wrong("preferred_name")} {...text("preferred_name")} />
      <Field label="Phone" type="tel" autoComplete="tel" error={wrong("phone")} {...text("phone")} />
      <Field label="Street" autoComplete="address-line1" error={wrong("address")} {...text("line1")} />
      <Field label="Apartment or floor" optional autoComplete="address-line2" {...text("line2")} />
      <Field label="Town" autoComplete="address-level2" {...text("city")} />
      <div className="m-pair">
        <Field label="State or region" autoComplete="address-level1" {...text("region")} />
        <Field label="Postal code" autoComplete="postal-code" {...text("postal_code")} />
      </div>
      <Choose label="Country" autoComplete="country" {...text("country")}><option value="">Choose</option>{countries().map(([code, name]) => <option key={code} value={code}>{name}</option>)}</Choose>
      {save.error && !placed && <Failed error={save.error} again={save.error instanceof Failure && save.error.status === 412 ? () => { save.reset(); again(); } : undefined} />}
      <Button type="submit" kind="main" busy={save.isPending} disabled={!is("preferred_name", "phone", ...lines)}>Save</Button>
    </form>
  );
}
