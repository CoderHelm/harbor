#![allow(clippy::unwrap_used)]
//! Every rule of a membership over time, on a real database.

mod common;

use chrono::Datelike;
use common::club::*;
use common::{A_NEW_KEY, Browser, list_file, with_key, with_person};
use harbor::app::{App, Job, Work};
use serde_json::{Value, json};
use sqlx::PgPool;

fn v(x: &Value) -> i64 {
    x["version"].as_i64().unwrap()
}

/// What the rows say is what the changes say, for every membership with changes.
async fn rows_agree(c: &Club) {
    let ids: Vec<(uuid::Uuid,)> = sqlx::query_as("SELECT membership_id FROM memberships.membership_start").fetch_all(&c.pool).await.unwrap();
    for (id,) in ids {
        let held = c.read(&id.to_string()).await;
        let (state, ends, _) = c.row(&id.to_string()).await;
        assert_eq!(held["state"], json!(state));
        assert_eq!(held["outlook"]["ends_on"], json!(ends));
        let (price,): (i64,) =
            sqlx::query_as("SELECT amount_minor FROM memberships.price_on($1, $2::date)").bind(id).bind(day(0)).fetch_one(&c.pool).await.unwrap();
        if ["active", "frozen"].contains(&state.as_str()) {
            assert_eq!(held["price_minor"], json!(price), "{held}");
        }
    }
}

#[sqlx::test]
async fn joining_shows_the_price_first_and_then_sells_it(pool: PgPool) {
    let c = open(pool).await;
    let ask = json!({ "plan_id": FAMILY, "club_id": NORTH, "holder_id": ADA, "covers": [BEN, DOT], "payer_id": ADA, "starts_on": day(0), "reason": "Moved to the area" });
    let quote = c.desk.send("POST", "/v1/memberships/preview", Some(ask.clone())).await;
    assert_eq!(quote.status, 200, "{}", quote.body);
    assert_eq!((quote.body["price_minor"].as_i64(), quote.body["plan_price"]["price_minor"].as_i64()), (Some(12900), Some(12900)));
    assert!(quote.body["warnings"].to_string().contains("Dot Moss is under 18 and nobody"), "{}", quote.body);
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership").await, 3, "a preview saves nothing");
    assert_eq!(c.count("SELECT count(*) FROM billing.account").await, 1, "not even an account");

    let r = c.sell(ask).await;
    assert_eq!((r.status.as_u16(), r.body["state"].as_str()), (201, Some("active")), "{}", r.body);
    let held = c.read(r.body["id"].as_str().unwrap()).await;
    assert_eq!(held["people"].as_array().unwrap().len(), 3);
    assert_eq!(held["cool_off_until"], json!(day(14)));
    assert_eq!(c.count("SELECT count(*) FROM platform.outbox_event WHERE type = 'membership.joined'").await, 1);
    let events: Vec<(Value,)> = sqlx::query_as("SELECT data FROM platform.outbox_event").fetch_all(&c.pool).await.unwrap();
    assert!(!format!("{events:?}").contains("Moss"), "events never carry names");
}

#[sqlx::test]
async fn joining_is_refused_with_the_reason(pool: PgPool) {
    let c = open(pool).await;
    let ask = |over: Value| {
        let mut b = json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": ADA, "payer_id": ADA, "starts_on": day(0), "reason": "Walked in" });
        b.as_object_mut().unwrap().extend(over.as_object().unwrap().clone());
        b
    };
    for (over, says) in [
        (json!({ "covers": [BEN] }), "covers up to 1 people"),
        (json!({ "payer_id": DOT }), "under 18 cannot be the payer"),
        (json!({ "starts_on": day(-1) }), "today or a later day"),
        (json!({ "reason": "  " }), "Say why"),
        (json!({ "price_minor": 0, "price_reason": "staff_override" }), "complimentary or an employee"),
        (json!({ "price_minor": 0, "price_reason": "complimentary" }), "has to approve"),
        (json!({ "price_minor": 100, "price_reason": "employee", "approved_by": STAFF }), "cost nothing"),
        (json!({ "price_minor": 100, "price_reason": "imported" }), "Choose one of the reasons"),
        (json!({ "holder_id": SOLO }), "no such person"),
    ] {
        let r = c.post("/v1/memberships", None, ask(over)).await;
        assert!(r.status.is_client_error() && r.body.to_string().contains(says), "{} is not {says}", r.body);
    }
    let r = c.post("/v1/memberships", None, ask(json!({ "price_minor": 0, "price_reason": "complimentary", "approved_by": STAFF }))).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(c.read(r.body["id"].as_str().unwrap()).await["prices"][0]["approved_by"], json!("Kai Rowe"));

    let b = c.post(&format!("/v1/people/{CAM}/blocks"), None, json!({ "scope": ["buy"], "reason": "Unpaid damage" })).await;
    assert_eq!(b.status, 201, "{}", b.body);
    let r = c.post("/v1/memberships", None, ask(json!({ "holder_id": CAM, "payer_id": CAM }))).await;
    assert!(r.body.to_string().contains("blocked from buying: Unpaid damage"), "{}", r.body);
}

#[sqlx::test]
async fn a_freeze_shows_its_effect_takes_effect_and_ends_by_itself(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    let seen = c
        .desk
        .send(
            "POST",
            &format!("/v1/memberships/{id}/changes/preview"),
            Some(json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(3), "until": day(32) })),
        )
        .await
        .body;
    let states: Vec<&str> = seen["after"]["moments"].as_array().unwrap().iter().map(|m| m["state"].as_str().unwrap()).collect();
    assert_eq!(states, ["active", "frozen", "active"]);
    assert_eq!(seen["after"]["commitment_ends_on"], json!(day(130)), "30 days are added to the commitment");
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change").await, 0);

    let made = c.made(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(3), "until": day(32) })).await;
    assert_eq!(made["state"], json!("scheduled"));
    assert_eq!(c.row(&id).await.0, "active");
    c.refused(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(20), "until": day(40) }), "frozen").await;
    c.settle(3).await;
    assert_eq!(c.row(&id).await.0, "frozen");
    c.settle(32).await;
    assert_eq!(c.row(&id).await.0, "frozen", "the last day counts");
    c.settle(33).await;
    assert_eq!(c.row(&id).await.0, "active");
    assert_eq!(c.count("SELECT count(*) FROM platform.outbox_event WHERE type = 'membership.state_changed'").await, 2);
}

#[sqlx::test]
async fn missed_days_are_caught_up_in_order_and_only_once(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    c.made(&id, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(5), "until": day(9) })).await;
    c.made(&id, json!({ "kind": "price", "price_minor": 9900, "price_reason": "staff_override", "on": day(12) })).await;
    c.made(&id, json!({ "kind": "cancel", "last_day": day(20) })).await;
    // Nothing ran for a month. Two run at the same moment.
    tokio::join!(c.settle(30), c.settle(30));
    assert_eq!(c.row(&id).await.0, "ended");
    let told: Vec<(String, Value)> =
        sqlx::query_as("SELECT type, data FROM platform.outbox_event WHERE type IN ('membership.state_changed', 'membership.change_applied') ORDER BY id")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    let told: Vec<String> =
        told.iter()
            .map(|(k, d)| {
                if k.ends_with("applied") { d["kind"].as_str().unwrap().into() } else { format!("{} {}", d["to"].as_str().unwrap(), d["on"].as_str().unwrap()) }
            })
            .collect();
    let want =
        ["freeze".to_string(), format!("frozen {}", day(5)), format!("active {}", day(10)), "price".into(), "cancel".into(), format!("ended {}", day(21))];
    assert_eq!(told, want);
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change WHERE state = 'done'").await, 3);
}

#[sqlx::test]
async fn work_that_is_stopped_carries_on(pool: PgPool) {
    let c = open(pool).await;
    for p in [ADA, BEN, CAM] {
        let id = c.old(FAMILY, p, 12900, -10, None).await;
        c.made(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(1) })).await;
    }
    let later = chrono::Utc::now() + chrono::Duration::days(1);
    let past = std::time::Instant::now();
    assert!(!harbor::memberships::settle::run(&crate::common::program(&c.app).await, later, Some(past)).await.unwrap(), "no time, so not finished");
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership WHERE state = 'frozen'").await, 0);
    assert!(harbor::memberships::settle::run(&crate::common::program(&c.app).await, later, None).await.unwrap());
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership WHERE state = 'frozen'").await, 3);
}

#[sqlx::test]
async fn work_that_is_overdue_is_noticed(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(FAMILY, ADA, 12900, -10, None).await;
    c.settle(0).await;
    crate::common::program(&c.app).await.publish().await;
    assert_eq!(harbor::watch::overdue(&crate::common::program(&c.app).await).await.unwrap(), [], "a day like any other");
    // A day nobody changed the membership on, and an event nobody handed on.
    sqlx::query("UPDATE memberships.membership SET next_on = (now() - interval '3 days')::date WHERE id = $1::uuid").bind(&id).execute(&c.pool).await.unwrap();
    let late = "INSERT INTO platform.outbox_event (id, occurred_at, type, subject_type, subject_id, sequence, actor, data)
                VALUES (gen_random_uuid(), now() - interval '3 hours', 'person.updated', 'person', gen_random_uuid(), 1, '{}', '{}')";
    sqlx::query(late).execute(&c.pool).await.unwrap();
    assert_eq!(harbor::watch::overdue(&crate::common::program(&c.app).await).await.unwrap(), [("memberships_late", 1), ("events_late", 1)]);
}

/// The day of this one came three days ago, and the database refuses what is to be written.
async fn breaks(c: &Club, id: &str) {
    let sql = format!(
        "UPDATE memberships.membership SET next_on = '{}' WHERE id = '{id}';
         CREATE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'it breaks'; END $$;
         CREATE TRIGGER breaks BEFORE UPDATE ON memberships.membership FOR EACH ROW WHEN (NEW.id = '{id}') EXECUTE FUNCTION public.breaks()",
        day(-3)
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
}

async fn mended(c: &Club) {
    sqlx::raw_sql("DROP TRIGGER breaks ON memberships.membership; DROP FUNCTION public.breaks()").execute(&c.pool).await.unwrap();
}

const NOTED: &str = "SELECT coalesce(sum(tries), 0)::bigint FROM platform.job_try WHERE kind = 'membership'";

#[sqlx::test]
async fn one_that_cannot_be_updated_is_shown_and_tried_again(pool: PgPool) {
    let c = open(pool).await;
    let ada = c.old(FAMILY, ADA, 12900, -10, None).await;
    let ben = c.old(FAMILY, BEN, 12900, -10, None).await;
    c.settle(0).await;
    assert_eq!(c.read(&ada).await["not_updated_since"], json!(null));
    breaks(&c, &ada).await;
    sqlx::query("UPDATE memberships.membership SET next_on = $2::date WHERE id = $1::uuid").bind(&ben).bind(day(-3)).execute(&c.pool).await.unwrap();
    c.settle(0).await;
    assert_eq!(c.read(&ada).await["not_updated_since"], json!(day(-3)));
    assert_eq!(c.read(&ben).await["not_updated_since"], json!(null), "it holds up nobody else");
    // Once a day, and the alarm goes on all the time.
    c.settle(0).await;
    assert_eq!(c.count(NOTED).await, 1);
    c.settle(1).await;
    assert_eq!(c.count(NOTED).await, 2);
    let program = crate::common::program(&c.app).await;
    let late = || async { harbor::watch::overdue(&program).await.unwrap().into_iter().filter(|o| o.0 != "events_late").collect::<Vec<_>>() };
    assert_eq!(late().await, [("memberships_late", 1)]);
    // Nobody begins it again like a longer job, and that is all an earlier version does with what it finds there.
    harbor::jobs::take_up(&program, true).await.unwrap();
    assert_eq!((c.count(NOTED).await, late().await), (2, vec![("memberships_late", 1)]));

    let found = c.desk.get("/v1/people/page?where=needs:any:up_to_date").await.body;
    assert_eq!(
        (found["rows"].as_array().unwrap().len(), &found["rows"][0]["id"], &found["rows"][0]["needs"]),
        (1, &json!(ADA), &json!("up_to_date")),
        "{found}"
    );
    let attention = || async { c.desk.get("/v1/overview").await.body["attention"].as_array().unwrap().iter().find(|a| a["code"] == "not_up_to_date").cloned() };
    assert_eq!(attention().await.unwrap()["count"], 1);

    let path = format!("/v1/memberships/{ada}/catch-up");
    assert_eq!(c.post(&path, None, json!({})).await.status, 409);
    assert_eq!(c.count(NOTED).await, 3);
    mended(&c).await;
    let done = c.post(&path, None, json!({})).await;
    assert_eq!(done.status, 204, "{}", done.body);
    assert_eq!((c.count(NOTED).await, late().await, attention().await), (0, vec![], None));
    assert_eq!(c.read(&ada).await["not_updated_since"], json!(null));
    assert_eq!(c.post(&path, None, json!({})).await.status, 204, "there is nothing to do any more");

    // While Harbor is being updated, the version before may bring one up to date and leave the note.
    sqlx::query("INSERT INTO platform.job_try (kind, job_id, tries, last_at) VALUES ('membership', $1::uuid, 1, now())")
        .bind(&ada)
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!((c.read(&ada).await["not_updated_since"].clone(), attention().await, late().await), (json!(null), None, vec![]));
}

#[sqlx::test]
async fn one_that_was_changed_is_tried_at_once(pool: PgPool) {
    let c = open(pool).await;
    let ada = c.old(FAMILY, ADA, 12900, -10, None).await;
    c.settle(0).await;
    breaks(&c, &ada).await;
    c.settle(0).await;
    mended(&c).await;
    c.settle(0).await;
    assert_eq!(c.count(NOTED).await, 1, "it is left alone for a day");
    sqlx::query("UPDATE memberships.membership SET updated_at = clock_timestamp() WHERE id = $1::uuid").bind(&ada).execute(&c.pool).await.unwrap();
    c.settle(0).await;
    assert_eq!(c.count(NOTED).await, 0);
    // What a person does writes it as well.
    breaks(&c, &ada).await;
    c.settle(0).await;
    mended(&c).await;
    assert_eq!(c.count(NOTED).await, 1);
    c.made(&ada, json!({ "kind": "price", "price_minor": 9900, "price_reason": "staff_override", "on": day(12) })).await;
    assert_eq!(c.count(NOTED).await, 0);
}

#[sqlx::test]
async fn cancelling_goes_by_notice_and_commitment(pool: PgPool) {
    let c = open(pool).await;
    let committed = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    let r = c.change(&committed, json!({ "kind": "cancel", "last_day": day(40) })).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str().or(r.body["kind"].as_str())), (409, Some("terms")), "{}", r.body);
    assert!(r.body.to_string().contains("Committed until"));
    let made = c.made(&committed, json!({ "kind": "cancel" })).await;
    assert_eq!(c.row(&committed).await.1, Some(day(100)), "the first day the terms allow");
    assert_eq!(c.undo(&made, v(&made)).await.status, 200);
    assert_eq!(c.row(&committed).await.1, None);
    let made = c.made(&committed, json!({ "kind": "cancel", "last_day": day(40), "waive": true })).await;
    assert_eq!(c.row(&committed).await.1, Some(day(40)));
    let ahead = c.read(&committed).await["ahead"].clone();
    assert_eq!((ahead[0]["waived"].clone(), ahead[0]["on"].clone()), (json!(true), json!(day(40))));
    c.refused(&committed, json!({ "kind": "cancel", "last_day": day(50) }), "").await;
    assert_eq!(made["state"], json!("scheduled"));

    let free = c.old(SOLO, BEN, 4900, -500, None).await;
    c.refused(&free, json!({ "kind": "cancel", "last_day": day(10) }), "30 days of notice").await;
    c.made(&free, json!({ "kind": "cancel" })).await;
    assert_eq!(c.row(&free).await.1, Some(day(30)));
}

#[sqlx::test]
async fn buying_out_costs_what_the_terms_say(pool: PgPool) {
    let c = open(pool).await;
    ruled(&c.pool, "cancel_policy", None, json!({ "early_percent": 50 })).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    let ask = json!({ "kind": "buy_out", "last_day": day(30) });
    let seen = c.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask.clone())).await.body;
    let fee = seen["fee_minor"].as_i64().unwrap();
    // 70 days at 49.00 a month is between 105 and 125, and half of that is owed.
    assert!((5_250..6_250).contains(&fee), "{seen}");
    c.refused(&id, json!({ "kind": "buy_out", "last_day": day(30), "fee_minor": 100 }), "Leaving before").await;
    // More than what is left takes a person who may go against the terms. So does a freeze that costs more than a month.
    for (wrong, says) in [
        (json!({ "kind": "buy_out", "last_day": day(30), "fee_minor": 49_000 }), "at most, which is what is left until"),
        (json!({ "kind": "freeze", "freeze_kind": "medical", "until": day(20), "fee_minor": 15_000 }), "can cost 49.00 USD at most"),
    ] {
        let r = c.change(&id, wrong.clone()).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some("fee_minor")), "{}", r.body);
        assert!(r.body["detail"].as_str().unwrap().contains(says), "{}", r.body);
    }
    // A day that has passed takes the same person, for one that was wrong and is entered again.
    let late = json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(-20), "until": day(-10) });
    let past = c.old(SOLO, BEN, 4900, -200, None).await;
    let r = c.change(&past, late).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (409, Some("terms")), "{}", r.body);
    let early = json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(-70), "until": day(-10), "waive": true });
    assert_eq!(c.change(&past, early).await.status, 422, "that is before the first of last month");
    c.made(&past, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(-20), "until": day(-10), "waive": true })).await;
    c.made(&id, ask).await;
    let (from, to) = (day(0).parse().unwrap(), day(60).parse().unwrap());
    let due = harbor::memberships::due(&mut c.pool.acquire().await.unwrap(), from, to, 1, None, 100).await.unwrap();
    let mine = due.iter().find(|d| d.membership_id.to_string() == id).unwrap();
    assert_eq!(mine.once.iter().map(|o| o.amount_minor).collect::<Vec<_>>(), [fee]);
    c.refused(&c.old(FAMILY, BEN, 12900, -10, None).await, json!({ "kind": "buy_out" }), "costs nothing").await;
}

#[sqlx::test]
async fn cooling_off_takes_the_sale_back_whole(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(SOLO, ADA, &[], 0).await;
    c.made(&id, json!({ "kind": "cool_off" })).await;
    assert_eq!(c.row(&id).await.0, "ended");
    assert_eq!(c.read(&id).await["void"], json!(true));
    let (from, to) = (day(-40).parse().unwrap(), day(60).parse().unwrap());
    let due = harbor::memberships::due(&mut c.pool.acquire().await.unwrap(), from, to, 1, None, 100).await.unwrap();
    assert!(due.iter().all(|d| d.membership_id.to_string() != id), "nothing is owed");
    let old = c.old(SOLO, BEN, 4900, -20, None).await;
    c.refused(&old, json!({ "kind": "cool_off" }), "taken back within 14 days").await;
    c.refused(&id, json!({ "kind": "cool_off" }), "has ended").await;
}

#[sqlx::test]
async fn one_that_has_not_started_is_called_off_for_nothing(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(SOLO, ADA, &[], 10).await;
    assert_eq!(c.row(&id).await.0, "pending");
    c.refused(&id, json!({ "kind": "buy_out" }), "has not started").await;
    let made = c.made(&id, json!({ "kind": "cancel" })).await;
    assert_eq!(c.row(&id).await.0, "ended");
    assert_eq!(c.undo(&made, v(&made)).await.status, 200, "the same day it can come back");
    assert_eq!(c.row(&id).await.0, "pending");
    c.settle(10).await;
    assert_eq!(c.row(&id).await.0, "active");
}

#[sqlx::test]
async fn a_plan_change_brings_its_price_terms_and_people(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[BEN, DOT], 0).await;
    c.refused(&id, json!({ "kind": "change_plan", "plan_id": FAMILY }), "already on this plan").await;
    c.refused(&id, json!({ "kind": "change_plan", "plan_id": SOLO, "on": day(5) }), "covers").await;
    let ask = json!({ "kind": "change_plan", "plan_id": SOLO, "on": day(5), "keep": [ADA] });
    let seen = c.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask.clone())).await.body;
    assert!(seen["lost"].to_string().contains("Ben Moss"), "{seen}");
    c.made(&id, ask).await;
    c.settle(5).await;
    let (plan, price, people): (String, i64, i64) = sqlx::query_as(
        "SELECT p.name, (SELECT amount_minor FROM memberships.membership_price_line WHERE membership_id = m.id AND ends_on IS NULL),
           (SELECT count(*) FROM memberships.membership_person WHERE membership_id = m.id AND ends_on IS NULL) FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE m.id = $1::uuid",
    )
    .bind(&id)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!((plan.as_str(), price, people), ("Solo", 4900, 1));
    assert_eq!(
        c.count("SELECT count(*) FROM memberships.membership_price_line WHERE amount_minor = 12900 AND ends_on IS NOT NULL").await,
        1,
        "the old price stays in the history"
    );
}

#[sqlx::test]
async fn transfers_move_who_pays_and_where(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[DOT], 0).await;
    c.refused(&id, json!({ "kind": "transfer_club", "club_id": NORTH }), "already at this club").await;
    c.made(&id, json!({ "kind": "transfer_club", "club_id": SOUTH })).await;
    let held = c.read(&id).await;
    assert_eq!((held["club"].as_str(), held["payer"].as_str(), held["price_minor"].as_i64()), (Some("Tidewater South"), Some("Ada Moss"), Some(12900)));
    c.refused(&id, json!({ "kind": "transfer_person", "person_id": ADA }), "already hold it").await;
    c.made(&id, json!({ "kind": "transfer_person", "person_id": BEN })).await;
    let held = c.read(&id).await;
    assert_eq!((held["holder_id"].as_str(), held["payer"].as_str()), (Some(BEN), Some("Ben Moss")), "{held}");
    c.refused(&id, json!({ "kind": "change_payer", "payer_id": DOT }), "under 18").await;
    c.made(&id, json!({ "kind": "change_payer", "payer_id": EVE })).await;
    assert_eq!(c.read(&id).await["payer"], json!("Eve Lund"));
    rows_agree(&c).await;
}

#[sqlx::test]
async fn a_change_of_who_pays_takes_somebody_who_just_signed_in(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    let proved = async |how: &'static str| sqlx::query(how).execute(&c.pool).await.unwrap();
    let (long_ago, now) =
        ("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'", "UPDATE platform.staff_session SET proved_at = now()");
    let refused = |r: common::Reply| assert!(r.status == 403 && r.body["type"] == "prove_again", "{} {}", r.status, r.body);
    proved(long_ago).await;
    // Now or later, by itself or because somebody else holds it from then on.
    for change in [
        json!({ "kind": "change_payer", "payer_id": EVE }),
        json!({ "kind": "change_payer", "payer_id": EVE, "on": day(20) }),
        json!({ "kind": "transfer_person", "person_id": BEN }),
        json!({ "kind": "transfer_person", "person_id": BEN, "payer_id": EVE }),
    ] {
        refused(c.change(&id, change).await);
    }
    assert_eq!(c.read(&id).await["payer"], json!("Ada Moss"));
    // Whoever holds it next, the same person goes on paying.
    c.made(&id, json!({ "kind": "transfer_person", "person_id": BEN, "payer_id": ADA })).await;

    // Taking it back would charge the other one again.
    proved(now).await;
    let made = c.made(&id, json!({ "kind": "change_payer", "payer_id": EVE, "on": day(20) })).await;
    let undo = format!("/v1/membership-changes/{}/undo", made["id"].as_str().unwrap());
    proved(long_ago).await;
    refused(c.post(&undo, made["version"].as_i64(), json!({})).await);
    proved(now).await;
    assert_eq!(c.post(&undo, made["version"].as_i64(), json!({})).await.status, 200);
}

#[sqlx::test]
async fn prices_people_extras_and_free_days(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    c.refused(&id, json!({ "kind": "price", "price_minor": 12900, "price_reason": "staff_override" }), "costs already").await;
    c.refused(&id, json!({ "kind": "price", "price_minor": 0, "price_reason": "employee" }), "has to approve").await;
    c.made(&id, json!({ "kind": "price", "price_minor": 9900, "price_reason": "promotion", "on": day(0), "until": day(30) })).await;
    let held = c.read(&id).await;
    assert_eq!(held["price_minor"], json!(9900));
    assert!(held["ahead"].to_string().contains("Usual price again"), "{held}");
    c.made(&id, json!({ "kind": "add_person", "person_id": BEN })).await;
    c.refused(&id, json!({ "kind": "add_person", "person_id": BEN }), "already covered").await;
    c.made(&id, json!({ "kind": "add_person", "person_id": CAM })).await;
    c.made(&id, json!({ "kind": "add_person", "person_id": DOT })).await;
    c.refused(&id, json!({ "kind": "add_person", "person_id": EVE }), "cover").await;
    c.made(&id, json!({ "kind": "remove_person", "person_id": CAM, "on": day(3) })).await;
    c.made(&id, json!({ "kind": "add_addon", "name": "Locker", "price_minor": 1500, "cadence": "monthly", "while_frozen": true })).await;
    let held = c.read(&id).await;
    let locker = held["addons"][0]["id"].clone();
    assert_eq!(held["addons"][0]["price_minor"], json!(1500));
    c.made(&id, json!({ "kind": "end_addon", "addon_id": locker, "on": day(10) })).await;
    c.refused(&id, json!({ "kind": "free_days", "until": day(-1) }), "").await;
    c.made(&id, json!({ "kind": "free_days", "on": day(1), "until": day(7) })).await;
    c.made(&id, json!({ "kind": "cancel", "last_day": day(20) })).await;
    c.refused(&id, json!({ "kind": "add_addon", "name": "Towels", "price_minor": 500, "cadence": "monthly", "while_frozen": false, "on": day(25) }), "").await;
    c.refused(&id, json!({ "kind": "extend", "ends_on": day(20) }), "already runs until").await;
    let later = c.made(&id, json!({ "kind": "extend", "ends_on": day(40) })).await;
    assert_eq!(c.row(&id).await.1, Some(day(40)));
    assert_eq!(c.undo(&later, c.row(&id).await.2.into()).await.status, 200);
    assert_eq!(c.row(&id).await.1, Some(day(20)), "without it the last day is the one that was planned");
    c.made(&id, json!({ "kind": "extend", "ends_on": null })).await;
    assert_eq!(c.row(&id).await.1, None);
    rows_agree(&c).await;
}

#[sqlx::test]
async fn undo_only_before_it_is_part_of_the_record(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(FAMILY, ADA, 12900, -30, None).await;
    let freeze = c.made(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(5) })).await;
    let back = c.made(&id, json!({ "kind": "unfreeze", "on": day(8) })).await;
    let r = c.undo(&freeze, v(&back)).await;
    assert!(r.status == 409 && r.body.to_string().contains("Undo that one first"), "{}", r.body);
    assert_eq!(c.undo(&back, v(&freeze)).await.status, 412, "someone changed it since");
    let r = c.undo(&back, v(&back)).await;
    assert_eq!(r.status, 200);
    assert_eq!(c.undo(&back, v(&r.body)).await.status, 409, "only once");
    assert_eq!(c.undo(&freeze, v(&r.body)).await.status, 200);
    let past: (i64,) = sqlx::query_as("SELECT count(*) FROM memberships.membership_change WHERE state = 'undone'").fetch_one(&c.pool).await.unwrap();
    assert_eq!(past.0, 2, "both stay on record");

    let done = c.made(&id, json!({ "kind": "freeze", "freeze_kind": "medical" })).await;
    sqlx::raw_sql("ALTER TABLE memberships.membership_change DISABLE TRIGGER USER; UPDATE memberships.membership_change SET made_at = now() - interval '2 days' WHERE state = 'done'; ALTER TABLE memberships.membership_change ENABLE TRIGGER USER")
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.undo(&done, v(&done)).await;
    assert!(r.status == 409 && r.body.to_string().contains("part of the record"), "{}", r.body);
}

#[sqlx::test]
async fn many_at_once_make_one_change(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(FAMILY, ADA, 12900, -30, None).await;
    let version = v(&c.read(&id).await);
    let path = format!("/v1/memberships/{id}/changes");
    let ask = || json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(2), "reason": "Knee" });
    let all = futures_join(&c, &path, version, ask).await;
    assert_eq!(all.iter().filter(|s| **s == 201).count(), 1, "{all:?}");
    assert_eq!(all.iter().filter(|s| **s == 412 || **s == 409).count(), 7, "{all:?}");
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change").await, 1);

    // The same request sent again gets the same answer and does nothing.
    let id = c.old(FAMILY, BEN, 12900, -30, None).await;
    let version = v(&c.read(&id).await);
    let again =
        common::Client { app: c.app.clone(), headers: c.desk.headers.clone() }.with("idempotency-key", "once").with("if-match", &format!("\"{version}\""));
    let path = format!("/v1/memberships/{id}/changes");
    let one = again.send("POST", &path, Some(ask())).await;
    let two = again.send("POST", &path, Some(ask())).await;
    assert_eq!((one.status, &one.body), (two.status, &two.body));
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change").await, 2);
}

async fn futures_join(c: &Club, path: &str, version: i64, ask: impl Fn() -> Value) -> Vec<u16> {
    let mut all = tokio::task::JoinSet::new();
    for n in 0..8 {
        let client = common::Client { app: c.app.clone(), headers: c.desk.headers.clone() }
            .with("idempotency-key", &format!("race {n}"))
            .with("if-match", &format!("\"{version}\""));
        let (path, body) = (path.to_string(), ask());
        all.spawn(async move { client.send("POST", &path, Some(body)).await.status.as_u16() });
    }
    all.join_all().await
}

#[sqlx::test]
async fn the_database_keeps_the_history(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(FAMILY, ADA, 12900, -30, None).await;
    c.made(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(2), "until": day(9) })).await;
    for sql in [
        "DELETE FROM memberships.membership_change",
        "UPDATE memberships.membership_change SET reason = 'Something else'",
        "UPDATE memberships.membership_change SET effective_on = effective_on + 1",
        "DELETE FROM memberships.membership_start",
        "UPDATE memberships.membership_start SET life = '{}'",
        "INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) SELECT gen_random_uuid(), membership_id, 1, 'USD', 'staff_override', current_date FROM memberships.membership_price_line",
        "INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on, ends_on) SELECT gen_random_uuid(), membership_id, person_id, 'covered', current_date, current_date + 1 FROM memberships.membership_person",
    ] {
        assert!(sqlx::query(sql).execute(&c.pool).await.is_err(), "{sql}");
    }
}

#[sqlx::test]
async fn only_those_who_may_and_only_their_clubs(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    let reader = with_key(&c.app, &["memberships.read", "people.read"]).await;
    assert_eq!(reader.get(&format!("/v1/memberships/{id}")).await.status, 200);
    let ask = json!({ "kind": "cancel", "reason": "x" });
    let look = format!("/v1/memberships/{id}/changes/preview");
    assert_eq!(reader.send("POST", &look, Some(ask.clone())).await.status, 200, "whoever may read a membership may look at a change");
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change").await, 0, "and changes nothing by it");
    let other = with_key(&c.app, &["export.read"]).await;
    assert_eq!(other.send("POST", &look, Some(ask)).await.status, 403);
    for path in [
        format!("/v1/memberships/{id}"),
        format!("/v1/people/{ADA}/memberships"),
        format!("/v1/people/{ADA}/timeline"),
        "/v1/membership-changes".into(),
        "/v1/membership-changes/page".into(),
        "/v1/price-increases".into(),
        "/v1/price-increases/page".into(),
        "/v1/companies".into(),
        format!("/v1/people/{ADA}/family"),
    ] {
        assert_eq!(other.get(&path).await.status, 403, "{path}");
    }
}

#[sqlx::test]
async fn someone_at_one_club_learns_nothing_of_another(pool: PgPool) {
    let c = open(pool).await;
    let [north, south]: [uuid::Uuid; 2] = [NORTH, SOUTH].map(|id| id.parse().unwrap());
    sqlx::query("UPDATE people.person SET home_club_id = CASE WHEN first_name IN ('Ben', 'Dot') THEN $1 ELSE $2 END")
        .bind(south)
        .bind(north)
        .execute(&c.pool)
        .await
        .unwrap();
    Browser::staff(&c.app, "ada@example.com", &[]).await;
    let desk = Browser::staff(&c.app, "grace@example.com", &[("Member services", Some(vec![north]))]).await;
    let made = async |path: &str, body: Value| {
        let r = c.post(path, None, body).await;
        assert!(r.status.is_success(), "{path}: {}", r.body);
        r.body
    };
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let price = json!({ "price_minor": 12900, "price_reason": "staff_override" });
    let sell = |club: &str, holder: &str, payer: &str| {
        let mut ask = json!({ "plan_id": FAMILY, "club_id": club, "holder_id": holder, "payer_id": payer, "starts_on": day(0), "reason": "Walked in" });
        ask.as_object_mut().unwrap().extend(price.as_object().unwrap().clone());
        ask
    };

    // At the other club: a member, what is planned for them, their household, a tie, a block and two price increases.
    let away = id(&made("/v1/memberships", sell(SOUTH, BEN, BEN)).await);
    let planned = id(&c.made(&away, json!({ "kind": "cancel", "last_day": day(40) })).await);
    let home = made("/v1/households", json!({ "name": "Moss", "person_id": BEN })).await;
    let place = id(&home["people"][0]);
    let tie = id(&made("/v1/relationships", json!({ "from_person_id": BEN, "to_person_id": DOT, "kind": "guardian", "rights": ["book_for"] })).await);
    let block = |club: Option<&str>| json!({ "scope": ["enter"], "reason": "Unpaid", "club_id": club });
    let blocked = id(&made(&format!("/v1/people/{BEN}/blocks"), block(Some(SOUTH))).await);
    let rise = |club: Option<&str>| json!({ "plan_id": FAMILY, "club_id": club, "effective_on": day(60), "how": "to", "amount": 14900, "reason": "Costs" });
    let rises = [id(&made("/v1/price-increases", rise(Some(SOUTH))).await), id(&made("/v1/price-increases", rise(None)).await)];

    // Whatever is asked, the answer is the very one for an id that nothing has.
    let nobody = "0190a000-0000-7000-8000-000000000000";
    let cancel = json!({ "kind": "cancel", "reason": "Moving" });
    let mut asks = vec![
        ("GET", "/v1/memberships/{}", &away, Value::Null),
        ("POST", "/v1/memberships/{}/changes/preview", &away, cancel.clone()),
        ("POST", "/v1/memberships/{}/changes", &away, cancel),
        ("POST", "/v1/membership-changes/{}/undo", &planned, json!({})),
        ("POST", "/v1/blocks/{}/lift", &blocked, json!({})),
        ("PATCH", "/v1/household-people/{}", &place, json!({ "role": "other" })),
        ("POST", "/v1/household-people/{}/leave", &place, json!({})),
        ("PATCH", "/v1/relationships/{}", &tie, json!({ "rights": ["pay_for"] })),
        ("POST", "/v1/relationships/{}/end", &tie, json!({})),
    ];
    let (ben, home) = (BEN.to_string(), id(&home));
    asks.extend([
        ("PATCH", "/v1/households/{}", &home, json!({ "name": "Reed" })),
        ("POST", "/v1/households/{}/people", &home, json!({ "person_id": ADA, "role": "other" })),
        ("GET", "/v1/people/{}", &ben, Value::Null),
        ("GET", "/v1/people/{}/memberships", &ben, Value::Null),
        ("GET", "/v1/people/{}/timeline", &ben, Value::Null),
        ("GET", "/v1/people/{}/family", &ben, Value::Null),
        ("GET", "/v1/companies?person_id={}", &ben, Value::Null),
        ("GET", "/v1/people/{}/company-agreements", &ben, Value::Null),
        ("POST", "/v1/people/{}/blocks", &ben, block(Some(NORTH))),
    ]);
    for rise in &rises {
        asks.extend([
            ("GET", "/v1/price-increases/{}", rise, Value::Null),
            ("GET", "/v1/price-increases/{}/members", rise, Value::Null),
            ("POST", "/v1/price-increases/{}/members", rise, json!({ "membership_id": away, "left_out": true })),
            ("POST", "/v1/price-increases/{}/commit", rise, json!({})),
            ("POST", "/v1/price-increases/{}/drop", rise, json!({})),
        ]);
    }
    for (method, path, id, body) in asks {
        let ask = async |id: &str| desk.send(method, &path.replace("{}", id), Some(1), (method != "GET").then(|| body.clone())).await;
        let (theirs, missing) = (ask(id).await, ask(nobody).await);
        assert_eq!((theirs.status.as_u16(), &theirs.body), (404, &missing.body), "{method} {path}");
    }
    // The same for someone a form names.
    let eves = "/v1/memberships/60000000-0000-7000-8000-000000000001/changes/preview";
    type Ask<'a> = &'a dyn Fn(&str) -> Value;
    let named: [(&str, Ask); 7] = [
        ("/v1/memberships", &|p| sell(NORTH, p, ADA)),
        ("/v1/memberships", &|p| sell(NORTH, ADA, p)),
        (eves, &|p| json!({ "kind": "add_person", "person_id": p })),
        (eves, &|p| json!({ "kind": "change_payer", "payer_id": p })),
        ("/v1/households", &|p| json!({ "name": "Moss", "person_id": p })),
        ("/v1/relationships", &|p| json!({ "from_person_id": ADA, "to_person_id": p, "kind": "guardian" })),
        ("/v1/relationships", &|p| json!({ "from_person_id": p, "to_person_id": ADA, "kind": "guardian" })),
    ];
    for (path, body) in named {
        let (theirs, missing) = (desk.post(path, body(BEN)).await, desk.post(path, body(nobody)).await);
        assert_eq!((theirs.status.as_u16(), &theirs.body), (422, &missing.body), "{path} {}", body(BEN));
        assert!(theirs.body["detail"].as_str().unwrap().contains("no such person"), "{path}: {}", theirs.body);
    }
    // A club that is named is refused as such, and so is what reaches every club.
    for (path, body) in [
        ("/v1/memberships".to_string(), sell(SOUTH, ADA, ADA)),
        (eves.to_string(), json!({ "kind": "transfer_club", "club_id": SOUTH })),
        (format!("/v1/people/{EVE}/blocks"), block(Some(SOUTH))),
        (format!("/v1/people/{EVE}/blocks"), block(None)),
        ("/v1/price-increases".to_string(), rise(Some(SOUTH))),
        ("/v1/price-increases".to_string(), rise(None)),
        ("/v1/companies".to_string(), json!({ "name": "Harbour Works" })),
    ] {
        assert_eq!(desk.post(&path, body.clone()).await.status, 403, "{path} {body}");
    }

    // A company is for every club. What is counted and listed is not.
    let company = id(&made("/v1/companies", json!({ "name": "Harbour Works" })).await);
    let list = json!({ "people": [{ "person_id": BEN }, { "person_id": EVE }, { "name": "Dana Whitlock", "email": "dana@example.com" }] });
    made(&format!("/v1/companies/{company}/people"), list).await;
    let seen = desk.get(&format!("/v1/companies/{company}")).await.body;
    assert_eq!((&seen["employees"], &seen["members"], seen["people"].as_array().unwrap().len()), (&json!(1), &json!(1), 1), "{seen}");
    assert_eq!(seen["people"][0]["person_id"], json!(EVE));
    assert_eq!(desk.get("/v1/companies").await.body[0]["employees"], 1);
    let coming = desk.get("/v1/membership-changes").await.body;
    assert_eq!((&coming["changes"], &coming["kinds"]), (&json!([]), &json!([])));
    assert_eq!(desk.get("/v1/price-increases").await.body, json!([]));
    for list in ["membership-changes", "price-increases"] {
        let none = desk.get(&format!("/v1/{list}/page")).await.body;
        assert_eq!((&none["rows"], &none["total"]["count"]), (&json!([]), &json!(0)), "{list}");
        assert_eq!(desk.get(&format!("/v1/{list}/page?scope=club:{SOUTH}")).await.status, 422, "{list}");
    }

    // At their own club the same person does all of it.
    let sold = desk.post("/v1/memberships", sell(NORTH, ADA, CAM)).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    assert_eq!(desk.get(&format!("/v1/memberships/{}", id(&sold.body))).await.status, 200);
    assert_eq!(desk.post("/v1/households", json!({ "name": "Moss", "person_id": ADA })).await.status, 201);
    assert_eq!(desk.post("/v1/price-increases", rise(Some(NORTH))).await.status, 201);
    let theirs = desk.get("/v1/price-increases/page").await.body;
    assert_eq!((&theirs["total"]["count"], &theirs["rows"][0]["club"], &theirs["rows"][0]["club_id"]), (&json!(1), &json!("Tidewater North"), &json!(NORTH)));
    let stop = desk.post(&format!("/v1/people/{ADA}/blocks"), block(Some(NORTH))).await;
    assert_eq!(stop.status, 201, "{}", stop.body);
    assert_eq!(desk.send("POST", &format!("/v1/blocks/{}/lift", id(&stop.body)), Some(1), Some(json!({}))).await.status, 200);

    // Someone with a membership at each club is seen at each, with what they have there.
    made("/v1/memberships", sell(NORTH, BEN, BEN)).await;
    assert_eq!(desk.get(&format!("/v1/people/{BEN}")).await.status, 200);
    let held = desk.get(&format!("/v1/people/{BEN}/memberships")).await.body;
    let at: Vec<&str> = held.as_array().unwrap().iter().map(|m| m["club"].as_str().unwrap()).collect();
    assert_eq!(at, ["Tidewater North"]);
}

#[sqlx::test]
async fn upcoming_and_timeline_say_what_was_and_will_be(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    let undone = c.made(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(4), "until": day(6), "reason": "Knee" })).await;
    c.undo(&undone, v(&undone)).await;
    c.made(&id, json!({ "kind": "add_person", "person_id": BEN, "on": day(9) })).await;
    c.made(&id, json!({ "kind": "cancel", "last_day": day(20), "reason": "Moving away" })).await;
    let list = c.desk.get("/v1/membership-changes?limit=1").await.body;
    assert_eq!((list["changes"][0]["kind"].as_str(), list["changes"][0]["person"].as_str()), (Some("add_person"), Some("Ada Moss")), "{list}");
    assert_eq!((&list["changes"][0]["club_id"], &list["changes"][0]["club"]), (&json!(NORTH), &json!("Tidewater North")));
    let next = c.desk.get(&format!("/v1/membership-changes?limit=1&after={}", list["next"].as_str().unwrap())).await.body;
    assert_eq!((next["changes"][0]["kind"].as_str(), next["next"].clone()), (Some("cancel"), Value::Null));
    assert_eq!(c.desk.get("/v1/membership-changes?kind=cancel").await.body["changes"].as_array().unwrap().len(), 1);

    // The same as a long list. Leaving stands under the last day, also when a day is asked for.
    let kinds = async |ask: String| -> Vec<String> {
        let page = c.desk.get(&format!("/v1/membership-changes/page?{ask}")).await.body;
        let rows = page["rows"].as_array().unwrap_or_else(|| panic!("{ask} is answered with rows"));
        assert_eq!(page["total"], json!({ "count": rows.len(), "exact": true }), "{ask}");
        rows.iter().map(|r| r["kind"].as_str().unwrap().to_string()).collect()
    };
    let boss = Browser::staff(&c.app, "boss@example.com", &[("Administrator", None)]).await;
    let file = list_file(&c.app, &boss, json!({ "list": "membership-changes", "columns": ["name", "club", "kind", "on", "reason"] })).await;
    let line = |kind: &str, on: String, reason: &str| ["Ada Moss", "Tidewater North", kind, &on, "", reason].map(String::from).to_vec();
    assert_eq!(file[1..], [line("Person joins", day(9), "Asked at the desk"), line("Leaving", day(20), "Moving away")]);
    let first = &c.desk.get("/v1/membership-changes/page?limit=1").await.body;
    assert!(first["rows"][0] == list["changes"][0], "a row says the same in both");
    let after = c.desk.get(&format!("/v1/membership-changes/page?limit=1&after={}", first["next"].as_str().unwrap())).await.body;
    assert_eq!((&after["rows"][0]["kind"], &after["next"]), (&json!("cancel"), &Value::Null));
    for (ask, is) in [
        (String::new(), &["add_person", "cancel"][..]),
        ("sort=-on".into(), &["cancel", "add_person"]),
        ("sort=name,on".into(), &["add_person", "cancel"]),
        ("sort=club,-on".into(), &["cancel", "add_person"]),
        ("where=kind:any:cancel".into(), &["cancel"]),
        (format!("where=on:from:{0}&where=on:to:{0}", day(20)), &["cancel"]),
        (format!("where=on:from:{}", day(21)), &[]),
        (format!("where=person_id:any:{ADA}"), &["add_person", "cancel"]),
        (format!("where=person_id:any:{DOT}"), &[]),
        ("search=ada%20moss".into(), &["add_person", "cancel"]),
        ("search=nobody%20here".into(), &[]),
        (format!("where=club_id:any:{SOUTH}"), &[]),
        (format!("scope=club:{NORTH}"), &["add_person", "cancel"]),
    ] {
        assert_eq!(kinds(ask.clone()).await, is, "{ask}");
    }
    assert_eq!(c.desk.get("/v1/membership-changes/marks").await.body["marks"][0]["position"], 0);

    let t = c.desk.get(&format!("/v1/people/{ADA}/timeline")).await.body;
    let ahead: Vec<&str> = t["ahead"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(ahead, ["add_person", "cancel"]);
    let past = t["past"].to_string();
    assert!(past.contains("\"undone\"") && past.contains("Walked in") && past.contains("Knee"), "{past}");

    // What undoing would do is said without doing it, and holds once it is done.
    let leaving = after["rows"][0]["id"].as_str().unwrap();
    let path = format!("/v1/membership-changes/{leaving}/undo");
    assert!(c.read(&id).await["outlook"]["ends_on"].is_string());
    let said = c.desk.get(&path).await.body;
    assert_eq!((&said["currency"], &said["outlook"]["ends_on"]), (&json!("USD"), &Value::Null));
    assert!(said["outlook"]["next_payment"]["amount_minor"].as_i64() > Some(0));
    assert_eq!(kinds("where=kind:any:cancel".into()).await, ["cancel"]);
    assert_eq!(c.post(&path, after["rows"][0]["version"].as_i64(), json!({})).await.status, 200);
    assert!(c.read(&id).await["outlook"]["next_payment"] == said["outlook"]["next_payment"], "it is as it was said");
    assert_eq!(c.desk.get(&path).await.status, 409);
}

/// Said at the desk and owed for the month are one sum. What was billed too much is said beside it and is no part of it.
#[sqlx::test]
async fn the_next_payment_is_what_the_month_then_owes(pool: PgPool) {
    let c = open(pool).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "monthly_fee": { "amount_minor": 1500, "currency": "USD" } })).await;
    let today: chrono::NaiveDate = day(0).parse().unwrap();
    let next = today.with_day0(0).unwrap() + chrono::Months::new(1);
    let (gone, whole) = (i64::from(today.day0()), (next - today.with_day0(0).unwrap()).num_days());
    // The month from today to its end, at a price.
    let rest = |price: i64| price - price * gone / whole;
    for (change, too_much) in [
        (json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(0), "until": day(30) }), rest(12900) - rest(1500)),
        (json!({ "kind": "change_plan", "plan_id": SOLO, "on": day(0) }), rest(12900) - rest(4900)),
        (json!({ "kind": "price", "price_minor": 15900, "price_reason": "staff_override", "on": day(0) }), rest(12900) - rest(15900)),
        (json!({ "kind": "cancel", "last_day": day(0) }), 12900 - 12900 * (gone + 1) / whole),
    ] {
        let id = c.old(FAMILY, ADA, 12900, -200, None).await;
        sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE id = $1::uuid")
            .bind(&id)
            .bind(next.pred_opt())
            .execute(&c.pool)
            .await
            .unwrap();
        let mut ask = change.clone();
        ask["reason"] = json!("Asked at the desk");
        let seen = c.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(ask)).await.body;
        // Another system billed these days, so a person settles them and the next bill leaves them alone.
        assert_eq!((&seen["paid_elsewhere_minor"], &seen["paid_ahead_minor"]), (&json!(too_much), &json!(0)), "{seen}");
        c.made(&id, change).await;
        let due = harbor::memberships::due(&mut c.pool.acquire().await.unwrap(), next, next + chrono::Months::new(1) - chrono::Days::new(1), 1, None, 100)
            .await
            .unwrap();
        let owed: i64 = due.iter().filter(|d| d.membership_id.to_string() == id).flat_map(|d| &d.periods).map(|p| p.total()).sum();
        let said = &seen["after"]["next_payment"];
        assert_eq!(said["amount_minor"].as_i64().unwrap_or(0), owed, "{seen}");
        let parts: i64 = said["parts"].as_array().into_iter().flatten().map(|p| p["amount_minor"].as_i64().unwrap()).sum();
        assert_eq!(parts, owed, "the parts come to the sum");
        assert_eq!(c.read(&id).await["outlook"]["next_payment"], *said, "it says the same once it is saved");
    }
}

#[sqlx::test]
async fn what_is_owed_adds_up_across_pages(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    c.made(&id, json!({ "kind": "add_addon", "name": "Locker", "price_minor": 1500, "cadence": "monthly", "while_frozen": true })).await;
    let mut db = c.pool.acquire().await.unwrap();
    let today: chrono::NaiveDate = day(0).parse().unwrap();
    let first = (today + chrono::Months::new(1)).with_day0(0).unwrap();
    let (mut after, mut seen, mut mine) = (None, 0, 0);
    loop {
        let page = harbor::memberships::due(&mut db, first, first, 1, after, 2).await.unwrap();
        let Some(last) = page.last() else { break };
        after = Some(last.membership_id);
        seen += page.len();
        mine += page.iter().filter(|d| d.membership_id.to_string() == id).flat_map(|d| &d.periods).map(|p| p.total()).sum::<i64>();
    }
    assert_eq!((seen, mine), (4, 12900 + 1500), "every live membership once, the whole price and the locker");
}

#[sqlx::test]
async fn an_increase_is_looked_at_trimmed_and_then_reaches_each_once(pool: PgPool) {
    let c = open(pool).await;
    let mut ids = vec![];
    for p in [ADA, BEN, CAM] {
        ids.push(c.old(FAMILY, p, 12900, -30, None).await);
    }
    c.made(&ids[1], json!({ "kind": "price", "price_minor": 10000, "price_reason": "staff_override" })).await;
    let ask = json!({ "plan_id": FAMILY, "effective_on": day(40), "how": "percent", "amount": 500, "reason": "Yearly review" });
    let draft = c.post("/v1/price-increases", None, ask).await;
    assert_eq!(draft.status, 201, "{}", draft.body);
    let (id, d) = (draft.body["id"].as_str().unwrap().to_string(), &draft.body);
    assert_eq!((d["waiting"].as_i64(), d["left_out"].as_i64(), d["more_minor"].as_i64()), (Some(3), Some(1), Some(3 * 645)), "{d}");
    assert_eq!((d.get("club_id"), d.get("club")), (Some(&Value::Null), Some(&Value::Null)), "it is for every club");
    assert_eq!(d["steps"][0], json!({ "from_minor": 12900, "to_minor": 13545, "count": 3 }));
    let path = format!("/v1/price-increases/{id}");
    let r = c.post(&format!("{path}/members"), Some(1), json!({ "membership_id": ids[1], "left_out": false })).await;
    assert_eq!(r.status, 409, "one with its own price is not put in by hand");
    let r = c.post(&format!("{path}/members"), Some(1), json!({ "membership_id": ids[2], "left_out": true, "why": "Promised last year" })).await;
    assert_eq!((r.status.as_u16(), r.body["waiting"].as_i64()), (200, Some(2)), "{}", r.body);
    assert_eq!(c.post(&format!("{path}/commit"), Some(1), json!({})).await.status, 412);
    let listed = async |ask: &str| c.desk.get(&format!("/v1/price-increases/page?{ask}")).await.body["rows"].as_array().map(Vec::len);
    for (ask, n) in [
        ("where=status:any:draft", 1),
        ("where=status:any:planned,in_effect", 0),
        ("search=yearly", 1),
        ("search=weekly", 0),
        ("where=club_id:empty:yes&sort=-effective_on,name", 1),
        (&format!("scope=club:{NORTH}&sort=club"), 1),
        (&format!("where=plan_id:any:{FAMILY}&where=effective_on:from:{}", day(41)), 0),
    ] {
        assert_eq!(listed(ask).await, Some(n), "{ask}");
    }
    let boss = Browser::staff(&c.app, "boss@example.com", &[("Administrator", None)]).await;
    let columns = json!({ "list": "price-increases", "columns": ["name", "club", "how", "effective_on", "status", "members", "more"] });
    let file = list_file(&c.app, &boss, columns).await;
    assert_eq!(file[0], ["Product", "Club", "Increase", "From", "Status", "Members", "More in all", "Currency", "Billed"]);
    assert_eq!(file[1], ["Family", "All clubs", "5% more", &day(40), "Not decided", "2", "12.90", "USD", "Monthly"]);
    // One member's price is changed between looking and committing.
    c.made(&ids[0], json!({ "kind": "price", "price_minor": 12000, "price_reason": "staff_override" })).await;
    assert_eq!(c.post(&format!("{path}/commit"), Some(2), json!({})).await.status, 202);
    let increase: uuid::Uuid = id.parse().unwrap();
    assert!(!harbor::memberships::increases::run(&crate::common::program(&c.app).await, increase, Some(std::time::Instant::now())).await.unwrap());
    let (a, b) = tokio::join!(async { harbor::memberships::increases::run(&crate::common::program(&c.app).await, increase, None).await }, async {
        harbor::memberships::increases::run(&crate::common::program(&c.app).await, increase, None).await
    });
    assert!(a.unwrap() && b.unwrap());
    let done = c.desk.get(&path).await.body;
    assert_eq!((done["state"].as_str(), done["done"].as_i64(), done["refused"].as_i64()), (Some("done"), Some(1), Some(1)), "{done}");
    assert_eq!((listed("where=status:any:planned").await, listed("where=status:any:draft,in_effect").await), (Some(1), Some(0)));
    assert_eq!(c.desk.get("/v1/price-increases/page").await.body["rows"][0]["status"], "planned");
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change WHERE kind = 'price' AND increase_id IS NOT NULL").await, 1);
    c.settle(75).await;
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_price_line WHERE amount_minor = 13545").await, 1);
    let r = c.post(&format!("{path}/drop"), Some(done["version"].as_i64().unwrap()), json!({})).await;
    assert_eq!(r.status, 409);
}

/// It comes into effect on its day at its own club, and one for every club once that day has come at all of them.
#[sqlx::test]
async fn an_increase_is_found_under_the_status_it_shows(pool: PgPool) {
    let c = open(pool).await;
    sqlx::raw_sql(
        "UPDATE platform.club SET time_zone = CASE WHEN n % 2 = 0 THEN 'Pacific/Kiritimati' ELSE 'Pacific/Pago_Pago' END
           FROM (SELECT id AS one, row_number() OVER (ORDER BY id) AS n FROM platform.club) x WHERE one = id;
         INSERT INTO memberships.price_increase (id, plan_id, club_id, effective_on, how, amount, own_prices, reason, state, made_by)
           SELECT gen_random_uuid(), p.id, c.id, platform.today(NULL) + n, 'by', 500, false, 'Yearly review', state, '{}'
           FROM (SELECT id FROM catalog.plan ORDER BY id LIMIT 1) p, (SELECT id FROM platform.club UNION ALL SELECT NULL) c,
             generate_series(-1, 3) n, unnest(ARRAY['draft', 'done']) state",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    let rows = async |ask: &str| c.desk.get(&format!("/v1/price-increases/page?limit=100{ask}")).await.body["rows"].as_array().unwrap().clone();
    let all = rows("").await;
    let of = |rows: &[Value], club: Option<&str>| rows.iter().filter(|r| r["club"].as_str() == club && r["status"] == "in_effect").count();
    let clubs: std::collections::BTreeSet<Option<&str>> = all.iter().map(|r| r["club"].as_str()).collect();
    let days: std::collections::BTreeSet<usize> = clubs.iter().map(|club| of(&all, *club)).collect();
    assert!(days.len() > 1, "it is not the same day at every club: {days:?}");
    for status in ["draft", "planned", "in_effect", "stands_still"] {
        let shown: Vec<_> = all.iter().filter(|r| r["status"] == status).cloned().collect();
        assert_eq!(rows(&format!("&where=status:any:{status}")).await, shown, "{status}");
    }
}

/// A price increase for three members that a person committed, and that nobody is at.
struct LeftIncrease {
    c: Club,
    id: uuid::Uuid,
    members: Vec<String>,
    /// Does its own jobs, like a server.
    server: App,
}

const GO: Option<std::time::Duration> = None;
const DONE: &str = "SELECT count(*) FROM memberships.price_increase WHERE state = 'done' AND NOT EXISTS (SELECT 1 FROM platform.job_try)";

async fn left(pool: PgPool) -> LeftIncrease {
    let c = open(pool).await;
    // Eve has been on the plan from the start.
    let mut members = vec!["60000000-0000-7000-8000-000000000001".to_string()];
    for p in [ADA, BEN] {
        members.push(c.old(FAMILY, p, 12900, -30, None).await);
    }
    members.sort();
    let ask = json!({ "plan_id": FAMILY, "effective_on": day(40), "how": "by", "amount": 600, "reason": "Yearly review" });
    let id: uuid::Uuid = c.post("/v1/price-increases", None, ask).await.body["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(c.post(&format!("/v1/price-increases/{id}/commit"), Some(1), json!({})).await.status, 202);
    let server = App { work: Work::Here, ..crate::common::program(&c.app).await };
    LeftIncrease { c, id, members, server }
}

impl LeftIncrease {
    async fn change(&self, sql: &str) {
        sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).execute(&self.c.pool).await.unwrap();
    }

    /// Nobody was at it for six minutes.
    async fn time_passes(&self) {
        self.change("UPDATE memberships.price_increase SET committed_at = now() - interval '6 minutes'").await;
        self.change("UPDATE platform.job_try SET last_at = now() - interval '6 minutes'").await;
    }

    async fn read(&self) -> Value {
        self.c.desk.get(&format!("/v1/price-increases/{}", self.id)).await.body
    }

    async fn tries(&self) -> Option<i16> {
        sqlx::query_scalar("SELECT tries FROM platform.job_try WHERE job_id = $1").bind(self.id).fetch_optional(&self.c.pool).await.unwrap()
    }

    async fn until(&self, what: &str, sql: &'static str) {
        for _ in 0..600 {
            if self.c.count(sql).await > 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("it took too long: {what}");
    }

    async fn is_done(&self) {
        self.until("the end", DONE).await;
    }

    /// The regular work, round after round. One round leaves whatever finds no room, and all tests here share the few places of one program.
    async fn looked_after_until(&self, sql: &'static str) {
        for _ in 0..150 {
            self.server.run(Job::Follow, GO).await.unwrap();
            if self.c.count(sql).await > 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        panic!("the regular work did not bring it to its end");
    }

    /// Every member is raised once, to the same price, and one message each goes out.
    async fn each_once(&self) {
        let of: Vec<(String, i64)> = sqlx::query_as(
            "SELECT membership_id::text, (details ->> 'amount_minor')::bigint FROM memberships.membership_change WHERE kind = 'price' AND increase_id = $1 ORDER BY 1",
        )
        .bind(self.id)
        .fetch_all(&self.c.pool)
        .await
        .unwrap();
        assert_eq!(of, self.members.iter().map(|m| (m.clone(), 13500)).collect::<Vec<_>>());
        assert_eq!(self.c.count("SELECT count(*) FROM platform.outbox_event WHERE type = 'membership.change_made'").await, 3);
        assert_eq!((self.read().await["done"].as_i64(), self.tries().await), (Some(3), None));
    }

    /// Somebody else holds one member, so whoever is at the increase waits there.
    async fn hold(&self, member: usize) -> sqlx::PgTransaction<'static> {
        let mut tx = self.c.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM memberships.membership WHERE id = $1::uuid FOR UPDATE").bind(&self.members[member]).execute(&mut *tx).await.unwrap();
        tx
    }

    /// Begins it and waits until it stands at the member that is held.
    async fn begun(&self) -> tokio::task::JoinHandle<()> {
        let (server, job) = (self.server.clone(), Job::PriceIncrease(self.id));
        let at_it = tokio::spawn(async move { server.run(job, GO).await.unwrap() });
        self.until("the first member", "SELECT count(*) FROM memberships.price_increase_item WHERE state = 'done'").await;
        self.until("the wait", "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'").await;
        at_it
    }
}

#[sqlx::test]
async fn an_increase_that_was_cut_off_goes_on_and_only_one_server_is_at_it(pool: PgPool) {
    let l = left(pool).await;
    let other = App { work: Work::Here, ..crate::common::program(&l.c.app).await };
    harbor::jobs::take_up(&l.server, false).await.unwrap();
    assert_eq!((l.tries().await, l.read().await["state"].as_str()), (None, Some("scheduling")), "one that was just asked for is left to its worker");
    l.time_passes().await;
    let (a, b) = tokio::join!(l.server.run(Job::Follow, GO), other.run(Job::Follow, GO));
    assert!(a.is_ok() && b.is_ok());
    l.looked_after_until(DONE).await;
    l.each_once().await;
}

#[sqlx::test]
async fn an_increase_that_goes_on_late_raises_nobody_for_days_past_or_without_notice(pool: PgPool) {
    goes_on_late(left(pool).await, false).await;
}

#[sqlx::test]
async fn a_person_who_goes_on_late_raises_nobody_for_days_past_or_without_notice(pool: PgPool) {
    goes_on_late(left(pool).await, true).await;
}

async fn goes_on_late(l: LeftIncrease, by_a_person: bool) {
    // It stood still for 35 days. One member's day was yesterday, and one's comes in 10 days.
    for (member, on) in [(0, day(-1)), (1, day(10))] {
        sqlx::query("UPDATE memberships.price_increase_item SET effective_on = $2::date WHERE membership_id = $1::uuid AND increase_id = $3")
            .bind(&l.members[member])
            .bind(on)
            .bind(l.id)
            .execute(&l.c.pool)
            .await
            .unwrap();
    }
    if by_a_person {
        l.change("INSERT INTO platform.job_try (kind, job_id, tries, given_up_at, reason) SELECT 'price_increase', id, 3, now(), 'x' FROM memberships.price_increase WHERE state = 'scheduling'").await;
    }
    l.change("UPDATE memberships.price_increase SET committed_at = now() - interval '35 days' WHERE state = 'scheduling'").await;
    let ended = "SELECT (count(*) = 0)::int::bigint FROM memberships.price_increase WHERE state = 'scheduling'";
    if by_a_person {
        assert_eq!(l.c.post(&format!("/v1/price-increases/{}/commit", l.id), Some(2), json!({})).await.status, 202);
        l.server.run(Job::PriceIncrease(l.id), GO).await.unwrap();
        l.until("the end", ended).await;
    } else {
        l.looked_after_until(ended).await;
    }
    let shown = l.read().await;
    assert_eq!((shown["state"].as_str(), shown["done"].as_i64(), shown["left_out"].as_i64()), (Some("done"), Some(1), Some(2)), "{shown}");
    for why in ["Their day had come before Harbor got to them", "They would have had less notice than the club gives"] {
        assert!(shown["left_out_because"].as_array().unwrap().contains(&json!({ "why": why, "count": 1 })), "{shown}");
    }
    let raised: Vec<String> = sqlx::query_scalar("SELECT membership_id::text FROM memberships.membership_change WHERE increase_id = $1")
        .bind(l.id)
        .fetch_all(&l.c.pool)
        .await
        .unwrap();
    assert_eq!(raised, [l.members[2].clone()]);
}

#[sqlx::test]
async fn an_increase_somebody_is_still_at_is_not_begun_again(pool: PgPool) {
    let l = left(pool).await;
    let held = l.hold(1).await;
    let at_it = l.begun().await;
    l.time_passes().await;
    let other = App { work: Work::Here, ..crate::common::program(&l.c.app).await };
    harbor::jobs::take_up(&other, true).await.unwrap();
    other.run(Job::PriceIncrease(l.id), GO).await.unwrap();
    assert_eq!((l.tries().await, l.read().await["done"].as_i64()), (Some(1), Some(1)));
    held.rollback().await.unwrap();
    at_it.await.unwrap();
    l.each_once().await;
}

#[sqlx::test]
async fn an_increase_stops_once_its_lock_is_lost_and_another_goes_on(pool: PgPool) {
    let l = left(pool).await;
    let held = l.hold(1).await;
    let at_it = l.begun().await;
    let ended = l
        .c
        .count("SELECT count(pg_terminate_backend(pid)) FROM pg_locks WHERE locktype = 'advisory' AND objsubid = 1 AND granted AND database = (SELECT oid FROM pg_database WHERE datname = current_database())")
        .await;
    assert_eq!(ended, 1);
    // It is still held at the second member, and lets go of it without having changed anything.
    at_it.await.unwrap();
    assert_eq!((l.read().await["done"].as_i64(), l.tries().await), (Some(1), Some(1)));
    held.rollback().await.unwrap();
    // What the first left behind may still hold its member for a moment. Then the next round takes them.
    for _ in 0..50 {
        l.time_passes().await;
        l.server.run(Job::Follow, GO).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        if l.read().await["state"] == "done" {
            break;
        }
    }
    l.is_done().await;
    l.each_once().await;
}

/// A worker that was cut off may still hold its member. Whoever comes next finds nobody else and ends, and the regular work takes the rest.
#[sqlx::test]
async fn a_member_somebody_else_holds_is_raised_once_they_let_go(pool: PgPool) {
    let l = left(pool).await;
    let mut held = l.c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM memberships.price_increase_item WHERE increase_id = $1 AND membership_id = $2::uuid FOR UPDATE")
        .bind(l.id)
        .bind(&l.members[1])
        .execute(&mut *held)
        .await
        .unwrap();
    l.server.run(Job::PriceIncrease(l.id), GO).await.unwrap();
    let shown = l.read().await;
    assert_eq!((shown["state"].as_str(), shown["done"].as_i64()), (Some("scheduling"), Some(2)));
    held.rollback().await.unwrap();
    l.time_passes().await;
    l.looked_after_until(DONE).await;
    l.each_once().await;
}

#[sqlx::test]
async fn an_increase_that_failed_once_goes_on_by_itself(pool: PgPool) {
    let l = left(pool).await;
    // The second member cannot be written.
    l.change("CREATE FUNCTION broken() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF (SELECT count(*) FROM memberships.membership_change WHERE increase_id = NEW.increase_id) > 0 THEN RAISE EXCEPTION 'broken'; END IF; RETURN NEW; END $$").await;
    l.change("CREATE TRIGGER broken BEFORE INSERT ON memberships.membership_change FOR EACH ROW EXECUTE FUNCTION broken()").await;
    l.server.run(Job::PriceIncrease(l.id), GO).await.unwrap();
    let shown = l.read().await;
    assert_eq!((shown["state"].as_str(), shown["done"].as_i64(), l.tries().await), (Some("scheduling"), Some(1), Some(1)));
    l.change("DROP TRIGGER broken ON memberships.membership_change").await;
    l.time_passes().await;
    l.looked_after_until(DONE).await;
    l.each_once().await;
}

#[sqlx::test]
async fn an_increase_that_never_ends_waits_for_a_person(pool: PgPool) {
    let l = left(pool).await;
    l.change("CREATE FUNCTION broken() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'broken'; END $$").await;
    l.change("CREATE TRIGGER broken BEFORE INSERT ON memberships.membership_change FOR EACH ROW EXECUTE FUNCTION broken()").await;
    let path = format!("/v1/price-increases/{}", l.id);
    for tries in 1..=3 {
        assert_eq!(l.c.post(&format!("{path}/commit"), Some(2), json!({})).await.status, 409, "it is not given up yet");
        l.server.run(Job::PriceIncrease(l.id), GO).await.unwrap();
        assert_eq!(l.tries().await, Some(tries));
    }
    let shown = l.read().await;
    assert!(shown["stands_still"].as_str().unwrap().starts_with("Harbor began this three times"), "{shown}");
    assert_eq!(l.c.desk.get("/v1/price-increases/page?where=status:any:stands_still").await.body["rows"][0]["status"], "stands_still");
    assert!(harbor::watch::overdue(&l.server).await.unwrap().contains(&("stands_still", 1)));
    assert_eq!(l.c.count("SELECT count(*) FROM platform.audit_log WHERE action = 'price_increase.stands_still'").await, 1);
    l.change("DROP TRIGGER broken ON memberships.membership_change").await;

    // Neither the regular work nor the start of a server begins it again, and no key does.
    l.time_passes().await;
    harbor::jobs::take_up(&l.server, true).await.unwrap();
    l.server.run(Job::PriceIncrease(l.id), GO).await.unwrap();
    assert_eq!((l.tries().await, l.read().await["done"].as_i64()), (Some(3), Some(0)));
    let key = with_key(&l.c.app, &["memberships.read", "memberships.write"]).await.with("idempotency-key", A_NEW_KEY);
    assert_eq!(key.send("POST", &format!("{path}/commit"), Some(json!({}))).await.status, 403);
    assert_eq!(l.c.post(&format!("{path}/commit"), Some(2), json!({})).await.status, 202);
    l.server.run(Job::PriceIncrease(l.id), GO).await.unwrap();
    l.is_done().await;
    l.each_once().await;
    assert_eq!(l.c.count("SELECT count(*) FROM platform.audit_log WHERE action = 'price_increase.gone_on'").await, 1);
}

#[sqlx::test]
async fn an_increase_the_queue_put_aside_is_handed_out_again(pool: PgPool) {
    let l = left(pool).await;
    let queue = App { work: Work::Queue, ..crate::common::program(&l.c.app).await };
    let before = queue.files.list("jobs").await.unwrap().len();
    l.time_passes().await;
    for _ in 0..2 {
        harbor::jobs::take_up(&queue, false).await.unwrap();
        assert_eq!(queue.files.list("jobs").await.unwrap().len(), before + 1, "it is handed out once");
    }
    let worker = App { work: Work::Caller, ..queue };
    worker.run(Job::PriceIncrease(l.id), GO).await.unwrap();
    l.each_once().await;
}

/// Says that another system still runs the memberships of one club, or of none.
async fn runs_there(c: &Club, club: Option<&str>) {
    let sql = format!(
        "CREATE OR REPLACE FUNCTION platform.runner(club uuid, what text, person uuid DEFAULT NULL, activity uuid DEFAULT NULL) RETURNS text LANGUAGE sql STABLE AS
         $$ SELECT CASE WHEN what = 'memberships' AND club::text = '{}' THEN 'there' END $$",
        club.unwrap_or_default()
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
}

#[sqlx::test]
async fn a_club_that_another_system_still_runs_is_left_alone(pool: PgPool) {
    let c = open(pool).await;
    let (north, south) = (c.old(FAMILY, ADA, 12900, -30, None).await, c.old(FAMILY, BEN, 12900, -30, None).await);
    sqlx::query("UPDATE memberships.membership SET club_id = $2::uuid WHERE id = $1::uuid").bind(&south).bind(SOUTH).execute(&c.pool).await.unwrap();
    for id in [&north, &south] {
        c.made(id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(1), "until": day(5) })).await;
    }
    let ask = |amount: i64| json!({ "plan_id": FAMILY, "effective_on": day(40), "how": "by", "amount": amount, "reason": "Yearly review" });
    let before = c.post("/v1/price-increases", None, ask(500)).await.body;
    assert_eq!((before["waiting"].as_i64(), before["left_out"].as_i64()), (Some(3), Some(0)), "{before}");

    // Its members are read by last name, also a page at a time.
    let members = format!("/v1/price-increases/{}/members", before["id"].as_str().unwrap());
    let all = c.desk.get(&members).await.body;
    let last = |m: &Value| m["person"].as_str().unwrap().rsplit(' ').next().unwrap().to_lowercase();
    assert!(all.as_array().unwrap().len() == 3 && all.as_array().unwrap().is_sorted_by_key(last), "{all}");
    let mut paged = Vec::new();
    while paged.len() < 3 {
        let after = paged.last().map(|m: &Value| format!("&after={}", m["membership_id"].as_str().unwrap())).unwrap_or_default();
        let page = c.desk.get(&format!("{members}?limit=1{after}")).await.body;
        assert_eq!(page.as_array().map(Vec::len), Some(1), "{page}");
        paged.push(page[0].clone());
    }
    assert_eq!(all, Value::Array(paged));

    runs_there(&c, Some(SOUTH)).await;
    let was = c.row(&south).await;
    c.settle(1).await;
    assert_eq!(c.row(&north).await.0, "frozen");
    assert_eq!(c.row(&south).await, was);

    let left = json!([{ "why": "Another system still runs this membership", "count": 1 }]);
    let after = c.post("/v1/price-increases", None, ask(700)).await.body;
    assert_eq!((after["waiting"].as_i64(), &after["left_out_because"]), (Some(2), &left), "{after}");
    let r =
        c.post(&format!("/v1/price-increases/{}/members", after["id"].as_str().unwrap()), Some(1), json!({ "membership_id": south, "left_out": false })).await;
    assert_eq!(r.status, 409, "it is not put in by hand");

    // One that was looked at before the club was followed is left out when its turn comes.
    let path = format!("/v1/price-increases/{}", before["id"].as_str().unwrap());
    assert_eq!(c.post(&format!("{path}/commit"), Some(1), json!({})).await.status, 202);
    assert!(harbor::memberships::increases::run(&crate::common::program(&c.app).await, before["id"].as_str().unwrap().parse().unwrap(), None).await.unwrap());
    let done = c.desk.get(&path).await.body;
    assert_eq!((done["state"].as_str(), done["done"].as_i64(), &done["left_out_because"]), (Some("done"), Some(2), &left), "{done}");
    assert_eq!(c.row(&south).await, was);

    // Once Harbor runs the club, the days that passed are made up for.
    runs_there(&c, None).await;
    c.settle(1).await;
    assert_eq!(c.row(&south).await.0, "frozen");
}

#[sqlx::test]
async fn an_import_never_undoes_what_was_changed_here(pool: PgPool) {
    use common::{actor, app, folder};
    use harbor::imports::run_folder;
    let a = app(pool.clone());
    let files = |price: &str| {
        folder(&[
            ("plans", "id,name,billing_cadence,people_covered\nL1,Family,monthly,4\n"),
            (
                "memberships",
                &format!(
                    "id,payer_person_id,club_id,plan_id,state,starts_on,billed_through,amount,currency\nM1,P1,C1,L1,active,2024-01-01,2024-01-31,{price},USD\n"
                ),
            ),
            ("membership_people", "id,membership_id,person_id,role\nX1,M1,P1,holder\n"),
        ])
    };
    run_folder(&a, &files("129.00"), "old", false, &actor()).await.unwrap();
    let (id,): (uuid::Uuid,) = sqlx::query_as("SELECT id FROM memberships.membership").fetch_one(&pool).await.unwrap();
    let c = Club { desk: with_person(&a, &["memberships.read", "memberships.sell", "memberships.write"]).await, app: a.clone(), pool: pool.clone() };
    c.made(&id.to_string(), json!({ "kind": "price", "price_minor": 9900, "price_reason": "staff_override" })).await;
    run_folder(&a, &files("135.00"), "again", true, &actor()).await.unwrap();
    assert_eq!(c.read(&id.to_string()).await["price_minor"], json!(9900));
    let more = folder(&[
        ("plans", "id,name,billing_cadence,people_covered\nL1,Family,monthly,4\n"),
        (
            "memberships",
            "id,payer_person_id,club_id,plan_id,state,starts_on,billed_through,amount,currency\nM1,P1,C1,L1,active,2024-01-01,2024-01-31,129.00,USD\n",
        ),
        ("membership_people", "id,membership_id,person_id,role\nX1,M1,P1,holder\nX2,M1,P2,covered\n"),
    ]);
    let done = run_folder(&a, &more, "new person", true, &actor()).await.unwrap();
    let people = done.counts.iter().find(|c| c.file == "membership_people").unwrap();
    assert_eq!(people.refused, 1, "said, never lost in silence");
}

#[sqlx::test]
async fn what_was_moved_in_stays_until_somebody_changes_it(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(FAMILY, ADA, 12000, -30, None).await;
    let sql = format!(
        "INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on) VALUES (gen_random_uuid(), '{id}', '{BEN}', 'covered', '{}');
         INSERT INTO memberships.brought_price (id, membership_id, starts_on, ends_on, amount_minor) VALUES
           (gen_random_uuid(), '{id}', '{}', '{}', 0), (gen_random_uuid(), '{id}', '{}', NULL, 15000);",
        day(20),
        day(10),
        day(14),
        day(40)
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
    let price = async |on: i64| -> i64 {
        let sql = "SELECT sum(amount_minor)::bigint FROM memberships.membership_price_line WHERE membership_id = $1::uuid AND $2::date BETWEEN starts_on AND coalesce(ends_on, 'infinity')";
        sqlx::query_as::<_, (i64,)>(sql).bind(&id).bind(day(on)).fetch_one(&c.pool).await.unwrap().0
    };
    c.settle(0).await;
    let (_, _, version) = c.row(&id).await;
    assert_eq!(price(0).await, 12000);
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_person WHERE role = 'covered'").await, 1, "somebody who joins later is not lost");
    c.settle(10).await;
    assert_eq!(price(10).await, 0, "free for five days");
    c.settle(15).await;
    assert_eq!(price(15).await, 12000);
    c.settle(40).await;
    assert_eq!(price(40).await, 15000);
    assert_eq!(c.row(&id).await.2, version, "nobody edited it, so a file may still correct it");

    // The first change made here starts from those prices and keeps them.
    c.made(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(50), "until": day(55) })).await;
    let start = "SELECT 10 * jsonb_array_length(life->'prices')::bigint + jsonb_array_length(life->'extras') FROM memberships.membership_start WHERE how = 'brought_in'";
    assert_eq!(c.count(start).await, 21, "two usual prices and one for a while");
}

#[sqlx::test]
async fn a_freeze_that_was_moved_in_ends_on_its_day(pool: PgPool) {
    let c = open(pool).await;
    let (dated, undated) = (c.old(FAMILY, ADA, 12900, -30, None).await, c.old(FAMILY, BEN, 12900, -30, None).await);
    let freeze = format!(
        "INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) VALUES (gen_random_uuid(), '{dated}', '{}', '{}')",
        day(-5),
        day(5)
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(freeze)).execute(&c.pool).await.unwrap();
    let frozen = format!("UPDATE memberships.membership SET state = 'frozen' WHERE id IN ('{dated}', '{undated}')");
    sqlx::raw_sql(sqlx::AssertSqlSafe(frozen)).execute(&c.pool).await.unwrap();
    let billed = async |through: i64| {
        let sql = format!("UPDATE memberships.membership SET billed_through = '{}' WHERE id = '{undated}'", day(through));
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
    };
    billed(-10).await;
    c.settle(0).await;
    let since =
        async || -> (String,) { sqlx::query_as("SELECT starts_on::text FROM memberships.membership_freeze WHERE undated").fetch_one(&c.pool).await.unwrap() };
    assert_eq!(since().await.0, day(-9), "the days nobody billed there are frozen, and not owed here");
    billed(-3).await;
    for days in [6, 7] {
        c.settle(days).await;
    }
    assert_eq!(since().await.0, day(-9), "it does not move");
    assert_eq!(c.row(&dated).await.0, "active", "it has a last day, so it is over");
    assert_eq!(c.row(&undated).await.0, "frozen", "nobody knows when it ends, so nobody is charged");
    // The next file says it goes on.
    sqlx::query("UPDATE memberships.membership SET state = 'active', next_on = NULL WHERE id = $1::uuid").bind(&undated).execute(&c.pool).await.unwrap();
    c.settle(8).await;
    assert_eq!(c.row(&undated).await.0, "active");
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_freeze").await, 1);
}

#[sqlx::test]
async fn a_freeze_that_nothing_ends_is_on_a_list(pool: PgPool) {
    let c = open(pool).await;
    let (undated, dated, here) =
        (c.old(FAMILY, ADA, 12900, -30, None).await, c.old(FAMILY, BEN, 12900, -30, None).await, c.old(FAMILY, CAM, 12900, -30, None).await);
    let sql = format!(
        "INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) VALUES (gen_random_uuid(), '{dated}', '{}', '{}');
         UPDATE memberships.membership SET state = 'frozen' WHERE id IN ('{dated}', '{undated}')",
        day(-5),
        day(5)
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.pool).await.unwrap();
    c.made(&here, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(0) })).await;
    // Eve pays for Ada, who holds it and is the one to be found.
    let paid = format!("UPDATE memberships.membership SET account_id = '50000000-0000-7000-8000-000000000001' WHERE id = '{undated}'");
    sqlx::raw_sql(sqlx::AssertSqlSafe(paid)).execute(&c.pool).await.unwrap();
    // Before the day was worked out, and after.
    for _ in 0..2 {
        let all = c.desk.get("/v1/endless-freezes").await.body;
        assert_eq!((all["moved_in"].as_i64(), all["made_here"].as_i64()), (Some(1), Some(1)), "{all}");
        let moved = c.desk.get("/v1/endless-freezes?moved_in=true").await.body;
        let f = &moved["freezes"][0];
        assert_eq!((&f["membership_id"], &f["person"], &f["since"]), (&json!(undated), &json!("Ada Moss"), &Value::Null), "{moved}");
        let made = c.desk.get("/v1/endless-freezes?moved_in=false").await.body;
        assert_eq!((&made["freezes"][0]["membership_id"], &made["freezes"][0]["since"]), (&json!(here), &json!(day(0))), "{made}");
        let found = c.desk.get("/v1/people?standing=endless_freeze").await.body;
        let mut names: Vec<&str> = found["people"].as_array().unwrap().iter().map(|p| p["first_name"].as_str().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["Ada", "Cam"]);
        assert!(
            c.desk.get("/v1/overview").await.body["attention"]
                .as_array()
                .unwrap()
                .contains(&json!({ "code": "endless_freeze", "list": "people", "filters": ["needs:any:no_end"], "filter": "needs:any:no_end", "count": 2 }))
        );
        c.settle(0).await;
    }
    c.made(&undated, json!({ "kind": "unfreeze", "on": day(0) })).await;
    assert_eq!(c.desk.get("/v1/endless-freezes").await.body["moved_in"], json!(0));
}

#[sqlx::test]
async fn a_change_whose_day_was_missed_is_still_made_up_for_after_another_one(pool: PgPool) {
    let c = open(pool).await;
    let id = c.join(FAMILY, ADA, &[], 0).await;
    c.made(&id, json!({ "kind": "add_person", "person_id": BEN, "on": day(1) })).await;
    // The day came, nothing ran, and somebody made another change.
    let mut tx = c.pool.begin().await.unwrap();
    let body = serde_json::from_value(json!({ "kind": "add_person", "person_id": CAM, "on": day(9), "reason": "Asked at the desk" })).unwrap();
    let then = chrono::Utc::now() + chrono::Duration::days(2);
    harbor::memberships::changes::make_at(&mut tx, &json!({ "kind": "staff", "name": "Kai Rowe" }), id.parse().unwrap(), &body, then).await.unwrap();
    tx.commit().await.unwrap();
    c.settle(2).await;
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change WHERE state = 'done'").await, 1);
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change WHERE state = 'scheduled'").await, 1);
}
