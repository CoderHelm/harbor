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

fn together(one: &Value, other: Value) -> Value {
    let mut all = one.clone();
    all.as_object_mut().unwrap().extend(other.as_object().unwrap().clone());
    all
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
        out.push(json!([names, held["cool_off_until"], held["leaving"]["rule"], held["leaving"]["offer"]]));
        for ask in [
            json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(0), "until": day(39) }),
            json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(-5), "until": day(39) }),
            json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(0), "until": day(39) }),
            json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(0), "until": day(9), "fee_minor": 0 }),
            json!({ "kind": "buy_out", "last_day": day(30) }),
            json!({ "kind": "buy_out", "last_day": day(30), "reason_id": health }),
            json!({ "kind": "change_plan", "plan_id": FAMILY, "price_minor": 1000, "price_reason": "staff_override", "on": day(3), "reason": "Fewer visits" }),
            json!({ "kind": "change_plan", "plan_id": FAMILY, "price_minor": 1000, "price_reason": "staff_override", "on": day(4), "reason": "Fewer visits" }),
        ] {
            let r = c.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask)).await;
            out.push(if r.status == 200 { json!([r.body["fee_minor"], r.body["terms"], r.body["after"], r.body["second_person"]]) } else { r.body });
        }
    }
    let mut db = c.pool.acquire().await.unwrap();
    for (id, who) in ids.iter().zip([ADA, BEN]) {
        let o = harbor::developer::changing::options(&mut db, who.parse().unwrap(), id.parse().unwrap(), None).await.unwrap();
        out.push(json!([o.freezes.iter().map(|f| f.ask_desk).collect::<Vec<_>>(), o.plans.len(), o.plans_note, o.cancel.map(|c| c.ask_desk)]));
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
    let ordinary = kind("Ordinary").await;
    let travel = ok(office.ada.post("/v1/content", json!({ "kind": "freeze_kind", "values": { "name": "Travel" } })).await)["id"].as_str().unwrap().to_string();
    office.publish(&travel, json!({})).await;
    let health = item(&c.pool, "reason", "Health").await;
    let members = [c.join(SOLO, ADA, &[], 0).await, c.old(SOLO, BEN, 4900, -200, Some(100)).await];
    office
        .publish(
            &item(&c.pool, "freeze_policy", "Ordinary freeze").await,
            json!({ "days_a_year": 30, "monthly_fee": { "amount_minor": 1000, "currency": "USD" } }),
        )
        .await;
    // Nobody has a rule for changing plan from the start.
    let changing = json!({ "kind": "plan_change", "values": { "name": "Changing", "begins": "month", "times_a_year": 1 } });
    let changing = ok(office.ada.post("/v1/content", changing).await)["id"].as_str().unwrap().to_string();
    office.publish(&changing, json!({})).await;
    let second = json!({ "name": "Second person", "second_amount": { "amount_minor": 500, "currency": "USD" }, "second_days": 5 });
    let second = ok(office.ada.post("/v1/content", json!({ "kind": "exception_rule", "values": second })).await)["id"].as_str().unwrap().to_string();
    office.publish(&second, json!({})).await;
    // One of them leaves and owes something, for the rules that look at that.
    c.made(&members[1], json!({ "kind": "cancel", "last_day": day(150) })).await;
    let owes = "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
        SELECT gen_random_uuid(), '70000000-0000-7000-8000-000000000001', '2024-01-01', code, a.id, amount, 'USD', '{\"name\":\"Test\"}'
        FROM billing.account a, (VALUES ('receivable', 2500), ('opening', -2500)) x(code, amount) WHERE a.person_id = $1::uuid";
    sqlx::query(owes).bind(BEN).execute(&c.pool).await.unwrap();

    // Another answer for each field that can be published. A new field needs a line here, and has to change something.
    let other = |kind: &str, field: &str| match (kind, field) {
        ("freeze_kind", "name") => json!("Away for a while"),
        ("freeze_policy" | "cancel_policy", "name") => json!("Another name"),
        ("freeze_policy", "freeze_kind") => json!(travel),
        ("freeze_policy" | "cancel_policy", "products") => json!([FAMILY]),
        ("freeze_policy" | "cancel_policy", "clubs") => json!([SOUTH]),
        ("freeze_policy", "counts") => json!(false),
        ("freeze_policy", "days_a_year") => json!(60),
        ("freeze_policy", "back_days") => json!(20),
        ("freeze_policy", "min_days") => json!(20),
        ("freeze_policy", "max_days") => json!(20),
        ("freeze_policy", "times_a_year") => json!(1),
        ("freeze_policy", "year") => json!("own"),
        ("freeze_policy", "notice_days") => json!(10),
        ("freeze_policy", "begins") => json!("month"),
        ("freeze_policy", "not_first_days") => json!(300),
        ("freeze_policy", "not_while_owing" | "not_after_notice" | "fee_once" | "desk_only") => json!(true),
        ("cancel_policy" | "plan_change", "desk_only") => json!(true),
        ("freeze_policy", "paper") => json!("A letter from the employer"),
        ("freeze_policy", "monthly_fee") => json!({ "amount_minor": 1500, "currency": "USD" }),
        ("freeze_policy", "extends_commitment") => json!(false),
        ("cancel_policy", "early_percent") => json!(40),
        ("cancel_policy", "ends") => json!("month"),
        ("cancel_policy", "early_is") => json!("months"),
        ("cancel_policy", "early_months") => json!(2),
        ("cancel_policy", "early_amount") => json!({ "amount_minor": 1200, "currency": "USD" }),
        ("cancel_policy", "free_for") => json!([health]),
        ("cancel_policy", "offer") => json!(["freeze"]),
        ("plan_change", "name") => json!("Another name"),
        ("plan_change", "products" | "into") => json!([YEARLY]),
        ("plan_change", "clubs") => json!([SOUTH]),
        ("plan_change", "begins") => json!("any"),
        ("plan_change", "times_a_year") => json!(3),
        ("plan_change", "no_cheaper") => json!(true),
        ("exception_rule", "name") => json!("Another name"),
        ("exception_rule", "clubs") => json!([SOUTH]),
        ("exception_rule", "second_amount") => json!({ "amount_minor": 50_000, "currency": "USD" }),
        ("exception_rule", "second_days") => json!(300),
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
            "plan_change" => changing.clone(),
            "exception_rule" => second.clone(),
            _ => item(&c.pool, code, "Ordinary freeze").await,
        };
        for f in k["fields"].as_array().unwrap() {
            let field = f["name"].as_str().unwrap();
            // Each of these is asked for only with another answer beside it.
            let usual = json!({ "early_is": "part", "early_percent": 100, "early_months": null, "early_amount": null });
            let beside = match field {
                "early_is" => json!({ "early_months": 1 }),
                "early_months" => json!({ "early_is": "months", "early_months": 1 }),
                "early_amount" => json!({ "early_is": "amount", "early_amount": { "amount_minor": 900, "currency": "USD" } }),
                _ => json!({}),
            };
            if field != "early_is" && beside != json!({}) {
                office.publish(&id, beside.clone()).await;
            }
            let was = office.read(&id).await["live"]["values"][field].clone();
            let before = outcomes(&c, &members, &health).await;
            office.publish(&id, together(&beside, json!({ field: other(code, field) }))).await;
            assert_ne!(outcomes(&c, &members, &health).await, before, "{code}.{field} can be published and changes nothing");
            office.publish(&id, together(if field == "early_is" { &usual } else { &beside }, json!({ field: was }))).await;
            assert_eq!(outcomes(&c, &members, &health).await, before, "{code}.{field} did not go back");
            if beside != json!({}) {
                office.publish(&id, usual).await;
            }
            seen += 1;
        }
    }
    assert!(seen >= 46, "{seen}");
}

/// What was set before the rules were published ones is what holds after, to the cent and to the day.
#[sqlx::test(migrations = false)]
async fn moving_the_rules_over_changes_nothing_for_anybody(pool: PgPool) {
    let earlier = harbor::db::MIGRATIONS.iter().filter(|m| m.version < 56).cloned().collect();
    sqlx::migrate::Migrator::with_migrations(earlier).run(&pool).await.unwrap();
    begun(&pool).await;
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
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&pool).await.unwrap();
    type Set = (Uuid, i32, i32, i64, Option<i32>, i32);
    let set: Vec<Set> = sqlx::query_as(
        "SELECT m.id, o.cool_off_days, o.buy_out_percent, o.freeze_fee_minor, o.freeze_most_days, coalesce(p.notice_days, 0)
         FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id CROSS JOIN LATERAL (SELECT * FROM memberships.policy
           WHERE (plan_id = m.plan_id OR plan_id IS NULL) AND (club_id = m.club_id OR club_id IS NULL) ORDER BY plan_id NULLS LAST, club_id NULLS LAST LIMIT 1) o",
    )
    .fetch_all(&pool)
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
    let print = async || sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(all.clone())).fetch_one(&pool).await.unwrap();
    let before = print().await;
    harbor::db::MIGRATIONS.run(&pool).await.unwrap();
    assert_eq!(print().await, before, "a rule that moves touches no membership");
    let c = opened(pool.clone()).await;

    let kinds: Vec<(String, bool, bool, i64, bool)> =
        sqlx::query_as("SELECT code, has_fee, counts, backdate_days::bigint, extends FROM memberships.freeze_kind").fetch_all(&pool).await.unwrap();
    for (id, cooling, percent, fee, most, notice) in set {
        let held = c.read(&id.to_string()).await;
        assert_eq!((&held["leaving"]["cooling_days"], &held["leaving"]["early_percent"]), (&json!(cooling), &json!(percent)), "{held}");
        assert_eq!(held["notice_days"], json!(notice));
        assert_eq!(held["freeze_kinds"].as_array().unwrap().len(), kinds.len());
        for (code, has_fee, counts, back, extends) in &kinds {
            let now = held["freeze_kinds"].as_array().unwrap().iter().find(|k| k["code"] == json!(code)).unwrap();
            assert_eq!(now["fee_minor"], json!(if *has_fee { fee } else { 0 }), "{now}");
            assert_eq!(now["days_a_year"], json!(most.filter(|_| *counts)), "{now}");
            for none in ["min_days", "max_days", "times_a_year", "paper"] {
                assert_eq!(now[none], Value::Null, "{now}");
            }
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
    .bind(json!({ "name": "Solo leaves free", "products": [SOLO], "early_is": "part", "early_percent": 0, "cooling_days": 14, "online": true }))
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

/// Before a rule goes out it says how many it is for, and what stays as it was.
#[sqlx::test]
async fn publishing_a_rule_says_first_whom_it_touches(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    let ada = c.old(SOLO, ADA, 4900, -200, None).await;
    c.old(SOLO, BEN, 4900, -200, None).await;
    c.made(&ada, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(1), "until": day(40) })).await;
    let rule = item(&c.pool, "freeze_policy", "Ordinary freeze").await;
    let path = format!("/v1/content/{rule}");
    ok(office.ada.post(&format!("{path}/draft"), json!({})).await);
    let v = async || office.read(&rule).await["draft"]["version"].as_i64();
    let write = async |values: Value| {
        ok(office.ada.send("PATCH", &format!("{path}/draft"), v().await, Some(json!({ "values": values }))).await);
        ok(office.ada.post(&format!("{path}/check"), json!({})).await)
    };
    let said = write(json!({ "max_days": 30, "monthly_fee": { "amount_minor": 1500, "currency": "USD" } })).await;
    // Three others are there from the start, one on each plan.
    let whole = json!([
        "It applies to 5 memberships at 1 club.",
        "It costs more than before. 5 memberships signed for less and keep that.",
        "1 freeze is longer than this and stays as it is."
    ]);
    assert_eq!((&said["counted"], &said["memberships"]), (&whole, &json!(0)), "{said}");
    let said = write(json!({ "max_days": 60, "monthly_fee": null, "products": [FAMILY] })).await;
    assert_eq!(said["counted"], json!(["It applies to 1 membership at 1 club."]), "{said}");
    let said = write(json!({ "min_days": 90 })).await;
    assert!(said["found"].as_array().unwrap().iter().any(|f| f["field"] == "min_days" && f["stops"] == json!(true)), "{said}");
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

/// What the list of freezes offers is what saving takes, and a day more is refused.
#[sqlx::test]
async fn what_is_offered_is_what_is_taken(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 4900, -20, None).await;
    let rule = json!({ "min_days": 7, "max_days": 30, "days_a_year": 50, "times_a_year": 2, "notice_days": 3, "not_first_days": 25 });
    ruled(&c.pool, "freeze_policy", Some("ordinary"), rule).await;
    let way = async |on: Option<i64>| {
        let path = format!("/v1/memberships/{id}/freezes{}", on.map_or(String::new(), |d| format!("?on={}", day(d))));
        let all = ok(c.desk.get(&path).await);
        all.as_array().unwrap().iter().find(|k| k["code"] == "ordinary").unwrap().clone()
    };
    let ask = |from: i64, until: i64| json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(from), "until": day(until) });
    let w = way(None).await;
    // It began 20 days ago, so the first 25 are over in five.
    assert_eq!((&w["no"], &w["first_day"], &w["shortest"], &w["longest"]), (&Value::Null, &json!(day(5)), &json!(day(11)), &json!(day(34))), "{w}");
    assert_eq!((&w["days_left"], &w["times_left"]), (&json!(50), &json!(2)), "{w}");
    c.refused(&id, ask(4, 20), "Not in the first 25 days").await;
    c.refused(&id, ask(5, 10), "The shortest is 7 days").await;
    c.refused(&id, ask(5, 35), "The longest at a time is 30 days").await;
    c.refused(&id, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(5) }), "give it a last day").await;
    c.made(&id, ask(5, 34)).await;

    let w = way(Some(60)).await;
    assert_eq!((&w["longest"], &w["days_left"], &w["times_left"]), (&json!(day(79)), &json!(20), &json!(1)), "{w}");
    c.refused(&id, ask(60, 80), "this makes 51").await;
    c.made(&id, ask(60, 66)).await;
    assert_eq!(way(None).await["no"], "All 2 freezes of the year are used.");
    c.refused(&id, ask(80, 86), "this is number 3").await;
    // Another year counts by itself.
    let w = way(Some(5 + 366)).await;
    assert_eq!(w["longest"], json!(day(5 + 366 + 29)), "{w}");
}

/// A paper that is asked for has to have been seen, and money that is late has to be paid first.
#[sqlx::test]
async fn a_paper_and_a_late_payment_stand_in_the_way(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 4900, -200, None).await;
    ruled(
        &c.pool,
        "freeze_policy",
        Some("medical"),
        json!({ "paper": "A letter from a doctor", "monthly_fee": { "amount_minor": 1500, "currency": "USD" }, "fee_once": true }),
    )
    .await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "not_while_owing": true })).await;
    let mut ask = json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(1), "until": day(40) });
    c.refused(&id, ask.clone(), "nobody has seen it yet").await;
    ask["paper_seen"] = json!(true);
    let seen = c.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask.clone())).await.body;
    assert_eq!((&seen["fee_minor"], &seen["needs_waiver"]), (&json!(1500), &json!(false)), "{seen}");
    assert!(c.made(&id, ask).await["text"].as_str().unwrap().contains("15.00 USD once"));
    let owes = "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
        SELECT gen_random_uuid(), '70000000-0000-7000-8000-000000000001', '2024-01-01', code, a.id, amount, 'USD', '{\"name\":\"Test\"}'
        FROM billing.account a, (VALUES ('receivable', 2500), ('opening', -2500)) x(code, amount) WHERE a.person_id = $1::uuid";
    sqlx::query(owes).bind(ADA).execute(&c.pool).await.unwrap();
    c.refused(&id, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(60), "until": day(70) }), "is owed and late").await;
}

/// Above the limit of a club it takes somebody else to say yes, and nothing changes before.
#[sqlx::test]
async fn far_against_the_rules_takes_a_second_person(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "max_days": 30 })).await;
    let limit = json!({ "name": "Second person", "second_days": 5 });
    let limit = ok(office.ada.post("/v1/content", json!({ "kind": "exception_rule", "values": limit })).await)["id"].as_str().unwrap().to_string();
    office.publish(&limit, json!({})).await;
    let id = c.old(SOLO, ADA, 4900, -200, None).await;
    let path = format!("/v1/memberships/{id}/changes");
    let ask = |until: i64| json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(1), "until": day(until), "reason": "Works abroad", "waive": true });
    let by = async |who: &Browser, body: Value| {
        let v = c.read(&id).await["version"].as_i64();
        who.send("POST", &path, v, Some(body)).await
    };
    let list = async |who: &Browser| ok(who.get("/v1/membership-exceptions").await);

    // Three days over is within the limit: done, and on the list.
    let small = by(&office.ada, ask(33)).await;
    assert_eq!((small.status.as_u16(), &small.body["state"]), (201, &json!("scheduled")), "{}", small.body);
    let v = c.read(&id).await["version"].as_i64();
    ok(office.ada.send("POST", &format!("/v1/membership-changes/{}/undo", small.body["id"].as_str().unwrap()), v, Some(json!({}))).await);

    // Ten days over waits, and nothing about the membership is another way.
    let before = c.read(&id).await;
    let seen = ok(office.ada.send("POST", &format!("{path}/preview"), None, Some(ask(40))).await);
    assert_eq!((&seen["needs_waiver"], &seen["second_person"]), (&json!(true), &json!("Second person")), "{seen}");
    let waits = by(&office.ada, ask(40)).await;
    assert_eq!((waits.status.as_u16(), &waits.body["state"]), (202, &json!("waiting")), "{}", waits.body);
    assert_eq!(c.read(&id).await, before);
    assert_eq!(by(&office.ada, ask(40)).await.status, 409, "one at a time");
    let mine = list(&office.ada).await;
    assert_eq!((&mine["waiting"], &mine["exceptions"][0]["yours_to_answer"]), (&json!(1), &json!(false)), "{mine}");
    assert_eq!((&mine["exceptions"][0]["over_days"], &mine["exceptions"][1]["over_days"]), (&json!(10), &json!(3)), "{mine}");
    assert_eq!(list(&office.ben).await["exceptions"][0]["yours_to_answer"], json!(true));

    let answer = format!("/v1/membership-exceptions/{}/answer", waits.body["id"].as_str().unwrap());
    assert_eq!(office.ada.post(&answer, json!({ "approved": true })).await.status, 403, "nobody answers their own");
    assert_eq!(office.ben.post(&answer, json!({ "approved": false })).await.status, 422, "a no has a reason");
    let yes = ok(office.ben.post(&answer, json!({ "approved": true })).await);
    assert_eq!((&yes["state"], &yes["asked_by"], &yes["answered_by"]), (&json!("made"), &json!("ada"), &json!("ben")), "{yes}");
    assert_eq!(office.ben.post(&answer, json!({ "approved": true })).await.status, 409, "answered once");
    let planned = "SELECT count(*) FROM memberships.membership_change WHERE state = 'scheduled' AND kind = 'freeze' AND waived";
    assert_eq!(c.count(planned).await, 1);

    // What is refused never happens.
    let other = c.old(SOLO, BEN, 4900, -200, None).await;
    let v = c.read(&other).await["version"].as_i64();
    let waits = office.ben.send("POST", &format!("/v1/memberships/{other}/changes"), v, Some(ask(50))).await;
    assert_eq!(waits.status, 202, "{}", waits.body);
    let answer = format!("/v1/membership-exceptions/{}/answer", waits.body["id"].as_str().unwrap());
    let no = ok(office.ada.post(&answer, json!({ "approved": false, "note": "Thirty days is enough" })).await);
    assert_eq!((&no["state"], &no["note"]), (&json!("refused"), &json!("Thirty days is enough")), "{no}");
    assert_eq!(c.count(planned).await, 1);
    assert_eq!(c.count("SELECT count(*) FROM platform.audit_log WHERE action LIKE 'membership.exception_%'").await, 4);
}

#[sqlx::test]
async fn what_waits_for_a_second_person_is_made_only_at_the_price_it_was_asked_at(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "max_days": 30 })).await;
    let limit = json!({ "name": "Second person", "second_days": 5 });
    let limit = ok(office.ada.post("/v1/content", json!({ "kind": "exception_rule", "values": limit })).await)["id"].as_str().unwrap().to_string();
    office.publish(&limit, json!({})).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    let path = format!("/v1/memberships/{id}/changes");
    let freeze = json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(1), "until": day(200), "reason": "Works abroad", "waive": true });
    let waits = office.ada.send("POST", &path, c.read(&id).await["version"].as_i64(), Some(freeze)).await;
    assert_eq!(waits.status, 202, "{}", waits.body);
    // No limit of a rule makes a change of plan wait, so one is put in its place.
    let mut ask = json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(3), "reason": "A child", "waive": true });
    let look = async |ask: &Value| ok(office.ada.send("POST", &format!("{path}/preview"), None, Some(ask.clone())).await)["plan_price"].clone();
    let wait = async |ask: &Value| {
        sqlx::query("UPDATE memberships.exception SET ask = $1").bind(ask).execute(&c.pool).await.unwrap();
    };
    ask["shown"] = look(&ask).await;
    wait(&ask).await;
    c.price(FAMILY, &[], 19_900, 0).await;
    let answer = format!("/v1/membership-exceptions/{}/answer", waits.body["id"].as_str().unwrap());
    let late = office.ben.post(&answer, json!({ "approved": true })).await;
    assert_eq!((late.status.as_u16(), &late.body["type"]), (409, &json!("price_changed")), "{}", late.body);
    let made = "SELECT count(*) FROM memberships.membership_change WHERE kind = 'change_plan'";
    assert_eq!((c.count(made).await, c.count("SELECT count(*) FROM billing.invoice").await), (0, 0));

    ask["shown"] = look(&ask).await;
    wait(&ask).await;
    ok(office.ben.post(&answer, json!({ "approved": true })).await);
    assert_eq!(c.count(made).await, 1);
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

/// What leaving early costs in months or as an amount, never more than what is left, and nothing for some reasons.
#[sqlx::test]
async fn leaving_early_costs_what_the_rule_says(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 3000, -200, Some(200)).await;
    let usd = |n: i64| json!({ "amount_minor": n, "currency": "USD" });
    let cost = async |last: i64, more: Value| {
        let ask = together(&json!({ "kind": "buy_out", "last_day": day(last) }), more);
        ok(c.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask)).await)
    };
    ruled(&c.pool, "cancel_policy", None, json!({ "early_is": "amount", "early_amount": usd(2500) })).await;
    let held = c.read(&id).await;
    assert_eq!((&held["leaving"]["early"], &held["leaving"]["early_percent"]), (&json!("25.00 USD"), &Value::Null));
    assert_eq!(cost(40, json!({})).await["fee_minor"], 2500);
    let little = cost(195, json!({})).await["fee_minor"].as_i64().unwrap();
    assert!(little > 0 && little < 600, "five days are left, so that is all it costs: {little}");
    ruled(&c.pool, "cancel_policy", None, json!({ "early_is": "months", "early_months": 2 })).await;
    let two = cost(40, json!({})).await["fee_minor"].as_i64().unwrap();
    assert!((5_800..=6_200).contains(&two), "two months at 30.00: {two}");

    let moved = item(&c.pool, "reason", "Moved away").await;
    ruled(&c.pool, "cancel_policy", None, json!({ "free_for": [moved] })).await;
    let free = cost(40, json!({ "reason_id": moved })).await;
    assert_eq!((&free["fee_minor"], &free["needs_waiver"]), (&json!(0), &json!(false)), "{free}");
    c.refused(&id, json!({ "kind": "cancel", "last_day": day(40) }), "Committed until").await;
    c.made(&id, json!({ "kind": "cancel", "last_day": day(40), "reason_id": moved })).await;
}

/// The list of rules: what each says, found by plan and club, in the order of what stands in a column.
#[sqlx::test]
async fn the_rules_are_a_list_to_search_sort_and_filter(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    let usd = |n: i64| json!({ "amount_minor": n, "currency": "USD" });
    let new = async |kind: &str, values: Value| {
        ok(office.ada.post("/v1/content", json!({ "kind": kind, "values": values })).await)["id"].as_str().unwrap().to_string()
    };
    let list = async |query: &str| ok(office.ada.get(&format!("/v1/rules/page?{query}")).await)["rows"].as_array().unwrap().clone();
    let named = |rows: &[Value]| rows.iter().map(|r| r["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let ordinary = item(&c.pool, "freeze_kind", "Ordinary").await;
    let freeze = |name: &str, more: Value| together(&json!({ "name": name, "freeze_kind": ordinary, "counts": true }), more);
    let north = new("freeze_policy", freeze("Aa north", json!({ "clubs": [NORTH], "days_a_year": 20, "monthly_fee": usd(500) }))).await;
    office.publish(&north, json!({})).await;
    let family = new("freeze_policy", freeze("Aa family", json!({ "products": [FAMILY], "days_a_year": 90, "monthly_fee": usd(2500) }))).await;
    let mine = "where=kind:any:freeze_policy&search=aa";

    let all = list(mine).await;
    assert_eq!(named(&all), ["Aa family", "Aa north"]);
    assert_eq!(
        (&all[1]["state"], &all[1]["where"], &all[1]["says"]["days_a_year"], &all[1]["says"]["monthly_fee"]),
        (&json!("live"), &json!("Tidewater North"), &json!("20 days"), &json!("5.00 USD"))
    );
    assert_eq!(
        (&all[0]["state"], &all[0]["draft"], &all[0]["where"], &all[0]["plans"]),
        (&json!("draft"), &json!("writing"), &json!("All clubs"), &json!("Family"))
    );
    assert_eq!(all[1]["plans"], "All plans");
    for (sort, first) in [
        ("days_a_year", "Aa north"),
        ("-days_a_year", "Aa family"),
        ("-amount", "Aa family"),
        ("club", "Aa family"),
        ("plans", "Aa north"),
        ("changed_at", "Aa north"),
    ] {
        assert_eq!(named(&list(&format!("{mine}&sort={sort}")).await)[0], first, "{sort}");
    }
    // A rule for every plan or club is found with each of them.
    assert_eq!(named(&list(&format!("{mine}&where=plan_id:any:{SOLO}")).await), ["Aa north"]);
    assert_eq!(named(&list(&format!("{mine}&where=plan_id:any:{FAMILY}")).await).len(), 2);
    assert_eq!(named(&list(&format!("{mine}&where=club_id:any:{SOUTH}")).await), ["Aa family"]);
    assert_eq!(named(&list(&format!("{mine}&where=amount:over:1000")).await), ["Aa family"]);

    // Asking for a review says since when it waits, and an edit ends that.
    let version = async || office.read(&family).await["draft"]["version"].as_i64();
    ok(office.ada.send("POST", &format!("/v1/content/{family}/ask"), version().await, Some(json!({}))).await);
    let waits = list(&format!("{mine}&where=draft:any:asked")).await;
    assert_eq!(named(&waits), ["Aa family"]);
    assert!(waits[0]["asked_at"].is_string());

    let leaving = new("cancel_policy", json!({ "name": "Aa leaving", "early_is": "amount", "early_amount": usd(9900), "cooling_days": 10 })).await;
    let row = &list("where=kind:any:cancel_policy&search=aa").await[0];
    assert_eq!((&row["says"]["early"], &row["says"]["cooling_days"]), (&json!("99.00 USD"), &json!("10 days")));
    let says = async |id: &str| ok(office.ada.post(&format!("/v1/content/{id}/preview"), json!({ "club_id": NORTH })).await)["says"].clone();
    assert_eq!(
        says(&leaving).await,
        "Members can leave when their notice is over. Whoever leaves within 10 days of joining gets everything back. Leaving before the shortest stay is over costs 99.00 USD, and never more than what is left."
    );

    // What is typed is said at once, also of a rule that is live and has no draft yet. Nothing is saved by it.
    let typed = json!({ "club_id": NORTH, "values": { "days_a_year": 77 } });
    let said = ok(office.ada.post(&format!("/v1/content/{north}/preview"), typed).await);
    assert!(said["says"].as_str().unwrap().contains("77 days"), "{said}");
    assert!(office.read(&north).await["draft"].is_null());

    // What was published before rules were followed is not called live, here or among the products.
    sqlx::query("INSERT INTO catalog.not_applied SELECT id FROM catalog.version WHERE item_id = $1::uuid").bind(&north).execute(&c.pool).await.unwrap();
    assert_eq!(list(&format!("{mine}&where=state:any:not_applied")).await[0]["name"], "Aa north");
    let among = ok(office.ada.get("/v1/content/page?where=kind:any:freeze_policy&where=state:any:not_applied").await);
    assert_eq!(among["rows"][0]["name"], "Aa north");
    assert_eq!(office.ada.get("/v1/rules/marks").await.status, 200);
    assert_eq!(c.desk.get("/v1/rules/page").await.status, 403);
}

/// The desk is told the commitment that holds at its own club.
#[sqlx::test]
async fn the_desk_sees_the_commitment_of_its_club(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    office.publish(SOLO, json!({ "commitment_months": 12, "at_clubs": [{ "clubs": [NORTH], "commitment_months": 6 }] })).await;
    for (club, months) in [(NORTH, 6), (SOUTH, 12)] {
        let shown = ok(office.ada.get(&format!("/v1/desk/plans?club_id={club}")).await);
        let solo = shown["plans"].as_array().unwrap().iter().find(|p| p["id"] == SOLO).unwrap().clone();
        assert_eq!(solo["commitment_months"], json!(months), "{solo}");
    }
}

#[sqlx::test]
async fn a_booked_class_opens_nothing_while_frozen_by_the_rule_or_after_leaving(pool: PgPool) {
    let c = open(pool).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "max_days": 30 })).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    let staff = common::with_key(&c.app, &["schedule.read", "schedule.write", "bookings.write", "people.read"]).await;
    let made = async |path: &str, body: Value| ok(staff.send("POST", path, Some(body)).await);
    let group = made("/v1/activity-groups", json!({ "name": "Studio" })).await["id"].clone();
    let row = json!({ "group_id": group, "kind": "class", "name": "Row", "minutes": 60, "capacity": 9, "entitlement": "classes" });
    let row = made("/v1/activities", row).await["id"].clone();
    let class = async |on: i64, clock: &str| {
        made("/v1/schedule/sessions", json!({ "activity_id": row, "club_id": NORTH, "starts_local": format!("{}T{clock}", day(on)), "publish": true })).await
    };
    let wants = |class: &Value| json!({ "session_id": class["id"], "person_id": ADA });
    let early = class(5, "07:15").await;
    made("/v1/bookings", wants(&early)).await;
    // From now on the plan opens the club from ten to four, so only the place opens it for the early class.
    let hours = "INSERT INTO access.plan_access (id, plan_id, days, opens, closes) VALUES (gen_random_uuid(), $1::uuid, '{1,2,3,4,5,6,7}', 600, 960)";
    sqlx::query(hours).bind(FAMILY).execute(&c.pool).await.unwrap();
    let door = async || {
        let at: chrono::DateTime<chrono::Utc> = early["starts_at"].as_str().unwrap().parse().unwrap();
        harbor::access::may_enter(&mut c.pool.acquire().await.unwrap(), ADA.parse().unwrap(), NORTH.parse().unwrap(), at).await.unwrap().reason
    };
    let freeze = |until: i64| json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(4), "until": day(until) });
    c.refused(&id, freeze(44), "30 days").await;
    assert_eq!(door().await, "booked", "a freeze that the rule refused stops nobody");

    let frozen = c.made(&id, freeze(6)).await;
    assert_eq!(door().await, "frozen");
    let (noon, before) = (class(5, "12:00").await, class(2, "12:00").await);
    let no = staff.send("POST", "/v1/bookings", Some(wants(&noon))).await;
    assert_eq!(no.status, 422, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("no membership or pack that covers this"), "{}", no.body);
    made("/v1/bookings", wants(&before)).await;

    assert!(c.undo(&frozen, c.row(&id).await.2.into()).await.status.is_success());
    assert_eq!(door().await, "booked");
    made("/v1/bookings", wants(&noon)).await;
    c.made(&id, json!({ "kind": "cancel", "last_day": day(3) })).await;
    assert_eq!(door().await, "ended");
}

/// A membership that was moved in keeps the notice its member agreed to, or gets a shorter one. A sale takes what is on the plan.
#[sqlx::test]
async fn a_longer_notice_does_not_reach_members_who_were_moved_in(pool: PgPool) {
    let c = open(pool).await;
    let office = Office::open(&c).await;
    let ada = c.old(SOLO, ADA, 4900, -400, None).await;
    let notice = async |id: &str| c.read(id).await["notice_days"].as_i64().unwrap();
    assert_eq!(notice(&ada).await, 30);
    for (plan, theirs) in [(60, 30), (10, 10), (45, 30)] {
        office.publish(SOLO, json!({ "notice_days": plan })).await;
        assert_eq!(notice(&ada).await, theirs, "{plan} on the plan");
    }
    let ben = c.join(SOLO, BEN, &[], 0).await;
    // Another one at one club changes nothing at the others.
    office.publish(SOLO, json!({ "at_clubs": [{ "clubs": [SOUTH], "notice_days": 5 }] })).await;
    assert_eq!((notice(&ada).await, notice(&ben).await), (30, 45));
    office.publish(SOLO, json!({ "at_clubs": [{ "clubs": [NORTH], "notice_days": 90 }] })).await;
    assert_eq!((notice(&ada).await, notice(&ben).await), (30, 45));

    // Moved in after that, by a program that does not know of any of this.
    let cam = c.old(SOLO, CAM, 4900, -100, None).await;
    assert_eq!(notice(&cam).await, 90);
    // A change made in Harbor writes down what they agreed to.
    c.made(&ada, json!({ "kind": "free_days", "until": day(3) })).await;
    assert_eq!(notice(&ada).await, 30);
    let signed: Option<i32> = sqlx::query_scalar("SELECT memberships.notice_signed($1::uuid)").bind(&ada).fetch_one(&c.pool).await.unwrap();
    assert_eq!(signed, Some(30));
}
