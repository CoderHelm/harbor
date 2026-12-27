-- For finding a payment by what somebody has in hand: the newest, a sum, a reference, the end of a card number.
CREATE INDEX payment_newest ON billing.payment (created_at DESC, id DESC);
CREATE INDEX payment_sum ON billing.payment ((coalesce(taken_minor, amount_minor)), created_at DESC, id DESC);
CREATE INDEX payment_reference ON billing.payment (lower(reference)) WHERE reference IS NOT NULL;
CREATE INDEX payment_method_last_four ON billing.payment_method (right(label, 4));
CREATE INDEX IF NOT EXISTS refund_ref ON billing.refund (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS dispute_ref ON billing.dispute (provider_ref);
