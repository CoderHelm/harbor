use chrono::{Datelike, Days, Months};
use harbor::app::Job;
use harbor::imports::run_folder;
use harbor_core::check::Folder;
use harbor_core::format::{MANIFEST, manifest};
use serde_json::{Value, json};
use uuid::Uuid;

use super::common::{actor, day};
use super::{Walk, id};

/// A club where Ada pays for herself and Ben, and Fay for herself. The former system has billed Fay only until this month.
fn files(phone: &str) -> Folder {
    let first = harbor::billing::settings::today("America/New_York").with_day(1).unwrap();
    let (ahead, before) = (first + Months::new(3), first - Days::new(1));
    let mut all = Folder::from([(MANIFEST.to_string(), manifest("old-bay").into_bytes())]);
    for (name, text) in [
        ("clubs", "id,name,time_zone,currency,country\nB,Tidewater Bay,America/New_York,USD,US\n".to_string()),
        (
            "people",
            "id,first_name,last_name,birth_date,home_club_id\nada,Ada,Bay,1980-02-03,B\nben,Ben,Bay,2016-05-06,B\ncy,Cy,Bay,1979-01-02,B\nfay,Fay,Bay,1985-07-08,B\n"
                .into(),
        ),
        ("contacts", format!("id,person_id,kind,value,is_primary\nk1,ada,phone,{phone},true\n")),
        ("plans", "id,name,billing_cadence\nsolo,Bay Solo,monthly\n".into()),
        (
            "memberships",
            format!(
                "id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n\
                 m1,solo,B,ada,active,2020-01-01,{ahead},80.00,USD\nm2,solo,B,ada,active,2020-01-01,{ahead},50.00,USD\nm3,solo,B,fay,active,2020-01-01,{before},80.00,USD\n"
            ),
        ),
        ("membership_people", "id,membership_id,person_id\nmp1,m1,ada\nmp2,m2,ben\nmp3,m3,fay\n".into()),
        (
            "payment_methods",
            "id,payer_person_id,club_id,provider,token_ref,kind,is_default\nt1,ada,B,demo,tok_bay_ada,card,true\nt2,fay,B,demo,tok_bay_fay,card,true\n".into(),
        ),
    ] {
        all.insert(format!("{name}.csv"), text.into_bytes());
    }
    all
}

async fn load(w: &Walk, phone: &str) {
    let done = run_folder(&w.app, &files(phone), "export", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
}

async fn known(w: &Walk, file: &str, key: &str) -> String {
    w.sql(&format!("SELECT target_id::text FROM platform.import_record WHERE source = 'old-bay' AND file = '{file}' AND source_key = '{key}'")).await
}

/// Lets Harbor finish a switch or a way back, which writes a line of its own.
async fn finish(w: &mut Walk, turn: &str, what: &str) {
    let last = w.last().await;
    w.app.run(Job::Turn(turn.parse().unwrap()), None).await.unwrap();
    w.look(what, last).await;
}

pub async fn walk(w: &mut Walk) {
    let plan = |name: &str, lead: &str| json!({ "name": name, "source": "old-bay", "size": "small", "switch_on": day() + Days::new(20), "billing_day": 1, "lead": lead });
    let other = w.does("startMove", &[], plan("Tidewater Cove", "Noor Hale")).await;
    w.does("dropMove", &[&id(&other)], json!({ "reason": "The club stays where it is" })).await;
    let bay = id(&w.does("startMove", &[], plan("Tidewater Bay", "Noor Hale")).await);
    w.does("changeMove", &[&bay], plan("Tidewater Bay", "Kai Rowe")).await;
    let feed = |every: i32, stopped: bool| json!({ "every_minutes": every, "full_every_days": 1, "shrink_percent": 20, "stopped": stopped });
    for (every, stopped) in [(1440, false), (720, false), (720, true)] {
        w.does("saveFeed", &["old-bay"], feed(every, stopped)).await;
    }
    let kind = w.admin.get(&format!("/v1/moves/{bay}/asks")).await.body["asks"][0]["key"].as_str().unwrap().to_string();
    for state in ["asked", "here", "none"] {
        w.does("saveAsk", &[&bay, &kind], json!({ "state": state, "note": "It is on paper" })).await;
    }
    load(w, "+12025550101").await;
    preparing(w, &bay).await;
    some_first(w, &bay).await;
    the_club(w, &bay).await;
    w.does("closeMove", &[&bay], json!({ "reason": "The old contract ended early." })).await;
}

async fn preparing(w: &mut Walk, bay: &str) {
    let (ada, fay) = (known(w, "people", "ada").await, known(w, "people", "fay").await);
    for (about, key) in [("payer", ada.as_str()), ("payer", fay.as_str()), ("billing", "other 2030-05-01"), ("refused", "a reason"), ("gone", "people 7")] {
        w.does("addMoveReason", &[bay], json!({ "about": about, "key": key, "reason": "Pays at the desk by check." })).await;
    }
    let csv = "Member ID,Name,Billed\nada,Ada,130.00\nfay,Fay,85.00\n";
    w.does("addBillingProof", &[bay], json!({ "month": "2030-05-01", "file_name": "run.csv", "csv": csv })).await;
    w.does("pickSample", &[bay], json!({})).await;
    w.does("markSample", &[bay, &ada], json!({ "state": "right" })).await;
    w.does("markSample", &[bay, &fay], json!({ "state": "wrong", "note": "The price is higher there" })).await;
    w.does("saveDeskStaff", &[bay], json!([{ "name": "Kai Rowe", "email": "kai@example.com", "trained": true }])).await;
    let line = |minutes: i32, more: &str| {
        let mut line = json!({ "title": "Open the doors", "day": day(), "starts_at": "06:30", "minutes": minutes });
        if !more.is_empty() {
            line[more] = json!(true);
        }
        line
    };
    let made = id(&w.does("addSheetLine", &[bay], line(10, "")).await);
    for change in [line(20, ""), line(20, "done"), line(20, "remove")] {
        w.does("changeSheetLine", &[bay, &made], change).await;
    }
    for frozen in [true, false] {
        w.does("freezeMove", &[bay], json!({ "frozen": frozen })).await;
    }
}

/// Ada and Ben come first, and go back.
async fn some_first(w: &mut Walk, bay: &str) {
    let (ada, ben) = (known(w, "people", "ada").await, known(w, "people", "ben").await);
    let who = json!({ "what": "people", "who": { "people": [ben] } });
    let turn = id(&w.does("switchToHarbor", &[bay], who.clone()).await);
    w.does("stopSwitch", &[bay, &turn], json!({})).await;
    let turn = id(&w.does("switchToHarbor", &[bay], who).await);
    finish(w, &turn, "the switch of some members").await;

    w.does("changePerson", &[&ada], json!({ "preferred_name": "Addie" })).await;
    load(w, "+12025550198").await;
    let came = w.sql("SELECT id::text FROM platform.incoming_change WHERE source = 'old-bay' LIMIT 1").await;
    w.does("settleIncomingChange", &[bay, &came], json!({})).await;

    w.does("switchBack", &[bay, &turn], json!({ "reason": "The doors do not open" })).await;
    finish(w, &turn, "the way back of some members").await;
    let changes = w.admin.get(&format!("/v1/moves/{bay}/turns/{turn}/changes")).await.body;
    let changes = changes.as_array().cloned().unwrap_or_default();
    assert!(!changes.is_empty(), "the new name is on the list");
    for change in changes {
        for state in ["harbor", "open", "theirs"] {
            w.does("settleChangeBack", &[bay, &id(&change)], json!({ "state": state })).await;
        }
    }
}

/// Everything that is open about payments, to be taken on by name.
pub fn taken_on(open: &Value) -> Vec<Value> {
    let one = |o: &Value| json!({ "problem": o["problem"], "account_id": o["account_id"], "membership_id": o["membership_id"] });
    open.as_array().into_iter().flatten().map(one).collect()
}

async fn the_club(w: &mut Walk, bay: &str) {
    let membership = known(w, "memberships", "m3").await;
    let (cy, foods) = (known(w, "people", "cy").await, id(&w.does("addCompany", &[], json!({ "name": "Bay Foods" })).await));
    for part in [json!({ "person_id": cy, "share_ppm": 330_000 }), json!({ "company_id": foods, "amount_minor": 1_333 })] {
        let mut part = part;
        (part["membership_id"], part["starts_on"]) = (json!(membership), json!("2020-01-01"));
        w.does("splitBill", &[], part).await;
    }
    let reason = json!({ "reason": "This is only a test club." });
    for gate in ["data", "billing", "payments", "staff", "back"] {
        w.does("passGateOver", &[bay, gate], reason.clone()).await;
    }
    w.does("keepGate", &[bay, "staff"], json!({})).await;
    w.does("passGateOver", &[bay, "staff"], reason).await;
    let turn = id(&w.does("switchToHarbor", &[bay], json!({ "what": "club" })).await);
    finish(w, &turn, "the switch of a club").await;
    let today = w.admin.get(&format!("/v1/moves/{bay}/days")).await.body[0]["day"].as_str().unwrap_or_default().to_string();
    w.does("lookAtDay", &[bay, &today], json!({ "note": "Quiet." })).await;

    let path = format!("/v1/moves/{bay}/turns/{turn}");
    let due = w.admin.get(&format!("{path}/unbilled")).await.body;
    let due = due.as_array().and_then(|d| d.iter().find(|d| d["membership_id"] == json!(membership))).cloned().unwrap_or_default();
    let fay = due["parts"].as_array().and_then(|p| p.iter().find(|p| p["payer"] == "Fay Bay")).map_or(Value::Null, |p| p["id"].clone());
    let said = |through: &Value, only: Value| json!({ "memberships": [membership], "through": through, "only": only, "reason": "Report 12 has Fay only" });
    w.does("sayWhoBilled", &[bay, &turn], said(&Value::Null, Value::Null)).await;
    w.does("sayWhoBilled", &[bay, &turn], said(&due["to"], json!([fay]))).await;
    let payers = w.admin.get(&format!("{path}/payers")).await.body.as_array().map_or(0, Vec::len);
    let club = w.sql(&format!("SELECT club_id::text FROM platform.move WHERE id = '{bay}'")).await;
    let open = w.admin.get(&format!("/v1/clubs/{club}/moving/open?turn={turn}")).await.body;
    w.does("acceptSwitchExceptions", &[&club], json!({ "accept": taken_on(&open), "turn": turn, "note": "They pay at the desk" })).await;
    w.does("confirmOffBilling", &[bay, &turn], json!({ "payers": payers })).await;
    let parts = w.admin.get(&format!("/v1/moves/{bay}/parts")).await.body;
    let part = |n: usize| parts[n]["id"].as_str().map_or(Uuid::nil().to_string(), Into::into);
    w.does("billOpenPart", &[bay, &part(0)], json!({ "not_billed_elsewhere": true })).await;
    w.does("waiveOpenPart", &[bay, &part(1)], json!({ "reason": "The company has left" })).await;
}
