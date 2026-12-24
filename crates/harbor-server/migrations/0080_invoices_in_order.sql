-- The newest invoices of every club together, without sorting all of them.
CREATE INDEX invoice_in_order ON billing.invoice (issued_on DESC, id DESC);
