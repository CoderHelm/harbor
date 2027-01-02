-- How much of a payer's bill account credit pays, so that a preview says what will be charged. Empty where it is not known:
-- in a run from before this step, or worked out by the release before.
ALTER TABLE billing.run_item ADD COLUMN credit_used_minor bigint CHECK (credit_used_minor >= 0);
-- Credit that waits for a decision and pays nothing meanwhile, so that whoever is charged beside it is looked at first.
ALTER TABLE billing.run_item ADD COLUMN waits_minor bigint NOT NULL DEFAULT 0 CHECK (waits_minor >= 0);
