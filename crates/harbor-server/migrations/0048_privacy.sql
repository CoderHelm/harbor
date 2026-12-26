-- What a club needs to answer people about their data. docs/spec/19-privacy.md says why.

-- A copy for a person: which notes were left out because they name another person, and who got it for a child.
ALTER TABLE platform.export ADD COLUMN left_out text[] NOT NULL DEFAULT '{}', ADD COLUMN given_to uuid REFERENCES people.person (id);
-- Whose details are not in a copy that a program asked for, as their data was kept and not used when it was written.
ALTER TABLE platform.export ADD COLUMN kept_out uuid[] NOT NULL DEFAULT '{}';
-- Whose copy it was goes with the copy.
ALTER TABLE platform.export_person DROP CONSTRAINT export_person_export_id_fkey, ADD CONSTRAINT export_person_export_id_fkey FOREIGN KEY (export_id) REFERENCES platform.export (id) ON DELETE CASCADE;

CREATE SCHEMA privacy;

-- What is held about a person and what becomes of it, as the running program knows it. The program's owner writes it
-- after each update from crates/harbor-server/src/privacy/held. The program's own user can only read it, so that
-- `privacy.erase` never runs what somebody else wrote.
CREATE TABLE privacy.held (
  table_name  text PRIMARY KEY,
  -- rows are deleted in this order, so that nothing points at what is gone
  step        int NOT NULL,
  -- which rows are about the people in $1
  of_people   text NOT NULL,
  ends        text NOT NULL CHECK (ends IN ('goes', 'loose', 'books')),
  sets_now    text,
  sets_later  text,
  file_column text
);

-- Somebody is to be erased. A second member of staff agrees, the same as for papers.
CREATE TABLE privacy.erasure (
  id            uuid PRIMARY KEY,
  person_id     uuid NOT NULL REFERENCES people.person (id),
  why           text NOT NULL CHECK (why <> ''),
  asked_by      jsonb NOT NULL,
  asked_at      timestamptz NOT NULL DEFAULT now(),
  agreed_by     jsonb,
  agreed_at     timestamptz,
  stopped_at    timestamptz,
  -- another system runs them, and staff say that they are erased there
  gone_there_at timestamptz,
  done_at       timestamptz,
  -- the transaction that erases. The guards of the tables let only this one through
  done_in       xid8,
  -- done once more, after the database was put back to an earlier time
  again         boolean NOT NULL DEFAULT false,
  -- how many rows of each table went, stayed for the books or stayed without the person
  counts        jsonb NOT NULL DEFAULT '{}',
  -- the id is in the files, outside the database
  listed_at     timestamptz,
  books_done_at timestamptz,
  CHECK ((agreed_by IS NULL) = (agreed_at IS NULL)),
  CHECK (done_at IS NULL OR agreed_at IS NOT NULL),
  CHECK (done_at IS NULL OR stopped_at IS NULL)
);
CREATE UNIQUE INDEX erasure_open ON privacy.erasure (person_id) WHERE done_at IS NULL AND stopped_at IS NULL;
CREATE INDEX erasure_done ON privacy.erasure (person_id) WHERE done_at IS NOT NULL;

-- What staff do by hand in other systems, and what a payment provider is asked for.
CREATE TABLE privacy.elsewhere (
  id          uuid PRIMARY KEY,
  erasure_id  uuid NOT NULL REFERENCES privacy.erasure (id),
  what        text NOT NULL CHECK (what <> ''),
  -- how the other system calls them, and why it did not work. Empty once it is done
  note        text,
  -- what a payment provider was asked for this
  ask_id      uuid UNIQUE REFERENCES billing.provider_ask (id),
  done_by     jsonb,
  done_at     timestamptz,
  CHECK ((done_by IS NULL) = (done_at IS NULL)),
  CHECK (done_at IS NULL OR note IS NULL)
);
CREATE INDEX elsewhere_erasure ON privacy.elsewhere (erasure_id);

-- Files that go once the rows are gone. A row stays until the storage has let go of the file.
CREATE TABLE privacy.file_to_go (
  object_key  text PRIMARY KEY,
  -- empty for a file whose time was up
  erasure_id  uuid REFERENCES privacy.erasure (id),
  tries       int NOT NULL DEFAULT 0,
  tried_at    timestamptz
);

-- Prints of what an old system would bring a person back with, made with a key only this Harbor has.
-- They are still about a person: whoever has the key and a name can ask whether that person was erased.
CREATE TABLE privacy.print (
  print       bytea NOT NULL,
  erasure_id  uuid NOT NULL REFERENCES privacy.erasure (id),
  kind        text NOT NULL CHECK (kind IN ('old_id', 'email', 'phone', 'name')),
  made_at     timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (print, erasure_id)
);
CREATE TABLE privacy.print_key (
  one    boolean PRIMARY KEY DEFAULT true CHECK (one),
  secret bytea NOT NULL CHECK (length(secret) = 32)
);

ALTER TABLE people.person ADD COLUMN erased_at timestamptz;

-- A stretch of the audit log that something was taken out of when somebody was erased. The first seal stays, for the
-- seals after it, and this one says what the stretch is now.
ALTER TABLE platform.audit_seal ADD COLUMN cut_at timestamptz, ADD COLUMN cut_rows bigint, ADD COLUMN cut_seal text, ADD COLUMN cut_stored_at timestamptz,
  ADD CHECK ((cut_at IS NULL) = (cut_seal IS NULL) AND (cut_at IS NULL) = (cut_rows IS NULL));

-- Whether this transaction is the one that erases somebody. Only `privacy.erase` can write that.
CREATE FUNCTION privacy.erasing() RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT EXISTS (SELECT 1 FROM privacy.erasure WHERE done_in = pg_current_xact_id_if_assigned())
$$;
CREATE INDEX erasure_done_in ON privacy.erasure (done_in) WHERE done_in IS NOT NULL;

-- ------------------------------------------- the guards let an erasing through, and nothing else

CREATE OR REPLACE FUNCTION platform.only_added_to() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP IN ('UPDATE', 'DELETE') AND privacy.erasing() THEN
    IF TG_LEVEL = 'ROW' AND TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    IF TG_LEVEL = 'ROW' THEN RETURN NEW; END IF;
    RETURN NULL;
  END IF;
  RAISE EXCEPTION '%.% is only added to', TG_TABLE_SCHEMA, TG_TABLE_NAME;
END $$;

CREATE OR REPLACE FUNCTION platform.guard(runner text, what text) RETURNS void LANGUAGE plpgsql STABLE AS $$
DECLARE follows boolean := coalesce(current_setting('harbor.follows', true), '') = 'on';
BEGIN
  IF runner = 'there' AND NOT follows THEN
    -- Harbor waits until they are gone there, and then erases them here.
    IF NOT privacy.erasing() THEN
      RAISE EXCEPTION 'the current system still runs %', what USING ERRCODE = 'HB012', DETAIL = what;
    END IF;
  ELSIF runner = 'here' AND follows THEN
    RAISE EXCEPTION 'Harbor runs % now', what USING ERRCODE = 'HB013', DETAIL = what;
  END IF;
END $$;

CREATE OR REPLACE FUNCTION billing.only_changes_hands() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND (to_jsonb(NEW) - '{account_id,person_id}'::text[] = to_jsonb(OLD) - '{account_id,person_id}'::text[] OR privacy.erasing()) THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION '% is only added to', TG_TABLE_NAME;
END $$;

CREATE OR REPLACE FUNCTION billing.agreement_stays() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND (to_jsonb(NEW) - '{method_id,account_id}'::text[] = to_jsonb(OLD) - '{method_id,account_id}'::text[] OR privacy.erasing()) THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'what a payer agreed to is never changed';
END $$;

CREATE OR REPLACE FUNCTION memberships.change_is_history() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP <> 'UPDATE' THEN
    RAISE EXCEPTION 'a membership change is never removed';
  END IF;
  IF privacy.erasing() THEN
    RETURN NEW;
  END IF;
  IF (NEW.id, NEW.membership_id, NEW.number, NEW.kind, NEW.effective_on, NEW.details, NEW.reason, NEW.waived, NEW.made_by, NEW.made_at)
     IS DISTINCT FROM (OLD.id, OLD.membership_id, OLD.number, OLD.kind, OLD.effective_on, OLD.details, OLD.reason, OLD.waived, OLD.made_by, OLD.made_at)
     OR OLD.state IN ('undone', 'passed_over') THEN
    RAISE EXCEPTION 'a membership change is never rewritten';
  END IF;
  RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION platform.only_the_person_moves() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF to_jsonb(NEW) - TG_ARGV IS DISTINCT FROM to_jsonb(OLD) - TG_ARGV AND NOT privacy.erasing() THEN
    RAISE EXCEPTION '%.% is only added to', TG_TABLE_SCHEMA, TG_TABLE_NAME;
  END IF;
  RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION platform.moved_with_a_merge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE c text; was text; is_now text; merged text;
BEGIN
  FOREACH c IN ARRAY TG_ARGV LOOP
    was := to_jsonb(OLD) ->> c;
    is_now := to_jsonb(NEW) ->> c;
    CONTINUE WHEN was IS NOT DISTINCT FROM is_now;
    CONTINUE WHEN is_now IS NULL AND privacy.erasing();
    EXECUTE format('SELECT to_jsonb(t) ->> ''merged_into'' FROM %s t WHERE t.id = $1', CASE c WHEN 'account_id' THEN 'billing.account' ELSE 'people.person' END) INTO merged USING was::uuid;
    IF merged IS DISTINCT FROM is_now OR is_now IS NULL THEN
      RAISE EXCEPTION '%.% moves only when two records become one', TG_TABLE_SCHEMA, TG_TABLE_NAME;
    END IF;
  END LOOP;
  RETURN NULL;
END $$;

-- ------------------------------------------- nothing new about somebody who was erased

-- Whoever writes something about a person waits here for an erasing that is under way, and is refused after it.
CREATE FUNCTION privacy.not_erased() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE c text; who uuid; gone timestamptz;
BEGIN
  FOREACH c IN ARRAY TG_ARGV LOOP
    who := (to_jsonb(NEW) ->> c)::uuid;
    CONTINUE WHEN who IS NULL;
    IF TG_OP = 'UPDATE' THEN
      CONTINUE WHEN who = (to_jsonb(OLD) ->> c)::uuid;
    END IF;
    SELECT erased_at INTO gone FROM people.person WHERE id = who FOR KEY SHARE;
    IF gone IS NOT NULL AND NOT privacy.erasing() THEN
      RAISE EXCEPTION 'this person was erased' USING ERRCODE = 'HB021';
    END IF;
  END LOOP;
  RETURN NEW;
END $$;

-- The same for what would let them be billed again: a payment, a card, a membership.
CREATE FUNCTION privacy.payer_not_erased() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE who uuid; gone timestamptz;
BEGIN
  IF NEW.account_id IS NULL THEN RETURN NEW; END IF;
  SELECT person_id INTO who FROM billing.account WHERE id = NEW.account_id FOR KEY SHARE;
  SELECT erased_at INTO gone FROM people.person WHERE id = who FOR KEY SHARE;
  IF gone IS NOT NULL AND NOT privacy.erasing() THEN
    RAISE EXCEPTION 'this person was erased' USING ERRCODE = 'HB021';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER payer_not_erased BEFORE INSERT ON billing.payment FOR EACH ROW EXECUTE FUNCTION privacy.payer_not_erased();
CREATE TRIGGER payer_not_erased BEFORE INSERT ON billing.payment_method FOR EACH ROW EXECUTE FUNCTION privacy.payer_not_erased();
CREATE TRIGGER payer_not_erased BEFORE INSERT ON billing.method_setup FOR EACH ROW EXECUTE FUNCTION privacy.payer_not_erased();
CREATE TRIGGER payer_not_erased BEFORE INSERT ON billing.method_link FOR EACH ROW EXECUTE FUNCTION privacy.payer_not_erased();
CREATE TRIGGER payer_not_erased BEFORE INSERT OR UPDATE OF account_id ON memberships.membership FOR EACH ROW EXECUTE FUNCTION privacy.payer_not_erased();

CREATE FUNCTION privacy.stays_erased() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT privacy.erasing() THEN
    RAISE EXCEPTION 'this person was erased' USING ERRCODE = 'HB021';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER stays_erased BEFORE UPDATE ON people.person FOR EACH ROW WHEN (OLD.erased_at IS NOT NULL) EXECUTE FUNCTION privacy.stays_erased();

-- Nobody becomes one with somebody who was erased.
CREATE TRIGGER not_erased BEFORE INSERT OR UPDATE OF merged_into ON people.person FOR EACH ROW EXECUTE FUNCTION privacy.not_erased('merged_into');

-- The list of members is worked out anew when a transaction ends, and somebody who was erased is not in it.
CREATE FUNCTION privacy.not_listed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RETURN CASE WHEN EXISTS (SELECT 1 FROM people.person WHERE id = NEW.id AND erased_at IS NOT NULL) THEN NULL ELSE NEW END;
END $$;

-- On every table with a column that points at a person. Safe to call again when there are more of them.
CREATE FUNCTION privacy.place_guards() RETURNS void LANGUAGE plpgsql AS $$
DECLARE t record;
BEGIN
  FOR t IN SELECT k.conrelid::regclass AS name, string_agg(DISTINCT quote_literal(a.attname), ', ') AS columns, string_agg(DISTINCT quote_ident(a.attname), ', ') AS plain
    FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1]
    WHERE k.contype = 'f' AND k.confrelid = 'people.person'::regclass AND cardinality(k.conkey) = 1 AND k.conparentid = 0 AND k.conrelid NOT IN ('people.person'::regclass, 'privacy.erasure'::regclass) AND NOT (n.nspname = 'privacy' AND c.relname = 'request') AND k.conrelid <> 'people.person'::regclass
    GROUP BY 1 LOOP
    EXECUTE format('CREATE OR REPLACE TRIGGER not_erased BEFORE INSERT OR UPDATE OF %s ON %s FOR EACH ROW EXECUTE FUNCTION privacy.not_erased(%s)', t.plain, t.name, t.columns);
  END LOOP;
  IF to_regclass('people.listed') IS NOT NULL THEN
    CREATE OR REPLACE TRIGGER not_listed BEFORE INSERT ON people.listed FOR EACH ROW EXECUTE FUNCTION privacy.not_listed();
  END IF;
END $$;
SELECT privacy.place_guards();

-- ------------------------------------------- what stands against erasing somebody

-- Another system runs them and no longer has them: a load came without them, or staff say so.
CREATE FUNCTION privacy.gone_there(who uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT NOT EXISTS (SELECT 1 FROM platform.import_record r WHERE r.file = 'people' AND r.target_id = who AND r.gone_at IS NULL)
    OR EXISTS (SELECT 1 FROM privacy.erasure e WHERE e.person_id = who AND e.gone_there_at IS NOT NULL AND e.stopped_at IS NULL)
$$;

CREATE FUNCTION privacy.stops(who uuid[]) RETURNS TABLE (code text, about text) LANGUAGE sql STABLE AS $$
  SELECT 'hold', h.why FROM documents.hold h WHERE h.person_id = ANY (who) AND h.ended_at IS NULL
  UNION ALL SELECT DISTINCT 'membership', p.name FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id JOIN billing.account a ON a.id = m.account_id
    WHERE m.state <> 'ended' AND NOT (a.person_id = ANY (who) AND coalesce(platform.runner(m.club_id, 'memberships', a.person_id), 'here') = 'there' AND privacy.gone_there(a.person_id)) AND (a.person_id = ANY (who) OR EXISTS (SELECT 1 FROM memberships.membership_person x WHERE x.membership_id = m.id AND x.person_id = ANY (who)
      AND (x.ends_on IS NULL OR x.ends_on >= platform.today(m.club_id))))
  UNION ALL SELECT CASE WHEN sum(l.amount_minor) > 0 THEN 'owes' ELSE 'credit' END, l.currency || ' ' || abs(sum(l.amount_minor)) FROM billing.ledger_entry l JOIN billing.account a ON a.id = l.account_id
    WHERE a.person_id = ANY (who) AND l.ledger_code IN ('receivable', 'credit') GROUP BY l.currency HAVING sum(l.amount_minor) <> 0
  UNION ALL SELECT 'payment', p.id::text FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = ANY (who) AND p.state IN ('sent', 'unknown', 'pending')
  UNION ALL SELECT 'refund', r.id::text FROM billing.refund r JOIN billing.account a ON a.id = r.account_id WHERE a.person_id = ANY (who) AND r.state IN ('sent', 'unknown')
  UNION ALL SELECT 'card', s.id::text FROM billing.method_setup s JOIN billing.account a ON a.id = s.account_id WHERE a.person_id = ANY (who) AND s.state IN ('asked', 'ready') AND s.created_at > now() - interval '1 day'
  UNION ALL SELECT 'dispute', '' WHERE EXISTS (SELECT 1 FROM unnest(who) w WHERE documents.held(w) AND NOT EXISTS (SELECT 1 FROM documents.hold h WHERE h.person_id = w AND h.ended_at IS NULL))
  UNION ALL SELECT DISTINCT 'there', platform.person_runner(w, 'people') FROM unnest(who) w WHERE platform.person_runner(w, 'people') = 'there' AND NOT privacy.gone_there(w)
$$;

-- ------------------------------------------- erasing

-- A person's ids: their own first, then those of every record that became one with it.
CREATE FUNCTION privacy.ids_of(who uuid) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  WITH RECURSIVE up AS (SELECT id, merged_into, 0 AS step FROM people.person WHERE id = who
      UNION ALL SELECT p.id, p.merged_into, up.step + 1 FROM people.person p JOIN up ON p.id = up.merged_into WHERE up.step < 50),
    whole AS (SELECT id, 0 AS step FROM up WHERE merged_into IS NULL UNION ALL SELECT p.id, whole.step + 1 FROM people.person p JOIN whole ON p.merged_into = whole.id WHERE whole.step < 50)
  SELECT coalesce(array_agg(id ORDER BY step, id), '{}') FROM (SELECT id, min(step) AS step FROM whole GROUP BY id) x
$$;

-- Takes words out of a value, whatever their capitals. Only whole ones, so that Ann Lee stays in Joann Leeds.
CREATE FUNCTION privacy.without(value jsonb, words text[]) RETURNS jsonb LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE w text; t text := value::text;
BEGIN
  FOREACH w IN ARRAY words LOOP
    w := btrim(to_json(w)::text, '"');
    IF strpos(lower(t), lower(w)) > 0 THEN
      -- A line break stands in the text as two characters, and the second one is a letter.
      t := regexp_replace(t, '(?:(?<![[:alnum:]])|(?<=\\[nrtbf]))' || regexp_replace(w, '([^[:alnum:][:space:]])', '\\\1', 'g') || '(?![[:alnum:]])', 'Erased', 'gi');
    END IF;
  END LOOP;
  RETURN t::jsonb;
END $$;

-- A pattern that finds any of these words in the text of a value. None for no words, which finds nothing.
CREATE FUNCTION privacy.any_of(words text[]) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT string_agg(regexp_replace(btrim(to_json(w)::text, '"'), '([^[:alnum:][:space:]_])', '\\\1', 'g'), '|') FROM unnest(words) w WHERE btrim(w) <> ''
$$;

-- What the audit log says about a person. The lines stay: when, who, what was done, and the id.
CREATE FUNCTION privacy.cut_log(ids uuid[], words text[], names text[]) RETURNS bigint LANGUAGE plpgsql SET timezone = 'UTC' AS $$
DECLARE lines uuid[]; theirs uuid[]; s record; now_is record;
  any_word text := privacy.any_of(words); any_name text := privacy.any_of(names);
BEGIN
  SELECT coalesce(array_agg(id), '{}') INTO theirs FROM platform.audit_log WHERE (person_id = ANY (ids) OR subject_id = ANY (ids)) AND (before IS NOT NULL OR after IS NOT NULL);
  -- One pattern for all of it, because the whole log is read for this.
  SELECT coalesce(array_agg(l.id), '{}') INTO lines FROM platform.audit_log l
    WHERE l.id <> ALL (theirs) AND (concat(l.actor, l.before, l.after) ~* any_word
      OR EXISTS (SELECT 1 FROM unnest(ids) i WHERE strpos(concat(l.actor, l.before, l.after), i::text) > 0) AND concat(l.actor, l.before, l.after) ~* any_name);
  -- A seal that fits now is made again. One that does not is left as it is, and goes on saying so.
  CREATE TEMP TABLE cut_seals ON COMMIT DROP AS
    WITH hit AS MATERIALIZED (SELECT DISTINCT a.number FROM platform.audit_log l JOIN platform.audit_seal a ON l.occurred_at >= a.since AND l.occurred_at < a.until WHERE l.id = ANY (theirs || lines))
    SELECT a.number, a.since, a.until, coalesce(b.seal, '') AS before FROM hit JOIN platform.audit_seal a USING (number) LEFT JOIN platform.audit_seal b ON b.number = a.number - 1
    CROSS JOIN LATERAL platform.audit_print(a.since, a.until, coalesce(b.seal, '')) p
    WHERE p.seal = coalesce(a.cut_seal, a.seal) AND p.rows_total = coalesce(a.cut_rows, a.rows_total);
  UPDATE platform.audit_log SET before = NULL, after = NULL, actor = CASE WHEN actor ->> 'id' = ANY (ids::text[]) THEN actor || '{"name": "Erased"}' ELSE privacy.without(actor, words) END WHERE id = ANY (theirs);
  UPDATE platform.audit_log l SET before = privacy.without(before, words || names), after = privacy.without(after, words || names), actor = privacy.without(actor, words || names) WHERE l.id = ANY (lines);
  FOR s IN SELECT * FROM cut_seals LOOP
    SELECT * INTO now_is FROM platform.audit_print(s.since, s.until, s.before);
    UPDATE platform.audit_seal SET cut_at = now(), cut_rows = now_is.rows_total, cut_seal = now_is.seal, cut_stored_at = NULL WHERE number = s.number;
  END LOOP;
  DROP TABLE cut_seals;
  RETURN cardinality(theirs) + cardinality(lines);
END $$;

-- Erases a person, after a second member of staff agreed. The only way to it, and it looks at everything again itself.
CREATE FUNCTION privacy.erase(this uuid) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE e privacy.erasure; ids uuid[]; words text[]; names text[]; h record; n bigint; went jsonb := '{}'; stop text; free jsonb;
BEGIN
  SELECT * INTO e FROM privacy.erasure WHERE id = this FOR UPDATE;
  IF e.id IS NULL OR e.agreed_at IS NULL OR e.stopped_at IS NOT NULL OR e.done_at IS NOT NULL THEN
    RAISE EXCEPTION 'nobody agreed to this, or it is done' USING ERRCODE = 'HB040';
  END IF;
  ids := privacy.ids_of(e.person_id);
  PERFORM 1 FROM billing.account WHERE person_id = ANY (ids) ORDER BY id FOR UPDATE;
  PERFORM 1 FROM people.person WHERE id = ANY (ids) ORDER BY id FOR UPDATE;
  PERFORM 1 FROM memberships.membership WHERE account_id IN (SELECT id FROM billing.account WHERE person_id = ANY (ids)) ORDER BY id FOR UPDATE;
  PERFORM 1 FROM bookings.booking WHERE person_id = ANY (ids) ORDER BY id FOR UPDATE;
  -- A record that became one with theirs while this waited.
  IF privacy.ids_of(e.person_id) IS DISTINCT FROM ids THEN
    RAISE EXCEPTION 'their records changed meanwhile' USING ERRCODE = 'HB022';
  END IF;
  SELECT code INTO stop FROM privacy.stops(ids) LIMIT 1;
  IF stop IS NOT NULL AND NOT e.again THEN
    RAISE EXCEPTION 'something stands against it: %', stop USING ERRCODE = 'HB040', DETAIL = stop;
  END IF;
  SELECT coalesce(array_agg(DISTINCT w), '{}') INTO words FROM (
      SELECT unnest(ARRAY[value, line1]) AS w FROM people.person_contact WHERE person_id = ANY (ids)
      UNION ALL SELECT unnest(ARRAY[email]) FROM people.company_employee WHERE person_id = ANY (ids)) x WHERE length(btrim(w)) >= 5;
  SELECT coalesce(array_agg(DISTINCT w), '{}') INTO names FROM people.person p, unnest(ARRAY[p.first_name || ' ' || p.last_name, p.preferred_name || ' ' || p.last_name]) w
    WHERE p.id = ANY (ids) AND w IS NOT NULL AND p.erased_at IS NULL;
  -- A name nobody else has goes wherever it stands. One that others share goes only where the line holds the id too.
  SELECT words || coalesce(array_agg(x), '{}') INTO words FROM unnest(names) x WHERE length(x) >= 5
    AND NOT EXISTS (SELECT 1 FROM people.person o WHERE o.id <> ALL (ids) AND o.erased_at IS NULL AND lower(x) IN (lower(o.first_name || ' ' || o.last_name), lower(o.preferred_name || ' ' || o.last_name)))
    AND NOT EXISTS (SELECT 1 FROM platform.staff_user u WHERE lower(u.name) = lower(x));
  UPDATE privacy.erasure SET done_at = now(), done_in = pg_current_xact_id() WHERE id = this;

  -- What another system had going for them is over there.
  UPDATE memberships.membership SET state = 'ended', ends_on = greatest(starts_on, least(ends_on, platform.today(club_id))), version = version + 1, updated_at = now()
    WHERE state <> 'ended' AND account_id IN (SELECT id FROM billing.account WHERE person_id = ANY (ids));
  -- Their places in classes are free again.
  WITH gone AS (UPDATE bookings.booking b SET state = 'cancelled', cancelled_at = now(), updated_at = now() FROM bookings.session s
      WHERE s.id = b.session_id AND b.person_id = ANY (ids) AND b.state IN ('booked', 'waiting') AND s.starts_at > now() RETURNING b.session_id)
    SELECT coalesce(jsonb_agg(DISTINCT session_id), '[]') INTO free FROM gone;

  -- Files, while the rows still say where they are.
  FOR h IN SELECT * FROM privacy.held WHERE ends = 'goes' AND file_column IS NOT NULL LOOP
    EXECUTE format('INSERT INTO privacy.file_to_go (object_key, erasure_id) SELECT %I, $2 FROM %s t WHERE (%s) AND %I IS NOT NULL ON CONFLICT DO NOTHING', h.file_column, h.table_name, h.of_people, h.file_column) USING ids, this;
  END LOOP;
  INSERT INTO privacy.file_to_go (object_key, erasure_id)
    SELECT k, this FROM messages.message m, LATERAL (SELECT 'outbox/' || m.id || '.json' UNION ALL SELECT 'outgoing/' || m.id || '-' || i || '.json' FROM generate_series(0, m.tries + 1) i) x (k)
      WHERE m.person_id = ANY (ids) OR m.about_id = ANY (ids)
    UNION SELECT f.object_key, this FROM platform.import_file f JOIN platform.import_batch b ON b.id = f.batch_id WHERE b.state IN ('done', 'failed') AND f.object_key IS NOT NULL
    ON CONFLICT DO NOTHING;
  UPDATE platform.import_batch SET files_removed_at = coalesce(files_removed_at, now()), sketch = NULL, preview = NULL WHERE state IN ('done', 'failed');
  -- One that waits for staff keeps its files for a week at most. What it shows of the first rows loses them now.
  UPDATE platform.import_batch SET sketch = privacy.without(sketch, words) WHERE sketch IS NOT NULL;
  -- What another system sent before Harbor knew whose it was, and rows about others that name them.
  DELETE FROM platform.incoming_change c USING platform.import_record r
    WHERE c.person_id IS NULL AND r.file = 'people' AND r.target_id = ANY (ids) AND r.source = c.source AND (c.file = 'people' AND c.source_key = r.source_key
      OR r.source_key IN (c.values ->> 'person_id', c.values ->> 'payer_person_id', c.values ->> 'primary_person_id', c.values ->> 'from_person_id', c.values ->> 'to_person_id'));
  UPDATE platform.incoming_change SET values = privacy.without(values, words) WHERE (person_id IS NULL OR person_id <> ALL (ids)) AND values::text ~* privacy.any_of(words);
  -- Everybody is in a full export. One that is still being written is thrown away when it is ready.
  INSERT INTO privacy.file_to_go (object_key, erasure_id) SELECT object_key, this FROM platform.export x WHERE NOT EXISTS (SELECT 1 FROM platform.export_person WHERE export_id = x.id) AND object_key IS NOT NULL AND file_removed_at IS NULL ON CONFLICT DO NOTHING;
  UPDATE platform.export x SET state = CASE state WHEN 'writing' THEN 'failed' ELSE state END, file_removed_at = now(), finished_at = coalesce(finished_at, now())
    WHERE NOT EXISTS (SELECT 1 FROM platform.export_person WHERE export_id = x.id) AND (state = 'writing' OR object_key IS NOT NULL AND file_removed_at IS NULL);

  -- What stays without them, and what stays for the books.
  UPDATE people.household o SET primary_person_id = x.person_id, version = o.version + 1, updated_at = now()
    FROM (SELECT DISTINCT ON (household_id) household_id, person_id FROM people.household_member WHERE person_id <> ALL (ids) AND left_on IS NULL ORDER BY household_id, role = 'child', created_at, id) x
    WHERE x.household_id = o.id AND o.primary_person_id = ANY (ids);
  UPDATE messages.message SET gathered_in = NULL WHERE gathered_in IN (SELECT id FROM messages.message WHERE person_id = ANY (ids) OR about_id = ANY (ids));
  FOR h IN SELECT * FROM privacy.held WHERE ends IN ('loose', 'books') AND sets_now IS NOT NULL ORDER BY step, table_name LOOP
    EXECUTE format('UPDATE %s t SET %s WHERE %s', h.table_name, h.sets_now, h.of_people) USING ids;
    GET DIAGNOSTICS n = ROW_COUNT;
    IF n > 0 THEN went := went || jsonb_build_object(h.table_name, n); END IF;
  END LOOP;

  -- Papers go on their day, as if they had asked for that alone.
  INSERT INTO documents.forget_request (person_id, why, asked_by, approved_by, approved_at)
    SELECT DISTINCT d.person_id, 'Erased', e.asked_by, e.agreed_by, now() FROM documents.document d WHERE d.person_id = ANY (ids)
    ON CONFLICT (person_id) DO UPDATE SET why = 'Erased', approved_by = coalesce(documents.forget_request.approved_by, excluded.approved_by), approved_at = coalesce(documents.forget_request.approved_at, now());

  -- Somebody else's class that was booked from a pack of theirs stays booked.
  UPDATE bookings.booking SET pack_id = NULL, pack_used = false WHERE person_id <> ALL (ids) AND pack_id IN (SELECT id FROM bookings.pack WHERE person_id = ANY (ids));

  FOR h IN SELECT * FROM privacy.held WHERE ends = 'goes' ORDER BY step, table_name LOOP
    EXECUTE format('DELETE FROM %s t WHERE %s', h.table_name, h.of_people) USING ids;
    GET DIAGNOSTICS n = ROW_COUNT;
    IF n > 0 THEN went := went || jsonb_build_object(h.table_name, n); END IF;
  END LOOP;

  -- Rows of an import that were refused say in words what was wrong with them.
  DELETE FROM platform.import_problem p WHERE EXISTS (SELECT 1 FROM unnest(words || names) w WHERE strpos(lower(concat(p.source_key, ' ', p.message, ' ', p.value)), lower(w)) > 0);
  -- A reason somebody gave for such a row keeps its sentence, without the name.
  UPDATE platform.move_reason SET seen = ARRAY(SELECT jsonb_array_elements_text(privacy.without(to_jsonb(seen), words || names))),
      seen_everywhere = ARRAY(SELECT jsonb_array_elements_text(privacy.without(to_jsonb(seen_everywhere), words || names)))
    WHERE seen IS NOT NULL AND concat(to_jsonb(seen), to_jsonb(seen_everywhere)) ~* privacy.any_of(words || names);

  UPDATE people.person p SET first_name = 'Erased', last_name = 'person', preferred_name = NULL, category = NULL, adult_said = NULL, joined_on = NULL, status = 'closed',
      birth_date = CASE WHEN EXISTS (SELECT 1 FROM documents.document d WHERE d.person_id = p.id) THEN birth_date END, erased_at = coalesce(erased_at, now()), version = version + 1, updated_at = now()
    WHERE id = ANY (ids);
  n := privacy.cut_log(ids, words, names);
  went := went || jsonb_build_object('platform.audit_log', n);
  UPDATE platform.request_key SET response = '{"erased": true}'
    WHERE response IS NOT NULL AND (EXISTS (SELECT 1 FROM unnest(ids) i WHERE strpos(response::text, i::text) > 0)
      OR EXISTS (SELECT 1 FROM unnest(words) w WHERE strpos(lower(response::text), lower(btrim(to_json(w)::text, '"'))) > 0));
  UPDATE privacy.erasure x SET counts = went, why = 'Erased' WHERE id = this;
  -- From here on this transaction is like any other.
  SET CONSTRAINTS ALL IMMEDIATE;
  UPDATE privacy.erasure SET done_in = NULL WHERE id = this;
  RETURN jsonb_build_object('counts', went, 'sessions', free, 'ids', to_jsonb(ids));
END $$;

-- The names on bills, once the years the club chose for its books are over.
CREATE FUNCTION privacy.finish_books(this uuid) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE e privacy.erasure; h record; ids uuid[];
BEGIN
  SELECT * INTO e FROM privacy.erasure WHERE id = this FOR UPDATE;
  IF e.done_at IS NULL OR e.books_done_at IS NOT NULL THEN
    RAISE EXCEPTION 'this person is not erased, or their books are done' USING ERRCODE = 'HB040';
  END IF;
  ids := privacy.ids_of(e.person_id);
  UPDATE privacy.erasure SET done_in = pg_current_xact_id(), books_done_at = now() WHERE id = this;
  FOR h IN SELECT * FROM privacy.held WHERE sets_later IS NOT NULL ORDER BY step, table_name LOOP
    EXECUTE format('UPDATE %s t SET %s WHERE %s', h.table_name, h.sets_later, h.of_people) USING ids;
  END LOOP;
  SET CONSTRAINTS ALL IMMEDIATE;
  UPDATE privacy.erasure SET done_in = NULL WHERE id = this;
END $$;

-- Once their last paper is gone: the links it was signed with, and the birth date its day was counted from.
CREATE FUNCTION privacy.after_papers() RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE e record; n bigint := 0; ids uuid[];
BEGIN
  FOR e IN SELECT x.id, x.person_id FROM privacy.erasure x WHERE x.done_at IS NOT NULL AND EXISTS (SELECT 1 FROM people.person p WHERE p.id = ANY (privacy.ids_of(x.person_id)) AND (p.birth_date IS NOT NULL
        OR EXISTS (SELECT 1 FROM documents.sign_link l WHERE l.signer_person_id = p.id))) ORDER BY x.id LOOP
    ids := privacy.ids_of(e.person_id);
    PERFORM 1 FROM people.person WHERE id = ANY (ids) ORDER BY id FOR UPDATE;
    CONTINUE WHEN EXISTS (SELECT 1 FROM documents.document WHERE person_id = ANY (ids));
    UPDATE privacy.erasure SET done_in = pg_current_xact_id() WHERE id = e.id;
    UPDATE people.person SET birth_date = NULL, version = version + 1, updated_at = now() WHERE id = ANY (ids) AND birth_date IS NOT NULL;
    DELETE FROM documents.link_item WHERE link_id IN (SELECT id FROM documents.sign_link WHERE signer_person_id = ANY (ids)
      AND id NOT IN (SELECT sign_link_id FROM documents.document WHERE sign_link_id IS NOT NULL));
    DELETE FROM documents.sign_link WHERE signer_person_id = ANY (ids) AND id NOT IN (SELECT sign_link_id FROM documents.document WHERE sign_link_id IS NOT NULL);
    SET CONSTRAINTS ALL IMMEDIATE;
    UPDATE privacy.erasure SET done_in = NULL WHERE id = e.id;
    n := n + 1;
  END LOOP;
  RETURN n;
END $$;

REVOKE EXECUTE ON FUNCTION privacy.erase, privacy.finish_books, privacy.after_papers, privacy.cut_log, privacy.place_guards FROM PUBLIC;
