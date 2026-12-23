use super::*;
use crate::check::{Checked, Folder, check};
use crate::format;
use crate::membership::{Cadence, Life, Price, Share, Term, due};

fn d(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

fn folder(files: &[(&str, &str)]) -> Folder {
    let mut f: Folder = files.iter().map(|(n, t)| (format!("{n}.csv"), t.as_bytes().to_vec())).collect();
    f.insert(format::MANIFEST.into(), format::manifest("old-system").into_bytes());
    f
}

const BASE: [(&str, &str); 4] = [
    ("clubs", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\n"),
    ("people", "id,first_name,last_name\nada,Ada,Moss\nben,Ben,Moss\ncleo,Cleo,Hart\n"),
    ("companies", "id,name\nquayside,Quayside Books\n"),
    ("plans", "id,name,billing_cadence\nL1,Monthly,monthly\n"),
];
const MEMBERSHIPS: &str =
    "id,payer_person_id,club_id,plan_id,state,amount,currency,starts_on,billed_through\nM1,ada,C1,L1,active,129.00,USD,2030-01-01,2030-03-31\n";
const HEAD: &str = "id,membership_id,person_id,company_id,pays,amount,currency,percent,starts_on,ends_on\n";
const THREE: &str = "S1,M1,ada,,amount,40.00,USD,,,\nS2,M1,ben,,percent,,,25,,\nS3,M1,,quayside,rest,,,,,\n";

fn with(files: &[(&str, &str)], known: &Known) -> Checked {
    let mut all = BASE.to_vec();
    if !files.iter().any(|f| f.0 == "memberships") {
        all.push(("memberships", MEMBERSHIPS));
    }
    all.extend_from_slice(files);
    check(&folder(&all), known).unwrap()
}

fn paid(rows: &str) -> Checked {
    with(&[("membership_payers", &format!("{HEAD}{rows}"))], &Known::new())
}

fn refusal(c: &Checked) -> String {
    assert_eq!(rows(&c.files, "memberships").len(), 0, "{:?}", c.problems);
    assert_eq!(rows(&c.files, FILE).len(), 0);
    assert_eq!(c.unsettled.len(), 1);
    assert_eq!((c.problems[0].file.as_str(), c.problems[0].severity), ("memberships", Severity::Refused));
    c.problems[0].message.clone()
}

#[test]
fn an_amount_a_percent_and_the_rest_come_to_the_price() {
    let c = paid(THREE);
    assert_eq!(c.refused(), 0, "{:?}", c.problems);
    let bills = first_bills(&c.files);
    assert_eq!(bills["M1"], [(Payer::Person("ada"), 4_000), (Payer::Person("ben"), 3_225), (Payer::Company("quayside"), 5_675)]);
    let kept: Vec<_> = rows(&c.files, FILE).iter().map(|r| (r.values["own"].clone(), r.values["agreed"].clone())).collect();
    // The company has the rest, so even the membership's own payer needs a part.
    assert_eq!(kept, vec![(json!(false), json!(false)); 3]);
}

#[test]
fn without_the_file_one_payer_pays_all_and_a_question_is_left() {
    let c = with(&[], &Known::new());
    assert_eq!(c.problems, []);
    assert_eq!(first_bills(&c.files)["M1"], [(Payer::Person("ada"), 12_900)]);
    assert_eq!(c.shares, Told { said: Said::Nobody, against: vec![] });
    assert_eq!(paid(THREE).shares.said, Said::File);
    // A blank file is no answer.
    assert_eq!(paid("").shares.said, Said::Nobody);
    let all: Vec<_> = BASE.to_vec();
    assert_eq!(check(&folder(&all), &Known::new()).unwrap().shares.said, Said::Nothing);
}

#[test]
fn a_missing_cent_refuses_the_membership_with_its_money_on_top() {
    let c = paid("S1,M1,ada,,amount,40.00,USD,,,\nS2,M1,,quayside,amount,88.99,USD,,,\n");
    let told = refusal(&c);
    assert!(told.contains("the parts come to 128.99 USD and the price is 129.00 USD. Say who pays the other 0.01 USD"), "{told}");
    assert!(told.contains("Nobody is billed for it until this is settled. The price is 129.00 USD. Who pays: ada 40.00, quayside 88.99."), "{told}");
    assert_eq!(c.unsettled[0], Unsettled { id: "M1".into(), club: "C1".into(), currency: "USD".into(), amount_minor: 12_900 });
    let who = |file: &str, key: &str| Listed { file: file.into(), key: key.into() };
    let left = Unbilled {
        id: "M1".into(),
        lines: vec![2],
        cause: Some("The rows in membership_payers.csv do not settle who pays how much.".into()),
        club: "C1".into(),
        plan: "L1".into(),
        currency: "USD".into(),
        prices: vec![12_900],
        payers: vec![who("people", "ada"), who("companies", "quayside")],
        covers: vec![],
        from: Some(d("2030-04-01")),
    };
    assert_eq!(c.unbilled, [left]);
    let c = paid("S1,M1,ada,,amount,40.00,USD,,,\nS2,M1,,quayside,amount,89.00,USD,,,\n");
    assert_eq!(c.refused(), 0, "{:?}", c.problems);
    let c = paid("S1,M1,ada,,amount,40.00,USD,,,\nS2,M1,,quayside,amount,89.01,USD,,,\n");
    assert!(refusal(&c).contains("the parts come to 129.01 USD"));
}

/// Three thirds of 100.00 are 99.99, and somebody has to pay the last cent.
#[test]
fn thirds_need_somebody_for_the_last_cent() {
    let m = MEMBERSHIPS.replace("129.00", "100.00");
    let thirds = |last: &str| format!("{HEAD}S1,M1,ada,,percent,,,33.3333,,\nS2,M1,ben,,percent,,,33.3333,,\nS3,M1,cleo,,{last},,\n");
    let run = |last: &str| with(&[("memberships", &m), ("membership_payers", &thirds(last))], &Known::new());
    assert!(refusal(&run("percent,,,33.3334")).contains("the other 0.01 USD"));
    let c = run("rest,,,");
    let sums: Vec<i64> = first_bills(&c.files)["M1"].iter().map(|b| b.1).collect();
    assert_eq!(sums, [3_333, 3_333, 3_334]);
}

#[test]
fn only_one_can_pay_the_rest_and_nobody_twice() {
    let c = paid("S1,M1,ben,,rest,,,,,\nS2,M1,cleo,,rest,,,,,\n");
    assert!(refusal(&c).contains("Two rows pay the rest, in lines 2 and 3"));
    let c = paid("S1,M1,ben,,amount,10.00,USD,,2030-01-01,2030-06-30\nS2,M1,ben,,amount,12.00,USD,,2030-06-30,\nS3,M1,ada,,rest,,,,,\n");
    assert!(refusal(&c).contains("The same payer is in lines 2 and 3"));
    let c = paid("S1,M1,ben,,amount,10.00,USD,,2030-01-01,2030-06-30\nS2,M1,ben,,amount,12.00,USD,,2030-07-01,\nS3,M1,ada,,rest,,,,,\n");
    assert_eq!(c.refused(), 0, "{:?}", c.problems);
}

#[test]
fn a_payer_nobody_knows_refuses_the_membership_and_what_points_at_it() {
    let freezes = "id,membership_id,starts_on\nF1,M1,2030-05-01\n";
    let payers = format!("{HEAD}S1,M1,dora,,amount,40.00,USD,,,\nS2,M1,ada,,rest,,,,,\n");
    let c = with(&[("membership_payers", &payers), ("freezes", freezes)], &Known::new());
    assert!(refusal(&c).contains("A row about who pays for it was refused"));
    assert_eq!(rows(&c.files, "freezes").len(), 0);
    assert!(c.problems.iter().any(|p| p.message.contains("\"dora\", which is not in people.csv")));
    assert_eq!(rows(&c.files, "people").len(), 3);
}

#[test]
fn a_row_is_one_payer_and_one_way_to_pay() {
    for (row, why) in [
        ("S1,M1,ada,quayside,rest,,,,,", "One of them pays"),
        ("S1,M1,,,rest,,,,,", "person_id is empty"),
        ("S1,M1,ben,,amount,,,,,", "amount is needed when pays is amount"),
        ("S1,M1,ben,,percent,4.00,USD,10,,", "amount should be empty when pays is percent"),
        ("S1,M1,ben,,amount,0.00,USD,,,", "amount should be above zero"),
        ("S1,M1,ben,,percent,,,0,,", "above 0 and up to 100"),
        ("S1,M1,ben,,percent,,,100.0001,,", "above 0 and up to 100"),
        ("S1,M1,ben,,percent,,,33.33333,,", "more than 4 decimals"),
        ("S1,M1,ben,,rest,,,,2030-05-01,", "starts_on should be empty when pays is rest"),
        ("S1,M1,ben,,amount,5.00,EUR,,,", "is in EUR and the membership is in USD"),
    ] {
        let c = paid(&format!("{row}\n"));
        refusal(&c);
        assert!(c.problems.iter().any(|p| p.message.contains(why)), "{why}: {:?}", c.problems);
    }
}

/// The parts are right today and wrong from June, when the second payer's part ends.
#[test]
fn every_stretch_of_days_is_checked() {
    let c = paid("S1,M1,ben,,amount,40.00,USD,,,2030-05-31\nS2,M1,,quayside,amount,89.00,USD,,,\n");
    assert!(refusal(&c).contains("On 2030-06-01 the parts come to 89.00 USD"));
    // What was billed already is not looked at again.
    let c = paid("S1,M1,ben,,amount,200.00,USD,,,2030-03-31\n");
    assert_eq!(c.refused(), 0, "{:?}", c.problems);
}

#[test]
fn a_company_alone_is_an_agreement_and_a_mix_is_not() {
    let flags = |c: &Checked| {
        rows(&c.files, FILE).iter().map(|r| (r.id.clone(), r.values["own"] == json!(true), r.values["agreed"] == json!(true))).collect::<Vec<_>>()
    };
    let c = paid("S1,M1,,quayside,percent,,,25.5,,\nS2,M1,ada,,rest,,,,,\n");
    assert_eq!(flags(&c), [("S1".into(), false, true), ("S2".into(), true, false)]);
    let c = paid("S1,M1,,quayside,percent,,,25.555,,\nS2,M1,ada,,rest,,,,,\n");
    assert_eq!(flags(&c), [("S1".into(), false, false), ("S2".into(), true, false)]);
    let c = paid("S1,M1,,quayside,percent,,,25,,\nS2,M1,ben,,amount,5.00,USD,,,\nS3,M1,ada,,rest,,,,,\n");
    assert_eq!(flags(&c), [("S1".into(), false, false), ("S2".into(), false, false), ("S3".into(), true, false)]);
}

#[test]
fn a_part_with_no_way_to_pay_is_listed() {
    let methods = "id,payer_person_id,payer_company_id,club_id,provider,token_ref,kind\nW1,ada,,C1,demo,tok_1,card\n";
    let c = with(&[("membership_payers", &format!("{HEAD}{THREE}")), ("payment_methods", methods)], &Known::new());
    assert_eq!(c.refused(), 0);
    let told: Vec<&str> = c.problems.iter().map(|p| p.message.as_str()).collect();
    // The company gets a bill to pay later, so it needs no card.
    assert_eq!(told, ["ben pays part of membership M1 and has no way to pay at its club in payment_methods.csv."]);
}

#[test]
fn one_agreement_with_two_payers_is_never_one_of_them() {
    let twice = format!("{MEMBERSHIPS}M1,ben,C1,L1,active,129.00,USD,2030-01-01,2030-03-31\n");
    let people = "id,membership_id,person_id\nX1,M1,cleo\n";
    let c = with(&[("memberships", &twice), ("membership_people", people)], &Known::new());
    assert!(refusal(&c).contains("they do not name the same payer: ada or ben. Harbor does not choose"));
    // Both rows are refused, each with its line, and both name both payers.
    let mut rows: Vec<_> = c.problems.iter().filter(|p| p.file == "memberships").map(|p| (p.line, p.column.as_deref(), p.message.as_str())).collect();
    rows.sort_unstable();
    assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), [Some(2), Some(3)]);
    assert_eq!((rows[0].1, rows[0].2), (rows[1].1, rows[1].2));
    // Nobody bills it, and everybody it is about is known.
    let left = &c.unbilled[0];
    assert_eq!(left.payers.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), ["ada", "ben"]);
    assert_eq!((left.covers.as_slice(), left.from, left.lines.as_slice()), (["cleo".to_string()].as_slice(), Some(d("2030-04-01")), [2, 3].as_slice()));
    assert_eq!(c.unbilled.len(), 1);
}

#[test]
fn every_paid_membership_that_is_refused_is_one_that_nobody_bills() {
    let row = |change: &[(&str, &str)]| {
        let mut row = MEMBERSHIPS.lines().nth(1).unwrap().to_string();
        for (from, to) in change {
            assert!(row.contains(from), "{from}");
            row = row.replacen(from, to, 1);
        }
        with(
            &[("memberships", &format!("{}\n{row}\n", MEMBERSHIPS.lines().next().unwrap())), ("membership_people", "id,membership_id,person_id\nX1,M1,cleo\n")],
            &Known::new(),
        )
    };
    let left = |change: &[(&str, &str)]| {
        let c = row(change);
        assert_eq!(rows(&c.files, "memberships").len(), 0, "{change:?}");
        c.unbilled
    };
    assert!(row(&[(",active,", ",active,")]).unbilled.is_empty(), "taken, so Harbor bills it");
    // The price, the first day, the plan, the payer, and a club that nobody knows.
    for (change, amount, payers) in [
        ((",129.00,", ",eighty,"), None, 1),
        ((",2030-01-01,", ",,"), Some(12_900), 1),
        ((",L1,", ",L9,"), Some(12_900), 1),
        ((",ada,", ",,"), Some(12_900), 0),
        ((",C1,", ",C9,"), Some(12_900), 1),
        ((",USD,", ",,"), None, 1),
        // The number of values is wrong, so no column can be trusted.
        ((",129.00,", ",129,00,"), None, 0),
    ] {
        let all = left(&[change]);
        assert_eq!((all.len(), all[0].id.as_str(), all[0].prices.first().copied(), all[0].payers.len()), (1, "M1", amount, payers), "{change:?}");
        assert_eq!((all[0].lines.as_slice(), all[0].covers.as_slice()), ([2].as_slice(), ["cleo".to_string()].as_slice()), "{change:?}");
    }
    // Free or over, and a state that cannot be read does not make it either.
    let bad = (",L1,", ",L9,");
    assert!(left(&[bad, (",129.00,", ",0.00,")]).is_empty());
    assert!(left(&[bad, (",active,", ",ended,")]).is_empty());
    assert_eq!(left(&[bad, (",active,", ",gone,")]).len(), 1);
}

#[test]
fn a_file_whose_columns_cannot_be_read_holds_only_paid_memberships() {
    let no_price = "id,payer_person_id,club_id,plan_id,state,currency,starts_on\nM1,ada,C1,L1,active,USD,2030-01-01\nM2,ben,C1,L1,ended,USD,2030-01-01\n";
    let c = with(&[("memberships", no_price)], &Known::new());
    assert_eq!(c.unbilled.iter().map(|u| u.lines[0]).collect::<Vec<_>>(), [2, 3], "without the column no row says enough");
}

#[test]
fn harbor_never_chooses_between_two_prices_for_one_membership() {
    let again = |first: &str, price: &str| with(&[("memberships", &format!("{first}M1,ada,C1,L1,active,{price},USD,2030-01-01,2030-03-31\n"))], &Known::new());
    let taken = |c: &Checked| rows(&c.files, "memberships").len();
    let c = again(MEMBERSHIPS, "99.00");
    let mut said: Vec<_> = c.problems.iter().filter(|p| p.file == "memberships").map(|p| (p.line, p.message.as_str())).collect();
    said.sort_unstable();
    assert_eq!((taken(&c), said.len(), said[0].0, said[1].0), (0, 2, Some(2), Some(3)));
    assert_eq!(said[0].1, said[1].1);
    assert!(said[0].1.contains("they do not have the same price: 129.00 USD or 99.00 USD."), "{}", said[0].1);
    assert_eq!((c.unbilled.len(), c.unbilled[0].prices.as_slice(), c.unbilled[0].lines.as_slice()), (1, [12_900, 9_900].as_slice(), [2, 3].as_slice()));
    // One that is free here and not there is a question too, and so is a price that cannot be read.
    let c = again(&MEMBERSHIPS.replace(",129.00,", ",0.00,"), "99.00");
    assert_eq!((taken(&c), c.unbilled[0].prices.as_slice()), (0, [0, 9_900].as_slice()));
    let c = again(MEMBERSHIPS, "eighty");
    assert_eq!((taken(&c), c.unbilled[0].prices.as_slice()), (0, [12_900].as_slice()));
    // The same price written in another way is the same, and Harbor bills the first row.
    let c = again(MEMBERSHIPS, "129");
    assert_eq!((taken(&c), c.unbilled.len()), (1, 0));
}

#[test]
fn harbor_never_chooses_between_two_ends_for_one_membership() {
    let columns = "id,payer_person_id,club_id,plan_id,state,amount,currency,starts_on,billed_through,ends_on\n";
    let both = |first: &str, second: &str| with(&[("memberships", &format!("{columns}M1,ada,C1,L1,{first}\nM1,ada,C1,L1,{second}\n"))], &Known::new());
    let (open, past) = ("active,129.00,USD,2030-01-01,2030-03-31,", "ended,129.00,USD,2030-01-01,2030-03-31,2030-03-31");
    // The first would go on being billed, or the second would not be.
    for (first, second) in [(open, past), (past, open), (open, "active,129.00,USD,2030-01-01,2030-04-30,"), (open, "frozen,129.00,USD,2030-01-01,2030-03-31,")]
    {
        let c = both(first, second);
        let said: Vec<_> = c.problems.iter().filter(|p| p.file == "memberships").map(|p| p.message.as_str()).collect();
        assert_eq!((rows(&c.files, "memberships").len(), said.len(), c.unbilled.len()), (0, 2, 1), "{first} and {second}: {said:?}");
        assert!(said[0] == said[1] && said[0].contains("they do not have the same state and days: "), "{}", said[0]);
        assert_eq!(c.unbilled[0].lines, [2, 3]);
    }
    let said = both(open, past).problems.iter().find(|p| p.file == "memberships").unwrap().message.clone();
    assert!(
        said.contains(
            "active, from 2030-01-01, billed through 2030-03-31, no last day; or ended, from 2030-01-01, billed through 2030-03-31, last day 2030-03-31."
        ),
        "{said}"
    );
    // A later row that leaves out the day it was billed through adds nothing. When the first leaves it out, months could be billed again.
    let unsaid = "active,129.00,USD,2030-01-01,,";
    assert_eq!(rows(&both(open, unsaid).files, "memberships").len(), 1);
    let c = both(unsaid, open);
    assert_eq!((rows(&c.files, "memberships").len(), c.unbilled.len()), (0, 1));
    // Nobody would be billed by either.
    let c = both(past, "ended,129.00,USD,2030-01-01,2030-02-28,2030-02-28");
    assert_eq!((rows(&c.files, "memberships").len(), c.unbilled.len()), (1, 0));
}

#[test]
fn a_membership_that_is_over_is_nobodys_only_when_no_row_says_otherwise() {
    let over = "id,payer_person_id,club_id,plan_id,state,amount,currency,starts_on,billed_through,ends_on\nM1,ada,C1,L1,ended,129.00,USD,2030-01-01,2030-03-31,2030-03-31\n";
    let active = "M1,ben,C1,L1,active,129.00,USD,2030-01-01,2030-03-31,\n";
    let counts = |c: Checked| (rows(&c.files, "memberships").len(), c.unsettled.len(), c.unbilled.len());
    let two_rests = format!("{HEAD}S1,M1,ben,,rest,,,,,\nS2,M1,cleo,,rest,,,,,\n");
    assert_eq!(counts(with(&[("memberships", over), ("membership_payers", &two_rests)], &Known::new())), (0, 1, 0));
    assert_eq!(counts(with(&[("memberships", &format!("{over}{active}"))], &Known::new())), (0, 1, 1));
    // Without a last day the row is refused before anybody looks at who pays.
    let unsaid = over.replace(",2030-03-31,2030-03-31\n", ",2030-03-31,\n");
    assert_eq!(counts(with(&[("memberships", &unsaid)], &Known::new())), (0, 0, 0));
    assert_eq!(counts(with(&[("memberships", &format!("{unsaid}{active}"))], &Known::new())), (0, 0, 1));
}

#[test]
fn a_file_that_does_not_come_again_changes_no_part() {
    let known = Known::from([(SHARED.to_string(), HashSet::from(["M1".to_string()]))]);
    let c = with(&[], &known);
    assert_eq!((c.refused(), c.shares.said, c.as_is.len()), (0, Said::Before, 1));
    assert_eq!(c.problems.len(), 1);
    assert!(c.problems[0].message.contains("says nothing about them now: M1. Harbor keeps the parts as they are"));
}

#[test]
fn companies_under_near_names_are_asked_about_and_never_made_one() {
    let near = |a: &str, b: &str| {
        let rows = format!("id,name,tax_number\nK1,{a},\nK2,{b},\n");
        let mut all = BASE.to_vec();
        all[2] = ("companies", &rows);
        let c = check(&folder(&all), &Known::new()).unwrap();
        (c.refused(), c.problems.len())
    };
    assert_eq!(near("Quayside Books", "Quayside Books Inc."), (0, 1));
    assert_eq!(near("Lantern & Sons", "Lantern and Sons LLC"), (0, 1));
    assert_eq!(near("Quayside Books", "Quaysid Books"), (0, 1));
    assert_eq!(near("Quayside Books", "Harborview Dental"), (0, 0));
    assert_eq!(near("Quayside Books", "quayside books"), (1, 1));
}

#[test]
fn nobody_pays_more_than_there_is() {
    let always = |who, pays| Part { who, pays, from: None, to: None };
    let fee = share(1_500, "own", &[always("a", Pays::Amount(4_000)), always("b", Pays::Share(250_000)), always("c", Pays::Rest)], d("2030-04-01"));
    // A percent is of the whole, and what is left of it is nothing.
    assert_eq!(fee, [("a", 1_500), ("b", 0), ("c", 0), ("own", 0)]);
    let rest = share(12_900, "own", &[always("a", Pays::Rest), always("b", Pays::Amount(4_000))], d("2030-04-01"));
    assert_eq!(rest, [("b", 4_000), ("a", 8_900), ("own", 0)]);
}

proptest::proptest! {
    #[test]
    fn the_parts_always_come_to_the_amount(amount in 0_i64..5_000_000, parts in proptest::collection::vec((0_i64..3_000_000, 0_i64..4), 0..6)) {
        let pays = |v: i64, kind: i64| match kind {
            0 => Pays::Amount(v),
            1 => Pays::Share(v % 1_000_001),
            2 => Pays::Agreement(v % 1_000_001),
            _ => Pays::Rest,
        };
        let parts: Vec<Part<usize>> = parts.iter().enumerate().map(|(n, (v, kind))| Part { who: n, pays: pays(*v, *kind), from: None, to: None }).collect();
        let paid = share(amount, 99, &parts, d("2030-04-01"));
        proptest::prop_assert_eq!(paid.iter().map(|p| p.1).sum::<i64>(), amount);
        proptest::prop_assert!(paid.iter().all(|p| p.1 >= 0));
    }
}

/// The first bills of a run, of an import and of the list for a switch all have to come to these.
#[test]
fn the_first_bill_of_everybody_to_the_cent() {
    let part = |who, pays, from: &str, to: &str| Part { who, pays, from: (!from.is_empty()).then(|| d(from)), to: (!to.is_empty()).then(|| d(to)) };
    let all = [
        part("ben", Pays::Share(333_333), "", ""),
        part("cleo", Pays::Amount(4_000), "2030-04-15", ""),
        part("dora", Pays::Amount(500), "", "2030-04-15"),
        part("quayside", Pays::Rest, "", ""),
    ];
    // A part counts from the first bill that begins on or after its first day.
    assert_eq!(share(12_900, "ada", &all, d("2030-04-01")), [("ben", 4_300), ("dora", 500), ("quayside", 8_100), ("ada", 0)]);
    assert_eq!(share(12_900, "ada", &all, d("2030-05-01")), [("ben", 4_300), ("cleo", 4_000), ("quayside", 4_600), ("ada", 0)]);
    assert_eq!(share(0, "ada", &all, d("2030-05-01")), [("ben", 0), ("cleo", 0), ("quayside", 0), ("ada", 0)]);
    assert_eq!(share(12_900, "ada", &all[..2], d("2030-05-01")), [("ben", 4_300), ("cleo", 4_000), ("ada", 4_600)]);
    // 32.9595: an agreement is rounded down, any other percent to the nearest cent.
    assert_eq!(share(12_900, "ada", &[part("quayside", Pays::Agreement(255_500), "", "")], d("2030-04-01")), [("quayside", 3_295), ("ada", 9_605)]);
    assert_eq!(share(12_900, "ada", &[part("quayside", Pays::Share(255_500), "", "")], d("2030-04-01")), [("quayside", 3_296), ("ada", 9_604)]);
}

#[test]
fn two_sides_are_apart_from_the_first_day_that_somebody_pays_another_amount() {
    let part = |who, pays, from: &str, to: &str| Part { who, pays, from: (!from.is_empty()).then(|| d(from)), to: (!to.is_empty()).then(|| d(to)) };
    let half = [part("ben", Pays::Share(500_000), "", "")];
    let first = d("2030-04-01");
    type One<'a> = (&'static str, &'a [Part<&'static str>], &'a Prices);
    let between = |one: One, other: One, until| {
        let (a, b): (Vec<_>, Vec<_>) = (one.2.turns().collect(), other.2.turns().collect());
        let (one_on, other_on) = (|day| one.2.on(day), |day| other.2.on(day));
        let one = Side { own: one.0, parts: one.1, price: &one_on, turns: &a };
        apart(&one, &Side { own: other.0, parts: other.1, price: &other_on, turns: &b }, first, until)
    };
    let price = Prices { usual: 10_000, changes: Vec::new() };
    let differ = |one: (&'static str, &[Part<&'static str>]), other: (&'static str, &[Part<&'static str>]), until| {
        between((one.0, one.1, &price), (other.0, other.1, &price), until)
    };
    assert_eq!(differ(("ada", &half), ("ada", &half), None), None);
    // The same said in another way.
    assert_eq!(differ(("ada", &half), ("ben", &[part("ada", Pays::Amount(5_000), "", "")]), None), None);
    assert_eq!(differ(("ada", &half), ("ada", &[]), None), Some((first, vec![("ada", 5_000, 10_000), ("ben", 5_000, 0)])));
    assert_eq!(differ(("ada", &[]), ("ben", &[]), None), Some((first, vec![("ada", 10_000, 0), ("ben", 0, 10_000)])));
    // One that ended before the first day, one that ends after it, and one that begins after the membership has ended.
    assert_eq!(differ(("ada", &[part("ben", Pays::Rest, "", "2030-03-31")]), ("ada", &[]), None), None);
    let ends = [part("ben", Pays::Share(500_000), "", "2030-05-31")];
    assert_eq!(differ(("ada", &half), ("ada", &ends), None).unwrap().0, d("2030-06-01"));
    assert_eq!(differ(("ada", &half), ("ada", &ends), Some(d("2030-05-31"))), None);
    // Half of the price and 50.00 are the same until the price changes.
    let fixed = [part("ben", Pays::Amount(5_000), "", "")];
    let rises = Prices { usual: 10_000, changes: vec![(d("2030-07-01"), None, 11_000)] };
    let apart_then = Some((d("2030-07-01"), vec![("ada", 5_500, 6_000), ("ben", 5_500, 5_000)]));
    assert_eq!(between(("ada", &half, &rises), ("ada", &fixed, &rises), None), apart_then);
    // Another price on one side is as wrong as another payer, and each side is divided from its own.
    let more = Prices { usual: 12_000, changes: Vec::new() };
    assert_eq!(between(("ada", &half, &more), ("ada", &half, &price), None), Some((first, vec![("ada", 6_000, 5_000), ("ben", 6_000, 5_000)])));
    assert_eq!(between(("ada", &[], &rises), ("ada", &[], &price), None), Some((d("2030-07-01"), vec![("ada", 11_000, 10_000)])));
    assert_eq!(between(("ada", &[], &rises), ("ada", &[], &price), Some(d("2030-06-30"))), None);
}

/// An agreement counts from its own day, also inside a month, and a whole month is the same either way.
#[test]
fn an_agreement_comes_to_the_same_on_the_bill() {
    let id = uuid::Uuid::from_u128;
    let life = |from: &str| Life {
        starts_on: d("2030-01-01"),
        ends_on: None,
        void_from: None,
        commitment_ends_on: None,
        terms: vec![Term {
            from: d("2030-01-01"),
            plan_id: id(1),
            plan: "Monthly".into(),
            cadence: Cadence::Monthly,
            covers: 1,
            notice_days: 0,
            club_id: id(2),
            account_id: id(3),
            currency: "USD".into(),
        }],
        prices: vec![Price { from: d("2030-01-01"), to: None, amount_minor: 12_900, reason: "imported".into(), note: None, approved_by: None }],
        extras: vec![],
        freezes: vec![],
        people: vec![],
        addons: vec![],
        shares: vec![Share { from: d(from), to: None, agreement_id: id(4), company_id: id(5), company: "Quayside Books".into(), basis_points: 2_555 }],
        charges: vec![],
        free: vec![],
    };
    let april =
        |from: &str| -> Vec<(i64, i64)> { due(&life(from), d("2030-04-01"), d("2030-04-30"), 1).iter().map(|l| (l.amount_minor, l.company_minor)).collect() };
    assert_eq!(april("2030-04-01"), [(9_605, 3_295)]);
    assert_eq!(april("2030-04-16"), [(6_450, 0), (4_802, 1_648)]);
}
