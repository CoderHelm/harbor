use chrono::{Days, Months};
use harbor::billing::provider::{About, Payout, PayoutLine};
use harbor::billing::runs;
use serde_json::{Value, json};
use uuid::Uuid;

use super::billing_help::{World, club, membership, missed, month};
use super::common::Browser;
use super::{Walk, id};

pub async fn walk(w: &mut Walk) {
    let town = club(w.app.clone(), "lines", &["good", "good", "declined", "timeout", "", "good", "stolen"]).await;
    settings(w, &town).await;
    splits(w, &town).await;
    let last_month = month().0 - Days::new(3);
    let fees = [missed(&town, 0, last_month, Some(700)).await, missed(&town, 1, last_month, Some(900)).await];
    // The first is from before Harbor began to charge, so a person decides about it.
    w.sql(&format!("UPDATE bookings.booking SET cancelled_at = now() - interval '3 days' WHERE id = '{}' RETURNING id::text", fees[0])).await;
    let began = "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from)";
    let began = w.sql(&format!("{began} VALUES (gen_random_uuid(), '{}', 'payments', 'here', now() - interval '1 day') RETURNING id::text", town.club)).await;
    w.does("billBookingFee", &[&fees[0].to_string()], json!({ "not_charged_elsewhere": true })).await;
    w.does("waiveBookingFee", &[&fees[1].to_string()], json!({ "reason": "The train was late" })).await;
    w.sql(&format!("DELETE FROM platform.run_by WHERE id = '{began}' RETURNING id::text")).await;
    month_of_bills(w, &town).await;
    accounts(w, &town).await;
    owed(w, &town).await;
    payouts(w, &town).await;
}

async fn settings(w: &mut Walk, town: &World) {
    let here = town.club.to_string();
    let plan = w.sql(&format!("SELECT plan_id::text FROM memberships.membership WHERE club_id = '{here}' LIMIT 1")).await;
    for part in [
        json!({ "account": { "code": "lessons", "name": "Lessons" } }),
        json!({ "tax_category": { "code": "sales", "name": "Sales tax" } }),
        json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 88_750, "starts_on": "2020-01-01" } }),
        json!({ "plan": { "plan_id": plan, "ledger_code": "lessons", "tax_category": "none" } }),
        json!({ "steps": [{ "after_days": 3, "action": "retry" }] }),
    ] {
        w.does("setBillingPart", &[&here], part).await;
    }
    let rate = w.sql(&format!("SELECT id::text FROM billing.tax_rate WHERE club_id = '{here}'")).await;
    w.does("setBillingPart", &[&here], json!({ "end_tax_rate": { "id": rate, "ends_on": "2020-02-01" } })).await;
    w.does("changeBillingSettings", &[&here], json!({ "approve_runs": true, "terms_days": 20 })).await;
}

async fn splits(w: &mut Walk, town: &World) {
    let company = id(&w.does("addCompany", &[], json!({ "name": "Quayside Books" })).await);
    let next = month().0 + Months::new(1);
    let part = |n: Uuid| json!({ "membership_id": n, "company_id": company, "amount_minor": 1_000, "starts_on": next });
    let split = async |w: &Walk| w.sql("SELECT id::text FROM billing.split ORDER BY id DESC LIMIT 1").await;
    let whose = membership(town, 0).await;
    w.does("splitBill", &[], part(whose)).await;
    let made = split(w).await;
    w.does("changeSplit", &[&made], json!({ "from": next + Months::new(1), "amount_minor": 2_000 })).await;
    let made = split(w).await;
    w.does("endSplit", &[&made], json!({ "ends_on": next + Months::new(3) - Days::new(1) })).await;
    let whose = membership(town, 1).await;
    w.does("splitBill", &[], part(whose)).await;
    let made = split(w).await;
    w.does("endSplit", &[&made], json!({})).await;
}

/// Asks for the bills of a month and works them out.
async fn look(w: &mut Walk, ask: &Value) -> String {
    let run = id(&w.does("previewBillingRun", &[], ask.clone()).await);
    runs::preview(&w.app, run.parse().unwrap()).await.unwrap();
    run
}

async fn month_of_bills(w: &mut Walk, town: &World) {
    let ask = json!({ "club_id": town.club, "month": month().0, "compare": false });
    let mut compare = ask.clone();
    compare["compare"] = json!(true);
    let run = look(w, &compare).await;
    w.does("compareBillingRun", &[&run], json!({ "file_name": "old.csv", "csv": "Member ID,Amount\nPlines0,100.00\n", "with_tax": false })).await;
    let run = look(w, &ask).await;
    w.does("changeBillingRun", &[&run], json!({ "action": "drop" })).await;

    let run = look(w, &ask).await;
    // Nobody approves the bills they worked out.
    let other = Browser::staff(&w.app, "second@example.com", &[("Administrator", None)]).await;
    let first = std::mem::replace(&mut w.admin, other);
    w.does("changeBillingRun", &[&run], json!({ "action": "approve" })).await;
    w.admin = first;
    for action in ["start", "pause", "resume"] {
        w.does("changeBillingRun", &[&run], json!({ "action": action })).await;
    }
    let last = w.last().await;
    assert!(runs::bill(&w.app, run.parse().unwrap(), None).await.unwrap());
    w.look("the bills of a month", last).await;
}

async fn accounts(w: &mut Walk, town: &World) {
    let someone = w.does("addPerson", &[], json!({ "first_name": "Priya", "last_name": "Shah" })).await;
    let made = w.does("openAccount", &[], json!({ "club_id": town.club, "person_id": id(&someone) })).await;
    w.does("changeAccount", &[&id(&made)], json!({ "collect": "invoice", "terms_days": 10 })).await;
    let (first, other) = (town.accounts[0].to_string(), town.accounts[1].to_string());
    let setup = id(&w.does("storePaymentMethod", &[&first], json!({ "kind": "card" })).await);
    w.does("pretendToStore", &[&setup], json!({ "behaves": "good" })).await;
    let methods = w.admin.get(&format!("/v1/billing/accounts/{first}")).await.body["methods"].clone();
    w.does("changePaymentMethod", &[&id(&methods[1])], json!({ "action": "use" })).await;
    w.does("changePaymentMethod", &[&id(&methods[0])], json!({ "action": "remove" })).await;

    w.does("giveCredit", &[&first], json!({ "amount_minor": 500, "reason": "Broken shower" })).await;
    let credit = w.sql("SELECT source_id::text FROM billing.ledger_txn WHERE kind = 'credit_given' ORDER BY id DESC LIMIT 1").await;
    let whose = membership(town, 0).await;
    w.does("sayWhatCreditWasFor", &[&credit], json!({ "membership_id": whose })).await;
    let card = w.does("sellGiftCard", &[], json!({ "account_id": first, "amount_minor": 5_000, "how": "cash" })).await;
    w.does("useGiftCard", &[&other], json!({ "code": card["code"] })).await;

    let bill = |amount: i64| json!({ "account_id": town.accounts[4], "lines": [{ "description": "Towel", "amount_minor": amount }] });
    let made = w.does("createInvoice", &[], bill(10_000)).await;
    w.does("creditInvoice", &[&id(&made)], json!({ "amount_minor": 500, "reason": "Torn" })).await;
    let made = w.does("createInvoice", &[], bill(6_000)).await;
    let today = harbor::billing::settings::today("America/New_York");
    let parts = json!({ "parts": [{ "due_on": today + Days::new(1), "amount_minor": 2_000 }, { "due_on": today + Days::new(30), "amount_minor": 4_000 }] });
    w.does("payInInstallments", &[&id(&made)], parts).await;

    let cash = w.does("takePayment", &[], json!({ "account_id": town.accounts[4], "amount_minor": 1_000, "how": "cash" })).await;
    let deposit = |amount: i64, payments: Value| json!({ "club_id": town.club, "kind": "cash", "amount_minor": amount, "received_on": today, "payment_ids": payments, "difference_reason": "Short" });
    w.does("recordDeposit", &[], deposit(900, json!([cash["id"]]))).await;
    let waiting = w.does("recordDeposit", &[], deposit(700, json!([]))).await;
    w.does("matchDeposit", &[&id(&waiting)], json!({ "account_id": town.accounts[4] })).await;

    let paid = w.sql(&format!("SELECT id::text FROM billing.payment WHERE account_id = '{other}' AND state = 'paid' LIMIT 1")).await;
    w.does("refundPayment", &[&paid], json!({ "amount_minor": 500, "reason": "Closed for a day" })).await;
    let open = town.last(3).await.0.to_string();
    w.does("askAboutPayment", &[&open], json!({})).await;
    w.sql(&format!("UPDATE billing.payment SET look = 'It was paid twice.' WHERE id = '{open}' RETURNING id::text")).await;
    w.does("markPaymentLookedAt", &[&open], json!({})).await;
}

async fn owed(w: &mut Walk, town: &World) {
    let debt = async |w: &Walk, n: usize| w.sql(&format!("SELECT id::text FROM billing.debt_case WHERE account_id = '{}'", town.accounts[n])).await;
    let (first, second) = (debt(w, 2).await, debt(w, 6).await);
    let soon = harbor::billing::settings::today("America/New_York") + Days::new(5);
    w.does("promiseToPay", &[&first], json!({ "on": soon, "note": "After payday" })).await;
    // A card is charged once a day.
    w.sql("UPDATE billing.payment SET tried_on = tried_on - 1 RETURNING id::text").await;
    w.does("chargeDebt", &[&first], json!({})).await;
    for (debt, approve) in [(first, true), (second, false)] {
        let asked = w.does("askToWriteOff", &[&debt], json!({ "reason": "Moved abroad" })).await;
        let asked = id(&asked["debt"]["write_off"]);
        // Nobody decides about what they asked for.
        let other = Browser::staff(&w.app, "second@example.com", &[]).await;
        let first = std::mem::replace(&mut w.admin, other);
        w.does("decideWriteOff", &[&asked], json!({ "approve": approve })).await;
        w.admin = first;
    }
}

async fn payouts(w: &mut Walk, town: &World) {
    let line = PayoutLine {
        line_ref: "1".into(),
        kind: "payment".into(),
        provider_ref: Some("demo_nobody".into()),
        payment_ref: None,
        gross_minor: 700,
        fee_minor: 0,
    };
    let payout = Payout { provider_ref: "po_lines".into(), arrived_on: month().0, net_minor: 700, currency: "USD".into(), lines: vec![line] };
    assert_eq!(town.notice(About::Payouts(vec![payout]), "lines").await, 200);
    let line = w.sql("SELECT l.id::text FROM billing.payout_line l JOIN billing.payout p ON p.id = l.payout_id WHERE p.provider_ref = 'po_lines'").await;
    w.does("settlePayoutLine", &[&line], json!({ "to": "differences", "note": "Asked the provider" })).await;
}
