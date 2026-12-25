-- The newest payments of one club, and the ones a person has to look at, without reading the others.
CREATE INDEX payment_club_in_order ON billing.payment (club_id, id DESC);
CREATE INDEX payment_look_in_order ON billing.payment (club_id, id DESC) WHERE look IS NOT NULL;
CREATE INDEX payment_waiting_since ON billing.payment (state, created_at) WHERE state IN ('sent', 'unknown', 'pending');
CREATE INDEX dispute_not_collected ON billing.dispute (payment_id) WHERE state = 'open' AND provider_ref LIKE 'capture:%';
