-- What the running program may do. It is a different database user from the one that
-- changes tables, and it can never edit the ledger or the audit log.
GRANT USAGE ON SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT DELETE ON platform.request_key, platform.sign_in_link, platform.staff_session, platform.sign_in_attempt, platform.role_grant, platform.group_rule, platform.role, platform.outbox_event, platform.import_problem, platform.import_ask, billing.switch_exception, billing.split TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA platform TO harbor_app;
GRANT EXECUTE ON FUNCTION billing.forget_old_days TO harbor_app;
GRANT DELETE ON catalog.draft, catalog.due, catalog.plan_reach TO harbor_app;
REVOKE UPDATE ON billing.ledger_entry, platform.audit_log, catalog.version, catalog.approval, catalog.called_off FROM harbor_app;
GRANT USAGE ON SCHEMA members TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA members TO harbor_app;
GRANT DELETE ON members.attempt, members.session, members.token, members.rate, members.proof_used, members.passkey, members.password, members.identity, members.visit, members.trip, members.consent, members.own_sign_in, members.handle, members.old_password TO harbor_app;
GRANT DELETE ON people.email_decision TO harbor_app;
REVOKE UPDATE ON catalog.website_record FROM harbor_app;
-- These rows are worked out from a membership's changes, which are never removed.
GRANT DELETE ON memberships.membership_price_line, memberships.membership_person, memberships.membership_freeze, memberships.membership_addon, memberships.membership_share, memberships.brought_price TO harbor_app;
REVOKE UPDATE ON memberships.membership_start, people.person_merge FROM harbor_app;
-- What lists are found by. All of it is worked out from other tables, and again when they change.
GRANT DELETE ON people.listed, people.touched, people.touching, people.list_later, billing.unpaid, catalog.plan_count, catalog.plan_stale TO harbor_app;
-- What is not in the bank yet, worked out from payments and payouts.
GRANT DELETE ON billing.not_banked, billing.payout_usual TO harbor_app;
-- Sums of the reports, which can always be counted again.
GRANT DELETE ON platform.report_day, platform.report_day_split, platform.report_day_changed TO harbor_app;
-- The front door of a server with many teams. Empty everywhere else.
GRANT DELETE ON platform.front_link, platform.front_session, platform.team_person, platform.team_job TO harbor_app;
