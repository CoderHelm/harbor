-- The one key that may hand over files for a system, and do nothing else.
ALTER TABLE platform.feed ADD COLUMN key_id uuid REFERENCES platform.api_key (id);

-- The other system said itself when its data was refreshed, and taken_at is that time. Without this,
-- taken_at is only when somebody read it, and the data may be older.
ALTER TABLE platform.import_batch ADD COLUMN refreshed boolean NOT NULL DEFAULT false CHECK (NOT refreshed OR taken_at IS NOT NULL);

-- Whoever pays what the others leave. Without one that is the membership's own payer, who then needs no split.
-- It counts as the whole, so that nothing which looks only at the part takes it for less.
ALTER TABLE billing.split
  ADD COLUMN rest boolean NOT NULL DEFAULT false,
  ADD CONSTRAINT split_rest_is_whole CHECK (NOT rest OR share_ppm IS NOT DISTINCT FROM 1000000),
  ADD CONSTRAINT split_one_rest EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&) WHERE (rest);

-- Everyone who pays for a membership, now that its own payer can have a part and somebody else the rest.
-- The own payer has one row, with the part of today when there is one.
CREATE OR REPLACE FUNCTION platform.who_pays(club uuid) RETURNS TABLE (membership_id uuid, payer uuid, account_id uuid, person_id uuid, company_id uuid, name text, sorted_by text,
  own boolean, company_share boolean, rest boolean, share_ppm int, fixed_minor bigint, made_at timestamptz, split_id uuid, collect text, starts_on date, ends_on date) LANGUAGE sql STABLE AS $$
  SELECT x.membership_id, coalesce(p.id, co.id, x.account_id), x.account_id, p.id, co.id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name'),
    lower(coalesce(p.last_name || ' ' || p.first_name, co.name)), x.own, x.company_share, x.rest, x.share_ppm, x.fixed_minor, x.made_at, x.split_id, x.collect, x.starts_on, x.ends_on
  FROM (
    SELECT m.id AS membership_id, a.id AS account_id, a.person_id, a.company_id, true AS own, false AS company_share, s.id IS NULL AS rest, s.share_ppm, s.amount_minor AS fixed_minor,
        s.created_at AS made_at, s.id AS split_id, a.collect, NULL::date AS starts_on, NULL::date AS ends_on
      FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
      LEFT JOIN billing.split s ON s.membership_id = m.id AND s.account_id = m.account_id AND s.starts_on <= current_date AND (s.ends_on IS NULL OR s.ends_on >= current_date)
      WHERE m.club_id = $1
    UNION ALL
    SELECT m.id, a.id, a.person_id, a.company_id, false, false, s.rest, CASE WHEN NOT s.rest THEN s.share_ppm END, s.amount_minor, s.created_at, s.id, a.collect, s.starts_on, s.ends_on
      FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account a ON a.id = s.account_id WHERE m.club_id = $1 AND s.account_id <> m.account_id
    UNION ALL
    SELECT m.id, a.id, NULL, s.company_id, false, true, false, s.basis_points * 100, NULL, NULL, NULL, coalesce(a.collect, 'invoice'), s.starts_on, s.ends_on
      FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account o ON o.id = m.account_id
      LEFT JOIN billing.account a ON a.company_id = s.company_id AND a.club_id = m.club_id AND a.currency = o.currency WHERE m.club_id = $1
  ) x LEFT JOIN people.person p ON p.id = x.person_id LEFT JOIN people.company co ON co.id = x.company_id
$$;

-- So that an export can name the row, and the next import knows it again.
ALTER TABLE memberships.membership_share ADD COLUMN id uuid NOT NULL DEFAULT gen_random_uuid() UNIQUE;

-- A company's percent next to other payers can only come from an import. An agreement cannot say it.
-- What came in that way can still be ended by hand.
CREATE OR REPLACE FUNCTION billing.shared_one_way() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE met boolean;
BEGIN
  -- held, so that two people who each add one take turns
  PERFORM 1 FROM memberships.membership WHERE id = NEW.membership_id FOR UPDATE;
  IF TG_TABLE_NAME = 'split' THEN
    IF TG_OP = 'INSERT' AND coalesce(current_setting('harbor.follows', true), '') <> 'on' AND NEW.share_ppm IS NOT NULL
      AND EXISTS (SELECT 1 FROM billing.account WHERE id = NEW.account_id AND company_id IS NOT NULL) THEN
      RAISE EXCEPTION 'a company pays a share of membership % by an agreement', NEW.membership_id USING ERRCODE = 'check_violation', CONSTRAINT = 'company_share_by_agreement';
    END IF;
    met := EXISTS (SELECT 1 FROM memberships.membership_share s WHERE s.membership_id = NEW.membership_id
      AND daterange(s.starts_on, s.ends_on, '[]') && daterange(NEW.starts_on, NEW.ends_on, '[]'));
  ELSE
    met := EXISTS (SELECT 1 FROM billing.split s WHERE s.membership_id = NEW.membership_id
      AND daterange(s.starts_on, s.ends_on, '[]') && daterange(NEW.starts_on, NEW.ends_on, '[]'));
  END IF;
  IF met THEN
    RAISE EXCEPTION 'membership % is shared in two ways', NEW.membership_id USING ERRCODE = 'exclusion_violation', CONSTRAINT = 'shared_one_way';
  END IF;
  RETURN NEW;
END $$;
