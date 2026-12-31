-- Which card is the newest is told by the provider's clock, since its notices can come late and in any order.

ALTER TABLE billing.payment_method
  -- when the payer stored it, as the provider says. Empty for one from before, or when nobody said
  ADD COLUMN stored_at timestamptz,
  -- when a person last made it the usual one
  ADD COLUMN chosen_at timestamptz,
  -- it was stored, but nobody can say whether it is newer than the usual one
  ADD COLUMN passed_over boolean NOT NULL DEFAULT false;
