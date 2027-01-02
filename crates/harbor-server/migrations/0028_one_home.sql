-- Papers and messages each have one home: documents and messages. What was written about them as content stays
-- as it is and can still be read. Nothing of it is deleted, and nobody adds to it.
ALTER TABLE catalog.kind ADD COLUMN IF NOT EXISTS ended boolean NOT NULL DEFAULT false;
UPDATE catalog.kind SET ended = true WHERE code IN ('document', 'form', 'requirement', 'message');

-- A draft of such a kind would keep a release from going out. The draft is kept.
UPDATE catalog.draft SET release_id = NULL WHERE item_id IN (SELECT i.id FROM catalog.item i JOIN catalog.kind k ON k.code = i.kind WHERE k.ended);

-- A step of the unpaid balance rule no longer asks which message.
UPDATE catalog.kind SET definition = jsonb_set(definition, '{fields,4,fields,2,show_when,is}', '[]')
  WHERE code = 'debt_policy' AND definition #>> '{fields,4,fields,2,name}' = 'message';

-- The first day a text counts, by the clock of each club. Empty is the moment it was published.
ALTER TABLE documents.template_version ADD COLUMN starts_on date CHECK (starts_on IS NULL OR published_at IS NOT NULL);
ALTER TABLE messages.text_version ADD COLUMN starts_on date CHECK (starts_on IS NULL OR published_at IS NOT NULL);

-- A published text that was called off before its day.
CREATE TABLE documents.text_called_off (
  version_id  uuid PRIMARY KEY REFERENCES documents.template_version (id),
  by          jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE messages.text_called_off (
  version_id  uuid PRIMARY KEY REFERENCES messages.text_version (id),
  by          jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE TRIGGER text_called_off_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON documents.text_called_off
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
CREATE TRIGGER text_called_off_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON messages.text_called_off
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- The latest day it is at any club. From then on a text that begins that day may have been signed or sent.
-- What it calls may come with a later step, so it is looked up when it runs.
SET LOCAL check_function_bodies = off;
CREATE FUNCTION platform.last_today() RETURNS date LANGUAGE sql STABLE AS $$
  SELECT coalesce(max(platform.local(now(), c.zone_moments, c.zone_offsets)::date), (now() AT TIME ZONE 'UTC')::date) FROM platform.club c
$$;
SET LOCAL check_function_bodies = on;

-- The version of a paper that is in effect on a day.
CREATE FUNCTION documents.live_version(of_template uuid, on_day date) RETURNS uuid LANGUAGE sql STABLE AS $$
  SELECT v.id FROM documents.template_version v
  WHERE v.template_id = of_template AND v.published_at IS NOT NULL AND (v.starts_on IS NULL OR v.starts_on <= on_day)
    AND NOT EXISTS (SELECT 1 FROM documents.text_called_off c WHERE c.version_id = v.id)
  ORDER BY v.number DESC LIMIT 1
$$;

-- Whether a second person has to approve a paper before it is published. One row.
CREATE TABLE documents.text_rule (
  only_row       boolean PRIMARY KEY DEFAULT true CHECK (only_row),
  second_person  boolean NOT NULL DEFAULT false,
  version        int NOT NULL DEFAULT 1,
  updated_at     timestamptz NOT NULL DEFAULT now()
);
INSERT INTO documents.text_rule DEFAULT VALUES;

ALTER TABLE documents.template_version
  -- the ids of everyone who wrote in the draft. None of them may approve it
  ADD COLUMN writers jsonb NOT NULL DEFAULT '[]',
  -- who asked for a look at it, and when
  ADD COLUMN asked jsonb;

-- A second person's answer. It holds what they read, so it is good for nothing else.
CREATE TABLE documents.text_approval (
  id          uuid PRIMARY KEY,
  version_id  uuid NOT NULL REFERENCES documents.template_version (id),
  approved    boolean NOT NULL,
  title       text NOT NULL,
  body        text NOT NULL,
  questions   jsonb NOT NULL,
  note        text,
  by          jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT clock_timestamp(),
  CHECK (approved OR note IS NOT NULL)
);
CREATE INDEX text_approval_version ON documents.text_approval (version_id, created_at DESC);
CREATE TRIGGER text_approval_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON documents.text_approval
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- While the switch is on, a paper goes out only as a second person approved it, to the letter.
CREATE FUNCTION documents.text_is_approved() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  answer documents.text_approval;
BEGIN
  IF NEW.published_at IS NULL OR NOT (SELECT second_person FROM documents.text_rule) THEN
    RETURN NEW;
  END IF;
  SELECT * INTO answer FROM documents.text_approval WHERE version_id = NEW.id ORDER BY created_at DESC, id DESC LIMIT 1;
  IF answer.approved IS NOT TRUE OR answer.title <> NEW.title OR answer.body <> NEW.body OR answer.questions <> NEW.questions
    OR answer."by" ->> 'kind' <> 'staff' OR NEW.writers @> jsonb_build_array(answer."by" -> 'id')
  THEN
    RAISE EXCEPTION 'version % of this paper was not approved by a second person', NEW.number;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER text_is_approved BEFORE INSERT OR UPDATE ON documents.template_version FOR EACH ROW EXECUTE FUNCTION documents.text_is_approved();

-- A stop on booking begins today unless it says otherwise, also under the old name, which was a table once.
ALTER VIEW bookings.booking_block ALTER COLUMN starts_on SET DEFAULT platform.today(NULL);

-- Who approves a paper has to be able to open it. A role somebody already works with stays as it is.
UPDATE platform.role SET permissions = permissions || '{documents.read}'
WHERE name = 'Content approver' AND NOT 'documents.read' = ANY(permissions) AND NOT EXISTS (SELECT 1 FROM platform.staff_user);

-- The newest entries and sales of every club together, without sorting all of them. The few that were refused are found among many.
CREATE INDEX entry_in_order ON access.entry (happened_at DESC, id DESC);
CREATE INDEX entry_refused ON access.entry (happened_at DESC, id DESC) WHERE NOT let_in;
CREATE INDEX sale_in_order ON desk.sale (created_at DESC, id DESC);
CREATE UNIQUE INDEX sale_number ON desk.sale (number);
-- A sale is also found by what was sold and who sold it, and sorted by its amount, which is below zero when money went back.
CREATE INDEX sale_line_item ON desk.sale_line (item_id);
CREATE INDEX sale_by ON desk.sale ((actor ->> 'id'), created_at DESC);
CREATE INDEX sale_amount ON desk.sale ((CASE WHEN kind = 'return' THEN -total_minor ELSE total_minor END), id);
