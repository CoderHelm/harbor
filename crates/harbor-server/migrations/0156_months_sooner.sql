-- Few days say until when another system billed, and Months not billed asks for exactly those.
CREATE INDEX billed_days_there ON billing.billed_days (membership_id) WHERE there_until IS NOT NULL;
ANALYZE billing.billed_days (membership_id, there_until);
