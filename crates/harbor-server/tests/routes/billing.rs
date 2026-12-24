use serde_json::json;

use super::Asks::May;
use super::Where::{Every, Its, Named};
use super::{NOBODY, Route, none, person};

pub fn routes() -> Vec<Route> {
    let club = || json!(format!("club_id={NOBODY}"));
    let days = || json!(format!("club_id={NOBODY}&from=2030-01-01&to=2030-01-31"));
    let (day, x) = ("2030-01-07", json!({ "reason": "x" }));
    let split = json!({ "membership_id": NOBODY, "person_id": NOBODY, "amount_minor": 1, "starts_on": day });
    let deposit = json!({ "club_id": NOBODY, "kind": "wire", "amount_minor": 1, "received_on": day, "payment_ids": [] });
    vec![
        ("readBilling", May("billing.read", Named), club()),
        ("readMoney", May("billing.read", Its), json!("from=2030-01-01&to=2030-01-31")),
        ("readMoneyBy", May("billing.read", Its), json!("from=2030-01-01&to=2030-01-31")),
        ("readNotPaid", May("billing.read", Its), json!("from=2030-01-01&to=2030-01-31")),
        ("listPayouts", May("billing.read", Its), none()),
        ("tracePayout", May("billing.read", Its), none()),
        ("listOpenMoney", May("billing.read", Its), none()),
        ("takeCareOfOpenMoney", May("billing.write", Its), json!({})),
        ("closeOpenMoney", person(May("billing.write", Its)), x.clone()),
        ("listMoneyLines", May("billing.read", Its), json!("number=billed&from=2030-01-01&to=2030-01-31")),
        ("readLedger", May("billing.read", Named), club()),
        ("readJournal", May("billing.read", Named), days()),
        ("downloadJournal", May("billing.read", Named), days()),
        ("listBillingRuns", May("billing.read", Its), none()),
        ("previewBillingRun", May("billing.write", Named), json!({ "club_id": NOBODY, "month": "2030-01-01" })),
        ("readBillingRun", May("billing.read", Its), none()),
        ("changeBillingRun", person(May("billing.write", Its)), json!({ "action": "start" })),
        ("checkBillingRun", May("billing.read", Its), none()),
        ("listBillingRunItems", May("billing.read", Its), none()),
        ("compareBillingRun", May("billing.write", Its), json!({ "file_name": "x", "csv": "x", "with_tax": true })),
        ("listComparisons", May("billing.read", Its), none()),
        ("findAccounts", May("billing.read", Its), none()),
        ("openAccount", May("billing.write", Named), json!({ "club_id": NOBODY, "person_id": NOBODY })),
        ("readAccount", May("billing.read", Its), none()),
        ("changeAccount", May("billing.write", Its), json!({ "collect": "charge" })),
        ("listPayingCompanies", May("billing.read", Its), none()),
        // A company is the same at every club.
        ("changeCompanyBilling", May("billing.write", Every), none()),
        ("readShares", May("billing.read", Its), none()),
        ("splitBill", person(May("billing.write", Its)), split.clone()),
        ("previewSplit", May("billing.write", Its), json!({ "add": split })),
        ("changeSplit", person(May("billing.write", Its)), json!({ "from": day, "amount_minor": 1 })),
        ("endSplit", person(May("billing.write", Its)), json!({ "ends_on": day })),
        ("storePaymentMethod", May("billing.write", Its), json!({ "kind": "card" })),
        ("changePaymentMethod", May("billing.write", Its), json!({ "action": "use" })),
        ("readSetup", May("billing.read", Its), none()),
        ("pretendToStore", May("billing.write", Its), json!({ "behaves": "good" })),
        ("giveCredit", May("billing.write", Its), json!({ "amount_minor": 1, "reason": "x" })),
        ("sayWhatCreditWasFor", May("billing.write", Its), none()),
        ("sellGiftCard", May("billing.write", Its), json!({ "account_id": NOBODY, "amount_minor": 1, "how": "cash" })),
        ("useGiftCard", May("billing.write", Its), json!({ "code": "x" })),
        ("findDebts", May("billing.read", Its), none()),
        ("promiseToPay", May("billing.write", Its), none()),
        ("chargeDebt", May("billing.write", Its), none()),
        ("askToWriteOff", May("billing.write", Its), x.clone()),
        ("decideWriteOff", person(May("billing.refund", Its)), json!({ "approve": true })),
        ("findInvoices", May("billing.read", Its), none()),
        ("createInvoice", May("billing.write", Its), json!({ "account_id": NOBODY, "lines": [{ "description": "x", "amount_minor": 1 }] })),
        ("readInvoice", May("billing.read", Its), none()),
        ("creditInvoice", May("billing.write", Its), x.clone()),
        ("payInInstallments", May("billing.write", Its), json!({ "parts": [] })),
        ("findPayments", May("billing.read", Its), none()),
        ("takePayment", May("billing.write", Its), json!({ "account_id": NOBODY, "amount_minor": 1, "how": "cash" })),
        ("readPayment", May("billing.read", Its), none()),
        ("searchPayments", May("billing.read", Its), none()),
        ("explainPayment", May("billing.read", Its), none()),
        ("tracePayment", May("billing.read", Its), none()),
        ("askAboutPayment", May("billing.write", Its), none()),
        ("refundPayment", May("billing.write", Its), x.clone()),
        ("markPaymentLookedAt", May("billing.write", Its), none()),
        ("readMatching", May("billing.read", Named), club()),
        ("readPayout", May("billing.read", Its), none()),
        ("settlePayoutLine", May("billing.write", Its), json!({ "to": "fees", "note": "x" })),
        ("recordDeposit", May("billing.write", Named), deposit),
        ("matchDeposit", May("billing.write", Its), json!({ "account_id": NOBODY })),
        ("billBookingFee", May("billing.write", Its), json!({ "not_charged_elsewhere": true })),
        ("waiveBookingFee", May("bookings.write", Its), x),
        // The club is named in the path.
        ("readBillingSettings", May("billing.read", Named), none()),
        ("changeBillingSettings", person(May("settings.manage", Named)), none()),
        // Its other parts are open to a key as well.
        ("setBillingPart", person(May("settings.manage", Named)), json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })),
    ]
}
