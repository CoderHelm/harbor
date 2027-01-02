//! A club with members to bill, and ways to look at what became of the money.
#![allow(dead_code, clippy::unwrap_used)]

use std::panic::Location;

use axum::http::StatusCode;
use chrono::{DateTime, Datelike, Days, Duration, Months, NaiveDate, Utc};
use harbor::app::App;
use harbor::billing::provider::{About, Notice, Outcome, sign_demo_notice};
use harbor::imports::run_folder;
use harbor_core::check::Folder;
use harbor_core::membership::What;
use harbor_core::zone::Zone;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, ConnectOptions, Connection, PgConnection, PgPool};
use uuid::Uuid;

use crate::common::{Client, Reply, actor, folder, with_person};

pub const EVERYTHING: &[&str] = &["billing.read", "billing.write", "billing.refund", "settings.manage", "people.read"];

/// The first and last day of this month where the test club is.
pub fn month() -> (NaiveDate, NaiveDate) {
    let today = harbor::billing::settings::today("America/New_York");
    let first = today.with_day(1).unwrap();
    (first, first + Months::new(1) - chrono::Days::new(1))
}

/// No month ends in the middle of a test: in its last minute the test waits for the next one.
async fn month_stays() {
    let zone = Zone::of_club("America/New_York");
    let month = |at: DateTime<Utc>| at.with_timezone(&zone).month();
    while month(Utc::now()) != month(Utc::now() + Duration::minutes(1)) {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

/// The n-th day of this month.
pub fn on(n: u64) -> NaiveDate {
    month().0 + Days::new(n - 1)
}

/// The first day of the month so many months back.
pub fn ago(months: u32) -> NaiveDate {
    month().0 - Months::new(months)
}

pub fn end_of(month: NaiveDate) -> NaiveDate {
    month + Months::new(1) - Days::new(1)
}

pub async fn membership(w: &World, n: usize) -> Uuid {
    sqlx::query_scalar("SELECT id FROM memberships.membership WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap()
}

/// A finished run for a month that left this payer out.
pub async fn left_out(w: &World, n: usize, months: u32) -> Uuid {
    let run = Uuid::now_v7();
    let id = membership(w, n).await;
    sqlx::query(
        "INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_at, finished_at, created_at, left_over, left_who)
         VALUES ($1, $2, $3, $4, 'done', '{}', $3, $3, $3, 1, ARRAY[$5, $6]::uuid[])",
    )
    .bind(run)
    .bind(w.club)
    .bind(ago(months))
    .bind(end_of(ago(months)))
    .bind(id)
    .bind(w.accounts[n])
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO billing.run_item (id, run_id, account_id, group_no, memberships, state, net_minor, tax_minor, total_minor, previous_minor, currency, how, lines, changes, odd, tries)
         VALUES (gen_random_uuid(), $1, $2, 1, ARRAY[$3::uuid], 'held', 12900, 0, 12900, 12900, 'USD', 'card', $4, '[]', '{}', 5)",
    )
    .bind(run)
    .bind(w.accounts[n])
    .bind(id)
    .bind(json!([{ "description": "One Club", "detail": null, "amount_minor": 12900, "net_minor": 12900, "tax_minor": 0, "membership_id": id, "person_id": null, "from": ago(months), "to": end_of(ago(months)) }]))
    .execute(&w.pool)
    .await
    .unwrap();
    run
}

/// Writes a change down for any day, also one that has passed.
pub async fn change(w: &World, n: usize, on: NaiveDate, what: What) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO memberships.membership_change (id, membership_id, number, kind, effective_on, details, reason, state, made_by)
         SELECT $1, $2, 1 + count(*), $3, $4, $5, 'Asked at the desk', 'scheduled', $6 FROM memberships.membership_change WHERE membership_id = $2",
    )
    .bind(id)
    .bind(membership(w, n).await)
    .bind(what.kind())
    .bind(on)
    .bind(serde_json::to_value(&what).unwrap())
    .bind(actor())
    .execute(&w.pool)
    .await
    .unwrap();
    id
}

/// As soon as an answer of a provider is written down, this table can no longer be read.
pub async fn away_after_the_answer(pool: &PgPool, table: &str) {
    let sql = format!(
        "CREATE FUNCTION public.away() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS $$ BEGIN ALTER TABLE billing.{table} RENAME TO away; RETURN NULL; END $$;
         CREATE TRIGGER away AFTER UPDATE ON billing.provider_ask FOR EACH ROW EXECUTE FUNCTION public.away()"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
}

/// It can be read again. Fails when it never was away.
pub async fn back_again(pool: &PgPool, table: &str) {
    let sql = format!("DROP TRIGGER away ON billing.provider_ask; ALTER TABLE billing.away RENAME TO {table}");
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
}

pub fn days_in_month() -> i64 {
    (month().1 - month().0).num_days() + 1
}

pub struct World {
    pub app: App,
    pub pool: PgPool,
    pub desk: Client,
    pub club: Uuid,
    /// An account for each token, in order.
    pub accounts: Vec<Uuid>,
}

/// One club, and a member who pays 129.00 a month for each token. An empty token is no way to pay.
pub async fn world(app: App, tokens: &[&str]) -> World {
    club(app, "a", tokens).await
}

/// The files a club of these tests comes from. With a last day, everybody leaves then.
pub fn club_files(name: &str, tokens: &[&str], billed_through: NaiveDate, ends_on: Option<NaiveDate>) -> Folder {
    let (first, _) = month();
    let ends = ends_on.map(|d| d.to_string()).unwrap_or_default();
    let joined = first - Months::new(5);
    let mut people = String::from("id,first_name,last_name,birth_date\n");
    let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,ends_on,billed_through,amount,currency\n");
    let mut covered = String::from("id,membership_id,person_id\n");
    let mut methods = String::from("id,payer_person_id,club_id,provider,token_ref,kind,label,is_default\n");
    for (n, token) in tokens.iter().enumerate() {
        let id = format!("{name}{n}");
        people += &format!("P{id},Ada{n},Moss{name},1980-02-03\n");
        memberships += &format!("M{id},L{name},C{name},P{id},active,{joined},{ends},{billed_through},129.00,USD\n");
        covered += &format!("MP{id},M{id},P{id}\n");
        if !token.is_empty() {
            methods += &format!("T{id},P{id},C{name},demo,tok_{token}_{id},card,Visa ending 4242,true\n");
        }
    }
    folder(&[
        ("clubs", &format!("id,name,time_zone,currency,country\nC{name},Tidewater {name},America/New_York,USD,US\n")),
        ("people", &people),
        ("plans", &format!("id,name,billing_cadence\nL{name},One Club,monthly\n")),
        ("memberships", &memberships),
        ("membership_people", &covered),
        ("payment_methods", &methods),
    ])
}

/// `name` keeps clubs in one database apart.
pub async fn club(app: App, name: &str, tokens: &[&str]) -> World {
    month_stays().await;
    let files = club_files(name, tokens, month().0 - Days::new(1), None);
    let done = run_folder(&app, &files, name, false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let pool = app.pool.clone();
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = $1").bind(format!("Tidewater {name}")).fetch_one(&pool).await.unwrap();
    // These clubs are Harbor's from the start.
    sqlx::query("DELETE FROM platform.run_by WHERE club_id = $1").bind(club).execute(&pool).await.unwrap();
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.account a JOIN people.person p ON p.id = a.person_id WHERE a.club_id = $1 ORDER BY length(p.first_name), p.first_name",
    )
    .bind(club)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(accounts.len(), tokens.len());
    let desk = with_person(&app, EVERYTHING).await;
    let world = World { app, pool, desk, club, accounts };
    world.set(json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })).await;
    world
}

impl World {
    /// Puts a last billed day back by hand, which the database refuses otherwise, for books from before it did.
    pub async fn let_days_go_back(&self) {
        sqlx::query("ALTER TABLE memberships.membership DISABLE TRIGGER keep_billed").execute(&self.pool).await.unwrap();
    }

    pub async fn set(&self, part: Value) {
        let r = self.ask("POST", &format!("/v1/clubs/{}/billing", self.club), part).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }

    /// Sends a change under a key of its own.
    pub async fn ask(&self, method: &str, path: &str, body: Value) -> Reply {
        send(&self.desk, method, path, body, None).await
    }

    /// The same, for something that has to work. The address stays out of a failure, since it can name an account. The place of the call says enough.
    #[track_caller]
    pub fn done<'a>(&'a self, method: &'a str, path: &'a str, body: Value) -> impl Future<Output = Value> + 'a {
        let at = Location::caller();
        async move {
            let r = self.ask(method, path, body).await;
            assert!(r.status.is_success(), "{method} at {at}: {} {} {}", r.status, r.body["type"], r.body["field"]);
            r.body
        }
    }

    #[track_caller]
    pub fn get<'a>(&'a self, path: &'a str) -> impl Future<Output = Value> + 'a {
        let at = Location::caller();
        async move {
            let r = self.desk.get(path).await;
            assert!(r.status.is_success(), "GET at {at}: {} {} {}", r.status, r.body["type"], r.body["field"]);
            r.body
        }
    }

    /// Works a month out and says it may be billed, without billing it.
    pub async fn started(&self) -> Uuid {
        let id = self.looked(false).await;
        self.say_start(id).await;
        id
    }

    /// Waits until nobody is at a run of this club any more. The database takes a moment to notice that a program was killed, and a
    /// try that finds somebody there does nothing. Whoever stays there is named.
    pub async fn nobody_at_a_run(&self) {
        let runs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.run WHERE club_id = $1").bind(self.club).fetch_all(&self.pool).await.unwrap();
        let keys: Vec<i64> = runs.iter().map(|run| harbor::db::lock_key(&format!("billing run {run}"))).collect();
        let mut held = vec![];
        for _ in 0..300 {
            held = sqlx::query_scalar::<_, String>(
                "SELECT concat_ws(' ', 'process', l.pid, a.state, 'since', a.state_change::time, 'with', a.query)
                 FROM pg_locks l JOIN pg_database d ON d.oid = l.database LEFT JOIN pg_stat_activity a ON a.pid = l.pid
                 WHERE d.datname = current_database() AND l.locktype = 'advisory' AND l.objsubid = 1 AND l.granted AND (l.classid::bigint << 32 | l.objid::bigint) = ANY($1)",
            )
            .bind(&keys)
            .fetch_all(&self.pool)
            .await
            .unwrap();
            if held.is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("somebody is still at a run after half a minute: {held:?}");
    }

    /// Four workers go at one run at the same time. Only one at a time is at it. Whoever waits for that one for longer than a few
    /// seconds gives up, and says false while somebody is left to bill, so on a slow machine only one of them has to come to the end.
    pub async fn four_at_a_run(&self, run: Uuid) {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let app = self.app.clone();
                tokio::spawn(async move { harbor::billing::runs::bill(&crate::common::program(&app).await, run, None).await })
            })
            .collect();
        let mut done = vec![];
        for worker in workers {
            done.push(worker.await.unwrap().unwrap());
        }
        assert!(done.contains(&true), "nobody came to the end of the run: {done:?}");
        // To say false because something went wrong is another thing, and the run says so.
        let failure = self.text("SELECT failure FROM billing.run WHERE club_id = $1 AND failure IS NOT NULL").await;
        assert!(failure.is_empty(), "{failure:?}: {done:?}");
    }

    /// Works this month out.
    pub async fn looked(&self, compare: bool) -> Uuid {
        self.looked_at(month().0, compare).await
    }

    pub async fn looked_at(&self, month: NaiveDate, compare: bool) -> Uuid {
        let run = self.done("POST", "/v1/billing/runs", json!({ "club_id": self.club, "month": month, "compare": compare })).await;
        let id = run["id"].as_str().unwrap().parse().unwrap();
        harbor::billing::runs::preview(&crate::common::program(&self.app).await, id).await.unwrap();
        id
    }

    pub async fn say_start(&self, id: Uuid) {
        let n = sqlx::query(
            "UPDATE billing.run SET state = 'running', started_by = $2, started_at = now(), version = version + 1 WHERE id = $1 AND state = 'ready'",
        )
        .bind(id)
        .bind(actor())
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(n.rows_affected(), 1, "the preview was ready");
    }

    /// Bills the month from the preview to the end.
    pub async fn billed(&self) -> Uuid {
        let id = self.started().await;
        assert!(harbor::billing::runs::bill(&crate::common::program(&self.app).await, id, None).await.unwrap());
        id
    }

    pub async fn number(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).bind(self.club).fetch_one(&self.pool).await.unwrap()
    }

    pub async fn owes(&self, n: usize) -> i64 {
        harbor::billing::ledger::owes(&mut self.pool.acquire().await.unwrap(), self.accounts[n]).await.unwrap()
    }

    pub async fn credit(&self, n: usize) -> i64 {
        harbor::billing::ledger::credit(&mut self.pool.acquire().await.unwrap(), self.accounts[n]).await.unwrap()
    }

    pub async fn text(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar(sql).bind(self.club).fetch_all(&self.pool).await.unwrap()
    }

    /// What the provider really took from and gave back to this club's members, by its own books.
    pub async fn provider_took(&self) -> i64 {
        let ours: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.payment WHERE club_id = $1").bind(self.club).fetch_all(&self.pool).await.unwrap();
        let back: Vec<Uuid> = sqlx::query_scalar("SELECT r.id FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1")
            .bind(self.club)
            .fetch_all(&self.pool)
            .await
            .unwrap();
        let mut sum = 0;
        for (folder, ids, sign) in [("charges", ours, 1), ("refunds", back, -1)] {
            for id in ids {
                if let Some(bytes) = self.app.files.get(&format!("payments/demo/{folder}/{id}.json")).await.unwrap() {
                    let kept: Value = serde_json::from_slice(&bytes).unwrap();
                    if kept["state"] == "paid" {
                        sum += sign * kept["amount_minor"].as_i64().unwrap();
                    }
                }
            }
        }
        sum
    }

    /// What has to be true whatever happened, in the books and on the pages of somebody who is signed in.
    pub async fn sound(&self) {
        self.books_are_sound().await;
        self.clubs_are_told_right().await;
    }

    /// The ledger is even, and says the provider holds what it took. Nobody has to be signed in for it.
    pub async fn books_are_sound(&self) {
        assert_eq!(self.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1").await, 0, "the ledger is even");
        assert_eq!(
            self.number(
                "SELECT count(*) FROM (SELECT txn_id FROM billing.ledger_line WHERE club_id = $1 GROUP BY txn_id, currency HAVING sum(amount_minor) <> 0) x"
            )
            .await,
            0,
            "every transaction is even"
        );
        assert_eq!(
            self.number(
                "SELECT count(*) FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id WHERE m.club_id = $1 AND d.billed_by = 'harbor'
                   AND d.amount_minor <> (SELECT coalesce(sum(l.net_minor + CASE WHEN d.prices_include_tax THEN l.tax_minor ELSE 0 END), 0) FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
                     WHERE l.billed_days_id = d.id AND l.period_start IS NOT NULL AND i.kind = 'invoice')"
            )
            .await,
            0,
            "the parts of all payers come to the whole, once"
        );
        assert_eq!(self.unnamed().await, 0, "everybody is billed, excused or listed");
        assert_eq!(
            self.number(
                "SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND r.kind = 'bill' AND NOT i.changes @> '[{\"kind\": \"left_out\"}]'
                   AND i.previous_minor + (SELECT coalesce(sum((x ->> 'amount_minor')::bigint), 0) FROM jsonb_array_elements(i.changes) x)
                     <> (SELECT coalesce(sum((l ->> 'amount_minor')::bigint) FILTER (WHERE NOT coalesce((l ->> 'to_credit')::boolean, false)), 0) FROM jsonb_array_elements(i.lines) l)"
            )
            .await,
            0,
            "last month and all reasons come to this month, for every payer"
        );
        assert_eq!(self.number("SELECT count(*) FROM billing.owing_off($1)").await, 0, "the list of who owes is what the ledger says");
        assert_eq!(self.number("SELECT count(*) FROM billing.mend_open($1)").await, 0, "what is kept as open is what the settlements leave");
        assert_eq!(
            self.number(
                "SELECT count(*) FROM billing.payment p WHERE p.club_id = $1 AND p.cause <> 'history' AND NOT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.payment_id = p.id)
                   AND ((p.state = 'declined' AND p.method_id IS NOT NULL) OR EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.state <> 'won'))
                   AND NOT EXISTS (SELECT 1 FROM billing.unread_failure u WHERE u.payment_id = p.id)"
            )
            .await,
            0,
            "a failure that nobody read is on the list"
        );
        // Invoice numbers run from one without a hole.
        assert_eq!(
            self.number("SELECT coalesce(max(number) - count(*), 0)::bigint FROM billing.invoice WHERE club_id = $1 AND kind = 'invoice'").await,
            0,
            "no number is missing"
        );
    }

    /// The pages over all clubs say what is found by reading everything.
    pub async fn clubs_are_told_right(&self) {
        let slow: Value = sqlx::query_scalar(include_str!("every_club.sql")).bind(vec![self.club]).fetch_one(&self.pool).await.unwrap();
        let all = self.get("/v1/billing/clubs").await;
        let line = all.as_array().unwrap().iter().find(|c| c["club_id"] == json!(self.club)).unwrap();
        for (name, value) in slow.as_object().unwrap() {
            assert_eq!(&line[name], value, "{name} of a club");
        }
        let page = self.get(&format!("/v1/billing/clubs/page?where=id:any:{}", self.club)).await;
        let row = &page["rows"][0];
        for (name, value) in row.as_object().unwrap() {
            assert!(["id", "name", "waits"].contains(&name.as_str()) || &line[name] == value, "{name} on the page: {value}, {}", line[name]);
        }
        let books: Value = sqlx::query_scalar(
            "SELECT jsonb_build_object('collected_minor', coalesce(sum(l.amount_minor) FILTER (WHERE l.kind IN ('payment', 'refund') AND l.entry_date >= date_trunc('month', now() AT TIME ZONE c.time_zone)::date), 0)::bigint,
               'on_the_way_minor', coalesce(sum(l.amount_minor) FILTER (WHERE l.ledger_code IN ('clearing', 'undeposited')), 0)::bigint)
             FROM billing.ledger_line l JOIN platform.club c ON c.id = $1 WHERE l.club_id = $1 AND l.ledger_code IN ('clearing', 'undeposited', 'bank', 'unmatched')",
        )
        .bind(self.club)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        assert_eq!(self.get(&format!("/v1/billing?club_id={}&sums=true", self.club)).await["sums"], books, "what the books say of the money");
        // The numbers are the lists behind them.
        let calls = self.get(&format!("/v1/billing/debts?club_id={}&filter=person", self.club)).await;
        assert_eq!(calls["count"], line["needs_person"], "payers who need a call");
        let look = self.get(&format!("/v1/payments?club_id={}&state=look&limit=200", self.club)).await["payments"].as_array().unwrap().len();
        assert_eq!(Some(look as i64), line["look"].as_i64(), "payments to look at");
        let named = row["left_out"].as_array().is_some_and(|l| !l.is_empty());
        assert!(!named || row["waits"].as_i64() > Some(0), "a payer is named and not counted: {row}");
        assert_eq!(self.number("SELECT billing.mend_banked($1)").await, 0, "the list of payments that are not in the bank is what the payouts say");
    }

    /// Memberships a finished run says nothing about.
    async fn unnamed(&self) -> i64 {
        let runs: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM billing.run WHERE club_id = $1 AND state = 'done'").bind(self.club).fetch_all(&self.pool).await.unwrap();
        let mut unnamed = 0;
        for run in runs {
            let c = harbor::billing::check::check(&mut self.pool.acquire().await.unwrap(), run).await.unwrap();
            let named: i64 = c.billed.iter().chain(&c.excused).map(|t| t.count).sum::<i64>() + c.listed.len() as i64;
            unnamed += (c.memberships - named).abs();
        }
        unnamed
    }

    pub async fn notice(&self, about: About, id: &str) -> StatusCode {
        let body = serde_json::to_vec(&Notice { id: id.into(), kind: "test".into(), about, seen: Default::default() }).unwrap();
        let signature = self.sign(&body).await;
        self.raw_notice(body, &signature).await
    }

    /// The oldest provider account of the club, and the key it signs with.
    pub async fn provider(&self) -> (Uuid, String) {
        sqlx::query_as("SELECT id, pretend_key FROM billing.provider_account WHERE club_id = $1 ORDER BY id LIMIT 1")
            .bind(self.club)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn sign(&self, body: &[u8]) -> String {
        sign_demo_notice(&self.provider().await.1, body)
    }

    pub async fn raw_notice(&self, body: Vec<u8>, signature: &str) -> StatusCode {
        self.notice_to(self.provider().await.0, body, signature).await
    }

    pub async fn notice_to(&self, provider: Uuid, body: Vec<u8>, signature: &str) -> StatusCode {
        use tower::ServiceExt;
        let r = axum::http::Request::post(format!("/v1/payments/notices/{provider}"))
            .header("x-demo-signature", signature)
            .body(axum::body::Body::from(body))
            .unwrap();
        harbor::app::router(crate::common::program(&self.app).await).oneshot(r).await.unwrap().status()
    }

    /// The payment an account made last, as (id, state, the provider's reference).
    pub async fn last(&self, n: usize) -> (Uuid, String, Option<String>) {
        sqlx::query_as("SELECT id, state, provider_ref FROM billing.payment WHERE account_id = $1 ORDER BY id DESC LIMIT 1")
            .bind(self.accounts[n])
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// Holds a payer, as whoever records an answer does, and then what `next` takes. `other` has to wait for the payer, and
/// hold nothing of theirs until then.
pub async fn payer_first<T>(pool: &PgPool, payer: Uuid, next: &'static str, id: Uuid, other: impl Future<Output = T>) -> T {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(payer).execute(&mut *tx).await.unwrap();
    let answer = async {
        let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock')";
        for n in 0.. {
            if sqlx::query_scalar(waits).fetch_one(pool).await.unwrap() {
                break;
            }
            assert!(n < 200, "nobody waited for the payer");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        sqlx::query(next).bind(id).execute(&mut *tx).await.expect("the payer is taken first");
        tx.commit().await.unwrap();
    };
    tokio::join!(other, answer).0
}

pub const THE_PAYMENT: &str = "SELECT 1 FROM billing.payment WHERE id = $1 FOR UPDATE NOWAIT";

pub fn paid(id: Uuid, amount_minor: i64) -> About {
    let provider_ref = format!("demo_{}", id.simple());
    About::Charge { reference: Some(id), provider_ref: provider_ref.clone(), outcome: Outcome::Paid { provider_ref, amount_minor, currency: "USD".into() } }
}

pub fn dispute(id: Uuid, amount_minor: i64, state: &str) -> About {
    About::Dispute {
        payment_ref: format!("demo_{}", id.simple()),
        provider_ref: format!("dp_{}", id.simple()),
        amount_minor,
        state: state.into(),
        reason: Some("not recognized".into()),
        code: None,
        answer_by: None,
    }
}

/// A class on a day, and a place in it that cost a fee.
pub async fn missed(w: &World, n: usize, day: NaiveDate, fee: Option<i64>) -> Uuid {
    let (group, class, session, booking) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO bookings.activity_group (id, name) VALUES ($1, $1::text)").bind(group).execute(&w.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO bookings.activity (id, group_id, kind, name, minutes, capacity, rule_id)
         SELECT $1, $2, (SELECT min(code) FROM bookings.activity_kind), 'Row', 45, 10, id FROM bookings.booking_rule WHERE is_default",
    )
    .bind(class)
    .bind(group)
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bookings.session (id, activity_id, club_id, starts_at, ends_at, on_date, capacity, state)
         VALUES ($1, $2, $3, ($4::date + time '12:00') AT TIME ZONE 'America/New_York', ($4::date + time '12:45') AT TIME ZONE 'America/New_York', $4, 10, 'published')",
    )
    .bind(session)
    .bind(class)
    .bind(w.club)
    .bind(day)
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bookings.booking (id, session_id, person_id, state, late, penalty, fee_minor, cancelled_at)
         SELECT $1, $2, person_id, 'cancelled', true, CASE WHEN $4::bigint IS NULL THEN 'lose_session' ELSE 'fee' END, $4, now() FROM billing.account WHERE id = $3",
    )
    .bind(booking)
    .bind(session)
    .bind(w.accounts[n])
    .bind(fee)
    .execute(&w.pool)
    .await
    .unwrap();
    booking
}

pub async fn send(client: &Client, method: &str, path: &str, body: Value, version: Option<i64>) -> Reply {
    let mut c = Client { app: client.app.clone(), headers: client.headers.clone() }.with("idempotency-key", &Uuid::now_v7().to_string());
    if let Some(v) = version {
        c = c.with("if-match", &format!("\"{v}\""));
    }
    c.send(method, path, Some(body)).await
}

/// From now on every card is of this kind. Each payer keeps their own.
pub async fn cards(w: &World, kind: &str) {
    sqlx::query("UPDATE billing.payment_method SET token_ref = regexp_replace(token_ref, '^tok_[a-z]+', 'tok_' || $1)")
        .bind(kind)
        .execute(&w.pool)
        .await
        .unwrap();
}

/// What the provider took in all, by its own books, whatever the database knows.
pub async fn taken(w: &World) -> i64 {
    let mut sum = 0;
    for file in w.app.files.list("payments/demo/charges").await.unwrap() {
        let kept: Value = serde_json::from_slice(&w.app.files.get(&file).await.unwrap().unwrap()).unwrap();
        sum += if kept["state"] == "paid" { kept["amount_minor"].as_i64().unwrap() } else { 0 };
    }
    sum
}

/// The same club in another database, with the same files.
pub async fn world_in(w: &World, pool: PgPool) -> World {
    let app = App { pool: pool.clone(), ..w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    World { app, pool, desk, club: w.club, accounts: w.accounts.clone() }
}

/// A backup as the database is at this moment. Both can be worked in afterwards.
pub async fn backup(w: &mut World) -> World {
    let options = (*w.pool.connect_options()).clone();
    let name = options.get_database().unwrap().to_owned();
    // A name of its own, since a longer one would be cut off.
    let copy = format!("by_copy_{}", Uuid::now_v7().simple());
    crate::common::program(&w.app).await.pool.close().await;
    w.pool.close().await;
    // Nothing runs any more, and a connection of the test itself may still be there.
    let mut other: PgConnection = options.clone().database("postgres").connect().await.unwrap();
    sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1").bind(&name).execute(&mut other).await.unwrap();
    other.close().await.unwrap();
    let mut server: PgConnection = options.clone().database("postgres").connect().await.unwrap();
    let mut done = Err(sqlx::Error::PoolClosed);
    for _ in 0..50 {
        done = sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE \"{copy}\" TEMPLATE \"{name}\""))).execute(&mut server).await;
        if done.is_ok() {
            break;
        }
        // A connection that was closed takes a moment to be gone.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    done.unwrap();
    server.close().await.unwrap();
    let open = async |name: &str| PgPoolOptions::new().max_connections(5).connect_with(options.clone().database(name)).await.unwrap();
    *w = world_in(w, open(&name).await).await;
    world_in(w, open(&copy).await).await
}

pub async fn gone(copy: World) {
    let options = (*copy.pool.connect_options()).clone();
    let name = options.get_database().unwrap().to_owned();
    crate::common::program(&copy.app).await.pool.close().await;
    copy.pool.close().await;
    let mut server: PgConnection = options.database("postgres").connect().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!("DROP DATABASE \"{name}\" WITH (FORCE)"))).execute(&mut server).await.unwrap();
}

/// Why Harbor charges nobody by itself, if it was put back.
pub async fn put_back(w: &World) -> Value {
    w.get("/v1/billing/put-back").await["put_back"].clone()
}

/// A person who has compared the payments lets Harbor go on.
pub async fn goes_on(w: &World) {
    let id = put_back(w).await["id"].as_str().expect("nothing stands still").to_owned();
    let now = w.done("POST", &format!("/v1/billing/put-back/{id}/go-on"), json!({})).await;
    assert_eq!(now["put_back"], Value::Null);
}
