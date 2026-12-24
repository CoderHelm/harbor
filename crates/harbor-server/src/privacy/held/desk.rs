use super::Purpose::{Club, Money, Visits};
use super::{End, Held, held};

const SALE: &str = "sale_id IN (SELECT id FROM desk.sale WHERE person_id = ANY($1))";

pub const HELD: &[Held] = &[
    held("access.entry", "Each visit and each refusal at a door", Visits)
        .of("person_id = ANY($1)")
        .end(End::Loose(&[("person_id", "NULL"), ("words", "''"), ("note", "CASE WHEN overruled THEN 'Erased' END")]))
        .free("words note")
        .staff("actor")
        .plain("how reason"),
    held("access.entry_undone", "Visits that were taken back", Visits)
        .see("entry_id IN (SELECT id FROM access.entry WHERE person_id = ANY($1))")
        .staff("actor"),
    held("access.entry_taken", "Who at the desk was helping them", Visits)
        .see("entry_id IN (SELECT id FROM access.entry WHERE person_id = ANY($1))")
        .staff("name"),
    held("access.entry_credential", "Cards and codes that open a door", Visits).of("person_id = ANY($1)").goes().them("value").plain("kind ended_why"),
    held("access.guest_pass", "Guests they brought", Visits)
        .of("host_person_id = ANY($1)")
        .end(End::Loose(&[("host_person_id", "NULL"), ("name", "'Guest'"), ("contact", "NULL"), ("extra_reason", "NULL")]))
        .others("name contact")
        .free("extra_reason")
        .staff("made_by"),
    held("desk.sale", "What they bought at the front desk", Money)
        .of("person_id = ANY($1)")
        .end(End::Loose(&[("person_id", "NULL"), ("reason", "CASE WHEN reason IS NULL THEN NULL ELSE 'Erased' END")]))
        .free("reason")
        .staff("actor")
        .plain("kind"),
    held("desk.sale_line", "Each thing they bought", Money)
        .of(SALE)
        .end(End::Loose(&[("off_reason", "CASE WHEN off_reason IS NULL THEN NULL ELSE 'Erased' END")]))
        .free("off_reason")
        .plain("name"),
    held("desk.loan", "Things they borrowed at the desk", Visits).of("person_id = ANY($1)").goes().free("item").staff("lent_by returned_by"),
    held("desk.sale_payment", "How it was paid", Money)
        .of(SALE)
        .end(End::Stays("The number of a check or a transfer belongs to the books. The sale no longer names the person"))
        .them("reference")
        .keeps("reference")
        .plain("method"),
    held("desk.stock_movement", "Things that left the shelf for them, or came back", Money)
        .of(SALE)
        .end(End::Loose(&[("reason", "CASE WHEN reason IS NULL THEN NULL ELSE 'Erased' END")]))
        .free("reason")
        .staff("actor")
        .plain("kind"),
    held("desk.balance_payment", "A payment on account at the desk", Club),
    held("desk.club_pay_method", "How a club can be paid", Club).plain("method"),
    held("desk.deposit_part", "What was in a deposit", Club),
    held("desk.drawer", "Cash drawers", Club).staff("opened_by closed_by").plain("note"),
    held("desk.drawer_refund", "Refunds from a drawer", Club),
    held("desk.item", "What is sold", Club).plain("name category"),
    held("desk.item_barcode", "Barcodes", Club).plain("barcode"),
    held("desk.item_club", "Prices and stock", Club),
    held("desk.pay_method", "Ways to pay", Club).plain("code name asks"),
    held("access.card_system", "The systems cards come from", Club).plain("system"),
    held("access.club_rule", "The rules at a door", Club),
    held("access.machine", "Machines at the door and the desk", Club)
        .secret("pair_hash key_hash")
        .plain("name kind program_version platform devices switched_off_why"),
    held("access.machine_kind", "Kinds of machines", Club).plain("code name"),
    held("access.plan_access", "When a plan opens a door", Club),
    held("access.point", "Doors and desks", Club).plain("name kind"),
    held("access.signing_key", "Keys that sign codes for a door", Club).secret("secret public_key"),
];
