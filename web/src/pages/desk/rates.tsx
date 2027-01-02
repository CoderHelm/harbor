import type { Schemas } from "../../api";
import { find } from "../../lists";
import { MoneyField, PickerField, Problem, TextButton } from "../../ui";

type Item = Schemas["Shelf"];

/** What this person pays for one of it, worked out the way the server does it. */
export const priceFor = (item: Item, card?: Schemas["DeskCard"]) => {
  const of = card?.member_of ?? [];
  return Math.min(item.price_minor, ...item.rates.filter((r) => (r.plan_id ? of.includes(r.plan_id) : of.length > 0)).map((r) => r.price_minor));
};

/** A price for members as it stands in the form. Without a plan it is for every member. */
export type Rate = { key: string; every: boolean; plan: string; price: number | null };
export const ratesOf = (item?: Item): Rate[] => (item?.rates ?? []).map((r) => ({ key: r.plan_id ?? "every", every: !r.plan_id, plan: r.plan_id ?? "", price: r.price_minor }));
/** A row that was begun and left empty is no price. */
export const wantedRates = (rates: Rate[]) => rates.flatMap((r) => (r.price === null || (!r.every && !r.plan) ? [] : [{ plan_id: r.every ? undefined : r.plan, price_minor: r.price }]));

export function Rates({ rates, currency, error, onChange }: { rates: Rate[]; currency: string; error?: string; onChange: (rates: Rate[]) => void }) {
  const set = (key: string, part: Partial<Rate>) => onChange(rates.map((r) => (r.key === key ? { ...r, ...part } : r)));
  return (
    <fieldset className="item-rates">
      <legend>What members pay</legend>
      <p className="hint">The price depends on who the sale is for, not on who pays. A child on a family membership gets the member price when a parent pays. Someone with several memberships gets the lowest price.</p>
      {rates.map((r) => (
        <div className="two" key={r.key}>
          {r.every ? <p className="for-every">Every member</p> : <PickerField label="Membership" empty="Choose a membership" find={find("plans")} value={r.plan ? [r.plan] : []} onChange={([plan = ""]) => set(r.key, { plan })} />}
          <span className="rate-price"><MoneyField label="Price" currency={currency} value={r.price} onChange={(price) => set(r.key, { price })} /><TextButton onClick={() => onChange(rates.filter((o) => o.key !== r.key))}>Remove</TextButton></span>
        </div>
      ))}
      {error && <Problem>{error}</Problem>}
      <p className="rate-more">
        {!rates.some((r) => r.every) && <TextButton onClick={() => onChange([{ key: "every", every: true, plan: "", price: null }, ...rates])}>A price for every member</TextButton>}
        <TextButton onClick={() => onChange([...rates, { key: crypto.randomUUID(), every: false, plan: "", price: null }])}>A price for one membership</TextButton>
      </p>
    </fieldset>
  );
}
