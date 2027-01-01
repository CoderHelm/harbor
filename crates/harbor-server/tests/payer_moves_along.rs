//! Somebody pays a part of a membership that moves to another club. From then on it is a bill of the new club, on their own account there.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, club, end_of, membership, month, on, world};
use chrono::{Days, Months, NaiveDate, NaiveTime};
use common::{actor, app, charged_elsewhere, folder, with_person};
use harbor::app::App;
use harbor::billing::debts;
use harbor::imports::run_folder;
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn moves(pool: &PgPool, id: Uuid, to: Uuid, day: NaiveDate) {
    let change = NewChange {
        on: Some(day),
        reason: "Moved house".into(),
        reason_id: None,
        waive: true,
        change: Wanted::TransferClub { club_id: to, price_minor: None, take_price: false, shown: None },
    };
    let mut tx = pool.begin().await.unwrap();
    make_at(&mut tx, &actor(), id, &change, month().0.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap()).and_utc()).await.unwrap();
    tx.commit().await.unwrap();
}

/// A bill that has something for the membership.
#[derive(sqlx::FromRow, Debug)]
struct Bill {
    made_by: String,
    stands_at: String,
    /// The payer who shares, and not the member.
    other: bool,
    minor: i64,
    /// The club whose provider account was asked for the money.
    charged_at: Option<String>,
}

async fn bills(w: &World, id: Uuid) -> Vec<Bill> {
    let sql = "SELECT c.name AS made_by, ac.name AS stands_at, a.person_id = $2 AS other, sum(l.net_minor + l.tax_minor)::bigint AS minor,
                 (SELECT min(pc.name) FROM billing.payment p JOIN billing.provider_account pa ON pa.id = p.provider_account_id JOIN platform.club pc ON pc.id = pa.club_id WHERE p.invoice_id = i.id) AS charged_at
               FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id JOIN platform.club c ON c.id = i.club_id JOIN billing.account a ON a.id = i.account_id JOIN platform.club ac ON ac.id = a.club_id
               WHERE l.membership_id = $1 AND i.kind = 'invoice' GROUP BY i.id, c.name, ac.name, a.person_id ORDER BY c.name, 3";
    sqlx::query_as(sql).bind(id).bind(other(w).await).fetch_all(&w.pool).await.unwrap()
}

/// The person who pays a part.
async fn other(w: &World) -> Uuid {
    sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap()
}

/// Somebody at the desk who sees memberships too.
async fn sees_memberships(w: &mut World) {
    w.desk = with_person(&w.app, &[EVERYTHING, &["memberships.read"]].concat()).await;
}

/// 50.00 of the 129.00 a month.
async fn shared(w: &World, id: Uuid) {
    let sql = "INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, $2, 5000, $3)";
    sqlx::query(sql).bind(id).bind(w.accounts[1]).bind(month().0).execute(&w.pool).await.unwrap();
}

/// Gives somebody a card of their own at a club.
async fn card(there: &World, person: Uuid, token: &str) {
    let sql = "INSERT INTO billing.account (id, person_id, club_id, currency) VALUES (gen_random_uuid(), $1, $2, 'USD') ON CONFLICT DO NOTHING";
    sqlx::query(sql).bind(person).bind(there.club).execute(&there.pool).await.unwrap();
    let sql = "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, last_four, is_default)
               SELECT gen_random_uuid(), id, 'demo', $3, 'card', 'Visa ending 4242', '4242', true FROM billing.account WHERE person_id = $1 AND club_id = $2";
    sqlx::query(sql).bind(person).bind(there.club).bind(token).execute(&there.pool).await.unwrap();
}

async fn accounts_of(w: &World, person: Uuid, club: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM billing.account WHERE person_id = $1 AND club_id = $2").bind(person).bind(club).fetch_one(&w.pool).await.unwrap()
}

fn parts(found: &[Bill], other: bool) -> i64 {
    found.iter().filter(|b| b.other == other).map(|b| b.minor).sum()
}

const A: &str = "Tidewater a";
const B: &str = "Tidewater b";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_new_club_bills_the_other_payer_on_their_account_there(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    moves(&here.pool, id, there.club, month().0).await;
    here.billed().await;
    there.billed().await;
    let found = bills(&here, id).await;
    assert!(found.iter().all(|b| b.made_by == B && b.stands_at == B), "{found:?}");
    assert_eq!((found.len(), parts(&found, false), parts(&found, true)), (2, 7_900, 5_000), "{found:?}");
    // Neither of them allowed the new club to charge a card, so nobody is asked for this money and none is copied.
    assert!(found.iter().all(|b| b.charged_at.is_none()), "{found:?}");
    let person = other(&here).await;
    let sql = "SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1 AND a.club_id = $2";
    let cards: i64 = sqlx::query_scalar(sql).bind(person).bind(there.club).fetch_one(&here.pool).await.unwrap();
    let sql =
        "SELECT count(*) FROM billing.debt_case d JOIN billing.account a ON a.id = d.account_id WHERE a.person_id = $1 AND a.club_id = $2 AND d.state = 'open'";
    let open: i64 = sqlx::query_scalar(sql).bind(person).bind(there.club).fetch_one(&here.pool).await.unwrap();
    assert_eq!((cards, open), (0, 1), "the bill is among the unpaid ones of the new club");
    here.sound().await;
    there.sound().await;
}

/// The month is billed in two parts, one by each club. The fixed amount counts once for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_inside_a_month_takes_the_fixed_amount_once(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    moves(&here.pool, id, there.club, on(15)).await;
    here.billed().await;
    there.billed().await;
    let found = bills(&here, id).await;
    assert!(found.iter().all(|b| b.made_by == b.stands_at), "{found:?}");
    assert_eq!((parts(&found, false), parts(&found, true)), (7_900, 5_000), "{found:?}");
    here.sound().await;
    there.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn there_and_back_in_a_month_still_takes_it_once(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    moves(&here.pool, id, there.club, on(10)).await;
    moves(&here.pool, id, here.club, on(20)).await;
    here.billed().await;
    there.billed().await;
    let found = bills(&here, id).await;
    assert!(found.iter().all(|b| b.made_by == b.stands_at), "{found:?}");
    assert_eq!((parts(&found, false), parts(&found, true)), (7_900, 5_000), "{found:?}");
    here.sound().await;
    there.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_they_have_at_the_new_club_is_charged_there(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    let member: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(here.accounts[0]).fetch_one(&here.pool).await.unwrap();
    // An import can name the card a membership is charged to. It belongs to the club the member leaves.
    let sql = "UPDATE memberships.membership SET payment_method_id = (SELECT id FROM billing.payment_method WHERE account_id = $2) WHERE id = $1";
    sqlx::query(sql).bind(id).bind(here.accounts[0]).execute(&here.pool).await.unwrap();
    card(&there, member, "tok_good_member_b").await;
    card(&there, other(&here).await, "tok_good_other_b").await;
    moves(&here.pool, id, there.club, month().0).await;
    there.billed().await;
    let found = bills(&here, id).await;
    assert_eq!((found.len(), parts(&found, false), parts(&found, true)), (2, 7_900, 5_000), "{found:?}");
    assert!(found.iter().all(|b| b.stands_at == B && b.charged_at.as_deref() == Some(B)), "{found:?}");
    // The two of this membership, and the one member the club had.
    assert_eq!(there.provider_took().await, 12_900 + 12_900);
    assert_eq!(here.provider_took().await, 0);
    there.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_open_bill_stays_at_the_old_club(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", ""]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    here.billed().await;
    // Their own membership and the part, with no card for either.
    assert_eq!(here.owes(1).await, 17_900);
    let next = end_of(month().0) + Days::new(1);
    moves(&here.pool, id, there.club, next).await;
    there.billed().await;
    let run = there.looked_at(next, false).await;
    there.say_start(run).await;
    assert!(harbor::billing::runs::bill(&common::program(&there.app).await, run, None).await.unwrap());
    assert_eq!(here.owes(1).await, 17_900, "nothing moves with the membership");
    let found = bills(&here, id).await;
    let of = |club: &str| found.iter().filter(|b| b.stands_at == club && b.other).map(|b| b.minor).collect::<Vec<_>>();
    assert_eq!((of(A), of(B)), (vec![5_000], vec![5_000]), "{found:?}");
    here.sound().await;
    there.sound().await;
}

/// Their only card is at the old club, which cannot charge it for another one. The amount stays owed at the new club until they have a card there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_at_the_old_club_pays_nothing_for_the_new_one(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app.clone(), "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    moves(&here.pool, id, there.club, month().0).await;
    here.billed().await;
    there.billed().await;
    let sql = "SELECT i.id, i.account_id FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id
               WHERE a.person_id = $2 AND EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = i.id AND membership_id = $1)";
    let (bill, account): (Uuid, Uuid) = sqlx::query_as(sql).bind(id).bind(other(&here).await).fetch_one(&here.pool).await.unwrap();
    let took = (here.provider_took().await, there.provider_took().await);

    let charge = |account: Uuid| json!({ "account_id": account, "invoice_id": bill, "amount_minor": 5_000, "how": "stored" });
    let r = there.ask("POST", "/v1/payments", charge(account)).await;
    assert_eq!((r.status, r.body["detail"].as_str()), (StatusCode::CONFLICT, Some("There is no way to pay on file.")));
    let r = there.ask("POST", "/v1/payments", charge(here.accounts[1])).await;
    assert!(r.status.is_client_error(), "the bill is not one of their account at the old club: {}", r.status);

    // All the steps about the debt come due.
    for days in [0, 3, 5, 7, 30] {
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&here.pool).await.unwrap();
        sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&here.pool).await.unwrap();
        for w in [&here, &there] {
            debts::daily(&common::program(&app).await, w.club).await.unwrap();
        }
    }
    assert_eq!((here.provider_took().await, there.provider_took().await), took, "nobody was charged for it");
    let list = there.get(&format!("/v1/billing/debts?club_id={}", there.club)).await;
    let debt = list["debts"].as_array().unwrap().iter().find(|d| d["account_id"] == json!(account)).unwrap();
    assert_eq!((&debt["open_minor"], &debt["ask_for_card"], debt["id"].is_null()), (&json!(5_000), &json!(true), false));
    assert_eq!(here.get(&format!("/v1/billing/debts?club_id={}", here.club)).await["count"], 0, "the old club has nothing to collect");
    here.sound().await;
    there.sound().await;
}

/// The old club billed the whole month before anybody knew of the move. It gives its days back to the member, and the amount stays taken.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_after_the_bill_asks_the_other_payer_for_nothing_more(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    here.billed().await;
    moves(&here.pool, id, there.club, on(25)).await;
    there.billed().await;
    let found = bills(&here, id).await;
    assert_eq!(parts(&found, true), 5_000, "{found:?}");
    assert!(found.iter().all(|b| b.made_by == b.stands_at), "{found:?}");
    there.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_memberships_keep_an_amount_each(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good", "good"]).await, club(app, "b", &["good"]).await);
    let ids = [membership(&here, 0).await, membership(&here, 2).await];
    for id in ids {
        shared(&here, id).await;
        moves(&here.pool, id, there.club, on(15)).await;
    }
    here.billed().await;
    there.billed().await;
    for id in ids {
        let found = bills(&here, id).await;
        assert_eq!((parts(&found, false), parts(&found, true)), (7_900, 5_000), "{found:?}");
    }
    assert_eq!(accounts_of(&here, other(&here).await, there.club).await, 1);
    there.sound().await;
}

/// What the page shows is what the run bills, and looking makes nobody an account.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn looking_at_the_next_bills_writes_nothing_and_is_right(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    moves(&here.pool, id, there.club, month().0).await;
    let person = other(&here).await;
    let seen = there.get(&format!("/v1/memberships/{id}/shares")).await;
    assert_eq!(accounts_of(&here, person, there.club).await, 0);
    let mut shown: Vec<(String, i64)> =
        seen["bills"][0]["payers"].as_array().unwrap().iter().map(|p| (p["payer"].as_str().unwrap().to_string(), p["total_minor"].as_i64().unwrap())).collect();
    shown.sort();
    assert_eq!(shown, [("Ada0 Mossa".to_string(), 7_900), ("Ada1 Mossa".to_string(), 5_000)]);
    there.billed().await;
    let found = bills(&here, id).await;
    assert_eq!((parts(&found, false), parts(&found, true)), (7_900, 5_000), "{found:?}");
    assert_eq!(accounts_of(&here, person, there.club).await, 1);
}

/// Two who need the same account at the same moment get the same one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_account_is_made_once_when_two_need_it(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    moves(&here.pool, id, there.club, month().0).await;
    let person = other(&here).await;
    let by_hand = json!({ "club_id": there.club, "person_id": person });
    let (run, _) = tokio::join!(there.looked(false), there.done("POST", "/v1/billing/accounts", by_hand));
    assert_eq!(accounts_of(&here, person, there.club).await, 1);
    there.say_start(run).await;
    assert!(harbor::billing::runs::bill(&common::program(&there.app).await, run, None).await.unwrap());
    assert_eq!(parts(&bills(&here, id).await, true), 5_000);
    there.sound().await;
}

/// A part still names the account of the club where it was agreed on, and the same person cannot pay two parts of the same days.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_pays_a_part_cannot_get_a_second_one_at_the_new_club(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    moves(&here.pool, id, there.club, month().0).await;
    let twice = json!({ "membership_id": id, "person_id": other(&here).await, "amount_minor": 1_000, "starts_on": end_of(month().0) + Days::new(1) });
    assert_eq!(there.ask("POST", "/v1/billing/splits", twice).await.status, 409);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_preview_of_a_move_says_who_has_no_way_to_pay_there(pool: PgPool) {
    let app = app(pool);
    let (mut here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    sees_memberships(&mut here).await;
    let path = format!("/v1/memberships/{id}/changes/preview");
    let wish = json!({ "reason": "Moved house", "kind": "transfer_club", "club_id": there.club });
    let seen = here.done("POST", &path, wish.clone()).await;
    assert_eq!(seen["no_way_to_pay"], "Ada0 Mossa and Ada1 Mossa have no way to pay at Tidewater b. Their bills wait until they add one.");
    card(&there, other(&here).await, "tok_good_other_b").await;
    let seen = here.done("POST", &path, wish).await;
    assert_eq!(seen["no_way_to_pay"], "Ada0 Mossa has no way to pay at Tidewater b. Their bill waits until they add one.");
}

/// 50.00 in one currency is not 50.00 in another.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fixed_amount_is_not_read_in_another_currency(pool: PgPool) {
    let app = app(pool);
    let (mut here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &[]).await);
    let id = membership(&here, 0).await;
    shared(&here, id).await;
    sees_memberships(&mut here).await;
    sqlx::query("UPDATE platform.club SET currency = 'EUR' WHERE id = $1").bind(there.club).execute(&there.pool).await.unwrap();
    let wish = json!({ "reason": "Moved house", "kind": "transfer_club", "club_id": there.club, "price_minor": 11_900 });
    let refused = here.ask("POST", &format!("/v1/memberships/{id}/changes/preview"), wish).await;
    assert_eq!((refused.status.as_u16(), refused.body["field"].as_str()), (422, Some("club_id")));
}

/// The files of two clubs that another system still runs. Ada is a member, and Ben, a member himself, pays a part of hers.
#[derive(Clone, Copy)]
struct Sent<'a> {
    b_is_in: &'a str,
    /// Club, price and currency of Ada's membership.
    ada: (&'a str, &'a str, &'a str),
    bens_price: &'a str,
    /// What Ben pays of Ada's, with its currency. With nothing, the files have no list of who shares.
    part: Option<&'a str>,
    /// Ben's last name, for a change that has nothing to do with money.
    ben: &'a str,
}

const BEFORE: Sent<'static> = Sent { b_is_in: "USD", ada: ("CA", "129.00", "USD"), bens_price: "129.00", part: Some("50.00,USD"), ben: "Reed" };

async fn sent(app: &App, s: Sent<'_>) -> Uuid {
    let (joined, billed) = (month().0 - Months::new(5), month().0 - Days::new(1));
    let row = |id: &str, club: &str, payer: &str, price: &str| format!("{id},L1,{club},{payer},active,{joined},{billed},{price}\n");
    let (ada, ben) = (format!("{},{}", s.ada.1, s.ada.2), format!("{},USD", s.bens_price));
    let mut files = folder(&[
        ("clubs", &format!("id,name,time_zone,currency,country\nCA,{A},America/New_York,USD,US\nCB,{B},America/New_York,{},US\n", s.b_is_in)),
        ("people", &format!("id,first_name,last_name,birth_date\nada,Ada,Moss,1980-02-03\nben,Ben,{},1980-02-03\n", s.ben)),
        ("plans", "id,name,billing_cadence\nL1,One Club,monthly\n"),
        (
            "memberships",
            &format!(
                "id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n{}{}",
                row("M1", s.ada.0, "ada", &ada),
                row("M2", "CA", "ben", &ben)
            ),
        ),
        ("membership_people", "id,membership_id,person_id\nP1,M1,ada\nP2,M2,ben\n"),
    ]);
    if let Some(part) = s.part {
        let rows = format!("id,membership_id,person_id,pays,amount,currency\nS1,M1,ben,amount,{part}\nS2,M1,ada,rest,,\n");
        files.insert("membership_payers.csv".into(), rows.into_bytes());
    }
    let done = run_folder(app, &files, "files", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    done.id
}

async fn named(pool: &PgPool, file: &str, number: &str) -> Uuid {
    let sql = "SELECT target_id FROM platform.import_record WHERE file = $1 AND source_key = $2";
    sqlx::query_scalar(sql).bind(file).bind(number).fetch_one(pool).await.unwrap()
}

/// Harbor takes both clubs over, and one of them bills its month.
async fn billed_by(app: App, club: Uuid) {
    let pool = app.pool.clone();
    sqlx::query("DELETE FROM platform.run_by").execute(&pool).await.unwrap();
    let desk = with_person(&app, EVERYTHING).await;
    let w = World { app, pool, desk, club, accounts: vec![] };
    w.set(json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })).await;
    w.billed().await;
    w.sound().await;
}

/// The second club bills its month. Ben or not, at that club or not, and how much of Ada's membership.
async fn billed_by_b(app: App) -> Vec<(bool, bool, i64)> {
    let pool = app.pool.clone();
    let there = named(&pool, "clubs", "CB").await;
    billed_by(app, there).await;
    let sql = "SELECT a.person_id = $2, a.club_id = $3, sum(l.net_minor + l.tax_minor)::bigint FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id JOIN billing.account a ON a.id = i.account_id
               WHERE l.membership_id = $1 GROUP BY 1, 2 ORDER BY 1";
    sqlx::query_as(sql).bind(named(&pool, "memberships", "M1").await).bind(named(&pool, "people", "ben").await).bind(there).fetch_all(&pool).await.unwrap()
}

/// The first files, while the other system goes on charging both clubs. What its next files change is followed then.
async fn brought(app: &App, before: Sent<'_>) {
    let batch = sent(app, before).await;
    assert_eq!(left_out(&app.pool, batch).await, Vec::<String>::new());
    charged_elsewhere(&app.pool, true).await;
}

/// The rows that an import did not load, and why.
async fn left_out(pool: &PgPool, batch: Uuid) -> Vec<String> {
    let sql = "SELECT concat_ws(' ', file, source_key, column_name) || ': ' || message FROM platform.import_problem WHERE batch_id = $1 AND severity = 'refused' ORDER BY id";
    sqlx::query_scalar(sql).bind(batch).fetch_all(pool).await.unwrap()
}

/// The next files say that a membership is at another club now. The part is sent as it was, so nothing about it is written anew.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_moves_a_membership_and_the_new_club_bills_both(pool: PgPool) {
    let app = app(pool.clone());
    brought(&app, BEFORE).await;
    let batch = sent(&app, Sent { ada: ("CB", "129.00", "USD"), ..BEFORE }).await;
    assert_eq!(left_out(&pool, batch).await, Vec::<String>::new());
    assert_eq!(billed_by_b(app).await, [(false, true, 7_900), (true, true, 5_000)]);
}

/// The next files do not say who shares, so nobody can tell what 50.00 is now. The row is listed, and the rest is loaded.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_cannot_move_a_fixed_amount_into_another_currency(pool: PgPool) {
    let app = app(pool.clone());
    let before = Sent { b_is_in: "EUR", ..BEFORE };
    brought(&app, before).await;
    let batch = sent(&app, Sent { ada: ("CB", "119.00", "EUR"), bens_price: "139.00", part: None, ..before }).await;
    let sql = "SELECT amount_minor, currency::text FROM memberships.membership_price_line WHERE membership_id = $1";
    let mut prices: Vec<(i64, String)> = Vec::new();
    for number in ["M1", "M2"] {
        prices.push(sqlx::query_as(sql).bind(named(&pool, "memberships", number).await).fetch_one(&pool).await.unwrap());
    }
    assert_eq!(prices, [(12_900, "USD".to_string()), (13_900, "USD".to_string())], "the first stays as it was, the second is loaded");
    let listed = left_out(&pool, batch).await;
    assert!(listed.iter().any(|l| l.starts_with("memberships M1 currency:") && l.contains("Send their part too")), "{listed:?}");
    assert!(!listed.iter().any(|l| l.contains(" M2 ")), "{listed:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_that_names_the_new_currency_of_a_part_moves_it(pool: PgPool) {
    let app = app(pool);
    let before = Sent { b_is_in: "EUR", ..BEFORE };
    brought(&app, before).await;
    let batch = sent(&app, Sent { ada: ("CB", "119.00", "EUR"), part: Some("40.00,EUR"), ..before }).await;
    assert_eq!(left_out(&app.pool, batch).await, Vec::<String>::new());
    assert_eq!(billed_by_b(app).await, [(false, true, 7_900), (true, true, 4_000)]);
}

/// All that a move would change of Ada's membership: its club, payer, price and part, and what was billed for it.
async fn all_of_it(pool: &PgPool) -> Vec<serde_json::Value> {
    let sql = "SELECT jsonb_build_object('club', m.club_id, 'account', m.account_id, 'billed', m.billed_through,
                 'prices', (SELECT jsonb_agg(jsonb_build_array(amount_minor, currency) ORDER BY id) FROM memberships.membership_price_line WHERE membership_id = m.id),
                 'parts', (SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM billing.split s WHERE membership_id = m.id),
                 'lines', (SELECT jsonb_agg(to_jsonb(l) ORDER BY id) FROM billing.invoice_line l WHERE membership_id = m.id))
               FROM memberships.membership m WHERE m.id = $1";
    sqlx::query_scalar(sql).bind(named(pool, "memberships", "M1").await).fetch_all(pool).await.unwrap()
}

/// Sends a move into another currency, with the part in it, and expects that only Ada's membership stays as it was. Gives back what was
/// not loaded.
async fn stays(app: &App, before: Sent<'_>) -> Vec<String> {
    let pool = &app.pool;
    let stood = all_of_it(pool).await;
    let batch = sent(app, Sent { ada: ("CB", "119.00", "EUR"), part: Some("40.00,EUR"), ben: "Reeds", ..before }).await;
    assert_eq!(all_of_it(pool).await, stood, "everything is as before");
    let sql = "SELECT last_name FROM people.person WHERE id = $1";
    let ben: String = sqlx::query_scalar(sql).bind(named(pool, "people", "ben").await).fetch_one(pool).await.unwrap();
    assert_eq!(ben, "Reeds", "the rest of the files is loaded");
    left_out(pool, batch).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_does_not_move_a_part_that_was_changed_here(pool: PgPool) {
    let app = app(pool.clone());
    let before = Sent { b_is_in: "EUR", ..BEFORE };
    brought(&app, before).await;
    let changed = "UPDATE billing.split SET amount_minor = 6000, version = version + 1 WHERE membership_id = $1 AND amount_minor IS NOT NULL";
    sqlx::query(changed).bind(named(&pool, "memberships", "M1").await).execute(&pool).await.unwrap();
    let listed = stays(&app, before).await;
    assert!(listed.iter().any(|l| l.starts_with("memberships M1 currency:") && l.contains("End their part in Harbor first")), "{listed:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_does_not_move_a_part_that_harbor_billed(pool: PgPool) {
    let app = app(pool.clone());
    let before = Sent { b_is_in: "EUR", ..BEFORE };
    brought(&app, before).await;
    billed_by(app.clone(), named(&pool, "clubs", "CA").await).await;
    let listed = stays(&app, before).await;
    assert!(!listed.iter().any(|l| l.starts_with("memberships ")), "what Harbor billed is passed over, and not refused: {listed:?}");
}

/// What an import did, in words.
async fn said(pool: &PgPool, batch: Uuid) -> String {
    let counts: serde_json::Value = sqlx::query_scalar("SELECT counts FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(pool).await.unwrap();
    let of: Vec<String> = counts
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            format!(
                "{}: new {} changed {} same {} kept {} held {} refused {} waiting {}",
                c["file"],
                c["created"],
                c["updated"],
                c["same"],
                c["kept"],
                c["held"],
                c["refused"],
                c["waiting"].as_array().map_or(0, Vec::len)
            )
        })
        .collect();
    format!("{of:#?}\nnot loaded {:#?}", left_out(pool, batch).await)
}

async fn runs_said(pool: &PgPool) -> String {
    let who: Vec<String> =
        sqlx::query_scalar("SELECT c.name || ' ' || area || ' ' || runner FROM platform.run_by r JOIN platform.club c ON c.id = r.club_id ORDER BY 1")
            .fetch_all(pool)
            .await
            .unwrap();
    let items: Vec<String> = sqlx::query_scalar("SELECT concat_ws(' ', c.name, r.period_start, r.state, i.state, i.note) FROM billing.run r JOIN platform.club c ON c.id = r.club_id LEFT JOIN billing.run_item i ON i.run_id = r.id ORDER BY 1").fetch_all(pool).await.unwrap();
    let at: Option<String> = sqlx::query_scalar("SELECT concat_ws(' ', c.name, m.state, m.billed_through, 'version', m.version) FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id JOIN platform.import_record i ON i.target_id = m.id AND i.file = 'memberships' AND i.source_key = 'M1'").fetch_optional(pool).await.unwrap();
    format!("who runs what {who:#?}\nruns {items:#?}\nM1 is at {at:?}")
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn why_the_move_was_not_billed(pool: PgPool) {
    let app = app(pool.clone());
    let first = sent(&app, BEFORE).await;
    let second = sent(&app, Sent { ada: ("CB", "129.00", "USD"), ..BEFORE }).await;
    let found = billed_by_b(app).await;
    panic!("FIRST {}\nSECOND {}\nBILLED {found:?}\n{}", said(&pool, first).await, said(&pool, second).await, runs_said(&pool).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn why_the_new_currency_was_not_billed(pool: PgPool) {
    let app = app(pool.clone());
    let before = Sent { b_is_in: "EUR", ..BEFORE };
    sent(&app, before).await;
    let second = sent(&app, Sent { ada: ("CB", "119.00", "EUR"), part: Some("40.00,EUR"), ..before }).await;
    panic!("SECOND {}\n{}", said(&pool, second).await, runs_said(&pool).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn why_the_part_without_a_currency_is_gone(pool: PgPool) {
    let app = app(pool.clone());
    let first = sent(&app, Sent { part: Some("50.00,"), ..BEFORE }).await;
    panic!("FIRST {}", said(&pool, first).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn why_what_harbor_billed_is_not_listed(pool: PgPool) {
    let app = app(pool.clone());
    let before = Sent { b_is_in: "EUR", ..BEFORE };
    sent(&app, before).await;
    billed_by(app.clone(), named(&pool, "clubs", "CA").await).await;
    let second = sent(&app, Sent { ada: ("CB", "119.00", "EUR"), part: Some("40.00,EUR"), ..before }).await;
    panic!("SECOND {}\n{}", said(&pool, second).await, runs_said(&pool).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn why_the_preview_was_invalid(pool: PgPool) {
    let app = app(pool);
    let (mut here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    let id = membership(&here, 0).await;
    sees_memberships(&mut here).await;
    let wish = json!({ "reason": "Moved house", "change": { "kind": "transfer_club", "club_id": there.club } });
    let said = here.ask("POST", &format!("/v1/memberships/{id}/changes/preview"), wish).await;
    panic!("PREVIEW {} {}", said.status, said.body);
}
