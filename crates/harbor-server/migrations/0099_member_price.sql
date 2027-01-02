-- What members pay at the desk for an item, at one club: each member, or those of one plan. It is never asked of anybody
-- when the usual price is lower.
CREATE TABLE desk.item_rate (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  item_id      uuid NOT NULL,
  club_id      uuid NOT NULL,
  -- empty for every member
  plan_id      uuid REFERENCES catalog.plan (id),
  price_minor  bigint NOT NULL CHECK (price_minor >= 0),
  FOREIGN KEY (item_id, club_id) REFERENCES desk.item_club (item_id, club_id),
  UNIQUE NULLS NOT DISTINCT (item_id, club_id, plan_id)
);

-- The usual price of a line that was sold at a member's price
ALTER TABLE desk.sale_line ADD COLUMN list_minor bigint CHECK (list_minor > unit_minor);
