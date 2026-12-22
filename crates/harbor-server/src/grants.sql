-- What the running program may do. It is a different database user from the one that
-- changes tables, and it can never edit the ledger or the audit log.
GRANT USAGE ON SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT DELETE ON platform.request_key, platform.sign_in_link, platform.staff_session, platform.outbox_event, platform.import_problem TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA platform TO harbor_app;
REVOKE UPDATE ON billing.ledger_entry, platform.audit_log FROM harbor_app;
GRANT USAGE ON SCHEMA members TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA members TO harbor_app;
GRANT DELETE ON members.attempt, members.session, members.token, members.rate TO harbor_app;
