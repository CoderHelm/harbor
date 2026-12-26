-- When a copy of everything was last fetched, and with which key.
CREATE INDEX audit_log_copies ON platform.audit_log ((actor ->> 'id'), occurred_at) WHERE action = 'export.fetched';
