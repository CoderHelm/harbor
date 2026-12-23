use serde_json::json;

use super::common::club::{ADA, BEN, CAM, Club, EVE, FAMILY, NORTH, SOLO, SOUTH, YEARLY, day};
use super::{Walk, id};

pub async fn walk(w: &mut Walk, club: &Club) {
    sqlx::query("UPDATE memberships.policy SET buy_out_percent = 50").execute(&w.app.pool).await.unwrap();
    let sell = |plan: &str, price: i64, holder: &str| json!({ "plan_id": plan, "club_id": NORTH, "holder_id": holder, "payer_id": holder, "price_minor": price, "price_reason": "list_price", "reason": "Walked in" });
    let sold = w.does("joinMembership", &[], sell(SOLO, 4900, CAM)).await;
    w.does("changeMembership", &[&id(&sold)], json!({ "kind": "cool_off", "reason": "Changed their mind" })).await;

    let early = club.old(SOLO, CAM, 4900, -100, Some(200)).await;
    w.does("changeMembership", &[&early], json!({ "kind": "buy_out", "last_day": day(30), "reason": "Moving away" })).await;

    let it = club.old(FAMILY, ADA, 12900, -40, None).await;
    let frozen =
        w.does("changeMembership", &[&it], json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(4), "until": day(6), "reason": "Knee" })).await;
    w.does("undoMembershipChange", &[&id(&frozen)], json!({})).await;
    let deal = w.sql("SELECT id::text FROM people.company_agreement").await;
    let changes = [
        json!({ "kind": "price", "price_minor": 11900, "price_reason": "staff_override" }),
        json!({ "kind": "add_person", "person_id": BEN }),
        json!({ "kind": "remove_person", "person_id": BEN }),
        json!({ "kind": "add_addon", "name": "Locker", "price_minor": 1500, "cadence": "monthly", "while_frozen": true }),
        json!({ "kind": "start_share", "agreement_id": deal }),
        json!({ "kind": "end_share", "on": day(3) }),
        json!({ "kind": "cancel", "last_day": day(60) }),
        json!({ "kind": "extend", "ends_on": day(90) }),
        json!({ "kind": "extend", "ends_on": null }),
        json!({ "kind": "free_days", "on": day(1), "until": day(7) }),
    ];
    for mut change in changes {
        change["reason"] = json!("Asked at the desk");
        w.does("changeMembership", &[&it], change).await;
    }
    let locker = w.admin.get(&format!("/v1/memberships/{it}")).await.body["addons"][0]["id"].clone();
    w.does("changeMembership", &[&it], json!({ "kind": "end_addon", "addon_id": locker, "on": day(10), "reason": "Does not need it" })).await;

    let other = club.old(FAMILY, BEN, 12900, -40, None).await;
    for mut change in [
        json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(0) }),
        json!({ "kind": "unfreeze", "on": day(3) }),
        json!({ "kind": "transfer_club", "club_id": SOUTH }),
        json!({ "kind": "change_payer", "payer_id": EVE }),
        json!({ "kind": "transfer_person", "person_id": EVE }),
        json!({ "kind": "change_plan", "plan_id": YEARLY, "price_minor": 45000, "price_reason": "staff_override", "on": day(5) }),
        json!({ "kind": "cancel", "last_day": day(40) }),
    ] {
        change["reason"] = json!("Asked at the desk");
        w.does("changeMembership", &[&other], change).await;
    }
    // What the job says when a day has come.
    let last = w.last().await;
    club.settle(41).await;
    w.look("settle", last).await;

    club.old(FAMILY, CAM, 12900, -40, None).await;
    let rise = |amount: i64| json!({ "plan_id": FAMILY, "club_id": NORTH, "effective_on": day(70), "how": "to", "amount": amount, "reason": "Costs went up" });
    let made = w.does("draftPriceIncrease", &[], rise(13900)).await;
    let first = w.sql("SELECT membership_id::text FROM memberships.price_increase_item WHERE state = 'waiting' LIMIT 1").await;
    w.does("leaveOutOfPriceIncrease", &[&id(&made)], json!({ "membership_id": first, "left_out": true, "why": "Was promised this price" })).await;
    w.does("leaveOutOfPriceIncrease", &[&id(&made)], json!({ "membership_id": first, "left_out": false })).await;
    w.does("commitPriceIncrease", &[&id(&made)], json!({})).await;
    let made = w.does("draftPriceIncrease", &[], rise(14900)).await;
    w.does("dropPriceIncrease", &[&id(&made)], json!({})).await;
}
