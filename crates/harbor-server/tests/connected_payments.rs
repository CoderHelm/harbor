//! Payments at a club whose current system still bills. That system takes the money, and nobody is charged twice for one debt.
#![allow(clippy::unwrap_used)]

mod common;

use common::front::nobody_knows_yet;
use common::payer::club;
use common::{A_NEW_KEY, actor, folder, program, someone, with_key};
use harbor::connected::command::due;
use harbor::imports::{Counts, run_folder};
use harbor_core::acting::faults::Fault;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

fn by_harbor(amount: i64) -> Vec<(String, i64)> {
    vec![("program".to_string(), amount)]
}

#[sqlx::test]
async fn a_debt_is_paid_there_once_and_its_own_run_charges_nobody_again(pool: PgPool) {
    let c = club(pool, false).await;
    let (key, body) = (Uuid::now_v7(), json!({ "account_id": c.account, "amount_minor": 8000, "how": "stored" }));
    let first = c.send(key, body.clone()).await;
    assert_eq!((first.status.as_u16(), &first.body["state"]), (202, &json!("done")), "{}", first.body);
    assert_eq!(c.send(key, body).await.body["id"], first.body["id"], "pressing twice is one payment");
    let again = c.pay(8000).await;
    assert_eq!((again.status.as_u16(), &again.body["type"]), (409, &json!("changed_meanwhile")), "{}", again.body);
    c.there("/payments/run", json!({})).await;
    assert_eq!(c.payments().await, by_harbor(8000));

    let here: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.payment").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(here, 0, "Harbor took nothing itself");
    let log: Vec<(String, Value)> = sqlx::query_as("SELECT action, after -> 'amount_minor' FROM platform.audit_log WHERE action LIKE 'pay.%' ORDER BY id")
        .fetch_all(&c.f.pool)
        .await
        .unwrap();
    let log: Vec<_> = log.iter().map(|(a, m)| (a.as_str(), m.as_i64().unwrap())).collect();
    assert_eq!(log, [("pay.asked", 8000), ("pay.done", 8000), ("pay.asked", 8000), ("pay.refused", 8000)]);
}

#[sqlx::test]
async fn a_payment_whose_answer_is_lost_is_found_and_never_asked_for_again(pool: PgPool) {
    let c = club(pool, false).await;
    c.next(Fault::AnswerLost).await;
    let first = c.pay(5000).await;
    assert_eq!((first.status.as_u16(), &first.body["state"]), (202, &json!("checking")), "{}", first.body);
    let other = c.pay(3000).await;
    assert_eq!((other.status.as_u16(), &other.body["type"]), (409, &json!("still_checking")), "another amount is the same payer: {}", other.body);
    assert!(c.switch().await.unwrap_err().contains("Ada Moss"));
    c.later(6).await;
    assert_eq!(c.request(&first).await["state"], "done");
    assert_eq!(c.switch().await, Ok(()));
    c.there("/payments/run", json!({})).await;
    assert_eq!(c.payments().await, [("program".to_string(), 5000), ("run".to_string(), 3000)]);
}

/// Whoever presses Switch hears at once whose payment is open, and no switch is begun that would only wait for it.
#[sqlx::test]
async fn a_switch_is_refused_at_once_while_a_payment_is_open(pool: PgPool) {
    let c = club(pool, false).await;
    let boss = someone(&c.f.app, &["settings.manage", "imports.run", "people.read", "billing.read", "billing.write", "memberships.read"]).await;
    let last: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch ORDER BY finished_at DESC LIMIT 1").fetch_one(&c.f.pool).await.unwrap();
    boss.send("POST", &format!("/v1/imports/{last}/nobody-shares"), Some(json!({ "name": "Rosa Hale" }))).await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM platform.move").fetch_one(&c.f.pool).await.unwrap();
    for gate in ["data", "billing", "payments", "staff", "back"] {
        let passed = boss.send("PUT", &format!("/v1/moves/{id}/gates/{gate}/pass"), Some(json!({ "reason": "This is only a test club." }))).await;
        assert_eq!(passed.status, 200, "{}", passed.body);
    }
    c.next(Fault::AnswerLost).await;
    assert_eq!(c.pay(8000).await.body["state"], "checking");
    for what in [json!({ "what": "club" }), json!({ "what": "people", "who": { "people": [c.f.ada] } })] {
        let no = boss.send("POST", &format!("/v1/moves/{id}/turns"), Some(what.clone())).await;
        assert_eq!(no.status, 409, "{what}: {}", no.body);
        assert!(no.body["detail"].as_str().unwrap().contains("request for Ada Moss has no confirmed result"), "{what}: {}", no.body);
    }
    let begun: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.move_turn").fetch_one(&c.f.pool).await.unwrap();
    let held: bool = sqlx::query_scalar("SELECT holding_until IS NOT NULL FROM platform.connected").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!((begun, held), (0, false), "nothing was begun, and nobody else has to wait");
    c.later(6).await;
    let yes = boss.send("POST", &format!("/v1/moves/{id}/turns"), Some(json!({ "what": "club" }))).await;
    assert_eq!(yes.status, 202, "{}", yes.body);
}

/// Somebody presses pay while the switch is being written. The payment waits for it, and then it is Harbor's.
#[sqlx::test]
async fn a_payment_pressed_in_the_middle_of_the_switch_is_never_sent_there(pool: PgPool) {
    let c = club(pool, false).await;
    let mut tx = c.f.pool.begin().await.unwrap();
    sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
    for area in ["people", "memberships", "payments", "classes", "access"] {
        sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES ($3, $1, $2, 'here') ON CONFLICT (club_id, area, activity_id) DO UPDATE SET runner = 'here'")
            .bind(c.f.club)
            .bind(area)
            .bind(Uuid::now_v7())
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let written = async {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        tx.commit().await.unwrap();
        std::time::Instant::now()
    };
    let paid = async {
        let reply = c.pay(8000).await;
        (reply, std::time::Instant::now())
    };
    let (written, (reply, answered)) = tokio::join!(written, paid);
    assert!(answered > written, "it was answered before anybody could know who decides: {} {}", reply.status, reply.body);
    assert_ne!(reply.status, 202, "{}", reply.body);
    assert_eq!(c.payments().await, [], "the other system was asked for nothing");
    let asked: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.command").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(asked, 0);
}

/// Harbor itself fails after the payment was sent. Nobody hears that nothing was done.
#[sqlx::test]
async fn a_failure_of_harbor_after_sending_is_never_told_as_nothing_done(pool: PgPool) {
    let c = club(pool, false).await;
    c.f.fail_after_sending().await;
    let key = Uuid::now_v7();
    let body = json!({ "account_id": c.account, "amount_minor": 8000, "how": "stored" });
    let first = c.send(key, body.clone()).await;
    nobody_knows_yet("a payment", &first);
    let same = c.send(key, body).await;
    assert_eq!((same.status.as_u16(), &same.body["state"]), (202, &json!("checking")), "{}", same.body);
    assert_eq!(c.pay(4000).await.body["type"], "still_checking", "another one has to wait");
}

#[sqlx::test]
async fn a_payment_that_never_arrived_waits_for_a_person(pool: PgPool) {
    let c = club(pool, false).await;
    c.next(Fault::LostOnTheWay).await;
    let first = c.pay(8000).await;
    c.later(30).await;
    let open = c.request(&first).await;
    assert_eq!(open["state"], "checking", "nobody says that no money was taken");
    assert!(open["by_hand"].as_str().unwrap().contains("Check there, and record the result"), "{open}");
    assert_eq!(c.payments().await, []);
    assert_eq!(c.settle(&c.person, &first, false).await.status, 200);
    assert_eq!(c.pay(8000).await.body["state"], "done");
}

#[sqlx::test]
async fn a_payment_that_is_there_twice_is_on_the_list_with_the_payer(pool: PgPool) {
    let c = club(pool, false).await;
    c.next(Fault::Twice).await;
    let first = c.pay(4000).await;
    assert_eq!(first.body["state"], "checking", "{}", first.body);
    assert_eq!(c.payments().await.len(), 2);
    let list = c.staff.get("/v1/requests?open=true").await.body;
    assert_eq!(list[0]["person"], "Ada Moss");
    assert!(list[0]["by_hand"].as_str().unwrap().contains("2 times"), "{list}");
    assert_eq!(c.settle(&c.person, &first, false).await.status, 409, "it is there");
    assert!(c.switch().await.unwrap_err().contains("Ada Moss"));
}

#[sqlx::test]
async fn a_bank_debit_is_open_until_the_bank_has_said_how_it_ended(pool: PgPool) {
    let c = club(pool, true).await;
    let first = c.pay(8000).await;
    assert_eq!(first.body["state"], "checking", "{}", first.body);
    c.later(3700).await;
    assert!(c.request(&first).await["by_hand"].as_str().unwrap().contains("bank"));
    assert!(c.switch().await.unwrap_err().contains("Ada Moss"));
    for done in [true, false] {
        let no = c.settle(&c.person, &first, done).await;
        assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("still_checking")), "nobody knows before the bank: {}", no.body);
    }
    let id = c.f.system().await.other.payments[0].id.clone();
    c.there("/payments/end", json!({ "id": id })).await;
    c.later(3700).await;
    assert_eq!(c.request(&first).await["state"], "done");
    assert_eq!(c.switch().await, Ok(()));
}

#[sqlx::test]
async fn a_debit_the_bank_returned_is_owed_again_and_ended_by_a_person(pool: PgPool) {
    let c = club(pool, true).await;
    let first = c.pay(8000).await;
    let id = c.f.system().await.other.payments[0].id.clone();
    c.there("/payments/end", json!({ "id": id, "returned": true })).await;
    c.later(3700).await;
    let open = c.request(&first).await;
    assert!(open["by_hand"].as_str().unwrap().contains("returned"), "{open}");
    let key = with_key(&c.f.app, &["billing.read", "billing.write", "desk.use"]).await.with("idempotency-key", A_NEW_KEY);
    for done in [true, false] {
        assert_eq!(c.settle(&key, &first, done).await.status, 403, "a key says nothing about money");
    }
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&c.f.pool).await.unwrap();
    assert_eq!(c.settle(&c.person, &first, false).await.body["type"], "prove_again");
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&c.f.pool).await.unwrap();
    assert_eq!(c.settle(&c.person, &first, true).await.status, 409, "it was taken back there");
    assert_eq!(c.settle(&c.person, &first, false).await.status, 200);
    assert_eq!(c.f.system().await.other.people["P1"].owes_minor, 8000);
    assert_eq!(c.pay(8000).await.status, 202, "it can be asked for again");
}

#[sqlx::test]
async fn a_slow_answer_that_still_comes_is_a_plain_yes(pool: PgPool) {
    let c = club(pool, false).await;
    c.next(Fault::Slow(2)).await;
    assert_eq!(c.pay(8000).await.body["state"], "done");
}

#[sqlx::test]
async fn money_that_harbor_cannot_write_there_is_refused(pool: PgPool) {
    let c = club(pool, false).await;
    for body in [
        json!({ "account_id": c.account, "amount_minor": 8000, "how": "cash" }),
        json!({ "account_id": c.account, "amount_minor": 8000, "how": "stored", "method_id": Uuid::now_v7() }),
    ] {
        let no = c.send(Uuid::now_v7(), body).await;
        assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("not_possible_there")), "{}", no.body);
    }
    c.next(Fault::Down).await;
    let down = c.pay(8000).await;
    assert_eq!((down.status.as_u16(), &down.body["detail"]), (503, &json!("This was not done. Please try again.")));
    assert_eq!(c.payments().await, []);
}

/// Another system says by itself whether the last payment has ended, and Harbor bills nobody before.
#[sqlx::test]
async fn the_other_system_fills_the_list_of_last_payments(pool: PgPool) {
    let c = club(pool, true).await;
    c.there("/payments/run", json!({})).await;
    let turn = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.move_turn (id, move_id, what, name, state, snapshot_key, started_by, switched_at) SELECT $1, id, 'club', 'All', 'switched', 'x', '{}', now() FROM platform.move",
    )
    .bind(turn)
    .execute(&c.f.pool)
    .await
    .unwrap();
    let open = async || sqlx::query_scalar::<_, bool>("SELECT platform.last_charge_open($1)").bind(c.account).fetch_one(&c.f.pool).await.unwrap();
    let who = [(c.f.ada, vec![c.account])];
    harbor::connected::debits::ask(&c.f.app, c.f.club, turn, &who).await.unwrap();
    assert!(open().await, "the bank has not collected it");

    let id = c.f.system().await.other.payments[0].id.clone();
    c.there("/payments/end", json!({ "id": id })).await;
    sqlx::query("UPDATE platform.last_charge SET said_at = said_at - interval '2 hours'").execute(&c.f.pool).await.unwrap();
    due(&program(&c.f.app).await).await.unwrap();
    assert!(!open().await);
    let said: Vec<String> =
        sqlx::query_scalar("SELECT actor ->> 'kind' FROM platform.audit_log WHERE action LIKE 'last_charge.%'").fetch_all(&c.f.pool).await.unwrap();
    assert_eq!(said, ["former", "former"]);

    // What a person said stands.
    sqlx::query("UPDATE platform.last_charge SET settled = false, said_by = '{\"kind\": \"staff\"}' WHERE ended_at IS NULL").execute(&c.f.pool).await.unwrap();
    harbor::connected::debits::ask(&c.f.app, c.f.club, turn, &who).await.unwrap();
    assert!(open().await);
}

/// Somebody says that nothing was taken, in the hour before Harbor looks again.
#[sqlx::test]
async fn harbor_looks_there_before_it_believes_that_nothing_was_taken(pool: PgPool) {
    let c = club(pool, true).await;
    c.next(Fault::AnswerLost).await;
    let first = c.pay(8000).await;
    c.f.pass(4).await;
    let no = c.settle(&c.person, &first, false).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("still_checking")), "the debit is on its way there: {}", no.body);
}

/// Payments are not passed on, and the other system still bills.
#[sqlx::test]
async fn money_in_the_hand_is_refused_wherever_the_other_system_bills(pool: PgPool) {
    let c = club(pool, false).await;
    let saved = c.f.save(1, &[]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let hand =
        |amount: i64, bill: Option<&Value>| json!({ "account_id": c.account, "amount_minor": amount, "how": "check", "reference": "1041", "invoice_id": bill });
    let no = c.send(Uuid::now_v7(), hand(8000, None)).await;
    let says = "Take this payment in your current system. It bills this person, and would charge the same amount again.";
    assert_eq!((no.status.as_u16(), &no.body["detail"]), (409, &json!(says)), "{}", no.body);

    let seen = c.person.get(&format!("/v1/billing/accounts?person_id={}", c.f.ada)).await.body;
    assert_eq!(seen[0]["takes_at_most_minor"], 0);
    assert_eq!(c.person.get(&format!("/v1/billing/matching?club_id={}", c.f.club)).await.body["billed_elsewhere"], true);
    let today = chrono::Utc::now().with_timezone(&harbor_core::zone::Zone::of_club("America/New_York")).date_naive();
    let deposit = json!({ "club_id": c.f.club, "kind": "check", "amount_minor": 8000, "received_on": today, "payment_ids": [] });
    let made = c.person.send("POST", "/v1/billing/deposits", Some(deposit)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let path = format!("/v1/billing/deposits/{}/match", made.body["id"].as_str().unwrap());
    let no = c.person.send("POST", &path, Some(json!({ "account_id": c.account }))).await;
    assert_eq!((no.status.as_u16(), &no.body["detail"]), (409, &json!(says)), "{}", no.body);
    let state: String = sqlx::query_scalar("SELECT state FROM billing.deposit").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(state, "waiting");

    // A gift card is Harbor's own bill: paid on the spot, or later.
    let card = |how: &str| json!({ "account_id": c.account, "amount_minor": 2500, "how": how });
    let sold = c.person.send("POST", "/v1/billing/gift-cards", Some(card("cash"))).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    let sold = c.person.send("POST", "/v1/billing/gift-cards", Some(card("bill"))).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice_standing WHERE open_minor > 0").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(c.send(Uuid::now_v7(), hand(2600, Some(&json!(bill)))).await.status, 409, "the rest would be for the other debt");
    assert_eq!(c.send(Uuid::now_v7(), hand(2500, Some(&json!(bill)))).await.status, 201);
}

/// A gift card is money too. It pays Harbor's own bill, and never the debt that the other system will charge for.
#[sqlx::test]
async fn a_gift_card_pays_only_what_is_owed_here(pool: PgPool) {
    let c = club(pool, false).await;
    let sold = async |how: &str, amount: i64| {
        let sold = c.person.send("POST", "/v1/billing/gift-cards", Some(json!({ "account_id": c.account, "amount_minor": amount, "how": how }))).await;
        assert_eq!(sold.status, 201, "{}", sold.body);
        sold.body["code"].clone()
    };
    c.owe(8000, true).await;
    let code = sold("cash", 9000).await;
    sold("bill", 2500).await;
    let open =
        async || sqlx::query_scalar::<_, i64>("SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.invoice_standing").fetch_one(&c.f.pool).await.unwrap();
    let used = async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.gift_card_move WHERE kind = 'used'").fetch_one(&c.f.pool).await.unwrap();
    let pay = async |amount: Option<i64>| {
        let body = json!({ "code": code, "amount_minor": amount });
        c.person.send("POST", &format!("/v1/billing/accounts/{}/gift-card", c.account), Some(body)).await
    };
    for too_much in [None, Some(2600)] {
        let no = pay(too_much).await;
        assert_eq!(no.status, 409, "{too_much:?}: {}", no.body);
        assert!(no.body["detail"].as_str().unwrap().contains("one payment for each debt here: 25.00 USD"), "{}", no.body);
    }
    assert_eq!((open().await, used().await), (2500, 0), "nothing went off the card");
    let yes = pay(Some(2500)).await;
    assert_eq!((yes.status.as_u16(), &yes.body["used_minor"]), (200, &json!(2500)), "{}", yes.body);
    assert_eq!(open().await, 0, "the bill made here is paid, and not the debt over there");
}

/// Harbor's own bills with nothing open, at a club whose current system takes the money: each says why, and nothing is taken.
#[sqlx::test]
async fn cash_for_a_bill_with_nothing_open_reads_why(pool: PgPool) {
    let c = club(pool, false).await;
    let mut bills: Vec<Uuid> = Vec::new();
    for _ in 0..4 {
        let sold = json!({ "account_id": c.account, "amount_minor": 2500, "how": "bill" });
        let sold = c.person.send("POST", "/v1/billing/gift-cards", Some(sold)).await;
        assert_eq!(sold.status, 201, "{}", sold.body);
        bills.push(
            sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1 AND kind = 'invoice' AND id <> ALL ($2)")
                .bind(c.account)
                .bind(&bills)
                .fetch_one(&c.f.pool)
                .await
                .unwrap(),
        );
    }
    let cash = async |bill: Uuid, amount: i64| {
        let body = json!({ "account_id": c.account, "amount_minor": amount, "how": "cash", "invoice_id": bill, "again": true });
        let r = c.send(Uuid::now_v7(), body).await;
        (r.status.as_u16(), r.body["detail"].as_str().unwrap_or_default().to_string())
    };
    let [written_off, paid, taken_off, open] = bills[..] else { panic!("four bills") };
    sqlx::query("INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id) VALUES (gen_random_uuid(), $1, 2500, 'write_off', $1)")
        .bind(written_off)
        .execute(&c.f.pool)
        .await
        .unwrap();
    assert_eq!(cash(paid, 2500).await.0, 201);
    let credit = json!({ "reason": "Sold by mistake" });
    let r = c.person.send("POST", &format!("/v1/invoices/{taken_off}/credit"), Some(credit)).await;
    assert!(r.status.is_success(), "{}", r.body);
    for (bill, why) in [
        (written_off, "Nothing was taken. This bill was written off, so nothing is open on it. Your current system takes what this person owes."),
        (paid, "This bill has been paid already. Nothing was taken."),
        (taken_off, "Nothing was taken. All of this bill was taken off, so nothing is open on it."),
    ] {
        assert_eq!(cash(bill, 2500).await, (409, why.to_string()));
    }
    // The open one takes what it has open and not a cent more.
    assert_eq!(cash(open, 2501).await.0, 409);
    assert_eq!(cash(open, 2500).await.0, 201);
    let taken: i64 =
        sqlx::query_scalar("SELECT sum(amount_minor)::bigint FROM billing.payment WHERE account_id = $1").bind(c.account).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(taken, 5000);
    let wrong: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.club c, billing.mend_open(c.id)").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(wrong, 0);
}

/// The answer is lost, somebody looks and finds nothing, and it arrives beside the one that was asked for again.
#[sqlx::test]
async fn a_payment_that_arrives_after_it_was_called_not_done_is_shown_to_a_person(pool: PgPool) {
    let c = club(pool, false).await;
    c.there("/people/owes", json!({ "person": "P1", "amount_minor": 16_000 })).await;
    c.next(Fault::Late(3000)).await;
    let first = c.pay(8000).await;
    c.later(30).await;
    assert_eq!(c.settle(&c.person, &first, false).await.status, 200);
    assert_eq!(c.pay(8000).await.body["state"], "done");
    c.later(3000).await;
    assert_eq!(c.payments().await.len(), 2);
    let open = c.request(&first).await;
    assert!(open["state"] == "checking" && open["by_hand"].as_str().unwrap().contains("after it was recorded as not done"), "{open}");
    assert_eq!(c.staff.get("/v1/requests?open=true").await.body[0]["person"], "Ada Moss");
    assert!(c.switch().await.unwrap_err().contains("Ada Moss"));
    // One was given back there.
    assert_eq!(c.settle(&c.person, &first, false).await.status, 200);
    c.later(4000).await;
    assert_eq!(c.request(&first).await["state"], "refused", "nobody is asked twice about the same one");
}

/// Money for what came over from the other system is taken there. What Harbor sold is paid here.
#[sqlx::test]
async fn the_front_desk_takes_no_cash_for_a_debt_of_the_other_system(pool: PgPool) {
    let c = club(pool, false).await;
    sqlx::query("INSERT INTO desk.club_pay_method (club_id, method) VALUES ($1, 'cash'), ($1, 'check') ON CONFLICT DO NOTHING")
        .bind(c.f.club)
        .execute(&c.f.pool)
        .await
        .unwrap();
    let take = async |how: &str, amount: i64| {
        let body = json!({ "club_id": c.f.club, "person_id": c.f.ada, "payments": [{ "method": how, "amount_minor": amount, "reference": "1042" }] });
        c.person.send("POST", "/v1/desk/payments", Some(body)).await
    };
    c.owe(12_900, true).await;
    let no = take("cash", 12_900).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("not_possible_there")), "{}", no.body);
    c.owe(700, false).await;
    assert_eq!(take("cash", 701).await.status, 409);
    let paid = take("check", 700).await;
    assert_eq!(paid.status, 201, "{}", paid.body);

    // A bill of Harbor's own is what the money pays, and not what is owed there.
    let card = json!({ "account_id": c.account, "amount_minor": 2500, "how": "bill" });
    let sold = c.person.send("POST", "/v1/billing/gift-cards", Some(card)).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    c.owe(300, false).await;
    let both = take("check", 2800).await;
    assert_eq!(both.status, 409, "{}", both.body);
    assert!(both.body["detail"].as_str().unwrap().contains("25.00, 3.00 USD"), "{}", both.body);
    assert_eq!(take("check", 2500).await.status, 201);
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.invoice_standing WHERE open_minor > 0").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(open, 0);
    assert_eq!(take("check", 300).await.status, 201);
    assert_eq!(take("check", 1).await.status, 409, "the rest is owed there");
}

/// Staff who name a bill pay that one. Without a name the one that is due first is paid, and in neither case what is owed there.
#[sqlx::test]
async fn the_front_desk_pays_the_bill_that_staff_name_and_otherwise_the_first(pool: PgPool) {
    let c = club(pool, false).await;
    sqlx::query("INSERT INTO desk.club_pay_method (club_id, method) VALUES ($1, 'cash') ON CONFLICT DO NOTHING")
        .bind(c.f.club)
        .execute(&c.f.pool)
        .await
        .unwrap();
    // Cash goes into a drawer that somebody opened.
    let desk: Uuid = sqlx::query_scalar("INSERT INTO access.point (id, club_id, name, kind) VALUES ($1, $2, 'Front desk', 'desk') RETURNING id")
        .bind(Uuid::now_v7())
        .bind(c.f.club)
        .fetch_one(&c.f.pool)
        .await
        .unwrap();
    let drawer = c.person.send("POST", "/v1/desk/drawers", Some(json!({ "point_id": desk, "float_minor": 0 }))).await;
    assert_eq!(drawer.status, 201, "{}", drawer.body);
    c.owe(12_900, true).await;
    for _ in 0..3 {
        let card = json!({ "account_id": c.account, "amount_minor": 2500, "how": "bill" });
        let sold = c.person.send("POST", "/v1/billing/gift-cards", Some(card)).await;
        assert_eq!(sold.status, 201, "{}", sold.body);
    }
    let bills: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.invoice_standing WHERE account_id = $1 AND open_minor > 0 ORDER BY due_on, number")
        .bind(c.account)
        .fetch_all(&c.f.pool)
        .await
        .unwrap();
    let take = async |amount: i64, bill: Option<Uuid>| {
        let cash = [json!({ "method": "cash", "amount_minor": amount })];
        let body = json!({ "club_id": c.f.club, "person_id": c.f.ada, "point_id": desk, "payments": cash, "invoice_id": bill, "again": true });
        c.person.send("POST", "/v1/desk/payments", Some(body)).await
    };
    let open = async || {
        let mut open: Vec<i64> = Vec::new();
        for bill in &bills {
            open.push(sqlx::query_scalar("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(bill).fetch_one(&c.f.pool).await.unwrap());
        }
        open
    };
    assert_eq!(open().await, [2500, 2500, 2500]);
    let no = take(2501, Some(bills[2])).await;
    assert_eq!((no.status.as_u16(), open().await), (422, vec![2500, 2500, 2500]), "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("This bill has 25.00 USD open"), "{}", no.body);
    let named = take(2500, Some(bills[2])).await;
    assert_eq!((named.status.as_u16(), open().await), (201, vec![2500, 2500, 0]), "{}", named.body);
    let first = take(2500, None).await;
    assert_eq!((first.status.as_u16(), open().await), (201, vec![0, 2500, 0]), "{}", first.body);
    let paid_again = take(2500, Some(bills[2])).await;
    assert_eq!((paid_again.status.as_u16(), open().await), (409, vec![0, 2500, 0]), "{}", paid_again.body);
    assert!(paid_again.body["detail"].as_str().unwrap().contains("has been paid already"), "{}", paid_again.body);
    let there: i64 =
        sqlx::query_scalar("SELECT amount_minor FROM billing.opening_balance WHERE account_id = $1").bind(c.account).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(there, 12_900);
    let owed: i64 = sqlx::query_scalar("SELECT sum(amount_minor)::bigint FROM billing.ledger_entry WHERE account_id = $1 AND ledger_code = 'receivable'")
        .bind(c.account)
        .fetch_one(&c.f.pool)
        .await
        .unwrap();
    assert_eq!(owed, 12_900 + 2500, "what is owed there stays owed");
}

/// A later export with another price for Ada. What it says of her membership, what waits for a person, and what she pays after it.
async fn exported(c: &common::payer::Club, price: &str) -> (Counts, Vec<i64>) {
    let memberships = format!(
        "id,payer_person_id,club_id,plan_id,state,starts_on,amount,currency,billed_through\nM1,P1,C1,monthly,active,2024-01-01,{price},USD,2030-05-31\n"
    );
    let files = [
        ("plans", "id,name,billing_cadence\nmonthly,One Club,monthly\n"),
        ("memberships", memberships.as_str()),
        ("membership_people", "id,membership_id,person_id,role\nX1,M1,P1,holder\n"),
    ];
    let done = run_folder(&c.f.app, &folder(&files), "export", true, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let pays = sqlx::query_scalar("SELECT l.amount_minor FROM memberships.membership_price_line l JOIN memberships.membership m ON m.id = l.membership_id WHERE m.club_id = $1 ORDER BY l.id")
        .bind(c.f.club)
        .fetch_all(&c.f.pool)
        .await
        .unwrap();
    (done.counts.into_iter().find(|c| c.file == "memberships").unwrap(), pays)
}

#[sqlx::test]
async fn a_price_from_there_is_followed_while_that_system_bills_and_asked_about_once_harbor_does(pool: PgPool) {
    let c = club(pool, false).await;
    let connected = async || sqlx::query_scalar::<_, Vec<String>>("SELECT areas FROM platform.connected").fetch_one(&c.f.pool).await.unwrap();
    let (said, pays) = exported(&c, "95.00").await;
    assert_eq!((said.waiting.len(), said.refused, pays), (0, 0, vec![9500]), "the other system sets the price, so nobody is asked");

    sqlx::raw_sql("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'payments'").execute(&c.f.pool).await.unwrap();
    assert_eq!(connected().await, ["payments"], "the club is still connected");
    let (said, pays) = exported(&c, "110.00").await;
    assert_eq!((said.waiting.len(), said.refused, pays), (1, 1, vec![9500]), "Harbor would charge it, so a person says yes first");
    assert_eq!((said.waiting[0].number.as_str(), said.waiting[0].person.as_str()), ("M1", "Ada Moss"));
}
