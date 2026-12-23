use super::Purpose::{Club, Membership};
use super::{COVERS, End, Held, PAYS, held};

pub const HELD: &[Held] = &[
    held("memberships.membership", "Each membership, with its dates and state", Membership)
        .of("account_id IN (SELECT id FROM billing.account WHERE person_id = ANY($1))")
        .see("id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = ANY($1))")
        .end(End::Books(&[("payment_method_id", "NULL"), ("payment_method_was", "NULL")], &[]))
        .them("payment_method_was")
        .plain("state"),
    held("memberships.membership_person", "Whom a membership covers", Membership).of("person_id = ANY($1)").end(End::Books(&[], &[])).plain("role"),
    held("memberships.membership_start", "How a membership began", Membership)
        .of(PAYS)
        .see(COVERS)
        .end(End::Books(&[("reason", "CASE WHEN reason IS NULL THEN NULL ELSE 'Erased' END")], &[]))
        .them("life")
        .keeps("life")
        .free("reason")
        .staff("made_by")
        .plain("how"),
    held("memberships.membership_change", "Each change to a membership, and why", Membership)
        .of(PAYS)
        .see(COVERS)
        .end(End::Books(&[("reason", "'Erased'"), ("details", "details - 'note' - 'reason'")], &[]))
        .them("details")
        .keeps("details")
        .free("reason")
        .staff("made_by undone_by")
        .plain("kind state"),
    held("memberships.membership_freeze", "Freezes, and why", Membership)
        .of(PAYS)
        .see(COVERS)
        .end(End::Books(&[("reason", "NULL")], &[]))
        .free("reason")
        .plain("code"),
    held("memberships.membership_price_line", "The price and the reason for it", Membership)
        .of(PAYS)
        .see(COVERS)
        .end(End::Books(&[("note", "CASE WHEN note IS NULL THEN NULL ELSE 'Erased' END")], &[]))
        .free("note")
        .plain("reason"),
    held("memberships.membership_addon", "Extras on a membership", Membership).of(PAYS).see(COVERS).end(End::Books(&[], &[])).plain("name cadence"),
    held("memberships.membership_share", "The part a company pays", Membership).of(PAYS).see(COVERS).end(End::Books(&[], &[])),
    held("memberships.brought_price", "Prices that came from another system", Membership)
        .of(PAYS)
        .see(COVERS)
        .end(End::Books(&[("reason", "NULL")], &[]))
        .free("reason"),
    held("memberships.price_increase_item", "Their place in a change of prices", Membership)
        .of(PAYS)
        .see(COVERS)
        .end(End::Books(&[("why", "NULL")], &[]))
        .free("why")
        .plain("state"),
    held("memberships.price_increase", "A change of prices for many", Club).staff("made_by").plain("how reason state"),
    held("memberships.freeze_kind", "The kinds of freezes", Club).plain("code name"),
    held("memberships.policy", "The rules of a plan", Club),
    held("memberships.price_reason", "The reasons for a price", Club).plain("code name"),
];
