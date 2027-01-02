-- Who has to sign what: a rule for several plans and clubs, a change that waits until it is published, who changed it,
-- and how many have to sign and have not, kept so that a million members can be asked about at any time.

CREATE SEQUENCE documents.rule_code AS int;

ALTER TABLE documents.requirement DROP CONSTRAINT requirement_signer_check;
ALTER TABLE documents.requirement
  ADD CONSTRAINT requirement_signer_check CHECK (signer IN ('self', 'payer', 'guardian')),
  -- empty is every club, and every plan
  ADD COLUMN club_ids uuid[] NOT NULL DEFAULT '{}',
  ADD COLUMN plan_ids uuid[] NOT NULL DEFAULT '{}',
  -- when it is asked for: by whoever joins, whoever books, or at the door
  ADD COLUMN asked text NOT NULL DEFAULT 'joining' CHECK (asked IN ('joining', 'booking', 'entry')),
  -- another one with every change that is published, so a number always belongs to one wording of the rule
  ADD COLUMN code int NOT NULL UNIQUE DEFAULT nextval('documents.rule_code'),
  ADD COLUMN changed_at timestamptz NOT NULL DEFAULT now(),
  ADD COLUMN changed_by jsonb NOT NULL DEFAULT '{"kind": "harbor", "name": "Harbor"}';
UPDATE documents.requirement r SET club_ids = array_remove(ARRAY[club_id], NULL), plan_ids = array_remove(ARRAY[plan_id], NULL),
  asked = CASE WHEN activity IS NOT NULL THEN 'booking' WHEN stops_entry THEN 'entry' ELSE 'joining' END, changed_at = created_at,
  changed_by = coalesce((SELECT a.actor FROM platform.audit_log a WHERE a.action = 'requirement.added' AND a.subject_id = r.id LIMIT 1), changed_by);
ALTER TABLE documents.requirement ADD CHECK (activity IS NULL OR asked = 'booking');

-- The release before knows one club, one plan and stops_entry, and may still run while this one starts. What it adds is
-- filled in here, and it reads the first club and plan of a rule for several, so it never asks somebody who is not meant.
CREATE FUNCTION documents.one_and_several() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.club_ids = '{}' AND NEW.club_id IS NOT NULL THEN NEW.club_ids := ARRAY[NEW.club_id]; END IF;
    IF NEW.plan_ids = '{}' AND NEW.plan_id IS NOT NULL THEN NEW.plan_ids := ARRAY[NEW.plan_id]; END IF;
    IF NEW.asked = 'joining' THEN
      NEW.asked := CASE WHEN NEW.activity IS NOT NULL THEN 'booking' WHEN NEW.stops_entry THEN 'entry' ELSE 'joining' END;
    END IF;
  END IF;
  NEW.club_id := NEW.club_ids[1];
  NEW.plan_id := NEW.plan_ids[1];
  NEW.stops_entry := NEW.asked = 'entry';
  RETURN NEW;
END $$;
CREATE TRIGGER one_and_several BEFORE INSERT OR UPDATE ON documents.requirement FOR EACH ROW EXECUTE FUNCTION documents.one_and_several();

-- What was saved and is not published. Until then the rule goes on as it is.
CREATE TABLE documents.requirement_draft (
  -- of the rule it will change, or of one that was never published
  requirement_id uuid PRIMARY KEY,
  code           int NOT NULL UNIQUE DEFAULT nextval('documents.rule_code'),
  template_id    uuid NOT NULL REFERENCES documents.template (id),
  club_ids       uuid[] NOT NULL,
  plan_ids       uuid[] NOT NULL,
  activity       text,
  age_from       int CHECK (age_from >= 0),
  age_to         int CHECK (age_to >= 0),
  signer         text NOT NULL CHECK (signer IN ('self', 'payer', 'guardian')),
  renew_months   int CHECK (renew_months > 0),
  each_version   boolean NOT NULL,
  asked          text NOT NULL CHECK (asked IN ('joining', 'booking', 'entry')),
  -- the ids of everyone who wrote in it. Where a second person is asked for, none of them may publish it
  writers        jsonb NOT NULL,
  -- who asked for it to be published, and when
  waits          jsonb,
  version        int NOT NULL,
  saved_at       timestamptz NOT NULL DEFAULT now(),
  saved_by       jsonb NOT NULL,
  CHECK (age_to >= age_from),
  CHECK (activity IS NULL OR asked = 'booking')
);

-- Every published wording of a rule.
CREATE TABLE documents.requirement_change (
  requirement_id uuid NOT NULL REFERENCES documents.requirement (id),
  number         int NOT NULL,
  said           jsonb NOT NULL,
  by             jsonb NOT NULL,
  approved_by    jsonb,
  created_at     timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (requirement_id, number)
);
CREATE TRIGGER requirement_change_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON documents.requirement_change
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
CREATE FUNCTION documents.first_wording(rule documents.requirement) RETURNS void LANGUAGE sql AS $$
  INSERT INTO documents.requirement_change (requirement_id, number, said, by, created_at)
    VALUES (rule.id, 1, jsonb_build_object('document_id', rule.template_id, 'club_ids', rule.club_ids, 'plan_ids', rule.plan_ids, 'activity', rule.activity, 'age_from', rule.age_from,
      'age_to', rule.age_to, 'signer', CASE rule.signer WHEN 'self' THEN 'member' ELSE rule.signer END, 'expires_months', rule.renew_months, 'each_version', rule.each_version, 'when', rule.asked), rule.changed_by, rule.created_at)
$$;
SELECT documents.first_wording(r) FROM documents.requirement r;
-- A rule that the release before adds names nobody who changed it.
CREATE FUNCTION documents.note_first_wording() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM documents.first_wording(NEW);
  RETURN NULL;
END $$;
CREATE TRIGGER note_first_wording AFTER INSERT ON documents.requirement FOR EACH ROW WHEN (NEW.changed_by ->> 'kind' = 'harbor') EXECUTE FUNCTION documents.note_first_wording();

-- Whether somebody is of the age a rule is for. Empty when it cannot be told: without a birth date only the word of
-- staff says whether somebody is a child, and nothing says how old a child is.
CREATE FUNCTION documents.fits_age(born date, said boolean, at_least int, at_most int, on_day date) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE
    WHEN at_least IS NULL AND at_most IS NULL THEN true
    WHEN born IS NOT NULL THEN (at_least IS NULL OR born <= on_day - make_interval(years => at_least)) AND (at_most IS NULL OR born > on_day - make_interval(years => at_most + 1))
    WHEN (said AND at_most < 18) OR (NOT said AND at_least > 17) THEN false
    WHEN (said AND coalesce(at_least, 0) <= 18 AND at_most IS NULL) OR (NOT said AND coalesce(at_least, 0) = 0 AND at_most >= 17) THEN true
  END
$$;

-- Every rule that counts, and every change that waits. A guardian signs for children only.
CREATE VIEW documents.rule AS
  SELECT id, code, true AS live, template_id, club_ids, plan_ids, activity, age_from, CASE signer WHEN 'guardian' THEN least(age_to, 17) ELSE age_to END AS age_to,
    renew_months, each_version FROM documents.requirement WHERE ended_at IS NULL
  UNION ALL
  SELECT requirement_id, code, false, template_id, club_ids, plan_ids, activity, age_from, CASE signer WHEN 'guardian' THEN least(age_to, 17) ELSE age_to END,
    renew_months, each_version FROM documents.requirement_draft;

-- The last signature of somebody under a paper that still counts. One that was taken back does not, nor one that a
-- guardian gave for somebody who is of age by now.
-- What these call may come with a later step, so it is looked up when they run.
SET LOCAL check_function_bodies = off;
CREATE FUNCTION documents.last_that_counts(who uuid, born date, template uuid) RETURNS TABLE (signed_at timestamptz, version_id uuid) LANGUAGE sql STABLE AS $$
  SELECT d.created_at, d.template_version_id FROM documents.document d
    WHERE d.person_id = who AND d.template_id = template AND d.signed_name IS NOT NULL AND NOT (d.signed_as = 'guardian' AND coalesce(people.of_age(born), false))
      AND NOT EXISTS (SELECT 1 FROM documents.withdrawal w WHERE w.document_id = d.id) ORDER BY d.created_at DESC LIMIT 1
$$;

-- What each of these people is asked to sign on a day, and why it is not signed. This is the only place that says so:
-- the door, the desk, the messages and the numbers all read it. Whose age cannot be told gets the reason age_unknown
-- and nothing more: they are asked for their birth date, not for a signature. The day of a signature is that at the club `clock`.
CREATE FUNCTION documents.asked_of(who uuid[], on_day date, clock uuid, with_drafts boolean)
RETURNS TABLE (person_id uuid, rule_id uuid, code int, version_id uuid, why text, last_day date, again_on date) LANGUAGE sql STABLE AS $$
  WITH holds AS MATERIALIZED (
    SELECT mp.person_id, array_agg(m.plan_id) AS plans FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
    WHERE mp.person_id = ANY (who) AND m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= on_day) GROUP BY 1)
  SELECT p.id, r.id, r.code, v.id,
    CASE WHEN age.fits IS NULL THEN 'age_unknown'
      WHEN last.day IS NULL THEN coalesce(lost.why, 'never')
      WHEN last.day + make_interval(months => r.renew_months) <= on_day THEN 'ran_out'
      WHEN r.each_version AND last.version_id IS DISTINCT FROM v.id THEN 'new_text' END,
    coalesce(last.day, lost.day),
    -- the next day on which this can change by itself
    (SELECT min(d) FROM unnest(ARRAY[(last.day + make_interval(months => r.renew_months))::date, people.adult_on(p.birth_date),
      (p.birth_date - 1 + make_interval(years => r.age_to + 1))::date + 1]) d WHERE d > on_day)
  FROM documents.rule r JOIN documents.template_version v ON v.id = documents.live_version(r.template_id, on_day)
  JOIN people.person p ON p.id = ANY (who) JOIN platform.club z ON z.id = clock LEFT JOIN holds h ON h.person_id = p.id
  CROSS JOIN LATERAL (SELECT documents.fits_age(p.birth_date, p.adult_said, r.age_from, r.age_to, on_day) AS fits) age
  LEFT JOIN LATERAL (SELECT platform.local(l.signed_at, z.zone_moments, z.zone_offsets)::date AS day, l.version_id FROM documents.last_that_counts(p.id, p.birth_date, r.template_id) l) last ON true
  LEFT JOIN LATERAL (SELECT platform.local(d.created_at, z.zone_moments, z.zone_offsets)::date AS day, CASE WHEN w.document_id IS NOT NULL THEN 'taken_back' ELSE 'grown_up' END AS why
    FROM documents.document d LEFT JOIN documents.withdrawal w ON w.document_id = d.id
    WHERE last.day IS NULL AND d.person_id = p.id AND d.template_id = r.template_id AND d.signed_name IS NOT NULL ORDER BY d.created_at DESC LIMIT 1) lost ON true
  WHERE (r.live OR with_drafts) AND age.fits IS NOT FALSE
    AND (cardinality(r.plan_ids) = 0 OR r.plan_ids && h.plans)
$$;
SET LOCAL check_function_bodies = on;

-- The members, with the rules they are under, those they have not signed for, and those where it takes their birth date
-- to tell. Worked out from the other tables. No link to the person, because joining two records of one person moves
-- every row that has one.
CREATE TABLE documents.signing (
  id         uuid PRIMARY KEY,
  last_name  text NOT NULL,
  first_name text NOT NULL,
  -- where they have a membership that has not ended. Nobody is counted without one
  clubs      uuid[] NOT NULL,
  must       int[] NOT NULL,
  missing    int[] NOT NULL,
  unsure     int[] NOT NULL,
  -- somebody comes of age, a paper runs out, or a membership ends
  again_on   date
);
CREATE INDEX signing_name ON documents.signing (last_name, first_name, id);
CREATE INDEX signing_last ON documents.signing (last_name text_pattern_ops);
CREATE INDEX signing_first ON documents.signing (first_name text_pattern_ops);
CREATE INDEX signing_must ON documents.signing USING gin (must);
CREATE INDEX signing_missing ON documents.signing USING gin (missing);
CREATE INDEX signing_unsure ON documents.signing USING gin (unsure);
CREATE INDEX signing_again ON documents.signing (again_on) WHERE again_on IS NOT NULL;

-- How many, by those clubs of the rule that they belong to. Whoever sees two clubs then counts nobody twice. Rows are
-- only added, so that two signatures at one moment never wait for each other. The regular work joins them.
CREATE TABLE documents.rule_tally (
  code    int NOT NULL,
  clubs   uuid[] NOT NULL,
  must    bigint NOT NULL,
  missing bigint NOT NULL,
  unsure  bigint NOT NULL
);
CREATE INDEX rule_tally_code ON documents.rule_tally (code);

-- Whose papers have to be looked at again. The same person can stand here more than once, so nobody waits to write it.
CREATE TABLE documents.signing_due (
  id        bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  person_id uuid NOT NULL
);
-- Which rules have to be counted for everybody, from which day, and how far that has come.
CREATE TABLE documents.rule_due (
  code    int NOT NULL,
  due_on  date NOT NULL DEFAULT '0001-01-01',
  done_to uuid,
  PRIMARY KEY (code, due_on)
);

-- Works these people out anew, for some of the rules or for all of them.
CREATE FUNCTION documents.count_again(who uuid[], only_codes int[]) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  day date := platform.today(NULL);
  -- the club where the day comes last, as for that day
  clock uuid := (SELECT id FROM platform.club ORDER BY platform.local(now(), zone_moments, zone_offsets), id LIMIT 1);
BEGIN
  INSERT INTO documents.signing (id, last_name, first_name, clubs, must, missing, unsure)
    SELECT p.id, '', '', '{}', '{}', '{}', '{}' FROM people.person p WHERE p.id = ANY (who) ORDER BY p.id ON CONFLICT DO NOTHING;
  PERFORM 1 FROM documents.signing WHERE id = ANY (who) ORDER BY id FOR UPDATE;
  WITH was AS MATERIALIZED (SELECT * FROM documents.signing WHERE id = ANY (who)),
    member AS MATERIALIZED (
      SELECT mp.person_id, array_agg(DISTINCT m.club_id) AS clubs, min(mp.ends_on) AS ends_on FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
      WHERE mp.person_id = ANY (who) AND m.state IN ('active', 'frozen', 'pending') AND (mp.ends_on IS NULL OR mp.ends_on >= day) GROUP BY 1),
    here AS MATERIALIZED (
      SELECT p.id, lower(p.last_name) AS last_name, lower(p.first_name) AS first_name, coalesce(m.clubs, '{}') AS clubs, m.ends_on, p.birth_date
      FROM people.person p LEFT JOIN member m ON m.person_id = p.id AND p.status = 'active' AND p.merged_into IS NULL
      WHERE p.id = ANY (who)),
    asked AS MATERIALIZED (
      SELECT a.person_id, a.code, a.why, a.again_on
      FROM documents.asked_of(ARRAY(SELECT id FROM here WHERE clubs <> '{}'), day, clock, true) a JOIN documents.rule r ON r.code = a.code JOIN here h ON h.id = a.person_id
      WHERE r.activity IS NULL AND (cardinality(r.club_ids) = 0 OR r.club_ids && h.clubs) AND (only_codes IS NULL OR a.code = ANY (only_codes))),
    by_person AS (
      SELECT person_id, coalesce(array_agg(code ORDER BY code) FILTER (WHERE why IS DISTINCT FROM 'age_unknown'), '{}') AS must,
        coalesce(array_agg(code ORDER BY code) FILTER (WHERE why <> 'age_unknown'), '{}') AS missing,
        coalesce(array_agg(code ORDER BY code) FILTER (WHERE why = 'age_unknown'), '{}') AS unsure, min(again_on) AS again_on FROM asked GROUP BY 1),
    now_is AS MATERIALIZED (
      SELECT h.id, h.last_name, h.first_name, h.clubs,
        CASE WHEN only_codes IS NULL THEN '{}' ELSE ARRAY(SELECT c FROM unnest(w.must) c WHERE c <> ALL (only_codes)) END || coalesce(b.must, '{}') AS must,
        CASE WHEN only_codes IS NULL THEN '{}' ELSE ARRAY(SELECT c FROM unnest(w.missing) c WHERE c <> ALL (only_codes)) END || coalesce(b.missing, '{}') AS missing,
        CASE WHEN only_codes IS NULL THEN '{}' ELSE ARRAY(SELECT c FROM unnest(w.unsure) c WHERE c <> ALL (only_codes)) END || coalesce(b.unsure, '{}') AS unsure,
        -- too young for a rule now is not in the list of what is asked, so a birthday on which one begins is looked for here
        least(h.ends_on + 1, b.again_on, CASE WHEN only_codes IS NOT NULL THEN w.again_on END,
          (SELECT min((h.birth_date - 1 + make_interval(years => r.age_from))::date + 1) FROM documents.rule r
            WHERE h.clubs <> '{}' AND r.age_from IS NOT NULL AND (h.birth_date - 1 + make_interval(years => r.age_from))::date + 1 > day)) AS again_on
      FROM here h JOIN was w ON w.id = h.id LEFT JOIN by_person b ON b.person_id = h.id),
    saved AS (
      UPDATE documents.signing s SET (last_name, first_name, clubs, must, missing, unsure, again_on) = (n.last_name, n.first_name, n.clubs, n.must, n.missing, n.unsure, n.again_on)
      FROM now_is n WHERE n.id = s.id
        AND (s.last_name, s.first_name, s.clubs, s.must, s.missing, s.unsure, s.again_on) IS DISTINCT FROM (n.last_name, n.first_name, n.clubs, n.must, n.missing, n.unsure, n.again_on)),
    both_ways AS (
      SELECT clubs, must, missing, unsure, -1 AS n FROM was UNION ALL SELECT clubs, must, missing, unsure, 1 FROM now_is),
    single AS (
      SELECT x.clubs, c AS code, n AS must, CASE WHEN c = ANY (x.missing) THEN n ELSE 0 END AS missing, 0 AS unsure FROM both_ways x CROSS JOIN LATERAL unnest(x.must) c
      UNION ALL SELECT x.clubs, c, 0, 0, n FROM both_ways x CROSS JOIN LATERAL unnest(x.unsure) c)
  INSERT INTO documents.rule_tally (code, clubs, must, missing, unsure)
    SELECT s.code, CASE WHEN cardinality(r.club_ids) = 0 THEN s.clubs ELSE ARRAY(SELECT k FROM unnest(s.clubs) k WHERE k = ANY (r.club_ids) ORDER BY k) END AS at, sum(must), sum(missing), sum(unsure)
    FROM single s JOIN documents.rule r ON r.code = s.code GROUP BY 1, 2 HAVING sum(must) <> 0 OR sum(missing) <> 0 OR sum(unsure) <> 0;
END $$;

-- Notes whose papers have to be looked at again.
CREATE FUNCTION documents.look_again() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  ids uuid[] := '{}';
BEGIN
  IF TG_OP <> 'DELETE' THEN ids := ids || (to_jsonb(NEW) ->> TG_ARGV[0])::uuid; END IF;
  IF TG_OP <> 'INSERT' THEN ids := ids || (to_jsonb(OLD) ->> TG_ARGV[0])::uuid; END IF;
  IF TG_ARGV[1] = 'membership' THEN
    ids := ARRAY(SELECT person_id FROM memberships.membership_person WHERE membership_id = ANY (ids));
  ELSIF TG_ARGV[1] = 'document' THEN
    ids := ARRAY(SELECT person_id FROM documents.document WHERE id = ANY (ids));
  END IF;
  INSERT INTO documents.signing_due (person_id) SELECT DISTINCT id FROM unnest(ids) id WHERE id IS NOT NULL;
  RETURN NULL;
END $$;
CREATE TRIGGER papers_look_again AFTER UPDATE OF first_name, last_name, birth_date, adult_said, status, merged_into ON people.person
  FOR EACH ROW WHEN (OLD IS DISTINCT FROM NEW) EXECUTE FUNCTION documents.look_again('id', '');
CREATE TRIGGER papers_look_again AFTER INSERT OR UPDATE OR DELETE ON memberships.membership_person FOR EACH ROW EXECUTE FUNCTION documents.look_again('person_id', '');
CREATE TRIGGER papers_look_again AFTER UPDATE OF state, club_id, plan_id ON memberships.membership
  FOR EACH ROW WHEN ((OLD.state, OLD.club_id, OLD.plan_id) IS DISTINCT FROM (NEW.state, NEW.club_id, NEW.plan_id)) EXECUTE FUNCTION documents.look_again('id', 'membership');
CREATE TRIGGER papers_look_again AFTER INSERT OR UPDATE OF person_id OR DELETE ON documents.document FOR EACH ROW EXECUTE FUNCTION documents.look_again('person_id', '');
CREATE TRIGGER papers_look_again AFTER INSERT ON documents.withdrawal FOR EACH ROW EXECUTE FUNCTION documents.look_again('document_id', 'document');

-- A rule with a new code is counted for everybody.
CREATE FUNCTION documents.rule_is_new() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.activity IS NULL AND NOT EXISTS (SELECT 1 FROM documents.rule_tally WHERE code = NEW.code) THEN
    INSERT INTO documents.rule_due (code) VALUES (NEW.code) ON CONFLICT DO NOTHING;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER rule_is_new AFTER INSERT OR UPDATE OF code ON documents.requirement FOR EACH ROW EXECUTE FUNCTION documents.rule_is_new();
CREATE TRIGGER rule_is_new AFTER INSERT OR UPDATE OF code ON documents.requirement_draft FOR EACH ROW EXECUTE FUNCTION documents.rule_is_new();

-- So is one whose paper gets another text. A text with a day counts from then on.
CREATE FUNCTION documents.text_is_new() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  text_of documents.template_version;
BEGIN
  SELECT * INTO text_of FROM documents.template_version WHERE id = (to_jsonb(NEW) ->> TG_ARGV[0])::uuid;
  IF text_of.published_at IS NOT NULL THEN
    INSERT INTO documents.rule_due (code, due_on)
      SELECT code, coalesce(text_of.starts_on, '0001-01-01') FROM documents.rule WHERE template_id = text_of.template_id AND activity IS NULL ORDER BY code
      ON CONFLICT (code, due_on) DO UPDATE SET done_to = NULL;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER text_is_new AFTER INSERT OR UPDATE OF published_at ON documents.template_version FOR EACH ROW EXECUTE FUNCTION documents.text_is_new('id');

INSERT INTO documents.signing_due (person_id) SELECT DISTINCT person_id FROM memberships.membership_person;

-- One row for every rule, as it was last saved. The code is that of the wording in force, and of the draft when there is none.
CREATE VIEW documents.signature_rule AS
  SELECT coalesce(r.id, d.requirement_id) AS id, CASE WHEN r.id IS NULL THEN 'draft' WHEN d.requirement_id IS NULL THEN 'live' ELSE 'changed' END AS state,
    coalesce(r.code, d.code) AS code, d.code AS draft_code, coalesce(d.template_id, r.template_id) AS template_id, coalesce(d.club_ids, r.club_ids) AS club_ids,
    coalesce(d.plan_ids, r.plan_ids) AS plan_ids, CASE WHEN d.requirement_id IS NULL THEN r.activity ELSE d.activity END AS activity,
    CASE WHEN d.requirement_id IS NULL THEN r.age_from ELSE d.age_from END AS age_from, CASE WHEN d.requirement_id IS NULL THEN r.age_to ELSE d.age_to END AS age_to,
    coalesce(d.signer, r.signer) AS signer, CASE WHEN d.requirement_id IS NULL THEN r.renew_months ELSE d.renew_months END AS renew_months,
    coalesce(d.each_version, r.each_version) AS each_version, coalesce(d.asked, r.asked) AS asked, coalesce(d.version, r.version) AS version,
    coalesce(d.saved_at, r.changed_at) AS changed_at, coalesce(d.saved_by, r.changed_by) AS changed_by, d.writers, d.waits,
    -- the clubs of the wording the code is of
    coalesce(r.club_ids, d.club_ids) AS counted_at
  FROM (SELECT * FROM documents.requirement WHERE ended_at IS NULL) r FULL JOIN documents.requirement_draft d ON d.requirement_id = r.id;

ANALYZE documents.requirement;
