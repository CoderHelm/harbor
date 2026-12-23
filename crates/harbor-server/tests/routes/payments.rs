use serde_json::json;

use super::Asks::{Any, May, Nothing};
use super::Where::{Its, Named};
use super::{NOBODY, Route, none, person};

/// Moving payments, card readers and links to pay.
pub fn routes() -> Vec<Route> {
    vec![
        ("readProving", May("billing.read", Named), none()),
        ("changeProving", May("billing.write", Named), json!({ "action": "start" })),
        ("listProvedMethods", May("billing.read", Named), none()),
        ("downloadProvedMethods", May("billing.read", Named), none()),
        ("fixStoredMethods", person(May("billing.write", Named)), json!({ "fixes": [] })),
        ("testProviderAccount", May("settings.manage", Its), none()),
        ("readProviderTest", May("settings.manage", Its), none()),
        ("takeOnOldPayment", May("billing.write", Its), none()),
        ("listPaidThere", May("billing.read", Its), none()),
        ("sayWhatOldPaymentWasFor", person(May("billing.write", Its)), json!({ "days": [], "reason": "x" })),
        ("listOldPayments", May("billing.read", Named), none()),
        ("listOldInvoices", May("billing.read", Its), none()),
        ("readPaymentsReady", May("billing.read", Named), none()),
        ("listOpenPayments", May("billing.read", Named), none()),
        ("listSwitchExceptions", May("billing.read", Named), none()),
        ("acceptSwitchExceptions", person(May("billing.refund", Named)), json!({ "accept": [], "note": "x" })),
        ("withdrawSwitchException", May("billing.refund", Its), none()),
        ("listUnseenCharges", May("billing.read", Its), none()),
        ("settleUnseenCharges", person(May("billing.refund", Its)), json!({ "reason": "x" })),
        ("listPaysWith", May("billing.read", Named), none()),
        ("makeMethodLinks", May("billing.write", Named), json!({ "account_ids": [NOBODY], "kind": "card" })),
        ("listMethodLinks", May("billing.read", Named), none()),
        ("readMethodLink", Nothing, json!({ "secret": "x" })),
        ("openMethodLink", Nothing, json!({ "secret": "x" })),
        ("backFromMethodLink", Nothing, json!({ "secret": "x" })),
        ("readWayBack", Nothing, json!({ "secret": "x" })),
        ("downloadCardsToMove", May("billing.write", Named), none()),
        // Reading it is open to a key, and saving what it says is not.
        ("readStoredFile", May("billing.write", Named), none()),
        ("compareLastRun", May("billing.read", Named), none()),
        ("listTerminals", May("billing.read", Named), none()),
        ("addTerminal", May("settings.manage", Named), json!({ "provider_account_id": NOBODY, "device": "x", "name": "x" })),
        ("removeTerminal", May("settings.manage", Its), none()),
        ("payAtTerminal", May("billing.write", Its), json!({ "account_id": NOBODY, "amount_minor": 1 })),
        ("cancelPayment", May("billing.write", Its), none()),
        ("makePayLink", May("billing.write", Its), json!({ "kind": "card" })),
        ("foundPaymentAtProvider", person(May("billing.refund", Its)), json!({ "provider_ref": "x", "reason": "x" })),
        ("letGoOfPayment", person(May("billing.refund", Its)), json!({ "looked_there": true, "reason": "x" })),
        ("pretendToPay", May("billing.write", Its), json!({ "paid": true })),
        ("listPaymentFailures", May("billing.read", Its), none()),
        ("listReturnRates", May("billing.read", Its), none()),
        ("listUnplacedNotices", May("billing.read", Its), none()),
        ("decideOnFailure", person(May("billing.refund", Its)), json!({ "action": "allow", "reason": "x" })),
        ("listNobodyCharges", Any(&["billing.read", "people.read"]), none()),
        ("listAgreements", May("billing.read", Its), none()),
    ]
}
