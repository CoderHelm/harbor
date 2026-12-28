-- The one key that may hand over files for a system, and do nothing else.
ALTER TABLE platform.feed ADD COLUMN key_id uuid REFERENCES platform.api_key (id);

-- The other system said itself when its data was refreshed, and taken_at is that time. Without this,
-- taken_at is only when somebody read it, and the data may be older.
ALTER TABLE platform.import_batch ADD COLUMN refreshed boolean NOT NULL DEFAULT false CHECK (NOT refreshed OR taken_at IS NOT NULL);

-- Whoever pays what the others leave. Without one that is the membership's own payer, who then needs no split.
-- It counts as the whole, so that nothing which looks only at the part takes it for less.
ALTER TABLE billing.split
  ADD COLUMN rest boolean NOT NULL DEFAULT false,
  ADD CONSTRAINT split_rest_is_whole CHECK (NOT rest OR share_ppm IS NOT DISTINCT FROM 1000000);
UPDATE billing.split SET rest = true WHERE share_ppm = 1000000;
ALTER TABLE billing.split
  ADD CONSTRAINT split_one_rest EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&) WHERE (rest);
-- The release before writes the whole and does not know the rest. An import says itself which of the two it is.
CREATE FUNCTION billing.whole_is_rest() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF coalesce(current_setting('harbor.follows', true), '') <> 'on' THEN
    NEW.rest := NEW.share_ppm IS NOT DISTINCT FROM 1000000;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER whole_is_rest BEFORE INSERT OR UPDATE OF share_ppm ON billing.split FOR EACH ROW EXECUTE FUNCTION billing.whole_is_rest();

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
      LEFT JOIN billing.split s ON s.membership_id = m.id AND s.account_id = m.account_id AND s.starts_on <= billing.today($1) AND (s.ends_on IS NULL OR s.ends_on >= billing.today($1))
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

-- What the files of an import said about shared bills: `file`, `nothing` when there is no membership, `before` when a file
-- came once and not this time, `nobody` when none says it, and `changes` when only a part was sent. With the memberships
-- that payments or bills show with more payers than one. Null when it was checked before Harbor looked at this.
ALTER TABLE platform.import_batch ADD COLUMN shares jsonb;

-- True from the first rows of a load until its end, also when it stopped half way.
ALTER TABLE platform.import_batch ADD COLUMN half_written boolean NOT NULL DEFAULT false;
CREATE INDEX import_batch_half ON platform.import_batch (source) WHERE half_written;

-- Whether an import has begun and not ended at a club that no move protects. Memberships are written before the
-- people who share them, so a bill made in between would ask one of them for the whole.
CREATE FUNCTION platform.import_open(club uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM platform.import_batch b WHERE b.half_written AND EXISTS (SELECT 1 FROM platform.import_record r
      JOIN memberships.membership m ON m.id = r.target_id WHERE r.source = b.source AND r.file = 'memberships' AND m.club_id = $1))
    AND NOT EXISTS (SELECT 1 FROM platform.run_by WHERE club_id = $1 AND area = 'payments' AND activity_id IS NULL)
$$;

-- The same guard as before, and no bill for a membership is made while an import is open.
CREATE OR REPLACE FUNCTION platform.guard_charge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer uuid; r jsonb := to_jsonb(NEW);
BEGIN
  IF TG_TABLE_NAME = 'invoice' AND (r ->> 'kind' <> 'invoice' OR r ->> 'period_start' IS NULL AND r ->> 'run_id' IS NULL)
    OR TG_TABLE_NAME = 'payment' AND (r ->> 'how' NOT IN ('card', 'bank') OR r ->> 'cause' IN ('desk', 'history') OR r ->> 'cause' = 'link' AND r ->> 'state' = 'paid') THEN
    RETURN NEW;
  END IF;
  IF TG_TABLE_NAME = 'invoice' AND platform.import_open(NEW.club_id) THEN
    RAISE EXCEPTION 'an import into this club is not finished' USING ERRCODE = 'HB015';
  END IF;
  PERFORM platform.steady();
  SELECT person_id INTO payer FROM billing.account WHERE id = NEW.account_id;
  IF NOT platform.may_charge(NEW.club_id, payer) THEN
    RAISE EXCEPTION 'this payer may still be billed by the current system' USING ERRCODE = 'HB014';
  END IF;
  RETURN NEW;
END $$;

-- Somebody said in writing that no bill of this system is shared.
CREATE TABLE platform.nobody_shares (
  id        uuid PRIMARY KEY,
  source    text NOT NULL,
  batch_id  uuid NOT NULL REFERENCES platform.import_batch (id),
  -- as they signed it
  name      text NOT NULL CHECK (trim(name) <> ''),
  actor     jsonb NOT NULL,
  said_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX nobody_shares_source ON platform.nobody_shares (source, said_at);

-- Why it is still open who shares the bills of a system, or null when it is settled. No club is switched before.
CREATE FUNCTION platform.shares_open(source text) RETURNS text LANGUAGE sql STABLE AS $$
  WITH last AS (
    SELECT b.id, b.finished_at, b.shares ->> 'said' AS said FROM platform.import_batch b WHERE b.source = $1 AND b.state = 'done' AND b.whole ORDER BY b.finished_at DESC, b.id DESC LIMIT 1
  )
  SELECT CASE
    WHEN NOT EXISTS (SELECT 1 FROM last) THEN 'no_import'
    WHEN (SELECT said FROM last) IS NULL THEN 'not_checked'
    WHEN (SELECT said FROM last) IN ('file', 'nothing') THEN NULL
    WHEN EXISTS (SELECT 1 FROM platform.import_batch b JOIN last l ON b.id = l.id OR b.finished_at > l.finished_at
      WHERE b.source = $1 AND b.state = 'done' AND jsonb_array_length(b.shares -> 'against') > 0) THEN 'shown'
    WHEN (SELECT said FROM last) = 'before' THEN 'file_missing'
    WHEN NOT EXISTS (SELECT 1 FROM platform.nobody_shares n WHERE n.source = $1) THEN 'not_said'
  END
$$;

-- Where another system's database is, for Harbor to read by itself. The password is not here: only the
-- reader outside the network holds it.
CREATE TABLE platform.connection (
  id             uuid PRIMARY KEY,
  feed_id        uuid NOT NULL UNIQUE REFERENCES platform.feed (id),
  engine         text NOT NULL CHECK (engine IN ('postgres', 'mysql')),
  host           text NOT NULL,
  port           int NOT NULL CHECK (port BETWEEN 1 AND 65535),
  database_name  text NOT NULL,
  user_name      text NOT NULL,
  certificates   text,
  recipe         text,
  -- a first recipe Harbor wrote, for a person to correct
  proposed       text,
  -- what the last trial found
  found          jsonb,
  -- the user could change data there. Null when Harbor could not tell
  may_write      boolean,
  -- read again and again, and not only when somebody asks
  keeps          boolean NOT NULL DEFAULT false CHECK (NOT keeps OR recipe IS NOT NULL),
  -- the question that has no answer yet, and whether it is a trial
  asked          uuid,
  asked_at       timestamptz,
  trial          boolean NOT NULL DEFAULT true,
  problem        text,
  read_at        timestamptz,
  -- files a read left for a team that cannot list them, until they are an import
  brought        text[] NOT NULL DEFAULT '{}',
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now(),
  CHECK ((asked IS NULL) = (asked_at IS NULL))
);
