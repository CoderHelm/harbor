use super::Purpose::{Club, Money};
use super::{ACCOUNT, COVERS, End, Held, INVOICE, PAYMENT, PAYS, held};

/// The last thing of a bill that names whoever it was for.
const NOBODY: &str = "jsonb_build_object('name', 'Erased', 'address', NULL, 'tax_number', NULL, 'po_number', NULL)";

pub const HELD: &[Held] = &[
    held("billing.account", "What they owe and pay at a club", Money).of("person_id = ANY($1)").end(End::Books(&[("po_number", "NULL")], &[])).them("po_number").plain("collect"),
    held("billing.payment_method", "Stored cards and bank accounts: a token, the last four digits and the day it ends", Money)
        .of(ACCOUNT)
        .end(End::Books(
            &[
                ("token_ref", "'erased-' || id"),
                ("payer_ref", "NULL"),
                ("label", "NULL"),
                ("last_four", "NULL"),
                ("expires_on", "NULL"),
                ("is_default", "false"),
                ("proof_found", "NULL"),
                ("same_account", "NULL"),
                ("new_details", "NULL"),
                ("ended_at", "coalesce(ended_at, now())"),
            ],
            &[],
        ))
        .them("label last_four proof_found new_details")
        .secret("token_ref payer_ref same_account")
        .plain("provider kind merchant_account proof finished finished_cause works_at"),
    held("billing.agreement", "What a payer agreed to when a card was stored, and from which address", Money)
        .of(ACCOUNT)
        .end(End::Books(&[("came_from", "NULL"), ("browser", "NULL")], &[]))
        .them("came_from browser")
        .staff("recorded_by")
        .plain("kind how words_version words"),
    held("billing.method_setup", "A page to store a card", Money)
        .of(ACCOUNT)
        .end(End::Books(&[("url", "NULL"), ("provider_ref", "NULL"), ("failure", "NULL")], &[]))
        .them("failure")
        .secret("url provider_ref")
        .plain("state"),
    held("billing.method_link", "A link sent to pay or to store a card", Money)
        .of(ACCOUNT)
        .goes()
        .staff("made_by")
        .secret("secret_hash url page_ref")
        .plain("what kind page_state"),
    held("billing.invoice", "Bills and credit notes, with the name and address they were made out to", Money)
        .of(ACCOUNT)
        .end(End::Books(&[], &[("bill_to", NOBODY), ("reason", "CASE WHEN reason IS NULL THEN NULL ELSE 'Erased' END")]))
        .them("bill_to")
        .keeps("bill_to reason")
        .free("reason")
        .staff("actor")
        .plain("kind prefix bill_from"),
    held("billing.invoice_line", "The lines of bills", Money)
        .of(INVOICE)
        .see("person_id = ANY($1)")
        .end(End::Books(&[], &[("description", "'Erased'"), ("detail", "NULL")]))
        .them("description detail")
        .keeps("description detail")
        .plain("tax_category ledger_code once_key"),
    held("billing.invoice_tax", "The tax on bills", Money).of(INVOICE).end(End::Books(&[], &[])).plain("category name"),
    held("billing.settlement", "Which payment settled which bill", Money).of(INVOICE).end(End::Books(&[], &[])).plain("kind"),
    held("billing.installment_plan", "Bills paid in parts", Money).of(INVOICE).end(End::Books(&[], &[])).staff("actor"),
    held("billing.installment", "Each part", Money).of("plan_id IN (SELECT p.id FROM billing.installment_plan p JOIN billing.invoice i ON i.id = p.invoice_id JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = ANY($1))").end(End::Books(&[], &[])),
    held("billing.payment", "Payments, and what the provider answered", Money)
        .of(ACCOUNT)
        .end(End::Books(&[("decline_text", "NULL"), ("look", "NULL")], &[("reference", "NULL"), ("provider_ref", "NULL"), ("found_ref", "NULL")]))
        .them("reference decline_text look")
        .keeps("reference")
        .staff("actor")
        .secret("provider_ref found_ref")
        .plain("how state cause provider decline_code"),
    held("billing.payment_failure", "Payments that did not go through", Money)
        .of(ACCOUNT)
        .end(End::Books(&[("lifted_why", "NULL")], &[]))
        .free("lifted_why")
        .staff("lifted_by")
        .plain("kind code cause next"),
    held("billing.refund", "Refunds, and why", Money)
        .of(ACCOUNT)
        .end(End::Books(&[("reason", "'Erased'"), ("failure", "NULL")], &[("provider_ref", "NULL")]))
        .them("failure")
        .free("reason")
        .staff("actor")
        .secret("provider_ref")
        .plain("state"),
    held("billing.dispute", "Payments a bank took back", Money).of(PAYMENT).end(End::Books(&[("reason", "NULL")], &[("provider_ref", "'erased-' || id")])).them("reason").secret("provider_ref").plain("state"),
    held("billing.ledger_entry", "The ledger", Money).of(ACCOUNT).end(End::Books(&[], &[])).staff("actor").plain("ledger_code memo"),
    held("billing.ledger_txn", "What belongs together in the ledger", Club).plain("kind"),
    held("billing.opening_balance", "What was owed when they came from another system", Money).of(ACCOUNT).end(End::Books(&[], &[])),
    held("billing.old_invoice", "Bills from the system before", Money)
        .of(ACCOUNT)
        .end(End::Books(&[], &[("number", "NULL"), ("description", "NULL")]))
        .them("number description")
        .keeps("number description"),
    held("billing.old_payment", "Payments from the system before", Money)
        .of("account_id IN (SELECT id FROM billing.account WHERE person_id = ANY($1))
              OR account_id IS NULL AND id IN (SELECT f.old_payment_id FROM billing.old_payment_fits f JOIN billing.account a ON a.id = f.account_id WHERE a.person_id = ANY($1))")
        .end(End::Books(&[("method_was", "NULL"), ("decided_why", "NULL")], &[("payment_ref", "NULL")]))
        .them("method_was dispute")
        .free("decided_why")
        .staff("decided_by")
        .secret("payment_ref")
        .plain("kind cause result provider merchant_account heard_by"),
    held("billing.old_payment_fits", "At which clubs such a payment could be theirs", Money).of(ACCOUNT).end(End::Books(&[], &[])),
    held("billing.owing", "What they owe at a club, kept ready for lists", Money)
        .of("person_id = ANY($1)")
        .end(End::Books(&[("payer", "'erased person'")], &[]))
        .them("payer"),
    held("billing.unpaid", "Since when they owe, and why, kept ready for lists", Money).of("person_id = ANY($1)").goes().plain("why"),
    held("billing.unread", "Payments that failed and were not looked at yet", Money).of(PAYMENT).end(End::Books(&[], &[])),
    held("billing.not_banked", "Payments that no deposit or payout has brought yet", Money).of(PAYMENT).end(End::Books(&[], &[])),
    held("billing.debt_case", "A debt that is followed", Money).of(ACCOUNT).end(End::Books(&[("promise_note", "NULL")], &[])).free("promise_note").plain("state"),
    held("billing.debt_step_done", "What was done about a debt", Money)
        .of("case_id IN (SELECT c.id FROM billing.debt_case c JOIN billing.account a ON a.id = c.account_id WHERE a.person_id = ANY($1))")
        .end(End::Books(&[], &[]))
        .plain("action message"),
    held("billing.write_off", "Debts let go, and why", Money)
        .of("case_id IN (SELECT c.id FROM billing.debt_case c JOIN billing.account a ON a.id = c.account_id WHERE a.person_id = ANY($1))")
        .end(End::Books(&[("reason", "'Erased'")], &[]))
        .free("reason")
        .staff("asked_by decided_by")
        .plain("state"),
    held("billing.split", "A bill shared with another payer", Money).of(ACCOUNT).see(COVERS).end(End::Books(&[("note", "NULL")], &[])).free("note"),
    held("billing.billed_days", "Which days were billed", Money).of(PAYS).end(End::Books(&[], &[])).plain("billed_by reference tax_rates made_of"),
    held("billing.correction", "Corrections of bills", Money).of(ACCOUNT).end(End::Books(&[], &[])).plain("tax_category ledger_code how made_of"),
    held("billing.credit_about", "What a credit is for", Money).of(PAYS).end(End::Books(&[], &[])).staff("actor"),
    held("billing.gift_card_move", "What was paid with a gift card", Money).of(ACCOUNT).end(End::Books(&[], &[])).staff("actor").plain("kind"),
    held("billing.gift_card", "Gift cards they bought", Money).of(INVOICE).end(End::Books(&[("note", "NULL")], &[])).free("note").secret("code_hash").plain("ends_with"),
    held("billing.run_item", "Their part of a billing run", Money)
        .of(ACCOUNT)
        .end(End::Books(&[("lines", "'[]'"), ("changes", "'[]'"), ("note", "NULL")], &[]))
        .them("lines changes note")
        .plain("state how odd"),
    held("billing.proof_item", "A stored card looked up at its provider", Money)
        .of("method_id IN (SELECT m.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = ANY($1))")
        .end(End::Books(&[("payer_ref", "NULL"), ("finding", "NULL")], &[]))
        .them("finding")
        .secret("payer_ref")
        .plain("state"),
    held("billing.switch_exception", "A difference accepted before a switch", Money)
        .of("account_id IN (SELECT id FROM billing.account WHERE person_id = ANY($1)) OR membership_id IN (SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = ANY($1))")
        .goes()
        .them("said")
        .free("note settled_why")
        .staff("accepted_by settled_by")
        .plain("problem covers"),
    held("billing.provider_ask", "What a payment provider was asked, and its answer", Money)
        .of("subject_id IN (SELECT p.id FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = ANY($1)
              UNION ALL SELECT r.id FROM billing.refund r JOIN billing.account a ON a.id = r.account_id WHERE a.person_id = ANY($1)
              UNION ALL SELECT s.id FROM billing.method_setup s JOIN billing.account a ON a.id = s.account_id WHERE a.person_id = ANY($1)
              UNION ALL SELECT m.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = ANY($1))")
        .end(End::Books(&[("body", "'{}'"), ("note", "NULL")], &[]))
        .secret("body")
        .free("note")
        .plain("what answer"),
    held("billing.payout_line", "A payment inside a payout of the provider", Money)
        .of(PAYMENT)
        .end(End::Books(&[("settled_note", "NULL")], &[]))
        .free("settled_note")
        .staff("settled_by")
        .secret("line_ref provider_ref payment_ref")
        .plain("kind problem"),
    held("billing.deposit_payment", "Which payment was in which deposit", Money).of(PAYMENT).end(End::Books(&[], &[])),
    held("billing.provider_notice", "What a payment provider sent by itself", Club).secret("notice_id about seen").plain("kind outcome lacks"),
    held("billing.accounting_map", "Which ledger code a plan is booked under", Club).plain("ledger_code tax_category"),
    held("billing.club_ledger", "The club's names for ledger codes", Club).plain("code name export_code"),
    held("billing.club_settings", "What stands on the club's bills", Club)
        .plain("legal_name address tax_number invoice_note invoice_prefix credit_prefix default_ledger_code default_tax fee_ledger_code fee_tax"),
    held("billing.comparison", "A run compared with a file, by the ids of payers", Club).staff("actor").plain("file_name result"),
    held("billing.debt_step", "The steps for a debt", Club).plain("action message"),
    held("billing.deposit", "Money brought to the bank", Club).staff("actor").plain("kind reference state difference_reason"),
    held("billing.invoice_counter", "The last number of a bill", Club).plain("kind"),
    held("billing.ledger_account", "The accounts of the ledger", Club).plain("code name kind"),
    held("billing.pages_stopped", "Until when no page to pay on is opened", Club),
    held("billing.owing_rules", "When what is owed at a club is worked out again", Club),
    held("billing.payout_usual", "How long payouts take", Club),
    held("billing.provider_look", "How far the list of news of a provider was read", Club).secret("key_name").plain("provider failure"),
    held("billing.payout", "Payouts of the provider", Club).secret("provider_ref"),
    held("billing.proof_run", "A look at stored cards", Club).staff("started_by").plain("state failure"),
    held("billing.provider_account", "The club's account at a payment provider", Club).secret("key_name pretend_key").plain("provider name kinds settings state"),
    held("billing.run", "Billing runs", Club).staff("created_by approved_by started_by").plain("kind state failure"),
    held("billing.run_work", "A run that is being worked on", Club),
    held("billing.tax_category", "Kinds of tax", Club).plain("code name"),
    held("billing.tax_rate", "Tax rates", Club).plain("category name"),
    held("billing.terminal", "Card readers", Club).plain("device name"),
];
