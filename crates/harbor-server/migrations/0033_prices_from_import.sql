-- The record an import wrote once for the price of a plan at a club. A line without a draft and without a
-- published version is one that somebody threw away, and it is not written again.
CREATE TABLE catalog.price_from_import (
  plan_id  uuid NOT NULL REFERENCES catalog.plan (id),
  club_id  uuid NOT NULL REFERENCES platform.club (id),
  item_id  uuid NOT NULL UNIQUE REFERENCES catalog.item (id),
  PRIMARY KEY (plan_id, club_id)
);

-- Opening a membership asks which accounts were made one with another. Hardly any are.
CREATE INDEX account_merged ON billing.account (merged_into) WHERE merged_into IS NOT NULL;
CREATE INDEX price_increase_item_waiting ON memberships.price_increase_item (increase_id, membership_id) WHERE state = 'waiting';
