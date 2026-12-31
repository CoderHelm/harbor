//! Somebody pays a part of a membership that moves to another club. From then on it is a bill of the new club, charged there.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, membership, month, on, world};
use chrono::{NaiveDate, NaiveTime};
use common::{actor, app};
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use sqlx::PgPool;
use uuid::Uuid;

async fn moves(from: &World, to: Uuid, day: NaiveDate) {
    let change = NewChange {
        on: Some(day),
        reason: "Moved house".into(),
        reason_id: None,
        waive: true,
        change: Wanted::TransferClub { club_id: to, price_minor: None, take_price: false, shown: None },
    };
    let mut tx = from.pool.begin().await.unwrap();
    make_at(&mut tx, &actor(), membership(from, 0).await, &change, month().0.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap()).and_utc()).await.unwrap();
    tx.commit().await.unwrap();
}

/// Each bill that has something for the membership: the club that made it, the club of the account it stands on, whether the other payer
/// has it, how much of it is for the membership, and the club whose provider account was asked for the money.
async fn bills(w: &World, id: Uuid) -> Vec<(String, String, bool, i64, Option<String>)> {
    let sql = "SELECT c.name, ac.name, a.person_id = $2, sum(l.net_minor + l.tax_minor)::bigint,
                 (SELECT min(pc.name) FROM billing.payment p JOIN billing.provider_account pa ON pa.id = p.provider_account_id JOIN platform.club pc ON pc.id = pa.club_id WHERE p.invoice_id = i.id)
               FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id JOIN platform.club c ON c.id = i.club_id JOIN billing.account a ON a.id = i.account_id JOIN platform.club ac ON ac.id = a.club_id
               WHERE l.membership_id = $1 AND i.kind = 'invoice' GROUP BY i.id, c.name, ac.name, a.person_id ORDER BY c.name, 3";
    let other: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap();
    sqlx::query_as(sql).bind(id).bind(other).fetch_all(&w.pool).await.unwrap()
}

async fn shared(w: &World) {
    let sql = "INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, $2, 5000, $3)";
    sqlx::query(sql).bind(membership(w, 0).await).bind(w.accounts[1]).bind(month().0).execute(&w.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_new_club_bills_the_other_payer_on_their_account_there(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    shared(&here).await;
    let id = membership(&here, 0).await;
    moves(&here, there.club, month().0).await;
    here.billed().await;
    there.billed().await;
    let (a, b) = ("Tidewater a".to_string(), "Tidewater b".to_string());
    let items: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT c.name, i.state, i.note FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id JOIN platform.club c ON c.id = r.club_id ORDER BY 1, 2",
    )
    .fetch_all(&here.pool)
    .await
    .unwrap();
    println!("run, state, note: {items:?}");
    let found = bills(&here, id).await;
    println!("made by, stands at, other payer, minor, charged at: {found:?}");
    assert!(found.iter().all(|x| x.0 == b && x.1 == b), "{found:?}");
    assert_eq!(found.iter().map(|x| (x.2, x.3)).collect::<Vec<_>>(), [(false, 7_900), (true, 5_000)]);
    assert!(found.iter().all(|x| x.4 != Some(a.clone())), "the old club's provider is asked for nothing: {found:?}");
    here.sound().await;
    there.sound().await;
}

/// The month is billed in two parts, one by each club. The fixed amount counts once for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_inside_a_month_takes_the_fixed_amount_once(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "good"]).await, club(app, "b", &["good"]).await);
    shared(&here).await;
    let id = membership(&here, 0).await;
    moves(&here, there.club, on(15)).await;
    here.billed().await;
    there.billed().await;
    let found = bills(&here, id).await;
    println!("made by, stands at, other payer, minor, charged at: {found:?}");
    assert!(found.iter().all(|x| x.0 == x.1), "{found:?}");
    let of = |other: bool| found.iter().filter(|x| x.2 == other).map(|x| x.3).sum::<i64>();
    assert_eq!((of(false) + of(true), of(true)), (12_900, 5_000), "{found:?}");
    here.sound().await;
    there.sound().await;
}
