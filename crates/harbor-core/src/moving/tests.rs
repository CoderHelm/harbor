use std::collections::HashSet;

use chrono::NaiveDate;

use super::*;
use crate::format;

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

#[test]
fn every_step_has_dates_in_order_and_ends_before_the_next_can() {
    for size in [Size::Small, Size::Large] {
        let (plan, _) = plan(size, day(2030, 6, 5), 1, day(2030, 1, 10));
        assert_eq!(plan.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), STEPS.iter().map(|s| s.key).collect::<Vec<_>>());
        assert!(plan.iter().all(|p| p.from <= p.to), "{plan:?}");
        assert!(plan.windows(2).all(|w| w[0].from <= w[1].from), "{plan:?}");
        assert!(plan.iter().filter(|p| !["switch", "close", "current"].contains(&p.key.as_str())).all(|p| p.to < day(2030, 6, 5)));
    }
}

#[test]
fn billing_days_fit_every_month() {
    let ends = billing_days(31, day(2030, 1, 15), day(2030, 4, 30));
    assert_eq!(ends, [day(2030, 1, 31), day(2030, 2, 28), day(2030, 3, 31), day(2030, 4, 30)]);
    assert_eq!(billing_days(1, day(2030, 12, 1), day(2031, 1, 1)), [day(2030, 12, 1), day(2031, 1, 1)]);
    assert!(billing_days(20, day(2030, 1, 21), day(2030, 2, 19)).is_empty());
}

#[test]
fn a_switch_right_before_a_billing_day_is_pointed_out() {
    let said = |switch, billing| plan(Size::Large, switch, billing, day(2030, 1, 2)).1.join(" ");
    let close = said(day(2030, 5, 29), 1);
    assert!(close.contains("The next billing day, 2030-06-01, is 3 days after the switch"), "{close}");
    assert!(close.contains("such as 2030-05-05"), "{close}");
    let calm = said(day(2030, 6, 5), 1);
    assert!(calm.contains("proved with the runs of 2030-05-01 and 2030-06-01") && !calm.contains("calmer"), "{calm}");
    // The move stays open until a whole month was billed in Harbor.
    let (dates, _) = plan(Size::Small, day(2030, 6, 5), 1, day(2030, 5, 1));
    assert_eq!(dates.last().unwrap().to, day(2030, 8, 1));
}

#[test]
fn a_date_that_cannot_be_met_is_said() {
    let said = |switch| plan(Size::Large, switch, 1, day(2030, 5, 1)).1.join(" ");
    assert!(said(day(2030, 5, 20)).contains("steps should have started before today"));
    assert!(said(day(2030, 4, 20)).contains("has passed"));
}

#[test]
fn what_is_asked_for_can_be_seen_to_arrive() {
    for a in ASKS {
        assert!(a.files.iter().all(|f| format::file(f).is_some()), "{}", a.key);
        assert!(!a.files.is_empty() || a.later || a.key == "bills", "{}", a.key);
    }
    let keys: HashSet<_> = ASKS.iter().map(|a| a.key).collect();
    assert_eq!(keys.len(), ASKS.len());
}

#[test]
fn the_letter_asks_only_for_what_is_still_wanted() {
    let all: Vec<_> = ASKS.iter().map(|a| a.key).collect();
    let text = letter("Tidewater Harbour", "Lee", &all);
    assert!(text.contains("move Tidewater Harbour to another system") && text.contains("1. Everyone you have a record of") && text.ends_with("Lee\n"));
    assert!(!text.contains("The provider's reference"), "the references are asked of the payment provider");
    let less = letter("Tidewater Harbour", "Lee", &["notes"]);
    assert!(less.contains("1. Notes staff wrote") && !less.contains("payment provider to payment provider"));
}

#[test]
fn a_run_sheet_goes_forward_in_time() {
    for rehearsal in [true, false] {
        let lines: Vec<_> = SHEET.iter().filter(|l| l.rehearsal.is_none_or(|r| r == rehearsal)).collect();
        let at = |l: &Line| l.day * 1440 + (l.hour * 60 + l.minute) as i32;
        assert!(lines.windows(2).all(|w| at(w[0]) + w[0].minutes <= at(w[1])), "rehearsal {rehearsal}");
        assert_eq!(lines.iter().any(|l| l.measured == Measured::Back), rehearsal);
        assert!(lines.iter().any(|l| l.measured == Measured::Switch));
        let off = lines.iter().any(|l| l.detail.contains("Turn its next billing run off"));
        assert_eq!((off, lines.last().unwrap().key), if rehearsal { (false, "billing_on") } else { (true, "evening") });
    }
}

/// The guide is read on its own, so it repeats the steps, the list and the letter. It must not drift.
#[test]
fn the_guide_says_what_the_program_says() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/moving");
    let page = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let start = page("README.md");
    for (n, s) in STEPS.iter().enumerate() {
        let file = format!("{:02}-{}.md", n + 1, s.key);
        assert!(page(&file).contains(&format!("# {}. {}", n + 1, s.title)), "{file} has another title");
        assert!(start.contains(&format!("({file})")), "the start page does not lead to {file}");
    }
    let asks = page("what-to-ask-for.md");
    for a in ASKS {
        assert!(asks.contains(a.label) && asks.contains(a.called), "{} is not on the list to ask for", a.label);
    }
    for (what, _) in CANNOT_MOVE {
        assert!(asks.contains(what), "{what}");
    }
    let all: Vec<_> = ASKS.iter().map(|a| a.key).collect();
    assert!(asks.contains(letter("(your club)", "(your name)", &all).trim_end()), "the letter on the page is not the one Harbor writes");
    let sheet = page("run-sheet.md");
    let (switch, rehearsal) = sheet.split_once("## The rehearsal").unwrap();
    for (part, rehearsed) in [(switch, false), (rehearsal, true)] {
        for l in SHEET.iter().filter(|l| l.rehearsal.is_none_or(|r| r == rehearsed)) {
            assert!(part.contains(&format!("**{}.** {}", l.title, l.detail)), "{} is not on the printed run sheet", l.title);
        }
    }
}

#[test]
fn nobody_is_parted_from_who_pays_for_them() {
    let link = |from: &str, to: &str, tie| Link { from: from.into(), to: to.into(), tie };
    // Ben is Ada's child and on a membership Cy pays for. Di lives with Cy. Eve is on nobody's.
    let links = [
        link("ben", "ada", Tie::LookedAfterBy),
        link("ben", "cy", Tie::PaidBy),
        link("cy", "ben", Tie::PaysFor),
        link("cy", "di", Tie::SameHousehold),
        link("di", "cy", Tie::SameHousehold),
    ];
    let who = |chosen: &[&str], out: &[&str]| {
        together(&chosen.iter().map(|c| c.to_string()).collect::<Vec<_>>(), &out.iter().map(|c| c.to_string()).collect(), &links)
    };
    let ids = |c: Vec<Comes>| c.into_iter().map(|c| c.id).collect::<Vec<_>>();
    let all = who(&["ben"], &[]).unwrap();
    assert_eq!(all[1].because, Some(("ben".into(), Tie::PaidBy)));
    assert_eq!(ids(all), ["ben", "cy", "ada", "di"]);
    assert_eq!(ids(who(&["ben"], &["di", "ada"]).unwrap()), ["ben", "cy"]);
    assert_eq!(who(&["ben"], &["cy"]), Err(Split { comes: "ben".into(), left_out: "cy".into(), tie: Tie::PaidBy }));
    assert_eq!(who(&["di"], &["ben"]).unwrap_err().tie, Tie::PaysFor);
    assert_eq!(ids(who(&["eve", "eve"], &[]).unwrap()), ["eve"]);
}

#[test]
fn thousands_of_differences_become_a_few_causes() {
    let d =
        |payer: &str, here, there, facts| Differs { key: payer.into(), payer: payer.into(), here_minor: here, there_minor: there, facts, ..Default::default() };
    let on = |plan: &str| Facts { plan: Some(plan.into()), ..Default::default() };
    let mut all = vec![
        d("nobody", 0, 5_000, Facts { unknown: true, ..Default::default() }),
        d("ice", 0, 1_000, Facts { frozen: true, ..Default::default() }),
        d("debt", 10_000, 14_500, Facts { owed_minor: 4_500, ..Default::default() }),
        d("cent", 3_333, 3_334, Facts::default()),
        d("odd", 100, 9_000, Facts::default()),
        // Taxed at one rate on two prices.
        d("t1", 10_000, 10_800, on("Solo")),
        d("t2", 20_000, 21_600, on("Family")),
        d("t3", 10_000, 10_800, on("Solo")),
    ];
    all.extend((0..40).map(|n| d(&format!("s{n}"), 12_900, 12_400, on("Student"))));
    let found = causes(all);
    let keys: Vec<(&str, usize)> = found.iter().map(|c| (c.key.as_str(), c.payers.len())).collect();
    assert_eq!(keys, [("plan:Student:-500", 40), ("tax", 3), ("frozen", 1), ("other", 1), ("owed", 1), ("rounding", 1), ("unknown", 1)]);
    assert_eq!(found[0].title, "Everyone on Student differs by the same amount");
}
