#![allow(clippy::unwrap_used)]
//! What is published under Rules is what happens. A field that changes nothing does not belong there.

mod common;

use common::club::*;
use common::{Browser, Reply};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Two people who may do everything: one writes and publishes, the other approves.
struct Office {
    ada: Browser,
    ben: Browser,
}

fn ok(r: Reply) -> Value {
    assert!(r.status.is_success(), "{} {}", r.status, r.body);
    r.body
}

impl Office {
    async fn open(c: &Club) -> Office {
        let one = |email: &'static str| Browser::staff(&c.app, email, &[("Administrator", None)]);
        Office { ada: one("ada@example.com").await, ben: one("ben@example.com").await }
    }
    async fn read(&self, id: &str) -> Value {
        ok(self.ada.get(&format!("/v1/content/{id}")).await)
    }
    async fn publish(&self, id: &str, values: Value) {
        let path = format!("/v1/content/{id}");
        if self.read(id).await["draft"].is_null() {
            ok(self.ada.post(&format!("{path}/draft"), json!({})).await);
        }
        let v = async || self.read(id).await["draft"]["version"].as_i64();
        ok(self.ada.send("PATCH", &format!("{path}/draft"), v().await, Some(json!({ "values": values }))).await);
        ok(self.ben.send("POST", &format!("{path}/answer"), v().await, Some(json!({ "approved": true }))).await);
        ok(self.ada.send("POST", &format!("{path}/publish"), v().await, Some(json!({}))).await);
    }
}

async fn item(pool: &PgPool, kind: &str, title: &str) -> String {
    let id: Uuid =
        sqlx::query_scalar("SELECT v.item_id FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id WHERE i.kind = $1 AND v.title = $2 LIMIT 1")
            .bind(kind)
            .bind(title)
            .fetch_one(pool)
            .await
            .unwrap();
    id.to_string()
}

/// What staff and members meet: the prices and refusals of a freeze and of leaving, the reasons to choose from, and
/// what Activity says about one that was chosen. What a rule says about itself is left out, or every field would count.
async fn outcomes(c: &Club, ids: &[String; 2], health: &str) -> Value {
    let mut out = Vec::new();
    for id in ids {
        let held = c.read(id).await;
        let names: Vec<Value> = held["freeze_kinds"].as_array().unwrap().iter().map(|k| json!([k["code"], k["name"], k["rule"]])).collect();
        out.push(json!([names, held["cool_off_until"], held["leaving"]["rule"]]));
        for ask in [
            json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(0), "until": day(39) }),
            json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(-5), "until": day(39) }),
            json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(0), "until": day(39) }),
            json!({ "kind": "buy_out", "last_day": day(30) }),
        ] {
            let r = c.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask)).await;
            out.push(if r.status == 200 { json!([r.body["fee_minor"], r.body["says"], r.body["after"]]) } else { r.body });
        }
    }
    out.push(ok(c.desk.get("/v1/membership-choices").await)["reasons"].clone());
    let mut tx = c.pool.begin().await.unwrap();
    let asked = serde_json::from_value(json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(0), "until": day(9), "reason_id": health })).unwrap();
    let made = harbor::memberships::changes::make_at(&mut tx, &common::actor(), ids[1].parse().unwrap(), &asked, chrono::Utc::now()).await;
    let said: Option<Value> = match made {
        Ok(_) => sqlx::query_scalar("SELECT after -> 'reason' FROM platform.audit_log WHERE action = 'membership.changed' ORDER BY id DESC LIMIT 1")
            .fetch_optional(&mut *tx)
            .await
            .unwrap(),
        Err(_) => None,
    };
    out.push(json!(said));
    json!(out)
}

#[sqlx::test]
async fn every_field_under_rules_changes_what_happens(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    let kind = async |name: &str| item(&c.pool, "freeze_kind", name).await;
    let (ordinary, medical) = (kind("Ordinary").await, kind("Medical").await);
    let health = item(&c.pool, "reason", "Health").await;
    let members = [c.join(SOLO, ADA, &[], 0).await, c.old(SOLO, BEN, 4900, -200, Some(100)).await];
    office.publish(&item(&c.pool, "freeze_policy", "Ordinary freeze").await, json!({ "days_a_year": 30 })).await;

    // Another answer for each field that can be published. A new field needs a line here, and has to change something.
    let other = |kind: &str, field: &str| match (kind, field) {
        ("freeze_kind", "name") => json!("Away for a while"),
        ("freeze_policy" | "cancel_policy", "name") => json!("Another name"),
        ("freeze_policy", "freeze_kind") => json!(medical),
        ("freeze_policy" | "cancel_policy", "products") => json!([FAMILY]),
        ("freeze_policy" | "cancel_policy", "clubs") => json!([SOUTH]),
        ("freeze_policy", "counts") => json!(false),
        ("freeze_policy", "days_a_year") => json!(60),
        ("freeze_policy", "back_days") => json!(20),
        ("freeze_policy", "monthly_fee") => json!({ "amount_minor": 1500, "currency": "USD" }),
        ("freeze_policy", "extends_commitment") => json!(false),
        ("cancel_policy", "early_percent") => json!(40),
        ("cancel_policy", "cooling_days") => json!(3),
        ("reason", "name") => json!("Illness or injury"),
        ("reason", "for_leaving" | "for_freezing" | "about_health") => json!(false),
        _ => panic!("nobody has shown that {kind}.{field} does anything"),
    };
    let kinds = ok(office.ada.get("/v1/content/kinds").await);
    let mut seen = 0;
    for k in kinds.as_array().unwrap().iter().filter(|k| k["section"] == "rules" && k["ended"] != json!(true)) {
        let code = k["code"].as_str().unwrap();
        let id = match code {
            "freeze_kind" => ordinary.clone(),
            "reason" => health.clone(),
            "cancel_policy" => item(&c.pool, code, "Leaving").await,
            _ => item(&c.pool, code, "Ordinary freeze").await,
        };
        for f in k["fields"].as_array().unwrap() {
            let field = f["name"].as_str().unwrap();
            let was = office.read(&id).await["live"]["values"][field].clone();
            let before = outcomes(&c, &members, &health).await;
            office.publish(&id, json!({ field: other(code, field) })).await;
            assert_ne!(outcomes(&c, &members, &health).await, before, "{code}.{field} can be published and changes nothing");
            office.publish(&id, json!({ field: was })).await;
            assert_eq!(outcomes(&c, &members, &health).await, before, "{code}.{field} did not go back");
            seen += 1;
        }
    }
    assert!(seen >= 15, "{seen}");
}

/// What was set before the rules were published ones is what holds after, to the cent and to the day.
#[sqlx::test(migrations = false)]
async fn moving_the_rules_over_changes_nothing_for_anybody(pool: PgPool) {
    let earlier = harbor::db::MIGRATIONS.iter().filter(|m| m.version < 56).cloned().collect();
    sqlx::migrate::Migrator::with_migrations(earlier).run(&pool).await.unwrap();
    let c = open(pool).await;
    let west = "10000000-0000-7000-8000-000000000003";
    let sql = format!(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('{west}', 'Tidewater West', 'America/Toronto', 'CAD', 'CA');
         UPDATE memberships.policy SET cool_off_days = 10, buy_out_percent = 50, freeze_fee_minor = 1500, freeze_most_days = 90;
         INSERT INTO memberships.policy SELECT (jsonb_populate_record(p, x.own || jsonb_build_object('id', gen_random_uuid()))).* FROM memberships.policy p CROSS JOIN (VALUES
           (jsonb_build_object('club_id', '{SOUTH}', 'freeze_fee_minor', 2500, 'freeze_most_days', NULL)),
           (jsonb_build_object('plan_id', '{SOLO}', 'buy_out_percent', 25, 'cool_off_days', 30, 'freeze_fee_minor', 0)),
           (jsonb_build_object('plan_id', '{SOLO}', 'club_id', '{SOUTH}', 'freeze_fee_minor', 700, 'freeze_most_days', 45))) x (own);
         INSERT INTO billing.account (id, person_id, club_id, currency) SELECT gen_random_uuid(), '{EVE}', id, currency FROM platform.club WHERE id <> '{NORTH}';
         INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on, commitment_ends_on, billed_through)
           SELECT gen_random_uuid(), a.id, p.id, a.club_id, 'active', '2024-01-01', current_date + 100, current_date FROM billing.account a CROSS JOIN catalog.plan p;
         INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on)
           SELECT gen_random_uuid(), m.id, 4900, a.currency, 'imported', m.starts_on FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.commitment_ends_on IS NOT NULL;
         INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on)
           SELECT gen_random_uuid(), id, '{EVE}', 'holder', starts_on FROM memberships.membership WHERE commitment_ends_on IS NOT NULL;"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
    type Set = (Uuid, i32, i32, i64, Option<i32>, i32);
    let set: Vec<Set> = sqlx::query_as(
        "SELECT m.id, o.cool_off_days, o.buy_out_percent, o.freeze_fee_minor, o.freeze_most_days, coalesce(p.notice_days, 0)
         FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id CROSS JOIN LATERAL (SELECT * FROM memberships.policy
           WHERE (plan_id = m.plan_id OR plan_id IS NULL) AND (club_id = m.club_id OR club_id IS NULL) ORDER BY plan_id NULLS LAST, club_id NULLS LAST LIMIT 1) o",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert_eq!(set.len(), 12);
    // Every row about a membership or money, but for what was added to its table.
    let mut rows = Vec::new();
    for table in
        ["memberships.membership", "memberships.membership_price_line", "memberships.membership_person", "memberships.membership_change", "billing.account"]
    {
        rows.push(format!("SELECT to_jsonb(t) - 'reason_id' AS row FROM {table} t"));
    }
    let all = format!("SELECT md5(string_agg(row::text, '' ORDER BY row::text)) FROM ({}) r", rows.join(" UNION ALL "));
    let print = async || sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(all.clone())).fetch_one(&c.pool).await.unwrap();
    let before = print().await;
    harbor::db::MIGRATIONS.run(&c.pool).await.unwrap();
    assert_eq!(print().await, before, "a rule that moves touches no membership");

    let kinds: Vec<(String, bool, bool, i64, bool)> =
        sqlx::query_as("SELECT code, has_fee, counts, backdate_days::bigint, extends FROM memberships.freeze_kind").fetch_all(&c.pool).await.unwrap();
    for (id, cooling, percent, fee, most, notice) in set {
        let held = c.read(&id.to_string()).await;
        assert_eq!((&held["leaving"]["cooling_days"], &held["leaving"]["early_percent"]), (&json!(cooling), &json!(percent)), "{held}");
        assert_eq!(held["notice_days"], json!(notice));
        assert_eq!(held["freeze_kinds"].as_array().unwrap().len(), kinds.len());
        for (code, has_fee, counts, back, extends) in &kinds {
            let now = held["freeze_kinds"].as_array().unwrap().iter().find(|k| k["code"] == json!(code)).unwrap();
            assert_eq!(now["fee_minor"], json!(if *has_fee { fee } else { 0 }), "{now}");
            assert_eq!(now["days_a_year"], json!(most.filter(|_| *counts)), "{now}");
            assert_eq!((&now["back_days"], &now["counts"], &now["extends_commitment"]), (&json!(back), &json!(counts), &json!(extends)));
        }
    }
}

/// What was published while nothing followed it stays aside until somebody publishes it again.
#[sqlx::test]
async fn what_was_never_followed_waits_to_be_published(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    let (item, version) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, 'cancel_policy')").bind(item).execute(&c.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
         VALUES ($1, $2, 1, 'Solo leaves free', $3, '{}', '2024-01-01', 'import', '[]', '{}')",
    )
    .bind(version)
    .bind(item)
    .bind(json!({ "name": "Solo leaves free", "products": [SOLO], "early_percent": 0, "cooling_days": 14, "online": true }))
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO catalog.not_applied VALUES ($1)").bind(version).execute(&c.pool).await.unwrap();

    let percent = async || c.read(&id).await["leaving"]["early_percent"].as_i64().unwrap();
    assert_eq!(percent().await, 100);
    let read = office.read(&item.to_string()).await;
    assert_eq!((&read["live"], &read["not_applied"]["title"]), (&Value::Null, &json!("Solo leaves free")), "{read}");
    let public = ok(office.ada.get("/v1/published?kind=cancel_policy").await);
    assert!(!public.to_string().contains("Solo leaves free"), "{public}");
    office.publish(&item.to_string(), json!({})).await;
    assert_eq!(percent().await, 0);
    let held = c.read(&id).await;
    assert_eq!((&held["leaving"]["rule"], &held["leaving"]["why"]), (&json!("Solo leaves free"), &json!("It is for this plan.")));
}

/// The fee and what leaving costs stay as they were signed, and get better with a better rule.
#[sqlx::test]
async fn a_rule_that_costs_more_is_for_who_signs_after_it(pool: PgPool) {
    let c = open(pool).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "monthly_fee": { "amount_minor": 1500, "currency": "USD" } })).await;
    ruled(&c.pool, "cancel_policy", None, json!({ "early_percent": 50 })).await;
    let office = Office::open(&c).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    sqlx::query("UPDATE memberships.membership SET created_at = now() - interval '9 days'").execute(&c.pool).await.unwrap();
    let (freeze, leaving) = (item(&c.pool, "freeze_policy", "Ordinary freeze").await, item(&c.pool, "cancel_policy", "Leaving").await);
    let says = async |id: &str| {
        let held = c.read(id).await;
        let k = held["freeze_kinds"].as_array().unwrap().iter().find(|k| k["code"] == "ordinary").unwrap().clone();
        (k["fee_minor"].as_i64().unwrap(), k["days_a_year"].as_i64(), held["leaving"]["early_percent"].as_i64().unwrap())
    };
    let usd = |n: i64| json!({ "amount_minor": n, "currency": "USD" });
    office.publish(&freeze, json!({ "monthly_fee": usd(2500), "days_a_year": 60 })).await;
    office.publish(&leaving, json!({ "early_percent": 100 })).await;
    assert_eq!(says(&id).await, (1500, Some(60), 50), "how many days there are goes by the rule of the day");
    assert_eq!(says(&c.join(SOLO, BEN, &[], 0).await).await, (2500, Some(60), 100));
    office.publish(&freeze, json!({ "monthly_fee": usd(500) })).await;
    office.publish(&leaving, json!({ "early_percent": 20 })).await;
    assert_eq!(says(&id).await, (500, Some(60), 20));
}

#[sqlx::test]
async fn a_reason_is_chosen_kept_and_later_no_longer_offered(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    let (moved, health) = (item(&c.pool, "reason", "Moved away").await, item(&c.pool, "reason", "Health").await);
    let id = c.old(FAMILY, ADA, 12900, -200, None).await;
    let make = async |id: &str, ask: Value| {
        let v = c.read(id).await["version"].as_i64();
        c.post(&format!("/v1/memberships/{id}/changes"), v, ask).await
    };
    let freeze =
        |reason: &str, note: &str| json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(1), "until": day(5), "reason_id": reason, "reason": note });
    let no = make(&id, freeze(&moved, "")).await;
    assert_eq!((no.status.as_u16(), &no.body["field"]), (422, &json!("reason_id")), "it is a reason to leave, not to freeze: {}", no.body);
    assert_eq!(make(&id, freeze(&health, "Knee surgery")).await.status, 201);
    let kept: (Option<Uuid>, String) = sqlx::query_as("SELECT reason_id, reason FROM memberships.membership_change").fetch_one(&c.pool).await.unwrap();
    assert_eq!(kept, (health.parse().ok(), "Knee surgery".into()));
    let logged: String = sqlx::query_scalar("SELECT after::text FROM platform.audit_log WHERE action = 'membership.changed' ORDER BY id DESC LIMIT 1")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert!(!logged.contains("Knee") && !logged.contains("Health"), "{logged}");
    assert_eq!(make(&id, json!({ "kind": "cancel", "last_day": day(20), "reason_id": moved })).await.status, 201);
    let ahead = c.read(&id).await["ahead"].clone();
    assert!(ahead.as_array().unwrap().iter().any(|e| e["kind"] == "cancel" && e["reason_name"] == "Moved away" && e["reason"] == "Moved away"), "{ahead}");

    // Taken off the list, it stays for what was counted under it.
    let path = format!("/v1/content/{moved}");
    ok(office.ada.post(&format!("{path}/draft"), json!({})).await);
    let v = async || office.read(&moved).await["draft"]["version"].as_i64();
    ok(office.ada.send("PATCH", &format!("{path}/draft"), v().await, Some(json!({ "retires": true }))).await);
    ok(office.ada.send("POST", &format!("{path}/publish"), v().await, Some(json!({}))).await);
    let list = ok(c.desk.get("/v1/membership-choices").await)["reasons"].clone();
    assert!(!list.to_string().contains("Moved away") && list.to_string().contains("Price"), "{list}");
    assert_eq!(
        c.count("SELECT count(*) FROM memberships.membership_change c JOIN memberships.reason r ON r.id = c.reason_id WHERE r.name = 'Moved away'").await,
        1
    );
    let other = c.old(FAMILY, BEN, 12900, -200, None).await;
    assert_eq!(make(&other, json!({ "kind": "cancel", "reason_id": moved })).await.status, 422);
}

/// Whoever published something else than Harbor does hears it once, with both.
#[sqlx::test]
async fn a_published_rule_that_is_not_followed_is_said_once(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    let put = async |kind: &str, title: &str, body: Value| {
        let (item, version) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(item).bind(kind).execute(&c.pool).await.unwrap();
        sqlx::query(
            "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
             VALUES ($1, $2, 1, $3, $4, '{}', '2024-01-01', 'import', '[]', '{}')",
        )
        .bind(version)
        .bind(item)
        .bind(title)
        .bind(body)
        .execute(&c.pool)
        .await
        .unwrap();
        version
    };
    let step = |day: i64, action: &str| json!({ "after_days": day, "action": action });
    let debt = put("debt_policy", "When a payment fails", json!({ "name": "When a payment fails", "steps": [step(3, "retry"), step(10, "call")] })).await;
    sqlx::query("DELETE FROM billing.debt_step").execute(&c.pool).await.unwrap();
    for (club, at) in [(NORTH, 3), (NORTH, 10), (SOUTH, 5)] {
        sqlx::query("INSERT INTO billing.debt_step (id, club_id, after_days, action) VALUES ($1, $2::uuid, $3, $4)")
            .bind(Uuid::now_v7())
            .bind(club)
            .bind(at)
            .bind(if at == 10 { "person" } else { "retry" })
            .execute(&c.pool)
            .await
            .unwrap();
    }
    let said = ok(office.ada.get("/v1/content/differences").await);
    // North does what was published, so only South is named.
    assert_eq!(
        (said.as_array().unwrap().len(), &said[0]["version_id"], &said[0]["lines"][0]["places"]),
        (1, &json!(debt), &json!(["Tidewater South"])),
        "{said}"
    );
    assert_eq!(said[0]["lines"][0]["published"], "Day 3, try the payment again. Day 10, ask staff to call");
    assert_eq!(said[0]["lines"][0]["applied"], "Day 5, try the payment again");
    assert_eq!(c.desk.get("/v1/content/differences").await.status, 403);
    ok(office.ada.post(&format!("/v1/content/differences/{debt}/seen"), json!({})).await);
    assert_eq!(ok(office.ben.get("/v1/content/differences").await), json!([]));
    let public = ok(office.ada.get("/v1/published?kind=debt_policy").await);
    assert_eq!(public["records"], json!([]));
}
