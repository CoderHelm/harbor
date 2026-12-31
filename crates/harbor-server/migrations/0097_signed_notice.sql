-- A membership that was moved in has no terms of its own until it is changed in Harbor, so its notice is that of its plan.
-- When the plan gets another one, what the member signed is kept here. A row with the notice in the file has one from the start.
-- A table beside the membership, because another system may still run the membership while Harbor publishes the plan.
CREATE TABLE memberships.signed_notice (
  membership_id  uuid PRIMARY KEY REFERENCES memberships.membership (id),
  days           int NOT NULL CHECK (days >= 0)
);

CREATE FUNCTION memberships.keep_signed_notice() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  -- Another system that corrects its plan says what the members it still runs signed.
  corrects boolean := (SELECT origin = 'import' FROM catalog.version WHERE id = NEW.content_version_id);
BEGIN
  INSERT INTO memberships.signed_notice (membership_id, days)
  SELECT m.id, k.was FROM platform.club c
  CROSS JOIN LATERAL (SELECT coalesce(catalog.term_at(OLD, c.id, 'notice_days'), 0) AS was, coalesce(catalog.term_at(NEW, c.id, 'notice_days'), 0) AS will_be) k
  JOIN memberships.membership m ON m.club_id = c.id AND m.plan_id = NEW.id JOIN billing.account a ON a.id = m.account_id
  WHERE k.was <> k.will_be AND m.state <> 'ended' AND (NOT coalesce(corrects, false) OR platform.runner(c.id, 'memberships', a.person_id) = 'here')
  ORDER BY m.id ON CONFLICT DO NOTHING;
  RETURN NULL;
END $$;
CREATE TRIGGER keep_signed_notice AFTER UPDATE ON catalog.plan FOR EACH ROW
  WHEN ((OLD.notice_days, OLD.at_clubs) IS DISTINCT FROM (NEW.notice_days, NEW.at_clubs)) EXECUTE FUNCTION memberships.keep_signed_notice();

-- What was signed in Harbor, and before that what was signed elsewhere. Null is the notice of the plan.
CREATE FUNCTION memberships.notice_signed(membership uuid) RETURNS int LANGUAGE sql STABLE AS $$
  SELECT coalesce(
    (SELECT (c.details #>> '{term,notice_days}')::int FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
      WHERE c.membership_id = membership AND c.details ->> 'what' = 'change_plan' AND c.state NOT IN ('undone', 'passed_over') AND c.effective_on <= platform.today(m.club_id)
      ORDER BY c.effective_on DESC, c.number DESC LIMIT 1),
    (SELECT (s.life #>> '{terms,-1,notice_days}')::int FROM memberships.membership_start s WHERE s.membership_id = membership),
    (SELECT n.days FROM memberships.signed_notice n WHERE n.membership_id = membership))
$$;
