-- Harbor keeps no pages and news of a club's website any more. What somebody wrote is kept to be read, and comes with every copy.
CREATE TABLE catalog.website_record (
  id          uuid PRIMARY KEY,
  kind        text NOT NULL,
  title       text NOT NULL,
  draft       jsonb,
  -- every version with who wrote and published it, and every answer to a request for a review, oldest first
  versions    jsonb NOT NULL,
  approvals   jsonb NOT NULL,
  created_at  timestamptz NOT NULL
);

INSERT INTO catalog.website_record (id, kind, title, draft, versions, approvals, created_at)
SELECT i.id, i.kind, coalesce(d.title, (SELECT v.title FROM catalog.version v WHERE v.item_id = i.id ORDER BY v.number DESC LIMIT 1), ''),
  CASE WHEN d.item_id IS NOT NULL THEN to_jsonb(d) END,
  coalesce((SELECT jsonb_agg(to_jsonb(v) || jsonb_build_object('called_off', to_jsonb(c)) ORDER BY v.number)
    FROM catalog.version v LEFT JOIN catalog.called_off c ON c.version_id = v.id WHERE v.item_id = i.id), '[]'),
  coalesce((SELECT jsonb_agg(to_jsonb(a) ORDER BY a.created_at) FROM catalog.approval a WHERE a.item_id = i.id), '[]'),
  i.created_at
FROM catalog.item i LEFT JOIN catalog.draft d ON d.item_id = i.id WHERE i.kind IN ('page', 'news');

CREATE TRIGGER website_record_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON catalog.website_record
FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- These are only added to, and leave this once, because all they said is in the table above.
ALTER TABLE catalog.version DISABLE TRIGGER version_only_added_to;
ALTER TABLE catalog.approval DISABLE TRIGGER approval_only_added_to;
ALTER TABLE catalog.called_off DISABLE TRIGGER called_off_only_added_to;
DELETE FROM catalog.due USING catalog.version v, catalog.website_record w WHERE v.id = due.version_id AND w.id = v.item_id;
DELETE FROM catalog.called_off USING catalog.version v, catalog.website_record w WHERE v.id = called_off.version_id AND w.id = v.item_id;
DELETE FROM catalog.draft USING catalog.website_record w WHERE w.id = draft.item_id;
DELETE FROM catalog.version USING catalog.website_record w WHERE w.id = version.item_id;
DELETE FROM catalog.approval USING catalog.website_record w WHERE w.id = approval.item_id;
DELETE FROM catalog.item USING catalog.website_record w WHERE w.id = item.id;
ALTER TABLE catalog.version ENABLE TRIGGER version_only_added_to;
ALTER TABLE catalog.approval ENABLE TRIGGER approval_only_added_to;
ALTER TABLE catalog.called_off ENABLE TRIGGER called_off_only_added_to;
DELETE FROM catalog.kind WHERE code IN ('page', 'news');

UPDATE platform.role SET about = 'Writes plans, prices, policies and club hours, for someone else to approve.'
  WHERE name = 'Content editor' AND about = 'Writes plans, prices, policies and pages, for someone else to approve.';
