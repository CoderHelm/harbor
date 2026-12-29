//! Whose debt keeps whom from checking in. The payer answers for everything, and whoever is covered by the membership only for that.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, account, member, owe_since, person, place};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

struct Home {
    p: Place,
    /// Of Ada, who pays.
    account: Uuid,
    /// Covers Ada, Leo and Mia.
    membership: Uuid,
    mia: Uuid,
}

/// What a line of a bill is for.
#[derive(Clone, Copy)]
enum For {
    Membership(Uuid),
    /// A fee for a class this person booked.
    Class(Uuid),
    Shop,
}

/// A family of three at a club that stops whoever owes anything.
async fn home(pool: PgPool) -> Home {
    let p = place(pool).await;
    let db = &p.app.pool;
    let mia = person(db, p.club, "Mia", "2016-05-04").await;
    let membership = member(db, p.ada, &[p.ada, p.leo, mia], p.club, p.plan, "active").await;
    let account = account(db, p.ada, p.club).await;
    limit(&p, Some(0)).await;
    Home { p, account, membership, mia }
}

async fn limit(p: &Place, minor: Option<i64>) {
    let sql = "INSERT INTO access.club_rule (club_id, owes_limit_minor) VALUES ($1, $2) ON CONFLICT (club_id) DO UPDATE SET owes_limit_minor = $2";
    sqlx::query(sql).bind(p.club).bind(minor).execute(&p.app.pool).await.unwrap();
}

/// A bill that was due so many days ago.
async fn bill(p: &Place, account: Uuid, days: i32, lines: &[(For, i64)]) -> Uuid {
    let (id, total) = (Uuid::now_v7(), lines.iter().map(|l| l.1).sum::<i64>());
    let mut tx = p.app.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    sqlx::query(
        "INSERT INTO billing.invoice (id, club_id, account_id, number, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, bill_to, bill_from, actor)
         SELECT $1, $2, $3, 1 + count(*), 'INV-', 'USD', $4, 0, $4, platform.today($2) - $5, platform.today($2) - $5, '{}', '{}', '{}' FROM billing.invoice",
    )
    .bind(id)
    .bind(p.club)
    .bind(account)
    .bind(total)
    .bind(days)
    .execute(&mut *tx)
    .await
    .unwrap();
    for (n, (what, minor)) in lines.iter().enumerate() {
        let (membership, person, key) = match what {
            For::Membership(m) => (Some(*m), None, None),
            For::Class(who) => (None, Some(*who), Some(format!("booking:{}", Uuid::now_v7()))),
            For::Shop => (None, None, None),
        };
        sqlx::query(
            "INSERT INTO billing.invoice_line (id, invoice_id, position, description, net_minor, tax_minor, tax_category, ledger_code, membership_id, person_id, once_key)
             VALUES ($1, $2, $3, 'Line', $4, 0, 'none', 'income', $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(n as i32 + 1)
        .bind(minor)
        .bind(membership)
        .bind(person)
        .bind(key)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    books(&mut tx, p.club, account, total).await;
    tx.commit().await.unwrap();
    id
}

async fn books(tx: &mut sqlx::PgConnection, club: Uuid, account: Uuid, minor: i64) {
    let txn = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.ledger_txn (id, club_id, kind, source_id) VALUES ($1, $2, 'invoice', $1)")
        .bind(txn)
        .bind(club)
        .execute(&mut *tx)
        .await
        .unwrap();
    for (code, whose, amount) in [("receivable", Some(account), minor), ("income", None, -minor)] {
        sqlx::query(
            "INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
             VALUES ($1, $2, $3, platform.today($3), $4, $5, $6, 'USD', '{}')",
        )
        .bind(Uuid::now_v7())
        .bind(txn)
        .bind(club)
        .bind(code)
        .bind(whose)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
}

async fn pay(p: &Place, account: Uuid, invoice: Uuid, minor: i64) {
    let mut tx = p.app.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind) VALUES ($1, $2, $3, 'balance')")
        .bind(Uuid::now_v7())
        .bind(invoice)
        .bind(minor)
        .execute(&mut *tx)
        .await
        .unwrap();
    books(&mut tx, p.club, account, -minor).await;
    tx.commit().await.unwrap();
}

/// What the desk is told when they stand there: the reason, and the amount of it.
async fn said(p: &Place, who: Uuid) -> String {
    let r = p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let decision = &r.body["decision"];
    match decision["reason"].as_str().unwrap() {
        "owes" => decision["words"].as_str().unwrap().split_whitespace().nth(1).unwrap().to_owned(),
        other => other.to_owned(),
    }
}

impl Home {
    /// Ada, Leo and Mia.
    async fn all(&self) -> [String; 3] {
        [said(&self.p, self.p.ada).await, said(&self.p, self.p.leo).await, said(&self.p, self.mia).await]
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_payer_bought_for_themselves_keeps_nobody_else_out(pool: PgPool) {
    let h = home(pool).await;
    assert_eq!(h.all().await, ["ok", "ok", "ok"]);
    let shop = bill(&h.p, h.account, 10, &[(For::Shop, 4_000)]).await;
    assert_eq!(h.all().await, ["40.00", "ok", "ok"]);
    let month = bill(&h.p, h.account, 9, &[(For::Membership(h.membership), 12_900)]).await;
    assert_eq!(h.all().await, ["169.00", "129.00", "129.00"]);
    pay(&h.p, h.account, month, 12_900).await;
    assert_eq!(h.all().await, ["40.00", "ok", "ok"]);
    pay(&h.p, h.account, shop, 4_000).await;
    assert_eq!(h.all().await, ["ok", "ok", "ok"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_paid_on_a_mixed_bill_is_for_the_membership_first(pool: PgPool) {
    let h = home(pool).await;
    // The towel stands above the membership, which changes nothing.
    let mixed = bill(&h.p, h.account, 10, &[(For::Shop, 4_000), (For::Membership(h.membership), 10_000)]).await;
    assert_eq!(h.all().await, ["140.00", "100.00", "100.00"]);
    pay(&h.p, h.account, mixed, 4_000).await;
    assert_eq!(h.all().await, ["100.00", "60.00", "60.00"]);
    pay(&h.p, h.account, mixed, 6_000).await;
    assert_eq!(h.all().await, ["40.00", "ok", "ok"]);
    // The bill itself is owed as before.
    assert_eq!(h.p.one::<i64>("SELECT open_minor FROM billing.invoice_standing").await, 4_000);
    pay(&h.p, h.account, mixed, 4_000).await;
    assert_eq!(h.all().await, ["ok", "ok", "ok"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_for_a_class_is_for_the_payer_and_whoever_booked_it(pool: PgPool) {
    let h = home(pool).await;
    bill(&h.p, h.account, 10, &[(For::Class(h.p.leo), 1_200), (For::Shop, 500)]).await;
    assert_eq!(h.all().await, ["17.00", "12.00", "ok"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_without_a_bill_is_for_the_payer_alone(pool: PgPool) {
    let h = home(pool).await;
    owe_since(&h.p.app.pool, h.account, 5_000, 10).await;
    assert_eq!(h.all().await, ["50.00", "ok", "ok"]);
    // An import that says what a balance is for is believed.
    for (membership, minor) in [(None, 700), (Some(h.membership), 900)] {
        let mut tx = h.p.app.pool.begin().await.unwrap();
        sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
        sqlx::query(
            "INSERT INTO billing.old_invoice (id, account_id, membership_id, issued_on, due_on, amount_minor, open_minor)
             VALUES ($1, $2, $3, current_date - 40, current_date - 30, $4, $4)",
        )
        .bind(Uuid::now_v7())
        .bind(h.account)
        .bind(membership)
        .bind(minor)
        .execute(&mut *tx)
        .await
        .unwrap();
        books(&mut tx, h.p.club, h.account, minor).await;
        tx.commit().await.unwrap();
    }
    assert_eq!(h.all().await, ["66.00", "9.00", "9.00"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_membership_that_is_paid_is_enough(pool: PgPool) {
    let h = home(pool).await;
    let db = &h.p.app.pool;
    let uma = person(db, h.p.club, "Uma", "1984-04-04").await;
    let other = member(db, uma, &[uma, h.p.leo], h.p.club, h.p.plan, "active").await;
    let of_uma = account(db, uma, h.p.club).await;
    bill(&h.p, h.account, 10, &[(For::Membership(h.membership), 10_000)]).await;
    assert_eq!(h.all().await, ["100.00", "ok", "100.00"]);

    // One that is frozen lets nobody in, so it does not stand in for the one that is owed.
    let state = "UPDATE memberships.membership SET state = $2 WHERE id = $1";
    sqlx::query(state).bind(other).bind("frozen").execute(db).await.unwrap();
    assert_eq!(said(&h.p, h.p.leo).await, "100.00");
    sqlx::query(state).bind(other).bind("active").execute(db).await.unwrap();

    // With both owed, the larger is said.
    bill(&h.p, of_uma, 10, &[(For::Membership(other), 3_000)]).await;
    assert_eq!(said(&h.p, h.p.leo).await, "100.00");
    // What Uma owes at the shop does not change that hers is paid.
    let paid = h.p.one::<Uuid>("SELECT id FROM billing.invoice ORDER BY number DESC LIMIT 1").await;
    pay(&h.p, of_uma, paid, 3_000).await;
    bill(&h.p, of_uma, 10, &[(For::Shop, 2_000)]).await;
    assert_eq!((said(&h.p, uma).await, said(&h.p, h.p.leo).await), ("20.00".into(), "ok".into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_limit_the_grace_and_the_steps_look_at_that_part_alone(pool: PgPool) {
    let h = home(pool).await;
    let db = &h.p.app.pool;
    // Within the days of grace nobody is stopped.
    let young = bill(&h.p, h.account, 2, &[(For::Membership(h.membership), 4_000)]).await;
    assert_eq!(h.all().await, ["ok", "ok", "ok"]);
    bill(&h.p, h.account, 10, &[(For::Shop, 4_000)]).await;
    // The payer is told all that is overdue, and the others nothing while theirs is in the days of grace.
    assert_eq!(h.all().await, ["80.00", "ok", "ok"]);
    pay(&h.p, h.account, young, 4_000).await;

    limit(&h.p, Some(5_000)).await;
    let month = bill(&h.p, h.account, 10, &[(For::Membership(h.membership), 4_000)]).await;
    assert_eq!(h.all().await, ["80.00", "ok", "ok"]);
    limit(&h.p, Some(3_999)).await;
    assert_eq!(h.all().await, ["80.00", "40.00", "40.00"]);

    // Without a limit, once the steps for a debt came to the door.
    limit(&h.p, None).await;
    assert_eq!(h.all().await, ["ok", "ok", "ok"]);
    let mut tx = db.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO billing.debt_step (id, club_id, after_days, action, place) VALUES ($1, $2, 5, 'block', 1)")
        .bind(Uuid::now_v7())
        .bind(h.p.club)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE billing.account SET blocked_since = current_date WHERE id = $1").bind(h.account).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(h.all().await, ["80.00", "40.00", "40.00"]);
    pay(&h.p, h.account, month, 4_000).await;
    assert_eq!(h.all().await, ["40.00", "ok", "ok"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_restriction_by_staff_is_not_about_money(pool: PgPool) {
    let h = home(pool).await;
    let block = json!({ "scope": ["enter"], "reason": "Took a towel" });
    assert_eq!(h.p.staff.send("POST", &format!("/v1/people/{}/blocks", h.p.leo), Some(block)).await.status, 201);
    assert_eq!(h.all().await, ["ok", "blocked", "ok"]);
}
