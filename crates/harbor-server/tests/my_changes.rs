//! What members change about their membership by themselves: the same days and money as at the desk, by the same rules,
//! and nothing that was not on the screen when they said yes.
#![allow(clippy::unwrap_used)]

mod common;

use common::club::*;
use common::desk::{Place, member, place};
use harbor::app::Job;
use harbor::developer::changing;
use harbor::developer::parts::{AgreedChange, Asker, ChangeEffect, ChangeOptions};
use harbor::error::{Error, Problem};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// One member at their own membership.
struct Mine<'a> {
    pool: &'a PgPool,
    who: Uuid,
    id: Uuid,
}

fn told<T>(r: Result<T, Error>) -> Result<T, Problem> {
    r.map_err(|e| match e {
        Error::Told(p) => *p,
        Error::Broken(e) => panic!("{e:?}"),
    })
}

impl<'a> Mine<'a> {
    fn new(c: &'a Club, who: &str, id: &str) -> Self {
        Mine { pool: &c.pool, who: who.parse().unwrap(), id: id.parse().unwrap() }
    }
    fn actor(&self) -> Value {
        json!({ "kind": "member", "id": self.who, "name": "Ada Moss" })
    }
    async fn options(&self, on: Option<i64>) -> ChangeOptions {
        let mut tx = self.pool.begin().await.unwrap();
        changing::options(&mut tx, self.who, self.id, on.map(|d| day(d).parse().unwrap())).await.unwrap()
    }
    async fn looks(&self, ask: &Value) -> Result<ChangeEffect, Problem> {
        let mut tx = self.pool.begin().await.unwrap();
        told(changing::preview(&mut tx, Asker { person: self.who, actor: &self.actor() }, self.id, &serde_json::from_value(ask.clone()).unwrap()).await)
    }
    async fn says_yes(&self, ask: &Value, seen: Option<&str>) -> Result<ChangeEffect, Problem> {
        let mut body = ask.clone();
        body["seen"] = json!(seen);
        let body: AgreedChange = serde_json::from_value(body).unwrap();
        let mut tx = self.pool.begin().await.unwrap();
        let made = told(changing::make(&mut tx, Asker { person: self.who, actor: &self.actor() }, self.id, &body).await);
        if made.is_ok() {
            tx.commit().await.unwrap();
        }
        made
    }
    /// Looks at it, and says yes to what was shown.
    async fn does(&self, ask: Value) -> ChangeEffect {
        let shown = self.looks(&ask).await.unwrap_or_else(|p| panic!("{ask}: {p:?}"));
        let made = self.says_yes(&ask, Some(&shown.seen)).await.unwrap_or_else(|p| panic!("{ask}: {p:?}"));
        assert_eq!(json!(made), json!(shown), "it did something else than it showed");
        made
    }
    async fn refused(&self, ask: Value, status: u16, says: &str) -> Problem {
        let p = self.looks(&ask).await.err().unwrap_or_else(|| panic!("{ask} went through"));
        assert!(p.status == status && p.detail.contains(says), "{ask}: {p:?}");
        assert!(!p.detail.contains("They ") && !p.detail.contains("Sell "), "words for staff: {}", p.detail);
        p
    }
    /// What was written, without the words around it and whose account it is.
    async fn written(&self) -> Vec<(String, String, Value)> {
        sqlx::query_as("SELECT kind, effective_on::text, (details - 'note') #- '{term,account_id}' FROM memberships.membership_change WHERE membership_id = $1 AND state <> 'undone' ORDER BY number")
            .bind(self.id)
            .fetch_all(self.pool)
            .await
            .unwrap()
    }
    async fn agreed(&self) -> Vec<Vec<String>> {
        sqlx::query_scalar("SELECT says FROM memberships.agreed WHERE membership_id = $1 ORDER BY agreed_at").bind(self.id).fetch_all(self.pool).await.unwrap()
    }
}

fn usd(minor: i64) -> Value {
    json!({ "amount_minor": minor, "currency": "USD" })
}

async fn reach(c: &Club) {
    sqlx::query("INSERT INTO messages.club_rule (club_id, postal, phone) VALUES ($1::uuid, '12 Harbor Street', '+12125550142')")
        .bind(NORTH)
        .execute(&c.pool)
        .await
        .unwrap();
}

/// Two memberships that are alike: one is changed at the desk and one by the member.
#[sqlx::test]
async fn a_member_and_the_desk_make_the_same_change(pool: PgPool) {
    let c = open(pool).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "monthly_fee": usd(1500), "min_days": 7, "max_days": 60, "notice_days": 2 })).await;
    ruled(&c.pool, "cancel_policy", None, json!({ "early_percent": 50 })).await;
    for (by_member, at_desk) in [
        (json!({ "kind": "freeze", "from": day(5), "until": day(40) }), json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(5), "until": day(40) })),
        (json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(9) }), json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(9) })),
        (json!({ "kind": "cancel", "last_day": day(120) }), json!({ "kind": "cancel", "last_day": day(120) })),
        (json!({ "kind": "leave_early", "last_day": day(45) }), json!({ "kind": "buy_out", "last_day": day(45) })),
    ] {
        let ids = [c.old(SOLO, ADA, 4900, -200, Some(100)).await, c.old(SOLO, BEN, 4900, -200, Some(100)).await];
        let (mine, theirs) = (Mine::new(&c, ADA, &ids[0]), Mine::new(&c, BEN, &ids[1]));
        let effect = mine.does(by_member).await;
        c.made(&ids[1], at_desk).await;
        assert_eq!(mine.written().await, theirs.written().await);
        assert_eq!(c.row(&ids[0]).await, c.row(&ids[1]).await);
        let next = async |id: &str| c.read(id).await["outlook"]["next_payment"].clone();
        assert!(next(&ids[0]).await.is_object());
        assert_eq!(next(&ids[0]).await, next(&ids[1]).await);
        assert_eq!(mine.agreed().await.len(), 1);
        assert!(theirs.agreed().await.is_empty());
        assert!(!effect.says.is_empty());
    }
}

/// What was shown is what is agreed to. After anything else happened, nothing is saved until they look again.
#[sqlx::test]
async fn nothing_is_saved_that_was_not_on_the_screen(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 4900, -200, None).await;
    let me = Mine::new(&c, ADA, &id);
    let freeze = json!({ "kind": "freeze", "from": day(5), "until": day(40) });
    let family = json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(9) });
    let changed = async |ask: &Value, seen: &str| {
        let p = me.says_yes(ask, Some(seen)).await.err().unwrap();
        assert_eq!((p.status, p.kind.as_str()), (409, "changed_since"), "{p:?}");
        assert!(me.written().await.is_empty() && me.agreed().await.is_empty());
    };
    assert_eq!(me.says_yes(&freeze, None).await.err().unwrap().status, 422, "nobody agrees to what they have not seen");

    // The rule asks for a fee since.
    let seen = me.looks(&freeze).await.unwrap().seen;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "monthly_fee": usd(1500) })).await;
    changed(&freeze, &seen).await;

    // The plan costs more since.
    let seen = me.looks(&family).await.unwrap();
    assert!(seen.says.iter().any(|s| s.contains("129.00 USD a month")), "{:?}", seen.says);
    c.price(FAMILY, &[], 13900, -1).await;
    changed(&family, &seen.seen).await;

    // The seen of one change is no yes to another.
    let seen = me.looks(&freeze).await.unwrap().seen;
    changed(&json!({ "kind": "freeze", "from": day(5), "until": day(41) }), &seen).await;

    // Pressed twice, and on two screens at once, it is made once.
    let (one, two) = tokio::join!(me.says_yes(&freeze, Some(&seen)), me.says_yes(&freeze, Some(&seen)));
    assert_ne!(one.is_ok(), two.is_ok());
    assert_eq!((me.written().await.len(), me.agreed().await.len()), (1, 1));
}

/// The club keeps it for the desk. Then the member still sees how to leave, when and for how much.
#[sqlx::test]
async fn what_is_kept_for_the_desk_says_how_to_reach_it(pool: PgPool) {
    let c = open(pool).await;
    reach(&c).await;
    ruled(&c.pool, "cancel_policy", None, json!({ "early_percent": 50 })).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    let me = Mine::new(&c, ADA, &id);
    let before = me.options(None).await;
    assert!(!before.cancel.as_ref().unwrap().ask_desk && before.freeze.is_some() && !before.plans.is_empty() && before.plans_note.is_none());

    ruled(&c.pool, "cancel_policy", None, json!({ "desk_only": true })).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "desk_only": true })).await;
    c.publish("plan_change", "Changing", &[], &day(-1), json!({ "desk_only": true })).await;
    let o = me.options(None).await;
    let (now, then) = (o.cancel.unwrap(), before.cancel.unwrap());
    assert!(now.ask_desk);
    assert_eq!((now.first_last_day, now.notice_days, now.commitment_ends_on), (then.first_last_day, then.notice_days, then.commitment_ends_on));
    assert_eq!(json!(now.early), json!(then.early));
    assert_eq!((o.club.phone.as_deref(), o.club.address.as_deref()), (Some("+12125550142"), Some("12 Harbor Street")));
    assert!(o.freeze.is_none() && o.freezes.iter().any(|f| f.kind == "ordinary" && f.ask_desk));
    assert!(o.plans.is_empty() && o.plans_note.is_some());
    for ask in [
        json!({ "kind": "cancel" }),
        json!({ "kind": "leave_early" }),
        json!({ "kind": "freeze", "from": day(5), "until": day(40) }),
        json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(9) }),
    ] {
        assert_eq!(me.refused(ask, 409, "+12125550142").await.kind, "ask_the_desk");
    }
    // Staff go on as before.
    c.made(&id, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(5), "until": day(40) })).await;
}

/// The free day and the day for a fee stand beside each other, and a reason that a member picks never makes it cost nothing.
#[sqlx::test]
async fn leaving_early_costs_what_was_shown(pool: PgPool) {
    let c = open(pool).await;
    let moved: Uuid = sqlx::query_scalar("SELECT id FROM memberships.reason WHERE name = 'Moved away'").fetch_one(&c.pool).await.unwrap();
    ruled(&c.pool, "cancel_policy", None, json!({ "early_percent": 50, "free_for": [moved] })).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(200)).await;
    let me = Mine::new(&c, ADA, &id);
    let leaving = me.options(None).await.cancel.unwrap();
    let early = leaving.early.unwrap();
    assert_eq!((leaving.first_last_day.to_string(), early.last_day.to_string()), (day(200), day(30)));
    assert!(early.fee.amount_minor > 0);
    assert_eq!(leaving.free_for, ["Moved away"]);
    let p = me.refused(json!({ "kind": "cancel", "last_day": day(60) }), 422, "minimum term until").await;
    assert!(p.detail.contains(&day(200)) && p.detail.contains(&day(30)), "both ways are named: {}", p.detail);
    me.refused(json!({ "kind": "leave_early", "last_day": day(3) }), 422, "first last day").await;
    let made = me.does(json!({ "kind": "leave_early", "last_day": day(30), "reason_id": moved })).await;
    assert_eq!(made.fee.map(|f| f.amount_minor), Some(early.fee.amount_minor));
    let kept: Option<Uuid> =
        sqlx::query_scalar("SELECT reason_id FROM memberships.membership_change WHERE membership_id = $1").bind(me.id).fetch_one(&c.pool).await.unwrap();
    assert_eq!(kept, Some(moved), "why they leave is still written down");
    assert_eq!(c.row(&id).await.1, Some(day(30)));
}

/// Somebody the club sells nothing to is sent to the desk without a word of why. Leaving and freezing stay theirs.
#[sqlx::test]
async fn who_may_not_buy_can_still_leave(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 4900, -200, None).await;
    let me = Mine::new(&c, ADA, &id);
    let block = "INSERT INTO people.block (id, person_id, club_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, $2::uuid, '{buy}', 'SECRET NOTE', $3::date, '{}')";
    sqlx::query(block).bind(me.who).bind(NORTH).bind(day(-3)).execute(&c.pool).await.unwrap();
    let p = me.refused(json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(9) }), 409, "front desk").await;
    assert!(!p.detail.contains("SECRET"));
    me.does(json!({ "kind": "freeze", "from": day(5), "until": day(40) })).await;
    me.does(json!({ "kind": "cancel", "last_day": day(60) })).await;
}

/// Only what this member decided, only before it happens, and never what staff did.
#[sqlx::test]
async fn a_member_takes_back_only_their_own(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 4900, -200, None).await;
    let me = Mine::new(&c, ADA, &id);
    let by_staff = c.made(&id, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(5), "until": day(40) })).await;
    let o = me.options(None).await;
    assert!(o.take_back.is_empty() && o.freezes.is_empty() && o.note.is_some());
    me.refused(json!({ "kind": "take_back", "change_id": by_staff["id"] }), 404, "no change").await;
    c.undo(&by_staff, c.row(&id).await.2.into()).await;

    me.does(json!({ "kind": "cancel", "last_day": day(60) })).await;
    let o = me.options(None).await;
    let back = &o.take_back[0];
    assert_eq!((back.kind.as_str(), back.on.to_string(), o.cancel.is_none()), ("cancel", day(60), true));
    let other = Mine { pool: &c.pool, who: BEN.parse().unwrap(), id: me.id };
    other.refused(json!({ "kind": "take_back", "change_id": back.change_id }), 404, "no change").await;
    me.does(json!({ "kind": "take_back", "change_id": back.change_id })).await;
    assert_eq!(c.row(&id).await.1, None);
    assert_eq!(me.agreed().await.len(), 2);
    let by: String = sqlx::query_scalar("SELECT undone_by ->> 'kind' FROM memberships.membership_change WHERE id = $1")
        .bind(back.change_id)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(by, "member");
}

/// Coming back before the end, once the shortest freeze is over.
#[sqlx::test]
async fn a_freeze_ends_when_its_shortest_is_over(pool: PgPool) {
    let c = open(pool).await;
    ruled(&c.pool, "freeze_policy", Some("ordinary"), json!({ "min_days": 14, "back_days": 5 })).await;
    let id = c.old(SOLO, ADA, 4900, -200, None).await;
    c.made(&id, json!({ "kind": "freeze", "freeze_kind": "ordinary", "on": day(-4), "until": day(50) })).await;
    let me = Mine::new(&c, ADA, &id);
    let u = me.options(None).await.unfreeze.unwrap();
    assert_eq!((u.first_day.to_string(), u.frozen_until.map(|d| d.to_string())), (day(10), Some(day(50))));
    me.refused(json!({ "kind": "unfreeze", "on": day(9) }), 422, &day(10)).await;
    me.does(json!({ "kind": "unfreeze" })).await;
    assert_eq!(c.read(&id).await["freezes"][0]["to"], json!(day(9)));
}

/// The rule for changing plan, in the words of the member, with the day on which it is possible.
#[sqlx::test]
async fn a_plan_is_changed_as_the_rule_says(pool: PgPool) {
    let c = open(pool).await;
    c.publish("plan_change", "Changing", &[], &day(-1), json!({ "begins": "month", "no_cheaper": true, "times_a_year": 1 })).await;
    let id = c.old(FAMILY, ADA, 12900, -200, Some(100)).await;
    let me = Mine::new(&c, ADA, &id);
    let o = me.options(None).await;
    assert!(o.plans.iter().all(|p| p.plan_id.to_string() != SOLO), "it is cheaper, and the minimum term is not over");
    assert!(o.plans_note.unwrap().contains(&day(101)));
    let yearly = o.plans.iter().find(|p| p.plan_id.to_string() == YEARLY).unwrap();
    assert!(yearly.from.to_string().ends_with("-01"));
    me.refused(json!({ "kind": "change_plan", "plan_id": SOLO, "on": day(9) }), 409, "minimum term").await;
    let first = yearly.from;
    me.refused(json!({ "kind": "change_plan", "plan_id": YEARLY, "on": first + chrono::Days::new(1) }), 422, "first day of a month").await;
    me.does(json!({ "kind": "change_plan", "plan_id": YEARLY, "on": first })).await;
    assert_eq!(me.options(None).await.take_back[0].plan.as_deref(), Some("Solo yearly"));

    // A plan for one is not offered to two, and the page says why.
    let id = c.old(FAMILY, BEN, 12900, -400, None).await;
    c.made(&id, json!({ "kind": "add_person", "person_id": CAM })).await;
    let me = Mine::new(&c, BEN, &id);
    let o = me.options(None).await;
    assert!(o.plans.is_empty() && o.plans_note.unwrap().contains("fewer people"));
    me.refused(json!({ "kind": "change_plan", "plan_id": YEARLY, "on": first }), 409, "fewer people").await;
}

async fn log(p: &Place) -> Vec<(String, String)> {
    p.app.run(Job::Route, None).await.unwrap();
    sqlx::query_as("SELECT kind, address FROM messages.message WHERE kind LIKE 'membership%' ORDER BY id").fetch_all(&p.app.pool).await.unwrap()
}

/// A new plan with a paper of its own is signed first. Each change is written to the payer, once, with what was agreed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_comes_first_and_a_message_after(pool: PgPool) {
    let p = place(pool.clone()).await;
    p.sends().await;
    let swim = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence, people_covered) VALUES ($1, 'Swim', 'monthly', 4)")
        .bind(swim)
        .execute(&pool)
        .await
        .unwrap();
    let c = Club { app: p.app.clone(), pool: pool.clone(), desk: common::with_person(&p.app, &["memberships.read"]).await };
    c.price(&p.plan.to_string(), &[], 12900, -400).await;
    c.price(&swim.to_string(), &[], 15900, -400).await;
    let id = member(&pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let me = Mine { pool: &pool, who: p.ada, id };
    let paper = p.template("waiver", "Pool rules", "I agree.", json!([])).await;
    p.asks_for(json!({ "template_id": paper, "plan_id": swim })).await;

    let ask = json!({ "kind": "change_plan", "plan_id": swim, "on": day(9) });
    let shown = me.looks(&ask).await.unwrap();
    assert!(!shown.sign_first.is_empty() && shown.sign_first.iter().all(|s| s.title == "Pool rules"), "{:?}", json!(shown));
    let refused = me.says_yes(&ask, Some(&shown.seen)).await.err().unwrap();
    assert_eq!((refused.status, refused.kind.as_str()), (409, "sign_first"));
    let on: Uuid = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&pool).await.unwrap();
    assert_eq!(on, p.plan, "looking moves nobody");
    assert!(log(&p).await.is_empty());

    me.does(json!({ "kind": "cancel", "last_day": day(20) })).await;
    let written = log(&p).await;
    assert_eq!(written, [("membership_agreed".to_string(), "ada@example.com".to_string())], "one message, and not that of the desk as well");
    let says = me.agreed().await.remove(0).join(" ");
    let last: chrono::NaiveDate = day(20).parse().unwrap();
    assert!(says.contains(&harbor::documents::long(last)), "{says}");
    assert!(says.contains("Leo"), "it names who loses it: {says}");
    let back = me.options(None).await.take_back[0].change_id;
    me.does(json!({ "kind": "take_back", "change_id": back })).await;
    assert_eq!(log(&p).await.len(), 2);
}
