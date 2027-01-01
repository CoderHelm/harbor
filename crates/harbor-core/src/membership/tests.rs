use chrono::Duration;

use super::*;

fn d(text: &str) -> Day {
    text.parse().unwrap()
}
fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
const PLAN: u128 = 1;
const ADA: u128 = 100;

fn term(from: Day, plan: u128, covers: u32) -> Term {
    Term {
        from,
        plan_id: id(plan),
        plan: format!("Plan {plan}"),
        cadence: Cadence::Monthly,
        covers,
        notice_days: 30,
        club_id: id(10),
        account_id: id(20),
        currency: "USD".into(),
    }
}
fn life(from: &str, amount: i64) -> Life {
    let from = d(from);
    Life {
        starts_on: from,
        ends_on: None,
        void_from: None,
        commitment_ends_on: None,
        terms: vec![term(from, PLAN, 3)],
        prices: vec![Price { from, to: None, amount_minor: amount, reason: "list_price".into(), note: None, approved_by: None, versions: vec![] }],
        extras: vec![],
        freezes: vec![],
        people: vec![Cover { person_id: id(ADA), role: "holder".into(), from, to: None }],
        addons: vec![],
        shares: vec![],
        charges: vec![],
        free: vec![],
    }
}
fn change(number: i64, on: &str, what: What) -> Change {
    Change { id: id(1000 + number as u128), number, on: d(on), what }
}
fn freeze(until: Option<&str>, fee: i64) -> What {
    What::Freeze { until: until.map(d), code: "ordinary".into(), fee_minor: fee, once_on: None, extends: true, note: None }
}
fn cancel() -> What {
    What::Cancel { asked_on: d("2030-01-01") }
}
fn price(plan: u128, amount: i64, until: Option<&str>) -> What {
    What::Price { plan_id: id(plan), amount_minor: amount, reason: "scheduled_increase".into(), note: None, approved_by: None, until: until.map(d) }
}
fn plan(from: u128, to: u128, covers: u32, amount: i64, keep: Option<Vec<Uuid>>) -> What {
    What::ChangePlan {
        from_plan: id(from),
        term: term(d("2000-01-01"), to, covers),
        amount_minor: amount,
        reason: "list_price".into(),
        note: None,
        approved_by: None,
        commitment_ends_on: None,
        keep,
        published: None,
    }
}
fn total(l: &Life, from: &str, to: &str) -> i64 {
    due(l, d(from), d(to), 1).iter().map(|l| l.amount_minor).sum()
}

#[test]
fn a_freeze_stops_the_price_and_adds_its_days_to_the_commitment() {
    let mut start = life("2030-01-01", 12_900);
    start.commitment_ends_on = Some(d("2030-12-31"));
    let l = build(&start, &[change(1, "2030-02-01", freeze(Some("2030-02-28"), 1_000))]).unwrap().life;
    assert_eq!([l.state_on(d("2030-01-31")), l.state_on(d("2030-02-01")), l.state_on(d("2030-03-01"))], [State::Active, State::Frozen, State::Active]);
    assert_eq!(l.commitment(), Some(d("2031-01-28")));
    assert_eq!((total(&l, "2030-01-01", "2030-01-31"), total(&l, "2030-02-01", "2030-02-28")), (12_900, 1_000));
    assert_eq!(next_charge(&l, d("2030-01-15"), 1), Some((d("2030-02-01"), 1_000)));
    // Coming back early gives the rest of the days back.
    let l = build(&start, &[change(1, "2030-02-01", freeze(Some("2030-02-28"), 0)), change(2, "2030-02-15", What::Unfreeze)]).unwrap().life;
    assert_eq!((l.state_on(d("2030-02-14")), l.state_on(d("2030-02-15")), l.commitment()), (State::Frozen, State::Active, Some(d("2031-01-14"))));
    assert_eq!(total(&l, "2030-02-01", "2030-02-28"), 6_450);
    // Coming back on the first day leaves no freeze at all.
    let l = build(&start, &[change(1, "2030-02-01", freeze(None, 0)), change(2, "2030-02-01", What::Unfreeze)]).unwrap().life;
    assert!(l.freezes.is_empty());
}

#[test]
fn changes_that_conflict_say_why() {
    let start = life("2030-01-01", 12_900);
    let why = |changes: &[Change]| build(&start, changes).unwrap_err().why;
    let frozen = change(1, "2030-02-01", freeze(Some("2030-02-28"), 0));
    assert_eq!(why(&[frozen.clone(), change(2, "2030-02-10", freeze(None, 0))]), "It is already frozen from 2030-02-01 to 2030-02-28.");
    assert_eq!(why(&[change(1, "2030-02-10", What::Unfreeze)]), "It is not frozen on 2030-02-10.");
    assert_eq!(why(&[change(1, "2029-12-01", freeze(None, 0))]), "The membership starts on 2030-01-01. Choose that day or a later one.");
    assert_eq!(
        why(&[change(1, "2030-02-01", price(PLAN, 1, None)), change(2, "2030-02-01", price(PLAN, 2, None))]),
        "Its price already changes on 2030-02-01."
    );
    // A change made from one plan does not quietly apply to another.
    let to = |n, on, from, to| change(n, on, plan(from, to, 3, 9_900, None));
    let e = build(&start, &[to(1, "2030-03-01", PLAN, 3), to(2, "2030-02-01", PLAN, 2)]).unwrap_err();
    assert_eq!((e.change, e.why.as_str()), (id(1001), "By 2030-03-01 it is already on Plan 2."));
    assert_eq!(
        why(&[change(1, "2030-02-01", What::RemovePerson { person_id: id(ADA) })]),
        "They hold this membership. Transfer it to someone else, or cancel it."
    );
    let add = |n, who| change(n, "2030-02-01", What::AddPerson { person_id: id(who), role: "covered".into() });
    assert_eq!(why(&[add(1, 101), add(2, 102), add(3, 103)]), "Plan 1 covers up to 3 people, and 4 would be covered.");
    assert_eq!(why(&[add(1, ADA)]), "They are already covered from 2030-01-01 with no end date.");
    assert_eq!(why(&[add(1, 101), change(2, "2030-03-01", plan(PLAN, 2, 1, 1, None))]), "Plan 2 covers up to 1 person, and 2 would be covered.");
    assert!(build(&start, &[add(1, 101), change(2, "2030-03-01", plan(PLAN, 2, 1, 1, Some(vec![id(ADA)])))]).is_ok());
}

#[test]
fn an_end_puts_later_changes_aside_and_undoing_it_brings_them_back() {
    let start = life("2030-01-01", 12_900);
    let rise = change(1, "2030-03-01", price(PLAN, 13_900, None));
    let built = build(&start, &[rise.clone(), change(2, "2030-02-01", cancel())]).unwrap();
    assert_eq!((built.life.ends_on, built.idle.len()), (Some(d("2030-01-31")), 1));
    assert_eq!(total(&built.life, "2030-01-01", "2030-12-31"), 12_900);
    let built = build(&start, std::slice::from_ref(&rise)).unwrap();
    assert_eq!((built.idle.len(), built.life.price_on(d("2030-03-01"))), (0, 13_900));
    // The same for a price meant for a plan it has left.
    let built = build(&start, &[rise, change(2, "2030-02-01", plan(PLAN, 2, 3, 5_000, None))]).unwrap();
    assert_eq!((built.idle.len(), built.life.price_on(d("2030-03-01"))), (1, 5_000));
}

#[test]
fn a_new_plan_brings_its_commitment_and_the_longer_one_holds() {
    let mut start = life("2030-01-01", 12_900);
    start.commitment_ends_on = Some(d("2030-12-31"));
    let with = |until: Option<&str>| {
        let What::ChangePlan { from_plan, term, amount_minor, reason, note, approved_by, keep, .. } = plan(PLAN, 2, 3, 9_900, None) else { unreachable!() };
        let new = What::ChangePlan { from_plan, term, amount_minor, reason, note, approved_by, keep, commitment_ends_on: until.map(d), published: None };
        build(&start, &[change(1, "2030-02-01", freeze(Some("2030-02-10"), 0)), change(2, "2030-06-01", new)]).unwrap().life.commitment()
    };
    assert_eq!([with(None), with(Some("2030-08-31")), with(Some("2031-05-31"))], [Some(d("2031-01-10")), Some(d("2031-01-10")), Some(d("2031-05-31"))]);
}

#[test]
fn taking_it_back_or_calling_it_off_owes_nothing() {
    let start = life("2030-01-10", 12_900);
    for (on, what) in [("2030-01-15", What::CoolOff), ("2030-01-05", cancel())] {
        let l = build(&start, &[change(1, on, what)]).unwrap().life;
        assert_eq!((l.state_on(d(on)), total(&l, "2030-01-01", "2030-12-31")), (State::Ended, 0));
        assert_eq!(next_charge(&l, d("2030-01-01"), 1), None);
    }
}

#[test]
fn leaving_early_is_charged_once() {
    let start = life("2030-01-01", 10_000);
    let l = build(&start, &[change(1, "2030-02-01", What::BuyOut { asked_on: d("2030-01-10"), fee_minor: 25_000 })]).unwrap().life;
    assert_eq!((l.ends_on, l.charges.len()), (Some(d("2030-01-31")), 1));
    assert_eq!(next_charge(&l, d("2030-01-09"), 1), Some((d("2030-01-10"), 25_000)));
}

#[test]
fn a_planned_end_can_be_moved_or_dropped_before_it_comes() {
    let start = life("2030-01-01", 10_000);
    let end = change(1, "2030-03-01", cancel());
    let extend = |number, on: &str, to: Option<&str>| change(number, on, What::Extend { ends_on: to.map(d) });
    let with = |more: Change| build(&start, &[end.clone(), more]);
    let built = with(extend(2, "2030-01-10", Some("2030-05-31"))).unwrap();
    assert_eq!((built.life.ends_on, built.idle[0].0), (Some(d("2030-05-31")), end.id));
    assert_eq!(with(extend(2, "2030-01-10", None)).unwrap().life.ends_on, None);
    assert!(with(extend(2, "2030-01-10", Some("2030-02-28"))).unwrap_err().why.contains("already runs until"));
    // Moved twice, the second time starts from the first, and not from the day that was planned.
    let twice = |to: Option<&str>| build(&start, &[end.clone(), extend(2, "2030-01-10", Some("2030-05-31")), extend(3, "2030-01-20", to)]);
    assert!(twice(Some("2030-04-30")).unwrap_err().why.contains("already runs until"));
    assert_eq!(twice(Some("2030-06-30")).unwrap().life.ends_on, Some(d("2030-06-30")));
    // An end asked for after that counts again.
    let again = [end.clone(), extend(2, "2030-01-10", None), change(3, "2030-04-01", cancel())];
    assert_eq!(build(&start, &again).unwrap().life.ends_on, Some(d("2030-03-31")));
    // One with a last day of its own can end sooner, and then later than either.
    let mut fixed = start.clone();
    fixed.ends_on = Some(d("2030-06-30"));
    fixed.prices[0].to = fixed.ends_on;
    let l = build(&fixed, &[end.clone(), extend(2, "2030-01-10", Some("2030-08-31"))]).unwrap().life;
    assert_eq!((l.ends_on, l.price_on(d("2030-08-31"))), (Some(d("2030-08-31")), 10_000));
}

#[test]
fn an_end_that_was_dropped_before_its_day_does_not_end_it() {
    let add = |person: u128| What::AddPerson { person_id: id(person), role: "covered".into() };
    let start = life("2030-01-15", 10_000);
    let changes = [
        change(0, "2030-09-10", add(101)),
        change(1, "2030-11-03", add(103)),
        change(3, "2030-05-01", freeze(None, 500)),
        change(4, "2030-07-03", cancel()),
        change(5, "2030-08-02", price(2, 8_000, Some("2030-10-23"))),
        change(8, "2030-01-22", cancel()),
        change(9, "2030-07-28", add(102)),
        change(10, "2030-10-26", What::RemovePerson { person_id: id(101) }),
        change(11, "2030-03-01", price(3, 9_000, Some("2030-04-15"))),
        change(12, "2030-01-19", What::Extend { ends_on: None }),
        change(13, "2030-07-06", What::Unfreeze),
    ];
    let built = build(&start, &changes).unwrap();
    let l = &built.life;
    assert_eq!(built.idle.iter().map(|i| i.0).collect::<Vec<_>>(), [id(1_008), id(1_011), id(1_004), id(1_005)]);
    let states = ["2030-01-21", "2030-01-22", "2030-05-01", "2030-07-05", "2030-07-06"].map(|day| l.state_on(d(day)));
    assert_eq!((l.ends_on, states), (None, [State::Active, State::Active, State::Frozen, State::Frozen, State::Active]));
    assert_eq!([total(l, "2030-02-01", "2030-02-28"), total(l, "2030-05-01", "2030-05-31"), total(l, "2030-08-01", "2030-08-31")], [10_000, 500, 10_000]);
}

#[test]
fn a_price_for_a_while_rides_on_the_one_under_it() {
    let start = life("2030-01-01", 10_000);
    let changes = [change(1, "2030-02-01", price(PLAN, 6_000, Some("2030-04-30"))), change(2, "2030-03-01", price(PLAN, 11_000, None))];
    let l = build(&start, &changes).unwrap().life;
    let at = |day: &str| l.price_on(d(day));
    assert_eq!([at("2030-01-31"), at("2030-02-01"), at("2030-03-01"), at("2030-05-01")], [10_000, 6_000, 7_000, 11_000]);
    let e = build(&start, &[changes[0].clone(), change(2, "2030-03-01", price(PLAN, 3_000, None))]).unwrap_err();
    assert!(e.why.contains("-10.00 USD"), "{}", e.why);
}

#[test]
fn a_published_price_brings_what_is_taken_off_at_first() {
    let off = |from: &str, to: &str, amount_minor| Price {
        from: d(from),
        to: Some(d(to)),
        amount_minor,
        reason: "promotion".into(),
        note: None,
        approved_by: None,
        versions: vec![id(8)],
    };
    let at_first = vec![off("2030-03-01", "2030-03-31", -9_900), off("2030-04-01", "2030-05-31", -5_000)];
    let mut to = plan(PLAN, 2, 3, 9_900, None);
    let What::ChangePlan { published, .. } = &mut to else { unreachable!() };
    *published = Some(Published { versions: vec![id(7), id(8)], at_first });
    let start = life("2030-01-01", 12_900);
    let made = |more: &[Change]| {
        let mut all = vec![change(1, "2030-02-01", price(PLAN, 10_000, Some("2030-06-30"))), change(2, "2030-03-01", to.clone())];
        all.extend_from_slice(more);
        build(&start, &all).unwrap().life
    };
    let l = made(&[]);
    assert_eq!(["2030-02-10", "2030-03-01", "2030-04-01", "2030-05-31", "2030-06-01"].map(|x| l.price_on(d(x))), [10_000, 0, 4_900, 4_900, 9_900]);
    assert_eq!(l.base_on(d("2030-03-01")).unwrap().versions, [id(7), id(8)]);
    assert!(l.base_on(d("2030-02-10")).unwrap().versions.is_empty(), "what they paid before was not published");
    // Another plan ends it early.
    let l = made(&[change(3, "2030-04-10", plan(2, PLAN, 3, 12_000, None))]);
    assert_eq!(["2030-04-09", "2030-04-10", "2030-06-01"].map(|x| l.price_on(d(x))), [4_900, 12_000, 12_000]);
}

#[test]
fn a_price_is_told_with_each_one_after_it() {
    let start = life("2030-01-01", 10_000);
    let told = |l: &Life, day: &str| l.prices_from(d(day)).into_iter().map(|(on, minor)| (on.to_string(), minor)).collect::<Vec<_>>();
    let is = |all: &[(&str, i64)]| all.iter().map(|(on, minor)| (on.to_string(), *minor)).collect::<Vec<_>>();
    let mut l =
        build(&start, &[change(1, "2030-02-01", price(PLAN, 6_000, Some("2030-04-30"))), change(2, "2030-06-01", price(PLAN, 11_000, None))]).unwrap().life;
    assert_eq!(told(&l, "2030-01-15"), is(&[("2030-01-15", 10_000), ("2030-02-01", 6_000), ("2030-05-01", 10_000), ("2030-06-01", 11_000)]));
    assert_eq!(told(&l, "2030-07-01"), is(&[("2030-07-01", 11_000)]));
    assert_eq!(told(&l, "2029-06-01")[0], ("2030-01-01".to_string(), 10_000), "one still to begin costs what its first day costs");
    // Nothing is told of the time after the last day.
    l.ends_on = Some(d("2030-04-30"));
    assert_eq!(told(&l, "2030-03-01"), is(&[("2030-03-01", 6_000)]));
    assert_eq!(told(&l, "2031-01-01"), is(&[("2030-04-30", 6_000)]));
    l.prices.clear();
    l.extras.clear();
    assert!(l.prices_from(d("2030-01-15")).is_empty(), "no price is not a price of nothing");
}

#[test]
fn prices_set_before_it_was_moved_in_hold_on_their_days() {
    let set = |from: &str, to: Option<&str>, amount_minor| Price {
        from: d(from),
        to: to.map(d),
        amount_minor,
        reason: "set_before".into(),
        note: None,
        approved_by: None,
        versions: vec![],
    };
    // Free for two weeks, dearer from May, and a cheaper month and a half that lies over that day.
    let dated = vec![set("2030-05-01", None, 12_000), set("2030-02-15", Some("2030-02-28"), 0), set("2030-04-15", Some("2030-05-31"), 9_000)];
    let l = life("2030-01-01", 10_000).with_dated_prices(dated);
    let at = |day: &str| l.price_on(d(day));
    assert_eq!([at("2030-02-14"), at("2030-02-15"), at("2030-02-28"), at("2030-03-01")], [10_000, 0, 0, 10_000]);
    assert_eq!(
        [at("2030-04-14"), at("2030-04-15"), at("2030-04-30"), at("2030-05-01"), at("2030-05-31"), at("2030-06-01")],
        [10_000, 9_000, 9_000, 9_000, 9_000, 12_000]
    );
    assert_eq!([total(&l, "2030-02-01", "2030-02-28"), total(&l, "2030-05-01", "2030-05-31")], [5_000, 9_000]);
    assert_eq!(l.next_turn(d("2030-02-01")), Some(d("2030-02-15")));
    // A price from the first day on takes the place of the one it was moved in with.
    let l = life("2030-01-01", 10_000).with_dated_prices(vec![set("2029-06-01", None, 8_000)]);
    assert_eq!((l.prices.len(), l.price_on(d("2030-01-01"))), (1, 8_000));
}

#[test]
fn billed_days_keep_the_price_they_were_billed_at() {
    let set = |from: &str, to: Option<&str>, amount_minor, reason: &str| Price {
        from: d(from),
        to: to.map(d),
        amount_minor,
        reason: reason.into(),
        note: None,
        approved_by: None,
        versions: vec![],
    };
    let dated = vec![
        set("2030-01-01", Some("2030-02-14"), 8_000, KEPT),
        set("2030-02-15", Some("2030-02-28"), 2_000, "set_before"),
        set("2030-03-01", Some("2030-03-31"), 9_000, KEPT),
        set("2030-03-10", None, 12_000, "set_before"),
    ];
    let l = life("2030-01-01", 10_000).with_dated_prices(dated);
    let at = |day: &str| l.price_on(d(day));
    assert_eq!([at("2030-01-01"), at("2030-02-14"), at("2030-02-15"), at("2030-02-28")], [8_000, 8_000, 2_000, 2_000]);
    assert_eq!([at("2030-03-01"), at("2030-03-31"), at("2030-04-01")], [9_000, 9_000, 12_000]);
    // They were the usual price then, so only the two weeks were for a while.
    assert_eq!(l.extras.iter().map(|p| (p.from, p.to)).collect::<Vec<_>>(), [(d("2030-02-15"), Some(d("2030-02-28")))]);
    assert_eq!(l.prices.iter().filter(|p| p.reason == KEPT).count(), 0);
}

#[test]
fn a_company_and_the_member_split_every_cent() {
    let start = life("2030-01-01", 9_999);
    let share = What::StartShare { agreement_id: id(7), company_id: id(8), company: "Quayworks".into(), basis_points: 3_333, until: Some(d("2030-01-20")) };
    let l = build(&start, &[change(1, "2030-01-05", share)]).unwrap().life;
    let lines = due(&l, d("2030-01-01"), d("2030-01-31"), 1);
    assert_eq!(lines.len(), 3);
    assert_eq!(lines.iter().map(|l| l.amount_minor + l.company_minor).sum::<i64>(), 9_999);
    assert!(lines[1].company_minor > 0 && lines[0].company_minor == 0 && lines[2].company_minor == 0);
}

#[test]
fn a_year_and_a_single_payment_are_owed_when_they_begin() {
    let mut l = life("2030-03-10", 189_000);
    l.terms[0].cadence = Cadence::Yearly;
    assert!(owed(&l, d("2031-02-01"), d("2031-02-28"), 1).is_empty());
    let next = owed(&l, d("2031-03-01"), d("2031-03-31"), 1);
    assert_eq!((next.len(), next[0].from, next[0].to, next[0].total()), (1, d("2031-03-10"), d("2032-03-09"), 189_000));
    assert_eq!([l.renews_on(d("2031-01-01"), 1), l.renews_on(d("2031-03-10"), 1)], [d("2031-03-10"), d("2031-03-10")]);
    // An extra by the month is still paid by the month.
    let locker = What::AddAddon { addon_id: id(5), name: "Locker".into(), amount_minor: 2_000, cadence: Cadence::Monthly, until: None, while_frozen: true };
    let with = build(&l, &[change(1, "2030-04-01", locker)]).unwrap().life;
    let next = owed(&with, d("2031-02-01"), d("2031-02-28"), 1);
    assert_eq!((next.len(), next[0].addon_id, next[0].total()), (1, Some(id(5)), 2_000));

    l.terms[0].cadence = Cadence::Once;
    let once = owed(&l, d("2030-03-01"), d("2030-03-31"), 1);
    assert_eq!((once.len(), once[0].total()), (1, 189_000));
    assert!(owed(&l, d("2030-04-01"), d("2031-12-31"), 1).is_empty());
    assert_eq!(total(&l, "2030-01-01", "2039-12-31"), 189_000);
}

#[test]
fn years_begin_on_the_day_they_began_even_a_leap_day() {
    let of = |day: &str| period(Cadence::Yearly, d("2028-02-29"), 1, d(day));
    assert_eq!(of("2028-02-29"), (d("2028-02-29"), d("2029-02-27")));
    assert_eq!(of("2029-02-28"), (d("2029-02-28"), d("2030-02-27")));
    assert_eq!(of("2032-02-28"), (d("2031-02-28"), d("2032-02-28")));
    assert_eq!(period(Cadence::Monthly, d("2030-01-01"), 15, d("2030-03-14")), (d("2030-02-15"), d("2030-03-14")));
}

/// A small repeatable number source, so a failure can be run again.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: i64) -> i64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % sides as u64) as i64
    }
}

#[test]
fn the_parts_of_any_split_of_a_month_add_up_to_the_price() {
    for (first, last, days) in
        [("2029-02-01", "2029-02-28", 28), ("2028-02-01", "2028-02-29", 29), ("2028-04-01", "2028-04-30", 30), ("2028-05-01", "2028-05-31", 31)]
    {
        for amount in [1, 9_999, 10_000, 12_900] {
            let l = life("2028-01-01", amount);
            let on = |day: i64| d(first) + Duration::days(day - 1);
            let part = |from: i64, to: i64| due(&l, on(from), on(to), 1).iter().map(|x| x.amount_minor).sum::<i64>();
            assert_eq!((on(days), part(1, days)), (d(last), amount));
            for cut in 1..days {
                assert_eq!(part(1, cut), amount * cut / days, "rounded down to a whole cent");
                assert_eq!(part(1, cut) + part(cut + 1, days), amount, "{amount} from {first}, cut after {cut} days");
            }
            assert_eq!((1..=days).map(|day| part(day, day)).sum::<i64>(), amount, "{amount} from {first}, day by day");
        }
    }
}

#[test]
fn however_a_period_is_cut_the_parts_add_up_to_the_whole() {
    for seed in 0..2_000 {
        let mut dice = Dice(seed);
        let amount = [0, 1, 7, 9_999, 12_900, 1_234_567][dice.roll(6) as usize] + dice.roll(100);
        let first_day = 1 + dice.roll(28) as u32;
        let mut l = life("2028-01-01", amount);
        l.terms[0].cadence = if dice.roll(3) == 0 { Cadence::Yearly } else { Cadence::Monthly };
        if dice.roll(2) == 0 {
            let from = d("2028-01-01");
            l.shares.push(Share { from, to: None, agreement_id: id(7), company_id: id(8), company: "Q".into(), basis_points: dice.roll(10_001) as u32 });
        }
        let day = d("2029-01-01") + Duration::days(dice.roll(900));
        let (from, to) = period(l.terms[0].cadence, l.starts_on, first_day, day);
        assert!(from <= day && day <= to);
        let (mut at, mut member, mut company) = (from, 0, 0);
        while at <= to {
            let end = (at + Duration::days(dice.roll(40))).min(to);
            for line in due(&l, at, end, first_day) {
                assert!(line.amount_minor >= 0 && line.company_minor >= 0, "seed {seed}");
                member += line.amount_minor;
                company += line.company_minor;
            }
            at = after(end);
        }
        assert_eq!(member + company, amount, "seed {seed}");
        let whole = due(&l, from, to, first_day);
        assert_eq!((whole.len(), whole[0].amount_minor, whole[0].company_minor), (1, member, company), "seed {seed}");
    }
}

/// A second, much plainer way to work out the same thing: walk every day and do what each change says.
struct Walked {
    ended: bool,
    last_day: Option<Day>,
    frozen_until: Option<Option<Day>>,
    plan: Uuid,
    base: i64,
    extra: Option<(i64, Day)>,
    people: Vec<Uuid>,
}

fn walk(start: &Life, changes: &[Change], days: i64) -> Vec<(Day, State, Uuid, i64, Vec<Uuid>)> {
    let mut w = Walked {
        ended: false,
        last_day: None,
        frozen_until: None,
        plan: start.terms[0].plan_id,
        base: start.prices[0].amount_minor,
        extra: None,
        people: vec![id(ADA)],
    };
    let mut order: Vec<&Change> = changes.iter().collect();
    order.sort_by_key(|c| (c.on, !matches!(c.what, What::Cancel { .. }), c.number));
    let mut out = Vec::new();
    for n in 0..days {
        let day = start.starts_on + Duration::days(n);
        if matches!(w.frozen_until, Some(Some(u)) if day > u) {
            w.frozen_until = None;
        }
        if w.extra.is_some_and(|(_, until)| day > until) {
            w.extra = None;
        }
        w.ended |= w.last_day.is_some_and(|last| day > last);
        for c in order.iter().filter(|c| c.on == day) {
            if w.ended {
                continue;
            }
            match &c.what {
                What::Freeze { until, .. } => w.frozen_until = Some(*until),
                What::Unfreeze => w.frozen_until = None,
                // Not when somebody had moved the last day by then, and after this was asked for.
                What::Cancel { .. } => w.ended = !order.iter().any(|e| matches!(e.what, What::Extend { .. }) && e.number > c.number && e.on < c.on),
                What::Extend { ends_on } => w.last_day = *ends_on,
                What::Price { plan_id, amount_minor, until, .. } if *plan_id == w.plan => match until {
                    None => {
                        w.base = *amount_minor;
                        if *amount_minor == 0 {
                            w.extra = None;
                        }
                    }
                    Some(u) => w.extra = Some((amount_minor - w.base, *u)),
                },
                What::ChangePlan { term, amount_minor, keep, .. } => {
                    (w.plan, w.base, w.extra) = (term.plan_id, *amount_minor, None);
                    if let Some(keep) = keep {
                        w.people.retain(|p| keep.contains(p));
                    }
                }
                What::AddPerson { person_id, .. } => w.people.push(*person_id),
                What::RemovePerson { person_id } => w.people.retain(|p| p != person_id),
                _ => {}
            }
        }
        let state = if w.ended {
            State::Ended
        } else if w.frozen_until.is_some() {
            State::Frozen
        } else {
            State::Active
        };
        let mut people = w.people.clone();
        people.sort();
        out.push((day, state, w.plan, w.base + w.extra.map_or(0, |e| e.0), people));
    }
    out
}

fn random_change(dice: &mut Dice, number: i64, start: &Life) -> Change {
    let on = start.starts_on + Duration::days(1 + dice.roll(300));
    let later = |dice: &mut Dice| on + Duration::days(dice.roll(90));
    let what = match dice.roll(10) {
        0 | 1 => {
            let until = (dice.roll(4) > 0).then(|| later(dice));
            let fee_minor = dice.roll(2) * 500;
            What::Freeze { until, code: "ordinary".into(), fee_minor, once_on: (dice.roll(3) == 0).then_some(on), extends: true, note: None }
        }
        2 => What::Unfreeze,
        3 if dice.roll(3) == 0 => What::Cancel { asked_on: on },
        4 => match price(1 + dice.roll(3) as u128, dice.roll(12) * 1_000, None) {
            What::Price { plan_id, amount_minor, reason, note, approved_by, .. } => {
                let until = (dice.roll(2) == 0).then(|| later(dice));
                What::Price { plan_id, amount_minor, reason, note, approved_by, until }
            }
            other => other,
        },
        5 => {
            let keep = (dice.roll(2) == 0).then(|| vec![id(ADA)]);
            plan(1 + dice.roll(3) as u128, 1 + dice.roll(3) as u128, 1 + dice.roll(4) as u32, 4_000 + dice.roll(9) * 1_000, keep)
        }
        9 => What::Extend { ends_on: (dice.roll(2) == 0).then(|| later(dice)) },
        6 | 7 => What::AddPerson { person_id: id(101 + dice.roll(3) as u128), role: "covered".into() },
        _ => What::RemovePerson { person_id: id(101 + dice.roll(3) as u128) },
    };
    Change { id: id(1_000 + number as u128), number, on, what }
}

/// Says how to run a seed again when it fails, wherever in it that was.
struct Said(u64);
impl Drop for Said {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("run it again: PROOF_SEED={} PROOF_WORLDS=1 cargo test --locked --release -p harbor-core any_sequence", self.0);
        }
    }
}

/// No two ranges of one kind on the same day.
fn never_two(name: &str, seed: u64, mut ranges: Vec<(Day, Option<Day>)>) {
    ranges.sort();
    for r in &ranges {
        assert!(r.1.is_none_or(|t| t >= r.0), "seed {seed}: a {name} ends before it begins");
    }
    for w in ranges.windows(2) {
        assert!(w[0].1.is_some_and(|t| t < w[1].0), "seed {seed}: two {name} at once {ranges:?}");
    }
}

#[test]
fn any_sequence_of_changes_keeps_its_promises() {
    let (mut kept, mut refused, mut idle) = (0, 0, 0);
    let read = |name: &str, or: u64| std::env::var(name).map_or(or, |s| s.parse().unwrap());
    let (first, seeds) = (read("PROOF_SEED", 0), read("PROOF_WORLDS", 1_000));
    for seed in first..first + seeds {
        let _said = Said(seed);
        let mut dice = Dice(seed.wrapping_mul(7_919));
        let mut start = life("2030-01-15", 10_000);
        start.charges.push(Charge { on: start.starts_on, amount_minor: 5_000, what: "joining".into(), change_id: id(999), tax_category: None });
        let joining_fees = |l: &Life| {
            once(l, d("2030-01-01"), d("2040-01-01")).into_iter().filter(|x| matches!(&x.item, Item::Once { what, .. } if what == "joining")).count()
        };
        let mut made: Vec<Change> = Vec::new();
        for number in 0..14 {
            // Undoing one is trying again without it. A refusal leaves everything as it was.
            if !made.is_empty() && dice.roll(6) == 0 {
                let mut without = made.clone();
                without.remove(dice.roll(made.len() as i64) as usize);
                if build(&start, &without).is_ok() {
                    made = without;
                }
                continue;
            }
            made.push(random_change(&mut dice, number, &start));
            if build(&start, &made).is_err() {
                refused += 1;
                made.pop();
            }
        }
        kept += made.len() as u64;
        let built = build(&start, &made).unwrap();
        idle += built.idle.len() as u64;
        let l = &built.life;

        // Whatever comes later, the fee on joining is owed once, unless it was called off.
        assert_eq!(joining_fees(l), usize::from(l.void_from.is_none()), "seed {seed}");
        never_two("freezes", seed, l.freezes.iter().map(|f| (f.from, f.to)).collect());
        never_two("prices", seed, l.prices.iter().map(|p| (p.from, p.to)).collect());
        never_two("prices for a while", seed, l.extras.iter().map(|p| (p.from, p.to)).collect());
        for who in [ADA, 101, 102, 103] {
            never_two("covers", seed, l.people.iter().filter(|p| p.person_id == id(who)).map(|p| (p.from, p.to)).collect());
        }
        // Prices leave no gap: each begins the day after the last, and the last has no end.
        assert_eq!((l.prices[0].from, l.prices.last().unwrap().to), (start.starts_on, None), "seed {seed}");
        assert!(l.prices.windows(2).all(|w| w[0].to.map(after) == Some(w[1].from)), "seed {seed}");

        // The order they arrive in does not matter, only when they take effect and which was made first.
        let mut turned = made.clone();
        turned.reverse();
        assert_eq!(build(&start, &turned).unwrap(), built, "seed {seed}");
        // It is the same after being stored and read back.
        let stored: Life = serde_json::from_value(serde_json::to_value(l).unwrap()).unwrap();
        assert_eq!(&stored, l);

        let short = l.trimmed();
        for (day, state, plan, price, people) in walk(&start, &made, 420) {
            assert_eq!(l.state_on(day), state, "seed {seed} on {day}");
            // A day is billed exactly when the membership runs, as what it is on that day.
            let billed: Vec<(Item, i64)> = due(l, day, day, 1).into_iter().map(|x| (x.item, x.whole_minor)).collect();
            let expected = match state {
                State::Active => vec![(Item::Membership, price)],
                State::Frozen => vec![(Item::Frozen, l.freeze_on(day).unwrap().fee_minor)],
                State::Pending | State::Ended => vec![],
            };
            assert_eq!(billed, expected, "seed {seed} on {day}");
            if state == State::Ended {
                assert_eq!(short.people_on(day).count(), 0);
                continue;
            }
            let mut covered: Vec<Uuid> = l.people_on(day).map(|p| p.person_id).collect();
            covered.sort();
            assert_eq!((l.term_on(day).plan_id, l.price_on(day), covered), (plan, price, people), "seed {seed} on {day}");
            assert!(price >= 0);
            assert_eq!(short.price_on(day), price);
        }

        // Every day is billed once: all lines are in order with no gap, and a day at a time adds up to the same.
        let (from, to) = (d("2030-01-01"), d("2031-02-28"));
        let lines = due(l, from, to, 1);
        assert_eq!(lines[0].from, start.starts_on);
        assert!(lines.windows(2).all(|w| after(w[0].to) == w[1].from), "seed {seed}");
        assert_eq!(lines.last().unwrap().to, l.ends_on.map_or(to, |e| e.min(to)));
        let mut by_day = 0;
        let mut day = from;
        while day <= to {
            by_day += due(l, day, day, 1).iter().map(|l| l.amount_minor).sum::<i64>();
            day = after(day);
        }
        assert_eq!(by_day, lines.iter().map(|l| l.amount_minor).sum::<i64>(), "seed {seed}");
        let by_period: i64 = owed(l, from, to, 1).iter().map(Owed::total).sum();
        assert_eq!(by_period, by_day, "seed {seed}");
        // A freeze that is paid once is asked for once, however the time is cut up, and never by the month as well.
        let paid_once: i64 = made
            .iter()
            .filter(|c| !built.idle.iter().any(|i| i.0 == c.id))
            .map(|c| match c.what {
                What::Freeze { fee_minor, once_on: Some(_), .. } => fee_minor,
                _ => 0,
            })
            .sum();
        let asked: i64 = l.charges.iter().filter(|c| c.what != "joining").map(|c| c.amount_minor).sum();
        assert_eq!(asked, paid_once, "seed {seed}");
        let by_month: i64 = (0..14)
            .map(|n| {
                let m = from + chrono::Months::new(n);
                once(l, m, before(m + chrono::Months::new(1))).iter().map(|x| x.amount_minor).sum::<i64>()
            })
            .sum();
        assert_eq!(by_month, once(l, from, to).iter().map(|x| x.amount_minor).sum::<i64>(), "seed {seed}");
        // Something changes only on a day it says it does.
        let turns = l.turns();
        let mut day = after(start.starts_on);
        while day < to {
            if !turns.contains(&day) {
                assert_eq!((l.state_on(day), l.price_on(day)), (l.state_on(before(day)), l.price_on(before(day))), "seed {seed} on {day}");
            }
            day = after(day);
        }
    }
    // The dice really did try every road.
    assert!(seeds < 1_000 || kept > seeds * 5 / 2 && refused > seeds * 6 / 5 && idle > seeds * 3 / 25, "{kept} kept, {refused} refused, {idle} idle");
}

fn days(addon_id: Option<Uuid>, from: &str, to: &str) -> Billed {
    Billed { addon_id, from: d(from), to: d(to) }
}
fn asked(l: &Life, from: &str, to: &str, billed: &[Billed]) -> Vec<(Day, Day, i64)> {
    unbilled(l, d(from), d(to), 1, billed).iter().map(|o| (o.from, o.to, o.lines.iter().map(|l| l.amount_minor + l.company_minor).sum())).collect()
}

#[test]
fn only_days_nobody_was_billed_for_are_asked_for() {
    let l = life("2030-01-01", 3_100);
    let march = |billed: &[Billed]| asked(&l, "2030-02-01", "2030-03-31", billed);
    let whole = (d("2030-03-01"), d("2030-03-31"), 3_100);
    assert_eq!(march(&[]), [(d("2030-02-01"), d("2030-02-28"), 3_100), whole]);
    let before = days(None, "2000-01-01", "2030-02-28");
    assert_eq!(march(std::slice::from_ref(&before)), [whole]);
    assert_eq!(march(&[before, days(None, "2030-03-01", "2030-03-31")]), []);
    // Billed up to the tenth somewhere else, and one day in the middle.
    let some = [days(None, "2030-03-20", "2030-03-20"), days(None, "2030-01-01", "2030-03-10")];
    assert_eq!(march(&some), [(d("2030-03-11"), d("2030-03-19"), 900), (d("2030-03-21"), d("2030-03-31"), 1_100)]);
}

#[test]
fn an_extra_is_billed_on_its_own_days() {
    let locker = What::AddAddon { addon_id: id(5), name: "Locker".into(), amount_minor: 3_100, cadence: Cadence::Monthly, until: None, while_frozen: true };
    let l = build(&life("2030-01-01", 10_000), &[change(1, "2030-03-15", locker)]).unwrap().life;
    // March was billed before anyone asked for the locker.
    let billed = [days(None, "2030-01-01", "2030-03-31"), days(Some(id(5)), "2030-03-15", "2030-03-31")];
    let april = asked(&l, "2030-03-01", "2030-04-30", &billed[..1]);
    assert_eq!(april, [(d("2030-03-15"), d("2030-03-31"), 1_700), (d("2030-04-01"), d("2030-04-30"), 10_000), (d("2030-04-01"), d("2030-04-30"), 3_100)]);
    assert_eq!(asked(&l, "2030-03-01", "2030-04-30", &billed).len(), 2);
}

#[test]
fn a_year_is_asked_for_when_it_begins_and_never_twice() {
    let mut l = life("2027-03-20", 189_000);
    l.terms[0].cadence = Cadence::Yearly;
    let paid = [days(None, "2000-01-01", "2030-03-19")];
    assert_eq!(asked(&l, "2030-02-01", "2030-03-31", &paid), [(d("2030-03-20"), d("2031-03-19"), 189_000)]);
    assert_eq!(asked(&l, "2030-03-01", "2030-04-30", &[days(None, "2000-01-01", "2031-03-19")]), []);
    // Halfway through a year nobody was billed for, a person has to look.
    assert_eq!(asked(&l, "2030-08-01", "2030-09-30", &[]), []);
    l.terms[0].cadence = Cadence::Once;
    assert_eq!(asked(&l, "2027-03-01", "2027-03-31", &[]).iter().map(|o| o.2).collect::<Vec<_>>(), [189_000]);
    assert_eq!(asked(&l, "2027-03-01", "2027-03-31", &[days(None, "2027-03-20", "2027-03-20")]), []);
}

#[test]
fn each_club_bills_its_own_days() {
    let to = What::TransferClub { from_club: id(10), club_id: id(11), account_id: id(21), currency: "USD".into(), amount_minor: 6_200, published: None };
    let l = build(&life("2030-01-01", 3_100), &[change(1, "2030-03-11", to)]).unwrap().life;
    assert_eq!(asked(&l, "2030-03-01", "2030-03-31", &[]), [(d("2030-03-01"), d("2030-03-10"), 1_000), (d("2030-03-11"), d("2030-03-31"), 4_200)]);
}

#[test]
fn what_is_owed_once_is_nothing_for_one_that_was_called_off() {
    let out = |on: &str| build(&life("2030-01-10", 10_000), &[change(1, on, What::BuyOut { asked_on: d("2030-01-05"), fee_minor: 2_500 })]).unwrap().life;
    let owes = |l: &Life| once(l, d("2030-01-01"), d("2030-01-31")).iter().map(|l| (l.from, l.amount_minor)).collect::<Vec<_>>();
    assert_eq!(owes(&out("2030-02-01")), [(d("2030-01-05"), 2_500)]);
    assert_eq!(owes(&out("2030-01-10")), []);
}

#[test]
fn whatever_was_billed_before_the_rest_adds_up_to_the_whole() {
    for price in [0, 1, 99, 9_999, 12_901] {
        let l = life("2030-01-01", price);
        for (a, b) in (0..31).flat_map(|a| (a..31).map(move |b| (a, b))) {
            let day = |n: i64| d("2030-03-01") + Duration::days(n);
            let billed = [Billed { addon_id: None, from: day(a), to: day(b) }];
            let before: i64 = due(&l, day(a), day(b), 1).iter().map(|l| l.amount_minor).sum();
            let rest: i64 = asked(&l, "2030-03-01", "2030-03-31", &billed).iter().map(|o| o.2).sum();
            assert_eq!(before + rest, price);
        }
    }
}
