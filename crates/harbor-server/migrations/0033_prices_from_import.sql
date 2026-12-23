-- The record an import wrote once for the price of a plan at a club. A line without a draft and without a
-- published version is one that somebody threw away, and it is not written again.
CREATE TABLE catalog.price_from_import (
  plan_id  uuid NOT NULL REFERENCES catalog.plan (id),
  club_id  uuid NOT NULL REFERENCES platform.club (id),
  item_id  uuid NOT NULL UNIQUE REFERENCES catalog.item (id),
  PRIMARY KEY (plan_id, club_id)
);
