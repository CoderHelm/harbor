use harbor::billing::provider::{About, Outcome, Payout, PayoutLine};
use serde_json::{Value, json};

use super::adyen_help::{Fake, files, moved};
use super::billing_help::{club, month, paid};
use super::walk_moves::taken_on;
use super::{Walk, id};

const PRICE: i64 = 12_900;

/// The steps here. They have a database of their own, since the club that moves comes with one.
pub const STEPS: &[&str] = &[
    "makePayLink",
    "pretendToPay",
    "sayWhatOldPaymentWasFor",
    "changeProving",
    "fixStoredMethods",
    "readStoredFile",
    "makeMethodLinks",
    "openMethodLink",
    "acceptSwitchExceptions",
    "withdrawSwitchException",
    "settleUnseenCharges",
    "takeOnOldPayment",
    "addTerminal",
    "payAtTerminal",
    "foundPaymentAtProvider",
    "cancelPayment",
    "letGoOfPayment",
    "decideOnFailure",
    "removeTerminal",
];

pub async fn walk(w: &mut Walk) {
    by_itself(w).await;
    paying_by_link(w).await;
    moving(w).await;
}

/// What Harbor does with payments without anybody asking. Each line has the club, the amount and the reason.
async fn by_itself(w: &mut Walk) {
    let last = w.last().await;
    let town = club(w.app.clone(), "own", &["pending", "pending"]).await;
    // One was declined before Harbor kept why, so its next bill waits. Of the other nobody hears.
    let ask = json!({ "account_id": town.accounts[0], "amount_minor": PRICE, "how": "stored", "more_than_owed": true });
    town.done("POST", "/v1/payments", ask).await;
    let first = town.last(0).await.0;
    let provider_ref = format!("demo_{}", first.simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: "12 raw:51".into(), text: "Not enough money.".into() };
    town.notice(About::Charge { reference: Some(first), provider_ref, outcome }, "no").await;
    w.sql("DELETE FROM billing.payment_failure RETURNING id::text").await;
    town.billed().await;
    harbor::db::migrate(&w.app.pool).await.unwrap();
    let second = town.last(1).await.0;
    w.sql("UPDATE billing.payment SET created_at = created_at - interval '11 days' WHERE state = 'pending' RETURNING id::text").await;
    harbor::billing::daily(&w.app).await;
    let line = PayoutLine {
        line_ref: "1".into(),
        kind: "payment".into(),
        provider_ref: Some(format!("demo_{}", second.simple())),
        payment_ref: None,
        gross_minor: PRICE,
        fee_minor: 0,
    };
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: PRICE, currency: "USD".into(), lines: vec![line] };
    town.notice(About::Payouts(vec![payout]), "payout").await;
    town.notice(paid(second, PRICE), "paid").await;
    w.look("what Harbor does by itself", last).await;
    for action in ["bill.not_charged", "payment_failure.read", "payment.marked", "payout_line.placed"] {
        let lines = town.lines(action).await;
        assert!(lines.iter().any(|l| l.0 == PRICE && !l.1.is_empty()), "{action}: {lines:?}");
    }
    assert_eq!(town.lines("payments.left_there").await.len(), 1);
}

/// What a link is opened with.
fn secret(url: &Value) -> String {
    url.as_str().and_then(|u| u.split_once('#')).map_or(String::new(), |u| u.1.into())
}

async fn paying_by_link(w: &mut Walk) {
    let town = club(w.app.clone(), "pay", &["declined"]).await;
    town.billed().await;
    let account = town.accounts[0].to_string();
    let link = w.does("makePayLink", &[&account], json!({ "kind": "card" })).await;
    w.does("openMethodLink", &[], json!({ "secret": secret(&link["url"]) })).await;
    let page = town.last(0).await.0.to_string();
    w.does("pretendToPay", &[&page], json!({ "paid": true })).await;

    let began = "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from)";
    w.sql(&format!("{began} VALUES (gen_random_uuid(), '{}', 'payments', 'here', now() - interval '1 hour') RETURNING id::text", town.club)).await;
    let paid = "INSERT INTO billing.old_payment (id, account_id, paid_on, kind, cause, result, amount_minor, provider, payment_ref, heard_by, taken_at)";
    let old = w
        .sql(&format!(
            "{paid} VALUES (gen_random_uuid(), '{account}', current_date, 'card', 'recurring', 'paid', 12900, 'demo', 'old', 'notice', now()) RETURNING id::text"
        ))
        .await;
    w.does("sayWhatOldPaymentWasFor", &[&old], json!({ "days": [], "reason": "They bought a towel" })).await;
}

async fn moving(w: &mut Walk) {
    let mut f = files(3);
    // The old system has a number of its own for the third card.
    f[4].1 = f[4].1.replace("adyen,TOK3,", "adyen,agreement 3,");
    f.push(("balances", format!("id,person_id,club_id,amount,currency,as_of\nB1,P1,C1,90.00,USD,{}\n", month().0)));
    let m = moved(w.app.clone(), f, 3).await;
    let here = m.club.to_string();

    for action in ["start", "stop", "carry_on"] {
        w.does("changeProving", &[&here], json!({ "action": action })).await;
    }
    let last = w.last().await;
    let run = w.sql("SELECT id::text FROM billing.proof_run WHERE state = 'running'").await;
    assert!(harbor::moving_payments::proving::go_on(&w.app, run.parse().unwrap(), None).await.unwrap());
    w.look("the end of a check", last).await;
    w.does("fixStoredMethods", &[&here], json!({})).await;

    let stored = "status,shopperReference,recurringDetailReference,expiryMonth,expiryYear,cardSummary,paymentMethodVariant,echodata,statusMessage,networkTxReferenceStatus\n\
         Success,SHOP2,TOK2,12,2039,1002,visa,T2,,Provided\n";
    w.sends("readStoredFile", "POST", &format!("/v1/clubs/{here}/moving/stored-file?provider=adyen&save=true"), "text/csv", stored.into()).await;
    let made = w.does("makeMethodLinks", &[&here], json!({ "account_ids": [m.account(2).await], "kind": "card" })).await;
    let secret = secret(&made[0]["url"]);
    let words = m.done("POST", "/v1/method-links/read", json!({ "secret": secret })).await["words"]["version"].clone();
    w.does("openMethodLink", &[], json!({ "secret": secret, "agreed": words })).await;

    // Nothing was heard of what the old system charges, and somebody lets it move all the same.
    w.sql("DELETE FROM billing.provider_notice RETURNING notice_id").await;
    let accept = json!({ "note": "We compare the payouts", "accept": [{ "problem": "old_charges_unseen" }] });
    let made = w.does("acceptSwitchExceptions", &[&here], accept).await;
    w.does("withdrawSwitchException", &[&id(&made[0])], json!({})).await;
    let open = m.get(&m.at("moving/open")).await;
    let made = w.does("acceptSwitchExceptions", &[&here], json!({ "note": "We compare the payouts", "accept": taken_on(&open) })).await;
    let unseen = made.as_array().into_iter().flatten().find(|e| e["problem"] == "old_charges_unseen").cloned().unwrap_or_default();
    let moved = m.take_over().await;
    assert!(moved.status.is_success(), "{}", moved.body);
    w.does("settleUnseenCharges", &[&id(&unseen)], json!({ "reason": "It is turned off for good" })).await;
    let old = m.get(&m.at("moving/payments")).await["payments"][0]["id"].as_str().unwrap().to_string();
    w.does("takeOnOldPayment", &[&old], json!({})).await;

    at_the_reader(w, &m.account(1).await.to_string(), &here, &m.provider.to_string(), &m.fake).await;
}

/// One payment works, and one gets no answer.
async fn at_the_reader(w: &mut Walk, account: &str, here: &str, provider: &str, fake: &Fake) {
    let reader = json!({ "provider_account_id": provider, "device": "V400m-324688179", "name": "Front desk" });
    let reader = id(&w.does("addTerminal", &[here], reader).await);
    let pay = json!({ "account_id": account, "amount_minor": 4_000 });
    w.does("payAtTerminal", &[&reader], pay.clone()).await;
    fake.books.lock().unwrap().terminal_away = true;
    // The first was an hour ago, so nobody takes the second for the same one.
    w.sql("UPDATE billing.payment SET created_at = created_at - interval '1 hour', settled_at = settled_at - interval '1 hour' RETURNING id::text").await;
    let payment = id(&w.does("payAtTerminal", &[&reader], pay).await);
    for number in [json!("DESK1"), Value::Null] {
        w.does("foundPaymentAtProvider", &[&payment], json!({ "provider_ref": number, "reason": "In their list of payments" })).await;
    }
    w.does("cancelPayment", &[&payment], json!({})).await;
    w.sql(&format!("UPDATE billing.payment SET created_at = created_at - interval '50 hours' WHERE id = '{payment}' RETURNING id::text")).await;
    let go = json!({ "looked_there": true, "no_answer": true, "reason": "Not in their list of payments" });
    w.does("letGoOfPayment", &[&payment], go).await;
    w.does("decideOnFailure", &[&payment], json!({ "action": "allow", "reason": "It was never taken" })).await;
    w.does("removeTerminal", &[&reader], json!({})).await;
}
