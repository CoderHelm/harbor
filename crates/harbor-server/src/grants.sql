-- What the running program may do. It is a different database user from the one that
-- changes tables, and it can never edit the ledger or the audit log.
GRANT USAGE ON SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT DELETE ON platform.request_key, platform.sign_in_link, platform.staff_session, platform.sign_in_attempt, platform.role_grant, platform.group_rule, platform.role, platform.outbox_event, platform.import_problem, billing.switch_exception, billing.split, billing.product_account, billing.accounting_map TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA platform TO harbor_app;
GRANT EXECUTE ON FUNCTION billing.forget_old_days TO harbor_app;
GRANT DELETE ON catalog.draft, catalog.due, catalog.plan_reach TO harbor_app;
REVOKE UPDATE ON billing.ledger_entry, platform.audit_log, catalog.version, catalog.approval, catalog.called_off FROM harbor_app;
-- the front desk, access, documents and messages
GRANT USAGE ON SCHEMA access, desk, documents, messages TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA access, desk, documents, messages TO harbor_app;
GRANT DELETE ON documents.document, documents.answer, documents.forget_request TO harbor_app; -- the database checks that their time is up
GRANT DELETE ON access.plan_access, desk.club_pay_method, desk.item_barcode TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA desk TO harbor_app;
REVOKE UPDATE ON access.entry, access.entry_undone, desk.sale, desk.sale_line, desk.sale_payment, desk.balance_payment, desk.drawer_refund, desk.deposit_part, desk.stock_movement, documents.document, documents.answer, messages.consent, platform.webhook_try FROM harbor_app;
-- these follow a person whose two records become one, and the database checks that it is so
GRANT UPDATE (person_id) ON access.entry, desk.sale, messages.consent TO harbor_app;
GRANT UPDATE (person_id, signer_person_id) ON documents.document TO harbor_app;
GRANT UPDATE (account_id) ON desk.sale_payment TO harbor_app;
GRANT USAGE ON SCHEMA members TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA members TO harbor_app;
GRANT DELETE ON members.attempt, members.session, members.token, members.rate TO harbor_app;
-- What waits for a bill leaves the list when it is billed or paid.
GRANT DELETE ON billing.desk_waiting TO harbor_app;
-- The history of a pack is only added to.
REVOKE UPDATE ON bookings.pack_line FROM harbor_app;
GRANT DELETE ON bookings.pack_club TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA bookings TO harbor_app;
-- These rows are worked out from a membership's changes, which are never removed.
GRANT DELETE ON memberships.membership_price_line, memberships.membership_person, memberships.membership_freeze, memberships.membership_addon, memberships.membership_share, memberships.brought_price TO harbor_app;
REVOKE UPDATE ON memberships.membership_start, people.person_merge FROM harbor_app;
-- Sums of the reports, which can always be counted again.
GRANT DELETE ON platform.report_day, platform.report_day_split, platform.report_day_changed TO harbor_app;
-- The front door of a server with many teams. Empty everywhere else.
GRANT DELETE ON platform.front_link, platform.front_session, platform.team_person, platform.team_job TO harbor_app;
