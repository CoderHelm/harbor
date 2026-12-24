-- Freezes and leaving follow the rule that is published, and nothing else. What was set about them before becomes
-- published rules with the same numbers.

-- It is written somewhere else, or nothing follows it. What was written stays and can be read.
ALTER TABLE catalog.kind ADD COLUMN IF NOT EXISTS ended boolean NOT NULL DEFAULT false;
UPDATE catalog.kind SET ended = true WHERE code IN ('debt_policy', 'booking_policy', 'account_map', 'fee');
-- A draft of such a kind would keep a release from going out. The draft is kept.
UPDATE catalog.draft SET release_id = NULL WHERE item_id IN (SELECT i.id FROM catalog.item i JOIN catalog.kind k ON k.code = i.kind WHERE k.ended);

-- Published at a time when nothing followed it. It does not begin to count by itself, only once somebody publishes it again.
CREATE TABLE catalog.not_applied (version_id uuid PRIMARY KEY REFERENCES catalog.version (id));
INSERT INTO catalog.not_applied SELECT v.id FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id WHERE i.kind IN ('freeze_policy', 'cancel_policy');

-- Its day does not come either.
DELETE FROM catalog.due WHERE version_id IN (SELECT version_id FROM catalog.not_applied);

-- What was published and differs from what is followed, and who has seen that.
CREATE TABLE catalog.difference_seen (
  version_id  uuid PRIMARY KEY REFERENCES catalog.version (id),
  by          jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);

INSERT INTO catalog.kind (code, sort, needs_review, definition) VALUES
('freeze_kind', 109, false, $j${
  "name": "Kind of freeze", "plural": "Kinds of freeze", "section": "rules", "public": true, "sold": false, "title_from": "name", "summary_from": [],
  "about": "The reasons a membership can be paused for. Each has rules of its own.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true, "help": "Such as Medical or Military." }
  ] }$j$);

UPDATE catalog.kind SET definition = $j${
  "name": "Freeze rule", "plural": "Freezes", "section": "rules", "public": true, "sold": false, "title_from": "name", "summary_from": ["freeze_kind", "days_a_year", "monthly_fee", "clubs"],
  "about": "How long a membership can be paused, and what it costs meanwhile.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "freeze_kind", "label": "Kind of freeze", "type": "link", "to": ["freeze_kind"], "required": true },
    { "name": "products", "label": "For", "type": "links", "to": ["plan"], "help": "Leave it empty for every plan. A rule for one plan goes before one for all." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "min_days", "label": "Shortest", "type": "number", "min": 1, "max": 366, "unit": "days", "section": "How long" },
    { "name": "max_days", "label": "Longest at a time", "type": "number", "min": 1, "max": 1830, "unit": "days", "help": "Leave it empty for no limit.", "section": "How long" },
    { "name": "counts", "label": "It counts toward the most in a year", "type": "yes_no", "start": true, "section": "How long" },
    { "name": "days_a_year", "label": "Most days in a year", "type": "number", "min": 1, "max": 366, "unit": "days", "help": "All freezes that count, together. Leave it empty for no limit.", "show_when": { "field": "counts", "is": ["yes"] }, "section": "How long" },
    { "name": "times_a_year", "label": "Most freezes in a year", "type": "number", "min": 1, "max": 24, "help": "Leave it empty for no limit.", "show_when": { "field": "counts", "is": ["yes"] }, "section": "How long" },
    { "name": "year", "label": "A year is", "type": "choice", "options": [{ "value": "any", "label": "Any twelve months" }, { "value": "own", "label": "Counted from the day they joined" }], "start": "any", "show_when": { "field": "counts", "is": ["yes"] }, "section": "How long" },
    { "name": "notice_days", "label": "Asked for ahead", "type": "number", "min": 0, "max": 90, "unit": "days", "section": "When" },
    { "name": "back_days", "label": "May begin in the past", "type": "number", "min": 0, "max": 365, "unit": "days", "help": "Not used when it is asked for ahead.", "section": "When" },
    { "name": "begins", "label": "Begins on", "type": "choice", "options": [{ "value": "any", "label": "Any day" }, { "value": "month", "label": "The first day of a month" }], "start": "any", "section": "When" },
    { "name": "not_first_days", "label": "Not in the first", "type": "number", "min": 1, "max": 730, "unit": "days", "help": "Counted from the day the membership began.", "section": "When" },
    { "name": "not_while_owing", "label": "Not while a payment is late", "type": "yes_no", "start": false, "section": "When" },
    { "name": "not_after_notice", "label": "Not once they said they leave", "type": "yes_no", "start": false, "section": "When" },
    { "name": "paper", "label": "Paper that is needed", "type": "text", "help": "Such as a letter from a doctor. Whoever makes the freeze says they have seen it.", "section": "When" },
    { "name": "monthly_fee", "label": "Cost", "type": "money", "section": "What it costs" },
    { "name": "fee_once", "label": "Paid once for the whole freeze, not for each month", "type": "yes_no", "start": false, "section": "What it costs" },
    { "name": "extends_commitment", "label": "The shortest stay gets longer by the same time", "type": "yes_no", "start": true, "section": "What it costs" }
  ] }$j$ WHERE code = 'freeze_policy';

UPDATE catalog.kind SET definition = $j${
  "name": "Leaving rule", "plural": "Leaving", "section": "rules", "public": true, "sold": false, "title_from": "name", "summary_from": ["early_is", "cooling_days", "clubs"],
  "about": "What it costs to leave early, and how long a purchase can be taken back. Notice and the shortest stay are set on the plan.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "products", "label": "For", "type": "links", "to": ["plan"], "help": "Leave it empty for every plan. A rule for one plan goes before one for all." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "ends", "label": "The last day is", "type": "choice", "options": [{ "value": "notice", "label": "When the notice is over" }, { "value": "month", "label": "The end of the month in which the notice is over" }], "start": "notice", "section": "When" },
    { "name": "cooling_days", "label": "Full refund within", "type": "number", "required": true, "min": 0, "max": 90, "unit": "days", "start": 14, "section": "When" },
    { "name": "early_is", "label": "Leaving before the shortest stay is over costs", "type": "choice", "options": [{ "value": "part", "label": "A part of what is left" }, { "value": "months", "label": "Some months" }, { "value": "amount", "label": "An amount" }], "start": "part", "help": "Never more than what is left.", "section": "What it costs" },
    { "name": "early_percent", "label": "Part of what is left", "type": "percent", "required": true, "min": 0, "max": 100, "start": 100, "show_when": { "field": "early_is", "is": ["part"] }, "section": "What it costs" },
    { "name": "early_months", "label": "Months to pay", "type": "number", "required": true, "min": 1, "max": 24, "unit": "months", "show_when": { "field": "early_is", "is": ["months"] }, "section": "What it costs" },
    { "name": "early_amount", "label": "Amount", "type": "money", "required": true, "show_when": { "field": "early_is", "is": ["amount"] }, "section": "What it costs" },
    { "name": "free_for", "label": "Costs nothing when the reason is", "type": "links", "to": ["reason"], "section": "What it costs" },
    { "name": "offer", "label": "Offer first", "type": "choices", "options": [{ "value": "freeze", "label": "A freeze" }, { "value": "plan", "label": "Another plan" }], "help": "Staff see it as a line above. Nobody has to take it.", "section": "What it costs" }
  ] }$j$ WHERE code = 'cancel_policy';

UPDATE catalog.kind SET definition = $j${
  "name": "Clubs it opens", "plural": "Clubs a plan opens", "section": "sell", "public": true, "sold": false, "title_from": "name", "summary_from": ["products", "home_only", "clubs"],
  "about": "The clubs a plan lets people in at, besides the one they joined.",
  "fields": [
    { "name": "name", "label": "In a few words", "type": "text", "required": true, "help": "Such as Every club." },
    { "name": "products", "label": "Comes with", "type": "links", "to": ["plan"], "required": true },
    { "name": "home_only", "label": "Only the club they joined at", "type": "yes_no", "start": false },
    { "name": "clubs", "label": "Works at", "type": "clubs" }
  ] }$j$ WHERE code = 'entitlement';

-- The shortest stay and the notice stand on the plan alone, also where a club has others.
UPDATE catalog.kind SET definition = jsonb_set(definition, '{fields}', (
  SELECT jsonb_agg(x.field ORDER BY x.place, x.own) FROM (
    SELECT f AS field, n AS place, 0 AS own FROM jsonb_array_elements(definition -> 'fields') WITH ORDINALITY l(f, n)
    UNION ALL
    SELECT $j${ "name": "at_clubs", "label": "Other terms at some clubs", "type": "lines", "section": "Terms", "help": "Where the law or the club asks for something else. What is left empty is as above.", "fields": [
        { "name": "clubs", "label": "At", "type": "clubs", "required": true },
        { "name": "commitment_months", "label": "Shortest stay", "type": "number", "min": 0, "max": 120, "unit": "months" },
        { "name": "notice_days", "label": "Notice to leave", "type": "number", "min": 0, "max": 365, "unit": "days" }
      ] }$j$::jsonb, n, 1 FROM jsonb_array_elements(definition -> 'fields') WITH ORDINALITY l(f, n) WHERE f ->> 'name' = 'notice_days') x))
  WHERE code = 'plan';
ALTER TABLE catalog.plan ADD COLUMN at_clubs jsonb NOT NULL DEFAULT '[]';

-- A term of a plan at a club: commitment_months or notice_days.
CREATE FUNCTION catalog.term_at(p catalog.plan, club uuid, term text) RETURNS int LANGUAGE sql STABLE AS $f$
  SELECT coalesce((SELECT (l ->> term)::int FROM jsonb_array_elements(p.at_clubs) l WHERE l -> 'clubs' ? club::text LIMIT 1),
    CASE term WHEN 'notice_days' THEN p.notice_days WHEN 'commitment_months' THEN p.commitment_months END)
$f$;

-- A draft holds only what can be written now, or a value nobody sees would go out with it.
UPDATE catalog.draft d SET version = d.version + 1, updated_at = now(),
    body = (SELECT coalesce(jsonb_object_agg(b.key, b.value), '{}') FROM jsonb_each(d.body) b WHERE EXISTS (SELECT 1 FROM jsonb_array_elements(k.definition -> 'fields') f WHERE f ->> 'name' = b.key))
  FROM catalog.item i JOIN catalog.kind k ON k.code = i.kind
  WHERE i.id = d.item_id AND k.code IN ('freeze_policy', 'cancel_policy', 'entitlement');

INSERT INTO catalog.kind (code, sort, needs_review, definition) VALUES
('plan_change', 112, true, $j${
  "name": "Rule for changing plan", "plural": "Changing plan", "section": "rules", "public": true, "sold": false, "title_from": "name", "summary_from": ["begins", "times_a_year", "clubs"],
  "about": "When somebody may go from one plan to another. Without a rule it can be any day.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "products", "label": "From", "type": "links", "to": ["plan"], "help": "Leave it empty for every plan. A rule for one plan goes before one for all." },
    { "name": "into", "label": "To", "type": "links", "to": ["plan"], "help": "Leave it empty for every plan." },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "begins", "label": "Begins on", "type": "choice", "options": [{ "value": "any", "label": "Any day" }, { "value": "month", "label": "The first day of a month" }], "start": "any" },
    { "name": "times_a_year", "label": "Most changes in twelve months", "type": "number", "min": 1, "max": 24, "help": "Leave it empty for no limit." },
    { "name": "no_cheaper", "label": "Not to a cheaper plan before the shortest stay is over", "type": "yes_no", "start": false }
  ] }$j$);

INSERT INTO catalog.kind (code, sort, needs_review, definition) VALUES
('exception_rule', 113, true, $j${
  "name": "Rule for exceptions", "plural": "Exceptions", "section": "rules", "public": false, "sold": false, "title_from": "name", "summary_from": ["second_amount", "second_days", "clubs"],
  "about": "From when a second person has to agree to something that goes against the rules.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true },
    { "name": "clubs", "label": "At", "type": "clubs" },
    { "name": "second_amount", "label": "A second person when more is given up than", "type": "money", "help": "Leave it empty to never ask for one because of money." },
    { "name": "second_days", "label": "A second person when it is over by more than", "type": "number", "min": 0, "max": 366, "unit": "days", "help": "Leave it empty to never ask for one because of days." }
  ] }$j$);

-- What goes against the rules. One that needs a second person waits here and changes nothing until somebody else says yes.
CREATE TABLE memberships.exception (
  id              uuid PRIMARY KEY,
  membership_id   uuid NOT NULL REFERENCES memberships.membership (id),
  club_id         uuid NOT NULL REFERENCES platform.club (id),
  ask             jsonb NOT NULL,
  title           text NOT NULL,
  text            text NOT NULL,
  broken          text[] NOT NULL,
  gives_up_minor  bigint NOT NULL CHECK (gives_up_minor >= 0),
  over_days       int NOT NULL CHECK (over_days >= 0),
  currency        char(3) NOT NULL,
  state           text NOT NULL CHECK (state IN ('waiting', 'made', 'refused')),
  -- Not a foreign key: the changes of a club that goes back to another system are kept in platform.move_membership.
  change_id       uuid,
  asked_by        jsonb NOT NULL,
  asked_by_id     uuid NOT NULL REFERENCES platform.staff_user (id),
  asked_at        timestamptz NOT NULL DEFAULT now(),
  answered_by     jsonb,
  answered_by_id  uuid REFERENCES platform.staff_user (id),
  answered_at     timestamptz,
  note            text,
  CHECK (answered_by_id <> asked_by_id),
  CHECK ((state = 'made') = (change_id IS NOT NULL))
);
CREATE INDEX exception_club ON memberships.exception (club_id, id);
CREATE INDEX exception_waiting ON memberships.exception (club_id) WHERE state = 'waiting';
CREATE INDEX exception_membership ON memberships.exception (membership_id);

-- The kinds of freeze are records now. The row stays for the code that freezes are kept under, with a copy of the name.
-- What it says about fees and days is no longer read, and neither is memberships.policy. Both are kept for a program that goes back one version.
ALTER TABLE memberships.freeze_kind ADD COLUMN item_id uuid UNIQUE REFERENCES catalog.item (id);
COMMENT ON TABLE memberships.policy IS 'No longer read. The published rules are followed.';

DO $$
DECLARE
  harbor jsonb := '{"kind": "system", "name": "Harbor"}';
  k memberships.freeze_kind;
  p record;
  place record;
  item uuid;
BEGIN
  FOR k IN SELECT * FROM memberships.freeze_kind LOOP
    -- The rules below hold this id, so it is the same in every database.
    INSERT INTO catalog.item (id, kind) VALUES (md5('freeze_kind ' || k.code)::uuid, 'freeze_kind') RETURNING id INTO item;
    INSERT INTO catalog.version (id, item_id, number, title, body, origin, written_by, published_by)
      VALUES (gen_random_uuid(), item, 1, k.name, jsonb_build_object('name', k.name), 'import', jsonb_build_array(harbor), harbor);
    UPDATE memberships.freeze_kind SET item_id = item WHERE code = k.code;
  END LOOP;

  FOR p IN
    SELECT o.*, concat(' for ' || l.name, ' at ' || c.name) AS where_it_is
    FROM memberships.policy o LEFT JOIN catalog.plan l ON l.id = o.plan_id LEFT JOIN platform.club c ON c.id = o.club_id
  LOOP
    INSERT INTO catalog.item (id, kind) VALUES (gen_random_uuid(), 'cancel_policy') RETURNING id INTO item;
    INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by)
      VALUES (gen_random_uuid(), item, 1, 'Leaving' || p.where_it_is,
        jsonb_strip_nulls(jsonb_build_object('name', 'Leaving' || p.where_it_is, 'products', CASE WHEN p.plan_id IS NOT NULL THEN jsonb_build_array(p.plan_id) END,
          'clubs', CASE WHEN p.club_id IS NOT NULL THEN jsonb_build_array(p.club_id) END, 'early_is', 'part', 'early_percent', p.buy_out_percent, 'cooling_days', p.cool_off_days)),
        CASE WHEN p.club_id IS NULL THEN '{}' ELSE ARRAY[p.club_id] END, 'import', jsonb_build_array(harbor), harbor);

    FOR k IN SELECT * FROM memberships.freeze_kind LOOP
      -- An amount is in one currency. One set for every club becomes a rule for the clubs of each.
      FOR place IN
        SELECT NULL::text AS currency, CASE WHEN p.club_id IS NULL THEN '{}'::uuid[] ELSE ARRAY[p.club_id] END AS clubs
          WHERE NOT (k.has_fee AND p.freeze_fee_minor > 0)
        UNION ALL
        SELECT c.currency::text, CASE WHEN p.club_id IS NULL AND (SELECT count(DISTINCT currency) FROM platform.club) = 1 THEN '{}'::uuid[] ELSE array_agg(c.id ORDER BY c.id) END
          FROM platform.club c
          WHERE k.has_fee AND p.freeze_fee_minor > 0 AND (p.club_id IS NULL OR p.club_id = c.id)
            -- a club with a row of its own has a rule of its own
            AND (p.club_id IS NOT NULL OR (SELECT count(DISTINCT currency) FROM platform.club) = 1
              OR NOT EXISTS (SELECT 1 FROM memberships.policy own WHERE own.club_id = c.id AND own.plan_id IS NOT DISTINCT FROM p.plan_id))
          GROUP BY c.currency
      LOOP
        INSERT INTO catalog.item (id, kind) VALUES (gen_random_uuid(), 'freeze_policy') RETURNING id INTO item;
        INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by)
          SELECT gen_random_uuid(), item, 1, named.title,
            jsonb_strip_nulls(jsonb_build_object('name', named.title, 'freeze_kind', k.item_id, 'products', CASE WHEN p.plan_id IS NOT NULL THEN jsonb_build_array(p.plan_id) END,
              'clubs', CASE WHEN place.clubs <> '{}' THEN to_jsonb(place.clubs) END, 'counts', k.counts, 'days_a_year', CASE WHEN k.counts THEN p.freeze_most_days END,
              'back_days', nullif(k.backdate_days, 0), 'extends_commitment', k.extends,
              'monthly_fee', CASE WHEN place.currency IS NOT NULL THEN jsonb_build_object('amount_minor', p.freeze_fee_minor, 'currency', place.currency) END)),
            place.clubs, 'import', jsonb_build_array(harbor), harbor
          FROM (SELECT k.name || ' freeze' || p.where_it_is || CASE WHEN p.club_id IS NULL AND place.clubs <> '{}' THEN ', ' || place.currency ELSE '' END AS title) named;
      END LOOP;
    END LOOP;
  END LOOP;
END $$;

-- Why somebody leaves or freezes, from a short list, so that it can be counted. It is changed like the other rules,
-- and one that was used stays for what was counted under it.
INSERT INTO catalog.kind (code, sort, needs_review, definition) VALUES
('reason', 111, false, $j${
  "name": "Reason", "plural": "Reasons", "section": "rules", "public": false, "sold": false, "title_from": "name", "summary_from": [],
  "about": "What staff choose from when somebody leaves or freezes.",
  "fields": [
    { "name": "name", "label": "Name", "type": "text", "required": true, "help": "Such as Moved away." },
    { "name": "for_leaving", "label": "For leaving", "type": "yes_no", "start": true },
    { "name": "for_freezing", "label": "For a freeze", "type": "yes_no", "start": true },
    { "name": "about_health", "label": "About somebody's health", "type": "yes_no", "start": false, "help": "Then only those who may see the membership see it beside a name." }
  ] }$j$);
CREATE TABLE memberships.reason (
  id            uuid PRIMARY KEY REFERENCES catalog.item (id),
  name          text NOT NULL,
  for_leaving   boolean NOT NULL,
  for_freezing  boolean NOT NULL,
  about_health  boolean NOT NULL,
  -- false once it was taken off the list
  offered       boolean NOT NULL DEFAULT true,
  sort          int NOT NULL
);
-- Empty is "Not recorded". What was written before is not guessed into a reason.
ALTER TABLE memberships.membership_change ADD COLUMN reason_id uuid REFERENCES memberships.reason (id);
CREATE INDEX membership_change_reason ON memberships.membership_change (reason_id, effective_on) WHERE reason_id IS NOT NULL;
CREATE OR REPLACE FUNCTION memberships.change_is_history() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP <> 'UPDATE' THEN
    RAISE EXCEPTION 'a membership change is never removed';
  END IF;
  IF (NEW.id, NEW.membership_id, NEW.number, NEW.kind, NEW.effective_on, NEW.details, NEW.reason, NEW.reason_id, NEW.waived, NEW.made_by, NEW.made_at)
     IS DISTINCT FROM (OLD.id, OLD.membership_id, OLD.number, OLD.kind, OLD.effective_on, OLD.details, OLD.reason, OLD.reason_id, OLD.waived, OLD.made_by, OLD.made_at)
     OR OLD.state IN ('undone', 'passed_over') THEN
    RAISE EXCEPTION 'a membership change is never rewritten';
  END IF;
  RETURN NEW;
END $$;

DO $$
DECLARE
  harbor jsonb := '{"kind": "system", "name": "Harbor"}';
  r record;
  item uuid;
BEGIN
  FOR r IN SELECT * FROM (VALUES (1, 'Moved away', true, false, false), (2, 'Price', true, true, false), (3, 'Not using it', true, true, false),
      (4, 'Health', true, true, true), (5, 'Unhappy with something', true, false, false), (1000, 'Other', true, true, false)) x (sort, name, leaving, freezing, health) LOOP
    INSERT INTO catalog.item (id, kind) VALUES (gen_random_uuid(), 'reason') RETURNING id INTO item;
    INSERT INTO catalog.version (id, item_id, number, title, body, origin, written_by, published_by)
      VALUES (gen_random_uuid(), item, 1, r.name, jsonb_build_object('name', r.name, 'for_leaving', r.leaving, 'for_freezing', r.freezing, 'about_health', r.health), 'import', jsonb_build_array(harbor), harbor);
    INSERT INTO memberships.reason (id, name, for_leaving, for_freezing, about_health, sort) VALUES (item, r.name, r.leaving, r.freezing, r.health, r.sort);
  END LOOP;
END $$;
