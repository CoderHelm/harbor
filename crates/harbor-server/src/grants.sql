-- What the running program may do. It is a different database user from the one that
-- changes tables, and it can never edit the ledger or the audit log.
GRANT USAGE ON SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT DELETE ON platform.bulk_look, platform.request_key, platform.sign_in_link, platform.staff_session, platform.staff_passkey, platform.sign_in_attempt, platform.role_grant, platform.group_rule, platform.role, platform.role_over, platform.group_over, platform.region, platform.club_region, platform.club_set, platform.club_in_set, platform.outbox_event, platform.import_problem, platform.job_try, platform.connection, platform.app_connection, platform.payers_told, platform.list_view, platform.long_job, billing.switch_exception, billing.split TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA platform TO harbor_app;
GRANT EXECUTE ON FUNCTION billing.forget_old_days, billing.undo_try TO harbor_app;
GRANT DELETE ON catalog.draft, catalog.due, catalog.plan_reach, catalog.price_from_import TO harbor_app;
REVOKE UPDATE ON billing.ledger_entry, platform.audit_log, catalog.version, catalog.approval, catalog.called_off, catalog.not_applied, catalog.difference_seen FROM harbor_app;
REVOKE UPDATE ON catalog.website_record FROM harbor_app;
-- the front desk, access, documents and messages
GRANT USAGE ON SCHEMA access, desk, documents, messages TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA access, desk, documents, messages TO harbor_app;
GRANT DELETE ON documents.document, documents.answer, documents.forget_request TO harbor_app; -- the database checks that their time is up
GRANT DELETE ON access.plan_access, access.used_code, desk.club_pay_method, desk.item_barcode, desk.item_rate TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA desk TO harbor_app;
REVOKE UPDATE ON access.entry, access.entry_undone, desk.sale, desk.sale_line, desk.sale_payment, desk.balance_payment, desk.drawer_refund, desk.deposit_part, desk.stock_movement, documents.document, documents.answer, messages.consent, platform.webhook_try FROM harbor_app;
-- these follow a person whose two records become one, and the database checks that it is so
GRANT UPDATE (person_id) ON access.entry, desk.sale, messages.consent TO harbor_app;
GRANT UPDATE (person_id, signer_person_id) ON documents.document TO harbor_app;
GRANT UPDATE (account_id) ON desk.sale_payment TO harbor_app;
GRANT USAGE ON SCHEMA members TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA members TO harbor_app;
GRANT DELETE ON members.attempt, members.session, members.token, members.rate, members.proof_used, members.passkey, members.password, members.identity, members.visit, members.trip, members.consent, members.own_sign_in TO harbor_app;
-- These rows are worked out from a membership's changes, which are never removed.
GRANT DELETE ON memberships.membership_price_line, memberships.membership_person, memberships.membership_freeze, memberships.membership_addon, memberships.membership_share, memberships.brought_price TO harbor_app;
-- An import that has them otherwise writes the parts of a membership anew.
REVOKE UPDATE ON memberships.membership_start, people.person_merge FROM harbor_app;
-- What lists are found by. All of it is worked out from other tables, and again when they change.
GRANT DELETE ON people.photo_refusal, people.listed, people.touched, people.touching, people.list_later, billing.unpaid, catalog.plan_count, catalog.plan_stale TO harbor_app;
-- Which failures have not been read yet.
GRANT DELETE ON billing.unread TO harbor_app;
-- What is not in the bank yet, worked out from payments and payouts.
GRANT DELETE ON billing.not_banked, billing.payout_usual, billing.open_invoice TO harbor_app;
-- Sums of the reports, which can always be counted again.
GRANT DELETE ON platform.report_day, platform.report_day_split, platform.report_day_changed TO harbor_app;
-- The front door of a server with many teams. Empty everywhere else.
GRANT DELETE ON platform.front_link, platform.front_session, platform.team_person, platform.team_job TO harbor_app;
-- The rules of the clocks come with an update and with nothing else.
REVOKE INSERT, UPDATE ON platform.zone, platform.zone_known FROM harbor_app;
-- What has to be moved after they changed is listed again until it is done.
GRANT DELETE ON platform.clock_mended TO harbor_app;
-- How floors are divided. The program reads it all, and changes it by the one function that keeps bookings apart.
GRANT USAGE ON SCHEMA spaces TO harbor_app;
GRANT SELECT ON ALL TABLES IN SCHEMA spaces TO harbor_app;
GRANT EXECUTE ON FUNCTION spaces.divide, spaces.touching TO harbor_app;
-- Rentals and their dates are never removed, only ended.
GRANT USAGE ON SCHEMA rentals TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA rentals TO harbor_app;
