-- What the running program may do. It is a different database user from the one that
-- changes tables, and it can never edit the ledger or the audit log.
GRANT USAGE ON SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA platform, people, catalog, memberships, billing, bookings TO harbor_app;
GRANT DELETE ON platform.request_key, platform.sign_in_link, platform.staff_session, platform.sign_in_attempt, platform.role_grant, platform.group_rule, platform.role, platform.role_over, platform.group_over, platform.region, platform.club_region, platform.club_set, platform.club_in_set, platform.outbox_event, platform.import_problem, billing.switch_exception, billing.split TO harbor_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA platform TO harbor_app;
GRANT EXECUTE ON FUNCTION billing.forget_old_days TO harbor_app;
GRANT DELETE ON catalog.draft, catalog.due, catalog.plan_reach TO harbor_app;
REVOKE UPDATE ON billing.ledger_entry, platform.audit_log, catalog.version, catalog.approval, catalog.called_off FROM harbor_app;
REVOKE UPDATE ON catalog.website_record FROM harbor_app;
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
-- These rows are worked out from a membership's changes, which are never removed.
GRANT DELETE ON memberships.membership_price_line, memberships.membership_person, memberships.membership_freeze, memberships.membership_addon, memberships.membership_share, memberships.brought_price TO harbor_app;
REVOKE UPDATE ON memberships.membership_start, people.person_merge FROM harbor_app;
-- What lists are found by. All of it is worked out from other tables, and again when they change.
GRANT DELETE ON people.listed, people.touched, people.touching, people.list_later, billing.unpaid, catalog.plan_count, catalog.plan_stale TO harbor_app;
-- Which failures have not been read yet.
GRANT DELETE ON billing.unread TO harbor_app;
-- What is not in the bank yet, worked out from payments and payouts.
GRANT DELETE ON billing.not_banked, billing.payout_usual TO harbor_app;
-- Sums of the reports, which can always be counted again.
GRANT DELETE ON platform.report_day, platform.report_day_split, platform.report_day_changed TO harbor_app;
-- The front door of a server with many teams. Empty everywhere else.
GRANT DELETE ON platform.front_link, platform.front_session, platform.team_person, platform.team_job TO harbor_app;
-- Privacy. Only the functions erase, and only the database's owner writes what they do.
GRANT USAGE ON SCHEMA privacy TO harbor_app;
GRANT SELECT ON ALL TABLES IN SCHEMA privacy TO harbor_app;
GRANT INSERT (id, person_id, why, asked_by, agreed_by, agreed_at, again), UPDATE (agreed_by, agreed_at, stopped_at, gone_there_at, listed_at) ON privacy.erasure TO harbor_app;
GRANT INSERT, UPDATE ON privacy.elsewhere TO harbor_app;
GRANT UPDATE, DELETE ON privacy.file_to_go TO harbor_app;
GRANT INSERT, DELETE ON privacy.print TO harbor_app;
GRANT INSERT ON privacy.print_key TO harbor_app;
GRANT EXECUTE ON FUNCTION privacy.erase, privacy.finish_books, privacy.after_papers, privacy.clear, privacy.forget_health TO harbor_app;
GRANT INSERT, UPDATE ON privacy.request, privacy.limit_on, privacy.breach TO harbor_app;
GRANT INSERT ON privacy.wording, privacy.consent, privacy.notice TO harbor_app;
-- these follow a person whose two records become one
GRANT UPDATE (person_id) ON privacy.erasure TO harbor_app;
GRANT UPDATE (person_id, given_by_id) ON privacy.consent, messages.consent TO harbor_app;
GRANT INSERT (id, kind, before, went) ON privacy.sweep TO harbor_app;
GRANT UPDATE ON privacy.period, privacy.setting TO harbor_app;
-- The rules of the clocks come with an update and with nothing else.
REVOKE INSERT, UPDATE ON platform.zone FROM harbor_app;
