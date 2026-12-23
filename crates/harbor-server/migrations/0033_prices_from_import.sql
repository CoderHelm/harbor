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

-- What a membership costs for one period, by what holds on a day: the one rule for every page, list and file.
-- `usual_minor` leaves out a price that is only for a while. Before a membership begins it is the price it begins
-- with, and after its last day the price it ended with. One that was moved in and never changed here goes by the
-- prices that came with it, as its bills do. A change that is planned counts once its day has come and it is written.
CREATE FUNCTION memberships.price_on(membership uuid, on_day date) RETURNS TABLE (amount_minor bigint, usual_minor bigint, currency text) LANGUAGE sql STABLE AS $$
  SELECT coalesce(whole.amount_minor, usual.amount_minor + coalesce(apart.amount_minor, 0)), usual.amount_minor, a.currency::text
  FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
  CROSS JOIN LATERAL (SELECT greatest(m.starts_on, least($2, m.ends_on)) AS day,
    NOT EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = m.id) AS as_brought) d
  LEFT JOIN LATERAL (
    SELECT p.amount_minor FROM (
      SELECT l.amount_minor, l.starts_on, l.starts_on AS written, 0 AS dated FROM memberships.membership_price_line l
        WHERE l.membership_id = m.id AND NOT l.for_a_while AND l.starts_on <= d.day
          AND CASE WHEN d.as_brought THEN l.reason = 'imported' ELSE l.ends_on IS NULL OR l.ends_on >= d.day END
      UNION ALL SELECT b.amount_minor, greatest(b.starts_on, m.starts_on), b.starts_on, 1 FROM memberships.brought_price b
        WHERE d.as_brought AND b.membership_id = m.id AND b.ends_on IS NULL AND b.starts_on <= d.day) p
    ORDER BY p.starts_on DESC, p.dated DESC, p.written DESC LIMIT 1) usual ON true
  LEFT JOIN LATERAL (SELECT b.amount_minor FROM memberships.brought_price b
    WHERE d.as_brought AND b.membership_id = m.id AND b.starts_on <= d.day AND b.ends_on >= d.day) whole ON true
  LEFT JOIN LATERAL (SELECT l.amount_minor FROM memberships.membership_price_line l
    WHERE NOT d.as_brought AND l.membership_id = m.id AND l.for_a_while AND l.starts_on <= d.day AND (l.ends_on IS NULL OR l.ends_on >= d.day)) apart ON true
  WHERE m.id = $1
$$;

-- Whether anything is to be paid for a membership on this day or later, also when it is free until then.
CREATE FUNCTION memberships.pays_from(membership uuid, on_day date) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = $1 AND l.amount_minor > 0 AND (l.ends_on IS NULL OR l.ends_on >= $2))
    OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = $1 AND b.amount_minor > 0 AND (b.ends_on IS NULL OR b.ends_on >= $2)
      AND NOT EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = $1))
    OR EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = $1 AND c.state = 'scheduled' AND (c.details ->> 'amount_minor')::bigint > 0)
    OR EXISTS (SELECT 1 FROM memberships.membership_addon a WHERE a.membership_id = $1 AND a.amount_minor > 0 AND a.cadence <> 'once' AND (a.ends_on IS NULL OR a.ends_on >= $2))
$$;
