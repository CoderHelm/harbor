//! A payer at a club whose current system still bills.

use harbor::connected::command::due;
use harbor_core::acting::Call;
use harbor_core::acting::faults::{Fault, Other};
use harbor_core::acting::pretend::{Person, System};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::front::{Front, followed_with};
use super::{Client, Reply, program, someone, with_person};

pub struct Club {
    pub f: Front,
    pub staff: Client,
    /// Signed in a moment ago.
    pub person: Client,
    pub account: Uuid,
}

/// Ada owes 80.00 there.
pub async fn club(pool: PgPool, by_bank: bool) -> Club {
    let f = followed_with(
        pool,
        &[
            ("plans", "id,name,billing_cadence\nmonthly,One Club,monthly\n"),
            (
                "memberships",
                "id,payer_person_id,club_id,plan_id,state,starts_on,amount,currency,billed_through\nM1,P1,C1,monthly,active,2024-01-01,80.00,USD,2030-05-31\n",
            ),
            ("membership_people", "id,membership_id,person_id,role\nX1,M1,P1,holder\n"),
        ],
    )
    .await;
    let saved = f.save(0, &["payments"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let mut system = System::default();
    system.people.insert("P1".into(), Person { owes_minor: 8000, by_bank, ..Person::default() });
    f.faults(system, &[]).await;
    let account = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1").bind(f.ada).fetch_one(&f.pool).await.unwrap();
    let staff = with_person(&f.app, &["billing.read", "billing.write", "desk.use"]).await;
    let person = someone(&f.app, &["billing.read", "billing.write", "desk.use"]).await;
    Club { f, staff, person, account }
}

impl Club {
    pub async fn send(&self, key: Uuid, body: Value) -> Reply {
        let staff = Client { app: self.f.app.clone(), headers: self.staff.headers.clone() }.with("idempotency-key", &key.to_string());
        staff.send("POST", "/v1/payments", Some(body)).await
    }
    /// A debt without a bill. `opening` is one that came over from the other system.
    pub async fn owe(&self, amount: i64, opening: bool) {
        let mut tx = self.f.pool.begin().await.unwrap();
        let txn = Uuid::now_v7();
        for (code, account, n) in [("receivable", Some(self.account), amount), ("other_income", None, -amount)] {
            sqlx::query("INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor) VALUES ($1, $2, current_date, $3, $4, $5, 'USD', '{}')")
                .bind(Uuid::now_v7())
                .bind(txn)
                .bind(code)
                .bind(account)
                .bind(n)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        if opening {
            sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
            sqlx::query("INSERT INTO billing.opening_balance (id, account_id, amount_minor, as_of) VALUES ($1, $2, $3, current_date)")
                .bind(Uuid::now_v7())
                .bind(self.account)
                .bind(amount)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
    }
    pub async fn pay(&self, amount: i64) -> Reply {
        self.send(Uuid::now_v7(), json!({ "account_id": self.account, "amount_minor": amount, "how": "stored" })).await
    }
    /// What goes wrong with the payment itself. Before it Harbor asks for the payments and the memberships that are there
    /// already, and both answers come.
    pub async fn next(&self, fault: Fault) {
        self.f.next(&[Fault::Slow(0), Fault::Slow(0), fault]).await;
    }
    /// The same club over another copy of its database.
    pub fn over(&self, pool: PgPool) -> Self {
        let app = super::app(pool.clone());
        let same = |c: &Client| Client { app: app.clone(), headers: c.headers.clone() };
        let f = Front { boss: same(&self.f.boss), app: app.clone(), pool, club: self.f.club, ada: self.f.ada };
        Self { staff: same(&self.staff), person: same(&self.person), account: self.account, f }
    }
    pub async fn later(&self, seconds: i32) {
        self.f.pass(seconds).await;
        due(&program(&self.f.app).await).await.unwrap();
    }
    pub async fn settle(&self, by: &Client, first: &Reply, done: bool) -> Reply {
        let path = format!("/v1/requests/{}/settle", first.body["id"].as_str().unwrap());
        by.send("POST", &path, Some(json!({ "done": done, "note": "I looked there" }))).await
    }
    pub async fn request(&self, first: &Reply) -> Value {
        self.staff.get(&format!("/v1/requests/{}", first.body["id"].as_str().unwrap())).await.body
    }
    /// Something the other system does by itself.
    pub async fn there(&self, path: &str, body: Value) {
        let mut system = self.f.system().await.other;
        let said = system.answer(&Call::json(path, &body, true), chrono::Utc::now());
        assert_eq!(said.status, 200, "{}", said.body);
        self.f.faults(system, &[]).await;
    }
    /// What every payment there amounts to, with who took it.
    pub async fn payments(&self) -> Vec<(String, i64)> {
        self.f.system().await.other.payments.into_iter().map(|p| (p.by, p.amount_minor)).collect()
    }
    /// What a switch says while something is open.
    pub async fn switch(&self) -> Result<(), String> {
        let mut tx = self.f.pool.begin().await.unwrap();
        sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
        let taken = sqlx::query("UPDATE platform.run_by SET runner = 'here' WHERE club_id = $1 AND area = 'access'").bind(self.f.club).execute(&mut *tx).await;
        taken.map(|_| ()).map_err(|e| match harbor::moves::owner::refused(&e) {
            Some(harbor::error::Error::Told(no)) => no.detail,
            _ => panic!("{e}"),
        })
    }
}
