use serde_json::json;

use super::Asks::{Bills, BillsAndSets, May};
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
        ("listBillingClubs", May("billing.read", Its), none()),
        ("pageBillingClubs", May("billing.read", Its), none()),
        ("markBillingClubs", May("billing.read", Its), none()),
        ("readLedger", May("billing.read", Named), club()),
        ("readJournal", May("billing.read", Named), days()),
        ("downloadJournal", May("billing.read", Named), days()),
        ("listBillingRuns", May("billing.read", Its), none()),
        ("previewBillingRun", Bills(Named), json!({ "club_id": NOBODY, "month": "2030-01-01" })),
        ("readBillingRun", May("billing.read", Its), none()),
        ("changeBillingRun", person(Bills(Its)), json!({ "action": "start" })),
        ("confirmBillingRunItem", person(Bills(Its)), json!({ "total_minor": 1 })),
        ("answerBillingRunPrice", person(Bills(Its)), json!({ "about_id": NOBODY, "price_minor": 1, "is_right": true })),
        ("checkBillingRun", May("billing.read", Its), none()),
        ("listBillingRunItems", May("billing.read", Its), none()),
        ("listUnbilledMonths", May("billing.read", Named), club()),
        ("billUnbilledMonth", person(Bills(Its)), json!({ "amount_minor": 1 })),
        ("letUnbilledMonthGo", person(Bills(Its)), json!({ "amount_minor": 1, "reason": "x" })),
        ("compareBillingRun", Bills(Its), json!({ "file_name": "x", "csv": "x", "with_tax": true })),
        ("listComparisons", May("billing.read", Its), none()),
        ("findAccounts", May("accounts.read", Its), none()),
        ("openAccount", May("billing.write", Named), json!({ "club_id": NOBODY, "person_id": NOBODY })),
        ("readAccount", May("accounts.read", Its), none()),
        ("changeAccount", person(May("billing.write", Its)), json!({ "collect": "charge" })),
        ("listPayingCompanies", May("billing.read", Its), none()),
        // A company is the same at every club.
        ("changeCompanyBilling", May("billing.write", Every), none()),
        ("readShares", May("accounts.read", Its), none()),
        ("splitBill", person(May("billing.write", Its)), split.clone()),
        ("previewSplit", May("billing.write", Its), json!({ "add": split })),
        ("changeSplit", person(May("billing.write", Its)), json!({ "from": day, "amount_minor": 1 })),
        ("endSplit", person(May("billing.write", Its)), json!({ "ends_on": day })),
        ("storePaymentMethod", May("billing.write", Its), json!({ "kind": "card" })),
        ("changePaymentMethod", person(May("billing.write", Its)), json!({ "action": "use" })),
        ("readSetup", May("accounts.read", Its), none()),
        ("pretendToStore", May("billing.write", Its), json!({ "behaves": "good" })),
        ("giveCredit", person(May("billing.write", Its)), json!({ "amount_minor": 1, "reason": "x" })),
        ("sayWhatCreditWasFor", person(May("billing.write", Its)), none()),
        ("sellGiftCard", May("billing.write", Its), json!({ "account_id": NOBODY, "amount_minor": 1, "how": "cash" })),
        ("useGiftCard", person(May("billing.write", Its)), json!({ "code": "x" })),
        ("findDebts", May("billing.read", Its), none()),
        ("pageUnpaid", May("billing.read", Its), none()),
        ("markUnpaid", May("billing.read", Its), none()),
        ("promiseToPay", May("billing.write", Its), none()),
        ("chargeDebt", person(May("billing.write", Its)), none()),
        ("askToWriteOff", May("billing.write", Its), x.clone()),
        ("decideWriteOff", person(May("billing.refund", Its)), json!({ "approve": true })),
        // For the account of one member these ask for accounts.read, which tests/one_member.rs looks at.
        ("findInvoices", May("billing.read", Its), none()),
        ("pageInvoices", May("billing.read", Its), none()),
        ("pagePayments", May("billing.read", Its), none()),
        ("markPayments", May("billing.read", Its), none()),
        ("markInvoices", May("billing.read", Its), none()),
        ("createInvoice", May("billing.write", Its), json!({ "account_id": NOBODY, "lines": [{ "description": "x", "amount_minor": 1 }] })),
        ("readInvoice", May("accounts.read", Its), none()),
        ("creditInvoice", person(May("billing.write", Its)), x.clone()),
        ("payInInstallments", person(May("billing.write", Its)), json!({ "parts": [] })),
        ("findPayments", May("billing.read", Its), none()),
        // A way to pay on file is charged by a person only. tests/key_money.rs asks for that, and for a gift card as a present.
        ("takePayment", May("billing.write", Its), json!({ "account_id": NOBODY, "amount_minor": 1, "how": "cash" })),
        ("readPayment", May("accounts.read", Its), none()),
        ("askAboutPayment", May("billing.write", Its), none()),
        ("refundPayment", person(May("billing.write", Its)), x.clone()),
        ("markPaymentLookedAt", person(May("billing.write", Its)), none()),
        ("keepPaymentAsCredit", person(May("billing.write", Its)), json!({ "reason": "x" })),
        ("readMatching", May("billing.read", Named), club()),
        ("readPayout", May("billing.read", Its), none()),
        ("settlePayoutLine", Bills(Its), json!({ "to": "fees", "note": "x" })),
        ("listSharedPayouts", Bills(Its), none()),
        ("giveSharedLine", person(Bills(Its)), json!({ "club_id": NOBODY, "note": "x" })),
        ("changeSharedFee", person(Bills(Its)), json!({ "club_id": NOBODY, "note": "x" })),
        ("recordDeposit", Bills(Named), deposit),
        ("matchDeposit", Bills(Its), json!({ "account_id": NOBODY })),
        ("billBookingFee", person(May("billing.write", Its)), json!({ "not_charged_elsewhere": true })),
        ("waiveBookingFee", person(May("bookings.write", Its)), x),
        // The club is named in the path.
        ("readBillingSettings", May("billing.read", Named), none()),
        ("readBillingByItself", May("billing.read", Named), none()),
        ("decideBillingByItself", person(BillsAndSets(Named)), json!({ "bills": true })),
        ("pauseBillingByItself", Bills(Named), json!({ "action": "pause" })),
        ("changeBillingSettings", person(May("settings.manage", Named)), none()),
        ("listRunsToGoOn", Bills(Named), none()),
        ("chargeAgain", person(Bills(Named)), none()),
        ("setBillingPart", person(May("settings.manage", Named)), json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })),
    ]
}
