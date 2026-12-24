-- Requests about personal data, people whose data is kept and not used, how long each kind is kept, what was agreed
-- to in which words, breaches, and what the club says about itself. docs/spec/19-privacy.md says why.

-- ------------------------------------------------------------------ requests

-- When an answer is due. A month ends on the same day of the next month, or on its last day.
CREATE FUNCTION privacy.due_on(kind text, came_in date, waited int, longer boolean) RETURNS date LANGUAGE sql IMMUTABLE AS $$
  SELECT (CASE WHEN kind = 'complaint' THEN came_in + 30 ELSE (came_in + make_interval(months => CASE WHEN longer THEN 3 ELSE 1 END))::date END) + waited
$$;

CREATE TABLE privacy.request (
  id            uuid PRIMARY KEY,
  -- nobody when it is about somebody the club does not know
  person_id     uuid REFERENCES people.person (id),
  asked_by_id   uuid REFERENCES people.person (id),
  -- who wrote, in their own words, when they are not in Harbor
  asker         text,
  kind          text NOT NULL CHECK (kind IN ('copy', 'correct', 'erase', 'restrict', 'object', 'consent', 'complaint')),
  what          text NOT NULL,
  came_by       text NOT NULL CHECK (came_by IN ('email', 'letter', 'phone', 'desk', 'own_page')),
  came_in       date NOT NULL,
  proof_asked_on date,
  proven_on     date,
  proven_how    text,
  longer_why    text,
  longer_told_on date,
  handled_by    uuid REFERENCES platform.staff_user (id),
  state         text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'done', 'refused')),
  answer        text,
  answered_on   date,
  made_by       jsonb NOT NULL,
  closed_by     jsonb,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK ((longer_why IS NULL) = (longer_told_on IS NULL)),
  CHECK (longer_told_on IS NULL OR kind <> 'complaint'),
  CHECK (proven_on IS NULL OR proven_how IS NOT NULL),
  CHECK (proven_on >= proof_asked_on),
  CHECK ((state = 'open') = (answered_on IS NULL)),
  CHECK (state = 'open' OR answer IS NOT NULL)
);
CREATE INDEX request_person ON privacy.request (person_id);
CREATE INDEX request_open ON privacy.request (came_in) WHERE state = 'open';

-- ------------------------------------------------------------------ kept and not used

CREATE TABLE privacy.limit_on (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  -- 'use': the person is kept and not used. 'news': no news and no other marketing, for good
  what        text NOT NULL CHECK (what IN ('use', 'news')),
  why         text NOT NULL CHECK (why <> ''),
  -- what goes on for a running membership, and that the person agreed to it
  goes_on     text[] NOT NULL DEFAULT '{}' CHECK (goes_on <@ ARRAY['billing', 'entry', 'classes']),
  agreed_how  text,
  made_by     jsonb NOT NULL,
  made_at     timestamptz NOT NULL DEFAULT now(),
  told_on     date,
  ended_at    timestamptz,
  ended_by    jsonb,
  CHECK (cardinality(goes_on) = 0 OR agreed_how IS NOT NULL),
  CHECK ((ended_at IS NULL) = (ended_by IS NULL)),
  -- whoever is no longer kept from use hears of it first
  CHECK (ended_at IS NULL OR what <> 'use' OR told_on IS NOT NULL)
);
CREATE UNIQUE INDEX limit_open ON privacy.limit_on (person_id, what) WHERE ended_at IS NULL;
-- Two records that become one were both limited. The limit of the one that is kept stays.
CREATE FUNCTION privacy.keep_the_limit() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RETURN CASE WHEN EXISTS (SELECT 1 FROM privacy.limit_on WHERE person_id = NEW.person_id AND what = NEW.what AND ended_at IS NULL) THEN NULL ELSE NEW END;
END $$;
CREATE TRIGGER keep_the_limit BEFORE UPDATE OF person_id ON privacy.limit_on
  FOR EACH ROW WHEN (NEW.person_id <> OLD.person_id AND NEW.ended_at IS NULL) EXECUTE FUNCTION privacy.keep_the_limit();

CREATE FUNCTION privacy.limited(who uuid, on_what text) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM privacy.limit_on WHERE person_id = who AND what = on_what AND ended_at IS NULL)
$$;

-- ------------------------------------------------------------------ how long

-- Empty until the club has chosen. Nothing goes by itself before that.
CREATE TABLE privacy.period (
  kind        text PRIMARY KEY,
  months      int CHECK (months BETWEEN 0 AND 1200),
  by_itself   boolean NOT NULL DEFAULT false,
  chosen_by   jsonb,
  chosen_at   timestamptz,
  version     int NOT NULL DEFAULT 1,
  CHECK (NOT by_itself OR months IS NOT NULL),
  CHECK ((chosen_by IS NULL) = (chosen_at IS NULL))
);
INSERT INTO privacy.period (kind) VALUES ('former'), ('leads'), ('visits'), ('messages'), ('bookings'), ('requests'), ('log'), ('imports'), ('books'), ('prints'), ('moves');

-- ------------------------------------------------------------------ consent

-- The words somebody agreed to. A version that was published never changes.
CREATE TABLE privacy.wording (
  id          uuid PRIMARY KEY,
  about       text NOT NULL CHECK (about IN ('news', 'health', 'photo')),
  number      int NOT NULL,
  words       text NOT NULL CHECK (words <> ''),
  made_by     jsonb NOT NULL,
  made_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE (about, number)
);
CREATE TRIGGER only_added_to BEFORE UPDATE OR DELETE ON privacy.wording FOR EACH ROW EXECUTE FUNCTION platform.only_added_to();
-- To start with. The club writes its own, and its lawyer reads them.
INSERT INTO privacy.wording (id, about, number, words, made_by) VALUES
  (gen_random_uuid(), 'health', 1, 'The club may keep these answers about health and use them only to keep this person safe during training. This can be taken back at any time, and the answers are then deleted.', '{"kind": "clock", "name": "Harbor"}'),
  (gen_random_uuid(), 'news', 1, 'The club may send me news and offers. I can stop this at any time, with the link in each message or at the club.', '{"kind": "clock", "name": "Harbor"}'),
  (gen_random_uuid(), 'photo', 1, 'The club may use photos and videos of this person on its website and in its own media. This can be taken back at any time.', '{"kind": "clock", "name": "Harbor"}');

ALTER TABLE messages.consent ADD COLUMN wording_id uuid REFERENCES privacy.wording (id), ADD COLUMN given_by_id uuid REFERENCES people.person (id);

-- A yes or a no to anything but messages. The newest line for each counts.
CREATE TABLE privacy.consent (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  about       text NOT NULL CHECK (about IN ('health', 'photo')),
  agreed      boolean NOT NULL,
  wording_id  uuid REFERENCES privacy.wording (id),
  how         text NOT NULL CHECK (how <> ''),
  -- the guardian who said it for a child
  given_by_id uuid REFERENCES people.person (id),
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (NOT agreed OR wording_id IS NOT NULL)
);
CREATE INDEX consent_person ON privacy.consent (person_id, about, id DESC);
CREATE TRIGGER only_added_to BEFORE DELETE OR TRUNCATE ON privacy.consent FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- A consent follows a person whose two records become one, and so does the guardian who gave it.
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['messages.consent', 'privacy.consent'] LOOP
    EXECUTE format('DROP TRIGGER IF EXISTS only_the_person_moves ON %s', t);
    EXECUTE format('DROP TRIGGER IF EXISTS moved_with_a_merge ON %s', t);
    EXECUTE format('CREATE TRIGGER only_the_person_moves BEFORE UPDATE ON %s FOR EACH ROW EXECUTE FUNCTION platform.only_the_person_moves(''person_id'', ''given_by_id'')', t);
    EXECUTE format('CREATE CONSTRAINT TRIGGER moved_with_a_merge AFTER UPDATE ON %s DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION platform.moved_with_a_merge(''person_id'', ''given_by_id'')', t);
  END LOOP;
END $$;

-- Whoever said no to photos on either record has said no.
CREATE FUNCTION privacy.a_no_stays() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO privacy.consent (id, person_id, about, agreed, how, actor)
  SELECT encode(set_bit(set_bit(overlay(uuid_send(gen_random_uuid()) PLACING substring(int8send(floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint) FROM 3) FROM 1 FOR 6), 52, 1), 53, 1), 'hex')::uuid,
    s.person_id, 'photo', false, 'Said no on another record of the same person', '{"kind": "system", "name": "Harbor"}'
  FROM (
    SELECT x.person_id, bool_and(x.agreed) AS both_yes FROM (
      SELECT DISTINCT ON (c.person_id, n.id IS NULL) c.person_id, c.agreed
      FROM privacy.consent c LEFT JOIN came n ON n.id = c.id WHERE c.about = 'photo' AND c.person_id IN (SELECT person_id FROM came)
      ORDER BY c.person_id, n.id IS NULL, c.id DESC) x
    GROUP BY 1) s
  WHERE NOT s.both_yes AND (SELECT agreed FROM privacy.consent c WHERE c.person_id = s.person_id AND c.about = 'photo' ORDER BY id DESC LIMIT 1);
  RETURN NULL;
END $$;
CREATE TRIGGER a_no_stays AFTER UPDATE ON privacy.consent REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION privacy.a_no_stays();

-- ------------------------------------------------------------------ a breach

CREATE TABLE privacy.breach (
  id            uuid PRIMARY KEY,
  name          text NOT NULL CHECK (name <> ''),
  what          text NOT NULL CHECK (what <> ''),
  -- the 72 hours are counted from here
  known_at      timestamptz NOT NULL,
  began_at      timestamptz,
  ended_at      timestamptz,
  -- the member of staff or the key whose use is looked at
  account_id    uuid,
  people        int,
  effects       text,
  measures      text,
  risk          text CHECK (risk IN ('none', 'some', 'high')),
  authority_told_at timestamptz,
  late_why      text,
  people_told_at timestamptz,
  closed_at     timestamptz,
  made_by       jsonb NOT NULL,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (ended_at >= began_at),
  CHECK (closed_at IS NULL OR risk IS NOT NULL),
  CHECK (authority_told_at IS NULL OR authority_told_at <= known_at + interval '72 hours' OR late_why IS NOT NULL)
);

-- ------------------------------------------------------------------ what the club says about itself

CREATE TABLE privacy.setting (
  one             boolean PRIMARY KEY DEFAULT true CHECK (one),
  controller      text,
  address         text,
  contact_name    text,
  contact_email   text,
  officer         text,
  representative  text,
  authority       text,
  child_age       int NOT NULL DEFAULT 16 CHECK (child_age BETWEEN 13 AND 16),
  region          text,
  receivers       jsonb NOT NULL DEFAULT '[]',
  security        text,
  version         int NOT NULL DEFAULT 1,
  updated_at      timestamptz NOT NULL DEFAULT now()
);
INSERT INTO privacy.setting DEFAULT VALUES;

-- The club's notice: its own text, or where it is on its website. The newest is the one that counts.
CREATE TABLE privacy.notice (
  number      int PRIMARY KEY,
  link        text,
  words       text,
  made_by     jsonb NOT NULL,
  made_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(link, words) = 1)
);
CREATE TRIGGER only_added_to BEFORE UPDATE OR DELETE ON privacy.notice FOR EACH ROW EXECUTE FUNCTION platform.only_added_to();

-- ------------------------------------------------------------------ what goes by itself

-- Each time something went because its time was up.
CREATE TABLE privacy.sweep (
  id        uuid PRIMARY KEY,
  -- a kind of period, or `health_taken_back`
  kind      text NOT NULL,
  before    date NOT NULL,
  went      bigint NOT NULL DEFAULT 0,
  ran_at    timestamptz NOT NULL DEFAULT now(),
  -- the transaction that clears. Only `privacy.clear` writes it
  done_in   xid8
);
CREATE INDEX sweep_done_in ON privacy.sweep (done_in) WHERE done_in IS NOT NULL;
CREATE OR REPLACE FUNCTION privacy.erasing() RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT EXISTS (SELECT 1 FROM privacy.erasure WHERE done_in = pg_current_xact_id_if_assigned()) OR EXISTS (SELECT 1 FROM privacy.sweep WHERE done_in = pg_current_xact_id_if_assigned())
$$;
-- A file can also go because its time was up.
ALTER TABLE privacy.file_to_go ALTER COLUMN erasure_id DROP NOT NULL;

-- The last day a person had anything to do with the club.
CREATE FUNCTION privacy.last_day(who uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT max(d) FROM (
    SELECT coalesce(m.ends_on, m.updated_at::date) AS d FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = who
    UNION ALL SELECT coalesce(x.ends_on, m.ends_on, m.updated_at::date) FROM memberships.membership_person x JOIN memberships.membership m ON m.id = x.membership_id WHERE x.person_id = who
    UNION ALL SELECT max(happened_at)::date FROM access.entry WHERE person_id = who
    UNION ALL SELECT max(s.starts_at)::date FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.person_id = who OR b.booked_by_id = who
    UNION ALL SELECT max(p.created_at)::date FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = who
    UNION ALL SELECT max(l.created_at)::date FROM billing.ledger_entry l JOIN billing.account a ON a.id = l.account_id WHERE a.person_id = who) x
$$;

-- People whose time is up: former members, and people who asked and never joined. Nobody who still has something to do with
-- the club is among them: staff, whoever looks after or pays for a member, an open request, and all that stands against erasing.
CREATE FUNCTION privacy.past(of_kind text, day date) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
  SELECT p.id FROM people.person p
  CROSS JOIN LATERAL (SELECT EXISTS (SELECT 1 FROM memberships.membership_person x WHERE x.person_id = p.id) OR EXISTS (SELECT 1 FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = p.id) AS was) j
  WHERE p.erased_at IS NULL AND p.merged_into IS NULL AND j.was = (of_kind = 'former')
    AND coalesce(privacy.last_day(p.id), p.created_at::date) < day AND (j.was OR p.created_at::date < day)
    AND NOT EXISTS (SELECT 1 FROM privacy.stops(privacy.ids_of(p.id)))
    AND NOT EXISTS (SELECT 1 FROM privacy.request r WHERE r.person_id = p.id AND r.state = 'open')
    AND NOT EXISTS (SELECT 1 FROM privacy.limit_on l WHERE l.person_id = p.id AND l.what = 'use' AND l.ended_at IS NULL)
    AND NOT EXISTS (SELECT 1 FROM privacy.erasure e WHERE e.person_id = p.id AND e.done_at IS NULL AND e.stopped_at IS NULL)
    AND NOT EXISTS (SELECT 1 FROM people.person_contact c JOIN platform.staff_user u ON lower(u.email) = lower(c.value) WHERE c.person_id = p.id AND c.kind = 'email')
    AND NOT EXISTS (SELECT 1 FROM people.relationship r WHERE p.id IN (r.from_person_id, r.to_person_id) AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL))
      AND EXISTS (SELECT 1 FROM memberships.membership_person x JOIN memberships.membership m ON m.id = x.membership_id WHERE x.person_id IN (r.from_person_id, r.to_person_id) AND m.state <> 'ended'))
    AND NOT EXISTS (SELECT 1 FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN memberships.membership_person x ON x.membership_id = m.id WHERE m.state <> 'ended' AND p.id IN (a.person_id, x.person_id))
$$;

-- How many are past this day. The same words as `privacy.clear`, so that the preview counts what would go.
CREATE FUNCTION privacy.waiting(of_kind text, day date) RETURNS bigint LANGUAGE plpgsql STABLE AS $$
DECLARE n bigint;
BEGIN
  CASE of_kind
    WHEN 'former', 'leads' THEN SELECT count(*) INTO n FROM privacy.past(of_kind, day);
    WHEN 'visits' THEN SELECT count(*) INTO n FROM access.entry WHERE person_id IS NOT NULL AND happened_at < day AND NOT documents.held(person_id);
    WHEN 'messages' THEN SELECT count(*) INTO n FROM messages.message WHERE created_at < day AND state NOT IN ('waiting', 'sending') AND (person_id IS NULL OR NOT documents.held(person_id));
    WHEN 'bookings' THEN SELECT count(*) INTO n FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE s.ends_at < day AND NOT documents.held(b.person_id);
    WHEN 'requests' THEN SELECT count(*) INTO n FROM privacy.request WHERE state <> 'open' AND answered_on < day;
    WHEN 'log' THEN SELECT count(*) INTO n FROM platform.audit_log WHERE occurred_at < day AND (before IS NOT NULL OR after IS NOT NULL);
    WHEN 'imports' THEN SELECT count(*) INTO n FROM platform.import_problem p JOIN platform.import_batch b ON b.id = p.batch_id WHERE b.state IN ('done', 'failed') AND b.finished_at < day;
    WHEN 'books' THEN SELECT count(*) INTO n FROM privacy.erasure e WHERE e.done_at IS NOT NULL AND e.books_done_at IS NULL
      AND NOT EXISTS (SELECT 1 FROM billing.ledger_entry l JOIN billing.account a ON a.id = l.account_id WHERE a.person_id = ANY (privacy.ids_of(e.person_id)) AND l.created_at >= day)
      AND NOT EXISTS (SELECT 1 FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = ANY (privacy.ids_of(e.person_id)) AND i.issued_on >= day);
    WHEN 'prints' THEN SELECT count(*) INTO n FROM privacy.print WHERE made_at < day;
    WHEN 'moves' THEN SELECT count(*) INTO n FROM platform.move WHERE state = 'closed' AND closed_at < day AND files_gone_at IS NULL;
  END CASE;
  RETURN n;
END $$;

-- Seals again what something was taken out of. The seals that did not fit before are left as they are.
CREATE FUNCTION privacy.cut_old(day date) RETURNS bigint LANGUAGE plpgsql SET timezone = 'UTC' AS $$
DECLARE n bigint; s record; now_is record;
BEGIN
  CREATE TEMP TABLE cut_seals ON COMMIT DROP AS
    SELECT a.number, a.since, a.until, coalesce(b.seal, '') AS before FROM platform.audit_seal a LEFT JOIN platform.audit_seal b ON b.number = a.number - 1
    CROSS JOIN LATERAL platform.audit_print(a.since, a.until, coalesce(b.seal, '')) p
    WHERE a.since < day AND p.seal = coalesce(a.cut_seal, a.seal) AND p.rows_total = coalesce(a.cut_rows, a.rows_total)
      AND EXISTS (SELECT 1 FROM platform.audit_log l WHERE l.occurred_at < day AND (l.before IS NOT NULL OR l.after IS NOT NULL) AND l.occurred_at >= a.since AND l.occurred_at < a.until);
  UPDATE platform.audit_log SET before = NULL, after = NULL WHERE occurred_at < day AND (before IS NOT NULL OR after IS NOT NULL);
  GET DIAGNOSTICS n = ROW_COUNT;
  FOR s IN SELECT * FROM cut_seals LOOP
    SELECT * INTO now_is FROM platform.audit_print(s.since, s.until, s.before);
    UPDATE platform.audit_seal SET cut_at = now(), cut_rows = now_is.rows_total, cut_seal = now_is.seal, cut_stored_at = NULL WHERE number = s.number;
  END LOOP;
  DROP TABLE cut_seals;
  RETURN n;
END $$;

ALTER TABLE platform.move ADD COLUMN files_gone_at timestamptz;

-- The day of the oldest record of a kind that can have very many, so that they go a month at a time.
CREATE FUNCTION privacy.oldest(of_kind text) RETURNS date LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN CASE of_kind
    WHEN 'visits' THEN (SELECT min(happened_at)::date FROM access.entry WHERE person_id IS NOT NULL AND NOT documents.held(person_id))
    WHEN 'messages' THEN (SELECT min(created_at)::date FROM messages.message WHERE state NOT IN ('waiting', 'sending') AND (person_id IS NULL OR NOT documents.held(person_id)))
    WHEN 'bookings' THEN (SELECT min(s.ends_at)::date FROM bookings.session s WHERE EXISTS (SELECT 1 FROM bookings.booking b WHERE b.session_id = s.id AND NOT documents.held(b.person_id)))
    WHEN 'log' THEN (SELECT min(occurred_at)::date FROM platform.audit_log WHERE before IS NOT NULL OR after IS NOT NULL)
  END;
END $$;

-- Clears one kind, as the club has chosen, or the part of it before an earlier day. People are erased one by one, through `privacy.erase`.
CREATE FUNCTION privacy.clear(of_kind text, up_to date) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE p privacy.period; day date; this uuid := gen_random_uuid(); n bigint; sets text;
BEGIN
  SELECT * INTO p FROM privacy.period WHERE kind = of_kind FOR UPDATE;
  IF p.kind IS NULL OR NOT p.by_itself OR of_kind IN ('former', 'leads', 'books', 'moves') THEN
    RAISE EXCEPTION 'nobody has chosen that this goes by itself' USING ERRCODE = 'HB040';
  END IF;
  day := least(up_to, (platform.today(NULL) - make_interval(months => p.months))::date);
  n := privacy.waiting(of_kind, day);
  IF n = 0 THEN RETURN 0; END IF;
  INSERT INTO privacy.sweep (id, kind, before, done_in) VALUES (this, of_kind, day, pg_current_xact_id());
  CASE of_kind
    WHEN 'visits' THEN
      SELECT sets_now INTO STRICT sets FROM privacy.held WHERE table_name = 'access.entry';
      EXECUTE format('UPDATE access.entry t SET %s WHERE person_id IS NOT NULL AND happened_at < $1 AND NOT documents.held(person_id)', sets) USING day;
    WHEN 'messages' THEN
      INSERT INTO privacy.file_to_go (object_key) SELECT k FROM messages.message m, LATERAL (SELECT 'outbox/' || m.id || '.json' UNION ALL SELECT 'outgoing/' || m.id || '-' || i || '.json' FROM generate_series(0, m.tries + 1) i) x (k)
        WHERE m.created_at < day AND m.state NOT IN ('waiting', 'sending') AND (m.person_id IS NULL OR NOT documents.held(m.person_id)) ON CONFLICT DO NOTHING;
      UPDATE messages.message SET gathered_in = NULL WHERE gathered_in IN (SELECT id FROM messages.message WHERE created_at < day);
      DELETE FROM messages.message WHERE created_at < day AND state NOT IN ('waiting', 'sending') AND (person_id IS NULL OR NOT documents.held(person_id));
    WHEN 'bookings' THEN DELETE FROM bookings.booking b USING bookings.session s WHERE s.id = b.session_id AND s.ends_at < day AND NOT documents.held(b.person_id);
    WHEN 'requests' THEN DELETE FROM privacy.request WHERE state <> 'open' AND answered_on < day;
    WHEN 'log' THEN PERFORM privacy.cut_old(day);
    WHEN 'imports' THEN DELETE FROM platform.import_problem p USING platform.import_batch b WHERE b.id = p.batch_id AND b.state IN ('done', 'failed') AND b.finished_at < day;
    WHEN 'prints' THEN DELETE FROM privacy.print WHERE made_at < day;
  END CASE;
  SET CONSTRAINTS ALL IMMEDIATE;
  UPDATE privacy.sweep SET done_in = NULL, went = n WHERE id = this;
  RETURN n;
END $$;
REVOKE EXECUTE ON FUNCTION privacy.clear, privacy.cut_old FROM PUBLIC;

-- Health answers of somebody who was erased go once the club has chosen how long it keeps them.
CREATE FUNCTION privacy.health_chosen() RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT version > 1 FROM documents.keep_rule WHERE kind = 'health'
$$;

-- Whoever takes back their consent for health answers has them deleted at once, also before the years are over.
CREATE OR REPLACE FUNCTION documents.only_after_its_time() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE d documents.document; free date;
BEGIN
  IF TG_TABLE_NAME = 'document' THEN
    d := OLD;
    free := documents.kept_until(d.person_id, d.kind, greatest(documents.day_of(d.created_at, d.club_id), d.good_until));
  ELSE
    IF OLD.health AND EXISTS (SELECT 1 FROM privacy.sweep WHERE kind = 'health_taken_back' AND done_in = pg_current_xact_id_if_assigned()) THEN RETURN OLD; END IF;
    SELECT * INTO d FROM documents.document WHERE id = OLD.document_id;
    free := documents.kept_until(d.person_id, CASE WHEN OLD.health THEN 'health' ELSE d.kind END, greatest(documents.day_of(d.created_at, d.club_id), d.good_until));
  END IF;
  -- The day has to have come at every club.
  IF free IS NULL OR free > platform.today(NULL) THEN
    RAISE EXCEPTION 'this paper is kept until %', coalesce(free::text, 'somebody ends what holds it');
  END IF;
  RETURN OLD;
END $$;

CREATE FUNCTION privacy.forget_health(who uuid) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE this uuid := gen_random_uuid(); n bigint;
BEGIN
  IF coalesce((SELECT agreed FROM privacy.consent WHERE person_id = who AND about = 'health' ORDER BY id DESC LIMIT 1), true) OR documents.held(who) THEN RETURN 0; END IF;
  INSERT INTO privacy.sweep (id, kind, before, done_in) VALUES (this, 'health_taken_back', platform.today(NULL), pg_current_xact_id());
  DELETE FROM documents.answer a USING documents.document d WHERE d.id = a.document_id AND a.health AND d.person_id = ANY (privacy.ids_of(who));
  GET DIAGNOSTICS n = ROW_COUNT;
  UPDATE privacy.sweep SET done_in = NULL, went = n WHERE id = this;
  RETURN n;
END $$;
REVOKE EXECUTE ON FUNCTION privacy.forget_health FROM PUBLIC;

-- The new columns that point at a person get their guard.
SELECT privacy.place_guards();
