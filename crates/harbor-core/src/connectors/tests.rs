#![allow(clippy::unwrap_used)]

use chrono::TimeZone;
use serde_json::json;

use super::proof::{Pretend, Recorded, at_once, run};
use super::*;
use crate::check::{Known, check};

fn pretend() -> (Described, Recorded) {
    (Described::parse(PRETEND).unwrap(), serde_json::from_str(PRETEND_ANSWERS).unwrap())
}

fn whole(it: &Described, recorded: &Recorded) -> crate::check::Folder {
    let (mut so_far, mut wire) = (Gathered::default(), Pretend::new(it, recorded));
    while !so_far.done() {
        at_once(so_far.step(it, &mut wire, &recorded.settings, None)).unwrap();
    }
    so_far.folder(it, "harbour-cloud", true).unwrap()
}

#[test]
fn the_pretend_app_passes_what_every_connector_has_to() {
    let (it, recorded) = pretend();
    assert_eq!(run(&it, &recorded), Vec::<String>::new());
}

#[test]
fn a_running_membership_without_its_last_billed_day_is_refused_and_the_others_go_on() {
    let (it, recorded) = pretend();
    let folder = whole(&it, &recorded);
    let text = String::from_utf8(folder["memberships.csv"].clone()).unwrap();
    assert!(text.contains(NOT_GIVEN), "{text}");
    let checked = check(&folder, &Known::new()).unwrap();
    let kept = &checked.files.iter().find(|f| f.spec.name == "memberships").unwrap().rows;
    let ids: Vec<_> = kept.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["A-1", "A-2", "A-4", "A-5"], "A-3 is billed every year and has no day. A-4 is paid once, and A-5 is over.");
    let first = text.lines().find(|l| l.starts_with("A-2,")).unwrap();
    assert!(first.contains(",101,") && first.contains("2030-01-31") && first.contains("45.05"), "{first}");
}

#[test]
fn only_what_changed_is_asked_for_where_the_app_can_say_it() {
    let (it, recorded) = pretend();
    let mut wire = Pretend::new(&it, &recorded);
    let since = Utc.with_ymd_and_hms(2030, 1, 15, 14, 2, 11).unwrap();
    assert!(at_once(it.page(&mut wire, &recorded.settings, Some(since), Some("1:1"))).is_err(), "nothing is recorded for it");
    assert!(wire.calls[0].query.contains(&("changed_since".into(), "2030-01-15T14:02:11Z".into())));
}

#[test]
fn one_record_is_read_fresh() {
    let (it, recorded) = pretend();
    let mut wire = Pretend::new(&it, &recorded);
    let mut one = |kind, id: &str| at_once(it.one(&mut wire, &recorded.settings, kind, id));
    let Ok(One::Rows(rows)) = one(Kind::Membership, "A-2") else { panic!("it is there") };
    assert_eq!(rows.iter().find(|r| r.file == "memberships").unwrap().cells["amount"], "45.05");
    assert_eq!(one(Kind::ClassSession, "1"), Ok(One::NotAlone));
    assert_eq!(one(Kind::Person, "../v2/keys"), Ok(One::NotThere), "an id never changes where a call goes");
    assert!(one(Kind::Person, "102").is_err(), "the app answered with somebody else");
}

#[test]
fn only_listed_reads_are_allowed() {
    let (it, _) = pretend();
    let call = |path: &str| Call { path: path.into(), ..Call::default() };
    assert!(it.about().allows(&call("/v2/members")) && it.about().allows(&call("/v2/members/101")));
    for bad in ["/v2/keys", "/v2/members/", "/v2/members/..", "/v2/members/1/cards", "/v2/members?x=1", "/v2/members/a%2Fb"] {
        assert!(!it.about().allows(&call(bad)), "{bad}");
    }
    assert!(!it.about().allows(&Call { post: Some(json!({})), ..call("/v2/members") }), "a listed read is no right to write");
}

#[test]
fn a_club_cannot_send_the_key_somewhere_else() {
    let (it, recorded) = pretend();
    assert_eq!(it.host(&recorded.settings).unwrap(), "tidewater.harbour-cloud.example");
    for bad in ["", "evil.example/", "evil.example#", "a@b", "a b", ".."] {
        let typed = Settings::from([("account".into(), bad.into()), ("currency".into(), "USD".into()), ("country".into(), "US".into())]);
        assert!(settle(it.about(), &typed).is_err(), "{bad}");
    }
    assert!(settle(it.about(), &Settings::from([("key".into(), "x".into())])).is_err(), "a setting nobody asked for is not kept");
}

#[test]
fn a_description_that_would_mislead_is_refused() {
    for (from, to, says) in [
        ("amount = { from = \"/price\", minor = 2 }", "", "memberships needs amount"),
        ("last_name = \"/last\"", "surname = \"/last\"", "surname is not a column of people"),
        ("host = \"{account}.harbour-cloud.example\"", "host = \"{account}\"", "nobody types in"),
        ("host = \"{account}.harbour-cloud.example\"", "host = \"api-{account}example\"", "nobody types in"),
        ("path = \"/v2/sites\"", "path = \"/v2/sites?all=1\"", "no question mark"),
        ("version = 1", "version = 2", "reads version 1"),
        ("per_minute = 120", "per_minute = 0", "how many calls"),
    ] {
        assert!(PRETEND.contains(from), "{from}");
        let said = Described::parse(&PRETEND.replace(from, to)).unwrap_err();
        assert!(said.contains(says), "{said}");
    }
}

#[test]
fn a_list_that_moves_while_it_is_read_begins_again() {
    let (it, mut recorded) = pretend();
    let at = recorded.answers.iter().position(|a| a.path == "/v2/agreements" && a.query["page"] == "2").unwrap();
    recorded.answers[at].answer["rows"][0] = json!({ "no": "A-1", "sku": "P-ALL", "site": "S1", "status": "live", "member": 101, "bill_to": 101, "begins": "2029-03-01", "next_bill": "2030-03-01", "price": 12900, "currency": "USD" });
    let (mut so_far, mut wire) = (Gathered::default(), Pretend::new(&it, &recorded));
    let stop = loop {
        if let Err(stop) = at_once(so_far.step(&it, &mut wire, &recorded.settings, None)) {
            break stop;
        }
    };
    assert_eq!(stop, Stop::Moving);
}
